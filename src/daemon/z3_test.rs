//! Optional, one-shot display check for #62. The service owns the timer,
//! including when the window closes, and keeps polling and driving cooling.
use super::{Daemon, Slot, LIQUID_CRITICAL_C};
use crate::drivers::{kraken3::Screen, Reading};
use anyhow::{bail, ensure, Context, Result};
use camless_core::status::{Z3Memory, Z3Sample};
use std::collections::HashSet;
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

pub(super) struct Active {
    pub(super) until: Instant,
    id: String,
    before: Z3Sample,
    original: Screen,
    selected: u8,
    polls: u32,
    reply: SyncSender<Result<String>>,
}

// Use the current table. Slot addresses and order differed between beta.4
// and beta.5. Metadata can identify the layout, never the picture itself.
fn choose(memory: &Z3Memory, original: Screen) -> Result<u8> {
    let mut chosen = None;
    for (i, slot) in memory.slots.iter().enumerate() {
        let Some(s) = slot else { continue };
        let start = u32::from(s.start_kib);
        let end = start + u32::from(s.size_kib);
        ensure!(s.size_kib > 0 && end <= memory.usable_kib, "invalid image range");
        for other in memory.slots[..i].iter().flatten() {
            let at = u32::from(other.start_kib);
            ensure!(
                end <= at || at + u32::from(other.size_kib) <= start,
                "overlapping LCD slots"
            );
        }
        let n = i as u8;
        if original != Screen::Slot(n)
            && s.status == 2
            && s.size_kib == 101
            && s.asset == n + 1
            && s.asset_type == 1
            && s.graphics == 1
        {
            chosen.get_or_insert(n);
        }
    }
    chosen.context("No other matching frame. Stop the camless service, show KrakenDial in CAM for 30 seconds, quit CAM from the tray, then start the service.")
}

pub(super) fn healthy(r: &Reading) -> bool {
    r.sensors
        .iter()
        .any(|&(name, c)| name == "liquid" && (0.0..LIQUID_CRITICAL_C).contains(&c))
        && r.fans
            .iter()
            .any(|(name, f)| *name == "pump" && matches!(f.rpm, Some(1..=65534)))
}

fn prepare(s: &mut Slot) -> Result<(Z3Sample, Screen, u8)> {
    ensure!(
        s.failures == 0 && s.reading.as_ref().is_some_and(healthy),
        "check the liquid temperature and pump speed"
    );
    let dev = s.dev.as_mut().context("Z3 disconnected")?;
    let before = dev.z3_memory()?;
    ensure!(before.memory.firmware == [5, 11, 0], "requires Z3 firmware 5.11.0");
    let original = dev.z3_screen(None).context("initial screen")?;
    let n = choose(&before.memory, original)?;
    ensure!(
        dev.z3_test_poll().is_ok_and(|r| healthy(&r)),
        "check the liquid temperature and pump speed before testing"
    );
    Ok((before, original, n))
}

impl Daemon {
    pub(super) fn start_z3_test(&mut self, running: &HashSet<String>, reply: SyncSender<Result<String>>) {
        let mut ready = || -> Result<_> {
            ensure!(!self.has_critical_liquid(), "liquid temperature too high");
            let s = self.z3_slot(running)?;
            let (before, original, selected) = prepare(s)?;
            let dev = s.dev.as_mut().context("Z3 disconnected")?;
            if let Err(e) = dev.z3_screen(Some(Screen::Slot(selected))) {
                // A missing response does not imply the screen stayed on liquid.
                return match dev.z3_screen(Some(Screen::Liquid)) {
                    Ok(_) => Err(e.context("slot switch failed, liquid restored")),
                    Err(back) => bail!("slot switch failed ({e:#}). Check LCD, liquid not confirmed ({back:#})"),
                };
            }
            Ok((s.id().to_owned(), before, original, selected))
        };
        match ready() {
            Ok((id, before, original, selected)) => {
                self.z3_test = Some(Active {
                    until: Instant::now() + Duration::from_secs(5),
                    id,
                    before,
                    original,
                    selected,
                    polls: 0,
                    reply,
                });
            }
            Err(e) => {
                let _ = reply.send(Err(e));
            }
        }
    }

    pub(super) fn check_z3_test(&mut self, critical: bool, running: &HashSet<String>) {
        let Some(test) = &mut self.z3_test else { return };
        let slot = self.slots.iter().find(|s| s.id() == test.id);
        let reason = if critical {
            "liquid temperature too high"
        } else if self.scan.is_some() {
            "fan scan started"
        } else if running.is_empty() || running.contains("nzxt cam.exe") {
            "could not confirm CAM stayed closed"
        } else if !slot.is_some_and(|s| s.dev.is_some() && s.failures == 0 && s.reading.as_ref().is_some_and(healthy)) {
            "lost cooling readings"
        } else {
            test.polls += 1;
            return;
        };
        self.finish_z3_test(Some(reason));
    }

