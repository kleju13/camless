//! Windows cards only. Compare feedback with the last successful, clamped
//! command. Never chase a transient RPM change or keep fighting another app.
use crate::drivers::{Driver, FanReading, Reading};
use anyhow::{bail, Context, Result};
use camless_core::lighting::Lighting;
use camless_core::status::{Device, GpuControl, Unit};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Sample {
    pub fan: FanReading,
    pub manual: Option<bool>,
    pub target: Option<u8>,
}

pub(super) trait Card {
    fn describe(&self) -> Device;
    fn read(&self, i: usize) -> Result<Sample>;
    fn set(&mut self, i: usize, duty: u8) -> Result<()>;
    fn reset(&mut self, i: usize) -> Result<()>;
    fn max(&self) -> u8;
}

#[derive(Default)]
struct Watch {
    last: Option<u8>,
    missed: u8,
    since: Option<Instant>,
    recovered: Option<Instant>,
    retry: bool,
    status: GpuControl,
}

impl Watch {
    fn clear(&mut self) {
        let GpuControl { manual, target, .. } = self.status;
        *self = Self { status: GpuControl { manual, target, ..Default::default() }, ..Default::default() };
    }

    fn observe(&mut self, sample: &Sample, now: Instant) {
        self.status.manual = sample.manual;
        self.status.target = sample.target;
        let Some(last) = self.last else { return };
        if self.status.paused || self.retry {
            return;
        }
        // A slow ramp is normal. Compare the driver's target, not RPM or
        // instantaneous duty, unless the card reports a complete stop.
        let stopped = sample.fan.duty == Some(0) || sample.fan.rpm == Some(0);
        let lost = sample.manual == Some(false) || sample.target.is_some_and(|t| t.abs_diff(last) > 2);
        if !stopped && !lost {
            self.missed = 0;
            self.since = None;
            if now.duration_since(*self.recovered.get_or_insert(now)) >= Duration::from_secs(30) {
                self.status.retried = false;
            }
            return;
        }
        self.recovered = None;
        self.missed = self.missed.saturating_add(1);
        let elapsed = now.duration_since(*self.since.get_or_insert(now));
        if self.missed >= 3 && elapsed >= Duration::from_secs(2) {
            self.status.paused = self.status.retried;
            self.retry = !self.status.paused;
        }
    }
}

pub(super) struct Controlled<C: Card> {
    card: C,
    info: Device,
    watches: Vec<Watch>,
}

impl<C: Card> Controlled<C> {
    pub fn new(card: C) -> Self {
        let info = card.describe();
        let watches = info.fans.iter().map(|_| Watch::default()).collect();
        Self { card, info, watches }
    }

    fn poll_at(&mut self, now: Instant) -> Result<Reading> {
        let mut reading = Reading::default();
        for (i, fan) in self.info.fans.iter().enumerate() {
            let sample = self.card.read(i)?;
            self.watches[i].observe(&sample, now);
            reading.fans.push((crate::drivers::static_id(&fan.id), sample.fan));
        }
        Ok(reading)
    }

    fn hand_back(&mut self, i: usize) -> Result<()> {
        let watch = &mut self.watches[i];
        if watch.last.is_some() {
            let result = self.card.reset(i);
            watch.status.reset_failed = result.is_err();
            if result.is_err() {
                watch.status.paused = true;
            }
            result?;
            watch.last = None;
        }
        if !watch.status.paused {
            watch.clear();
        }
        Ok(())
    }
}

impl<C: Card> Driver for Controlled<C> {
    fn describe(&self) -> Device {
        let mut info = self.info.clone();
        self.update_status(&mut info);
        info
    }

    fn update_status(&self, info: &mut Device) {
        for (fan, watch) in info.fans.iter_mut().zip(&self.watches) {
            fan.gpu_control = Some(watch.status.clone());
        }
    }

    fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
        Vec::new()
    }

    fn poll(&mut self) -> Result<Reading> {
        self.poll_at(Instant::now())
    }

    fn needs_duty(&self, id: &str) -> bool {
        self.info.fans.iter().zip(&self.watches).any(|(f, w)| f.id == id && w.retry)
    }

    fn set_duties(&mut self, duties: &[(&str, u8)]) -> Result<()> {
        for &(id, duty) in duties {
            let i = self.info.fans.iter().position(|f| f.id == id).context("unknown GPU fan")?;
            if self.watches[i].status.paused {
                continue;
            }
            if duty == 0 {
                // Only the card can decide whether zero RPM is possible.
                self.hand_back(i)?;
                continue;
            }
            let duty = duty.clamp(self.info.fans[i].min_duty, self.card.max());
            self.card.set(i, duty)?;
            let watch = &mut self.watches[i];
            watch.last = Some(duty);
            if watch.retry {
                watch.retry = false;
                watch.status.retried = true;
                watch.missed = 0;
                watch.since = None;
            }
        }
        Ok(())
    }

    fn release_unused(&mut self, used: &[&str]) -> Result<()> {
        let mut result = Ok(());
        for i in 0..self.watches.len() {
            let unused = !used.contains(&self.info.fans[i].id.as_str());
            if unused || self.watches[i].status.paused {
                if let Err(e) = self.hand_back(i) {
                    result = Err(e);
                } else if unused {
                    self.watches[i].clear();
                }
            }
        }
        result
    }

    fn release(&mut self) -> Result<()> {
        self.release_unused(&[])
    }

    fn set_lighting(&mut self, _: &str, _: &Lighting) -> Result<()> {
        bail!("no lighting on a GPU fan channel")
    }
}