    pub(super) fn finish_z3_test(&mut self, abort: Option<&str>) {
        let Some(test) = self.z3_test.take() else { return };
        let result = (|| {
            let dev = self
                .slots
                .iter_mut()
                .find(|s| s.id() == test.id)
                .and_then(|s| s.dev.as_mut())
                .context("Z3 disconnected. Check LCD, liquid not confirmed")?;
            dev.z3_screen(Some(Screen::Liquid))
                .context("check LCD, liquid not confirmed")?;
            if let Some(reason) = abort {
                bail!("test stopped ({reason}), liquid restored");
            }
            ensure!(test.polls > 0, "liquid restored, no cooling polls during test");
            ensure!(
                dev.z3_test_poll().is_ok_and(|r| healthy(&r)),
                "liquid restored, check cooling readings"
            );
            let after = dev.z3_memory().context("liquid restored, final slot check")?;
            ensure!(
                after.device_hash == test.before.device_hash && after.memory == test.before.memory,
                "liquid restored, LCD table or device changed"
            );
            Ok(format!(
                "Z3 5.11.0: {:?} -> slot {} -> Liquid. Both switches confirmed. {} cooling polls. Slot table unchanged.",
                test.original, test.selected, test.polls,
            ))
        })();
        let _ = test.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::tests::test_daemon;
    use crate::drivers::{kraken3::Z3, Driver, FanReading, Found};
    use camless_core::{
        config::Config,
        lighting::Lighting,
        status::{Device, Unit, Z3Slot},
    };
    use std::{
        cell::RefCell,
        ffi::CString,
        rc::Rc,
        sync::mpsc::{sync_channel, Receiver},
    };

    fn table() -> Z3Memory {
        let slots = std::array::from_fn(|i| {
            Some(Z3Slot {
                asset: i as u8 + 1,
                status: 2,
                start_kib: i as u16 * 101,
                size_kib: 101,
                asset_type: 1,
                graphics: 1,
            })
        });
        Z3Memory {
            firmware: [5, 11, 0],
            usable_kib: 24320,
            max_flash_size: 255,
            slots,
        }
    }

    #[test]
    fn only_a_different_complete_nonoverlapping_frame_is_eligible() {
        let mut m = table();
        assert_eq!(choose(&m, Screen::Slot(0)).unwrap(), 1);
        m.slots[15].as_mut().unwrap().start_kib = 100;
        assert!(choose(&m, Screen::Liquid).is_err());
        m.slots[15].as_mut().unwrap().start_kib = 24319;
        assert!(choose(&m, Screen::Liquid).is_err());
        m.slots.fill(None);
        assert!(choose(&m, Screen::Liquid).is_err());
        let slot = table().slots[3].unwrap();
        for bad in [
            Z3Slot { status: 0, ..slot },
            Z3Slot { asset: 2, ..slot },
            Z3Slot { graphics: 2, ..slot },
            Z3Slot { asset_type: 2, ..slot },
            Z3Slot { size_kib: 100, ..slot },
        ] {
            m.slots[3] = Some(bad);
            assert!(choose(&m, Screen::Liquid).is_err());
        }
        m.slots[3] = Some(slot);
        assert!(choose(&m, Screen::Slot(3)).is_err());
        assert_eq!(choose(&m, Screen::Liquid).unwrap(), 3);
    }

    fn reading() -> Reading {
        Reading {
            sensors: vec![("liquid", 33.0)],
            fans: vec![(
                "pump",
                FanReading {
                    rpm: Some(1700),
                    ..Default::default()
                },
            )],
        }
    }

    #[derive(Default)]
    struct State {
        switches: Vec<Screen>,
        fail: Option<Screen>,
        changed: bool,
        polls: usize,
        lost: bool,
    }

    struct Fake(Rc<RefCell<State>>);
    impl Driver for Fake {
        fn describe(&self) -> Device {
            Device {
                firmware: Some("5.11.0".into()),
                ..Default::default()
            }
        }
        fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
            vec![("liquid", "Liquid", Unit::Celsius)]
        }
        fn set_duties(&mut self, _: &[(&str, u8)]) -> Result<()> {
            Ok(())
        }
        fn set_lighting(&mut self, _: &str, _: &Lighting) -> Result<()> {
            unreachable!()
        }
        fn poll(&mut self) -> Result<Reading> {
            let mut s = self.0.borrow_mut();
            s.polls += 1;
            ensure!(!s.lost, "private device path");
            Ok(reading())
        }
        fn z3_screen(&mut self, select: Option<Screen>) -> Result<Screen> {
            let mut s = self.0.borrow_mut();
            if let Some(target) = select {
                s.switches.push(target);
                ensure!(s.fail != select, "missing ACK");
            }
            Ok(select.unwrap_or(Screen::Liquid))
        }
        fn z3_memory(&mut self) -> Result<Z3Sample> {
            let mut memory = table();
            if self.0.borrow().changed {
                memory.slots[3] = None;
            }
            Ok(Z3Sample {
                device_hash: [42; 32],
                memory,
            })
        }
    }

    fn fixture() -> (Daemon, Rc<RefCell<State>>) {
        let state = Rc::new(RefCell::new(State::default()));
        let mut d = test_daemon(Config::default());
        let mut slot = Slot::new(Found {
            model: &Z3,
            id: "kraken-z3".into(),
            path: CString::new("test").unwrap(),
        });
        let dev = Fake(state.clone());
        slot.info = dev.describe();
        slot.info.id = "kraken-z3".into();
        slot.sensors = dev.sensors();
        slot.reading = Some(reading());
        slot.dev = Some(Box::new(dev));
        slot.applied = true;
        d.slots.push(slot);
        (d, state)
    }
    fn running() -> HashSet<String> {
        HashSet::from(["camless.exe".into()])
    }
    fn start(d: &mut Daemon) -> Receiver<Result<String>> {
        let (tx, rx) = sync_channel(1);
        d.start_z3_test(&running(), tx);
        rx
    }
    fn error(rx: Receiver<Result<String>>) -> String {
        format!("{:#}", rx.try_recv().unwrap().unwrap_err())
    }

    #[test]
    fn polls_cooling_and_restores_once_without_waiting_in_the_loop() {
        let (mut d, state) = fixture();
        let now = Instant::now();
        let result = start(&mut d);
        assert!(d.z3_test.as_ref().unwrap().until >= now + Duration::from_secs(5));
        assert!(error(start(&mut d)).contains("already running"));
        assert!(d.z3_memory(&running()).is_err());
        for _ in 0..3 {
            d.poll(0);
            d.drive(false);
            d.check_z3_test(false, &running());
            assert!(result.try_recv().is_err());
        }
        d.finish_z3_test(None);
        d.shutdown();
        let msg = result.try_recv().unwrap().unwrap();
        assert!(msg.contains("3 cooling polls") && !msg.contains("42"));
        assert_eq!(state.borrow().polls, 5);
        assert_eq!(state.borrow().switches, [Screen::Slot(0), Screen::Liquid]);
    }

    #[test]
    fn refuses_unsafe_start_without_a_switch() {
        let (mut d, state) = fixture();
        let (tx, rx) = sync_channel(1);
        d.start_z3_test(&HashSet::from(["nzxt cam.exe".into()]), tx);
        assert!(error(rx).contains("quit NZXT CAM"));
        state.borrow_mut().lost = true;
        assert!(error(start(&mut d)).contains("pump speed"));
        state.borrow_mut().lost = false;
        d.slots[0].reading.as_mut().unwrap().fans[0].1.rpm = Some(0);
        assert!(error(start(&mut d)).contains("pump speed"));
        d.slots[0].reading.as_mut().unwrap().sensors[0].1 = LIQUID_CRITICAL_C;
        assert!(error(start(&mut d)).contains("too high"));
        assert!(state.borrow().switches.is_empty());
    }

    #[test]
    fn interruption_or_failed_switch_still_attempts_liquid_once() {
        for reason in [
            "service stopping",
            "too high",
            "stayed closed",
            "lost cooling",
            "switch failed",
        ] {
            let (mut d, state) = fixture();
            if reason == "switch failed" {
                state.borrow_mut().fail = Some(Screen::Slot(0));
            }
            let result = start(&mut d);
            match reason {
                "service stopping" => d.shutdown(),
                "too high" => d.check_z3_test(true, &running()),
                "stayed closed" => d.check_z3_test(false, &HashSet::from(["nzxt cam.exe".into()])),
                "lost cooling" => {
                    state.borrow_mut().lost = true;
                    d.poll(0);
                    d.check_z3_test(false, &running());
                }
                _ => {}
            }
            let msg = error(result);
            assert!(msg.contains(reason) && msg.contains("liquid restored"), "{msg}");
            assert!(d.z3_test.is_none());
            assert_eq!(state.borrow().switches, [Screen::Slot(0), Screen::Liquid]);
        }
    }

    #[test]
    fn reports_incomplete_recovery_and_never_exposes_usb_errors() {
        for reason in [
            "liquid not confirmed",
            "table or device changed",
            "check cooling readings",
        ] {
            let (mut d, state) = fixture();
            let result = start(&mut d);
            d.poll(0);
            d.check_z3_test(false, &running());
            match reason {
                "liquid not confirmed" => state.borrow_mut().fail = Some(Screen::Liquid),
                "table or device changed" => state.borrow_mut().changed = true,
                _ => state.borrow_mut().lost = true,
            }
            d.finish_z3_test(None);
            let msg = error(result);
            assert!(msg.contains(reason) && !msg.contains("private"), "{msg}");
            assert_eq!(state.borrow().switches, [Screen::Slot(0), Screen::Liquid]);
        }
    }
}