impl<C: Card> Drop for Controlled<C> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camless_core::status::FanChannel;

    #[derive(Default)]
    struct Mock {
        samples: [Sample; 2],
        writes: Vec<(usize, u8)>,
        resets: Vec<usize>,
        refuse_reset: bool,
    }

    impl Card for Mock {
        fn describe(&self) -> Device {
            Device {
                fans: ["fan1", "fan2"].map(|id| FanChannel { id: id.into(), min_duty: 30, ..Default::default() }).into(),
                ..Default::default()
            }
        }
        fn max(&self) -> u8 {
            95
        }
        fn read(&self, i: usize) -> Result<Sample> {
            let s = &self.samples[i];
            Ok(Sample { fan: s.fan, manual: s.manual, target: s.target })
        }
        fn set(&mut self, i: usize, duty: u8) -> Result<()> {
            self.writes.push((i, duty));
            Ok(())
        }
        fn reset(&mut self, i: usize) -> Result<()> {
            self.resets.push(i);
            if self.refuse_reset {
                bail!("reset refused");
            }
            Ok(())
        }
    }

    fn gpu() -> Controlled<Mock> {
        let mut d = Controlled::new(Mock::default());
        d.set_duties(&[("fan1", 55), ("fan2", 60)]).unwrap();
        d
    }

    fn polls(d: &mut Controlled<Mock>, start: Instant, seconds: std::ops::Range<u64>) {
        for t in seconds {
            d.poll_at(start + Duration::from_secs(t)).unwrap();
            d.release_unused(&["fan1", "fan2"]).unwrap();
        }
    }

    #[test]
    fn lost_control_retries_once_then_returns_only_that_channel() {
        let mut d = gpu();
        let now = Instant::now();
        d.card.samples[0].fan.duty = Some(0);
        polls(&mut d, now, 3..5);
        assert!(!d.needs_duty("fan1"));
        polls(&mut d, now, 5..6);
        assert!(d.needs_duty("fan1"));
        assert!(!d.needs_duty("fan2"));
        d.set_duties(&[("fan1", 55)]).unwrap();
        assert!(!d.needs_duty("fan1"));
        polls(&mut d, now, 6..80);
        d.set_duties(&[("fan1", 55), ("fan2", 68)]).unwrap();
        assert_eq!(d.card.writes, [(0, 55), (1, 60), (0, 55), (1, 68)]);
        assert_eq!(d.card.resets, [0]);
        assert!(d.describe().fans[0].gpu_control.as_ref().unwrap().paused);
        d.release_unused(&["fan2"]).unwrap();
        d.set_duties(&[("fan1", 49)]).unwrap();
        assert_eq!(d.card.writes.last(), Some(&(0, 49)));
        d.release().unwrap();
        assert_eq!(d.card.resets, [0, 0, 1]);
    }

    #[test]
    fn firmware_auto_and_changed_target_are_independent_signals() {
        let mut d = gpu();
        let now = Instant::now();
        d.card.samples[0].manual = Some(false);
        d.card.samples[1].target = Some(34);
        for ms in [0, 100, 200, 300, 1999] {
            d.poll_at(now + Duration::from_millis(ms)).unwrap();
            assert!(!d.needs_duty("fan1") && !d.needs_duty("fan2"));
        }
        polls(&mut d, now, 2..3);
        assert!(d.needs_duty("fan1") && d.needs_duty("fan2"));
    }

    #[test]
    fn slow_ramp_missing_rpm_and_transient_stop_do_not_force_writes() {
        let mut d = gpu();
        let now = Instant::now();
        d.card.samples[0].fan.rpm = Some(0);
        d.card.samples[1].target = Some(59);
        polls(&mut d, now, 0..2);
        d.card.samples[0].fan.rpm = Some(500);
        d.card.samples[0].fan.duty = Some(33);
        polls(&mut d, now, 2..40);
        assert!(!d.needs_duty("fan1") && !d.needs_duty("fan2"));
        assert!(d.card.resets.is_empty());
    }

    #[test]
    fn stopped_rotor_and_recovery_with_no_policy_or_target_api() {
        let mut d = gpu();
        let now = Instant::now();
        d.card.samples[0].fan.rpm = Some(0);
        polls(&mut d, now, 0..3);
        assert!(d.needs_duty("fan1"));
        d.set_duties(&[("fan1", 55)]).unwrap();
        d.card.samples[0].fan.rpm = Some(1234);
        polls(&mut d, now, 3..35);
        d.card.samples[0].fan.rpm = Some(0);
        polls(&mut d, now, 35..38);
        assert!(d.needs_duty("fan1"));
        assert!(d.card.resets.is_empty());
    }

    #[test]
    fn an_unmanaged_fan_still_reports_the_driver_policy() {
        let mut d = Controlled::new(Mock::default());
        d.card.samples[0].manual = Some(false);
        d.card.samples[0].target = Some(42);
        d.poll().unwrap();
        d.release_unused(&[]).unwrap();
        let info = d.describe();
        let gpu = info.fans[0].gpu_control.as_ref().unwrap();
        assert_eq!((gpu.manual, gpu.target), (Some(false), Some(42)));
        assert!(d.card.resets.is_empty() && d.card.writes.is_empty());
    }

    #[test]
    fn zero_releases_once_and_nonzero_uses_driver_limits() {
        let mut d = Controlled::new(Mock::default());
        d.set_duties(&[("fan1", 0), ("fan2", 1)]).unwrap();
        d.set_duties(&[("fan1", 100), ("fan2", 0)]).unwrap();
        d.set_duties(&[("fan2", 0)]).unwrap();
        assert_eq!(d.card.writes, [(1, 30), (0, 95)]);
        assert_eq!(d.card.resets, [1]);
        d.card.samples[1].fan.rpm = Some(0);
        polls(&mut d, Instant::now(), 0..65);
        assert!(!d.needs_duty("fan2"));
    }

    #[test]
    fn failed_reset_is_reported_and_tried_again_before_any_manual_write() {
        let mut d = gpu();
        let now = Instant::now();
        d.card.samples[0].manual = Some(false);
        polls(&mut d, now, 0..3);
        d.set_duties(&[("fan1", 55)]).unwrap();
        polls(&mut d, now, 3..5);
        d.card.refuse_reset = true;
        d.poll_at(now + Duration::from_secs(5)).unwrap();
        assert!(d.release_unused(&["fan1", "fan2"]).is_err());
        assert!(d.describe().fans[0].gpu_control.as_ref().unwrap().reset_failed);
        d.card.refuse_reset = false;
        d.release_unused(&["fan1", "fan2"]).unwrap();
        assert_eq!(d.card.resets, [0, 0]);
        assert!(!d.describe().fans[0].gpu_control.as_ref().unwrap().reset_failed);
    }
}
