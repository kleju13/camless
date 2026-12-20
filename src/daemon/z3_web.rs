//! One manually started Web Integration session. The renderer has a private
//! queue so public frame posts and old renderer jobs can never reach the Z3.
use super::{z3_test::healthy, Daemon, Event, LcdMode, Slot, FRAME_STALE};
use crate::{
    drivers::{
        kraken3::{Screen, SlotPolicy},
        Driver,
    },
    q565, web, z3,
};
use anyhow::{bail, ensure, Context, Result};
use camless_core::status::{Device, Z3Stage as Stage, Z3WebState};
use std::collections::{HashSet, VecDeque};
use std::sync::{
    mpsc::{sync_channel, Receiver},
    Arc,
};
use std::time::{Duration, Instant};

const MAX_FPS: u8 = 15;
const PREVIEW_GAP: Duration = Duration::from_millis(1200);
const PREVIEW: Duration = Duration::from_secs(5);
const CONFIRM: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Preview(SlotPolicy),
    Live(SlotPolicy),
    Stop,
}

pub(super) fn supported(d: &Device) -> bool {
    (cfg!(test) || (cfg!(windows) && env!("CARGO_PKG_VERSION_PRE").starts_with("beta.")))
        && d.id.split('#').next() == Some("kraken-z3")
        && d.firmware.as_deref() == Some("5.11.0")
}

pub(super) struct Session {
    pub(super) next: Instant,
    device: String,
    renderer: web::Renderer,
    frames: Receiver<Event>,
    playback: Playback,
}

struct Playback {
    stage: Stage,
    slots: SlotPolicy,
    images: u32,
    last_seen: Instant,
    last_sent: Option<Instant>,
    fps_limit: u8,
    confirmed: VecDeque<Instant>,
    until: Instant,
    current: Option<Arc<[u8]>>,
    restore: bool,
}

fn check_cooling(dev: &mut dyn Driver) -> Result<()> {
    ensure!(
        dev.z3_test_poll().is_ok_and(|r| healthy(&r)),
        "Check liquid temperature and pump speed."
    );
    Ok(())
}

impl Playback {
    fn new(now: Instant, slots: SlotPolicy) -> Self {
        Self {
            stage: Stage::Preview,
            slots,
            images: 0,
            last_seen: now,
            last_sent: None,
            fps_limit: MAX_FPS,
            confirmed: VecDeque::new(),
            until: now + Duration::from_secs(20),
            current: None,
            restore: false,
        }
    }

    fn restore(&mut self, dev: &mut dyn Driver) -> Result<()> {
        if std::mem::take(&mut self.restore) {
            dev.z3_screen(Some(Screen::Liquid))
                .context("Liquid screen not confirmed. Check the LCD")?;
        }
        Ok(())
    }

    fn live(&mut self, now: Instant, slots: SlotPolicy) -> Result<()> {
        ensure!(
            self.stage == Stage::Ready && now < self.until && slots == self.slots,
            "Preview the page and check the LCD first."
        );
        self.stage = Stage::Live;
        self.current = None;
        self.last_sent = None;
        self.last_seen = now;
        Ok(())
    }

    fn gap(&self) -> Duration {
        if self.stage == Stage::Live {
            Duration::from_secs_f64(1.0 / f64::from(self.fps_limit))
        } else {
            PREVIEW_GAP
        }
    }

    fn fps(&self, now: Instant) -> f32 {
        self.confirmed
            .iter()
            .filter(|&&t| now.duration_since(t) < Duration::from_secs(2))
            .count() as f32
            / 2.0
    }

    fn update(&mut self, dev: &mut dyn Driver, now: Instant, frame: Option<Arc<[u8]>>) -> Result<()> {
        // The renderer sends keepalives even on a static page. Don't offer
        // live updates if it died while we were showing the preview.
        if frame.is_some() {
            self.last_seen = now;
        } else if self.images > 0 {
            ensure!(
                now.duration_since(self.last_seen) < FRAME_STALE,
                "Page stopped sending images."
            );
        }
        if self.stage == Stage::Ready {
            ensure!(
                now < self.until,
                "Preview expired. Preview the page again to start live updates."
            );
            return Ok(());
        }
        if self.stage == Stage::Preview && now >= self.until {
            ensure!(
                self.images > 0,
                "No page image arrived. Check the address and the page server."
            );
            self.restore(dev)?;
            check_cooling(dev)?;
            self.stage = Stage::Ready;
            self.until = now + CONFIRM;
            return Ok(());
        }
        let Some(q) = frame else { return Ok(()) };
        if (self.stage == Stage::Preview && self.images >= 2)
            || self.current.as_deref() == Some(q.as_ref())
            || self.last_sent.is_some_and(|t| now.duration_since(t) < self.gap())
        {
            return Ok(());
        }
        let (w, h, pixels) = q565::decode(&q).context("Invalid Z3 page image")?;
        ensure!((w, h) == (z3::SIDE, z3::SIDE), "Wrong Z3 page size");
        let payload = z3::encode(&pixels)?;
        // Live playback uses the regular cooling poll and never competes for HID
        // reads with a second thread. Preview also probes each individual image.
        if self.stage == Stage::Preview {
            check_cooling(dev)?;
        }
        // A timeout can leave the switch applied despite a lost reply.
        self.restore = true;
        dev.z3_page_frame(payload, self.slots)?;
        self.current = Some(q);
        let sent = Instant::now().max(now);
        if self.stage == Stage::Live {
            // Schedule from the start. Counting USB time twice halves the rate.
            self.last_sent = Some(now);
            self.confirmed
                .retain(|&t| sent.duration_since(t) < Duration::from_secs(2));
            self.confirmed.push_back(sent);
        } else {
            self.last_sent = Some(sent);
        }
        self.images = self.images.saturating_add(1);
        if self.images == 1 {
            self.until = sent + PREVIEW;
        }
        Ok(())
    }
}

fn available(s: &Slot) -> bool {
    s.dev.is_some() && supported(&s.info) && s.failures == 0 && s.reading.as_ref().is_some_and(healthy)
}

impl Session {
    fn step(&mut self, dev: &mut dyn Driver, now: Instant) -> Result<()> {
        if let Some(e) = self.renderer.state().error {
            bail!("Page failed: {e}");
        }
        let mut frame = None;
        while let Ok(event) = self.frames.try_recv() {
            if let Event::ReadyFrame {
                device,
                q565,
                rotated: true,
            } = event
            {
                if device == self.device {
                    frame = Some(q565);
                }
            }
        }
        self.playback.update(dev, now, frame)?;
        self.next = match self.playback.stage {
            Stage::Live => now + self.playback.gap(),
            Stage::Preview => (now + Duration::from_millis(250)).min(self.playback.until),
            _ => (now + Duration::from_secs(1)).min(self.playback.until),
        };
        Ok(())
    }
}

impl Daemon {
    pub(super) fn z3_web_status(&self, d: &Device) -> Option<Z3WebState> {
        if !supported(d) {
            return None;
        }
        let active = self.z3_web.as_ref().filter(|s| s.device == d.id);
        let config = self
            .cfg
            .lcds
            .iter()
            .find(|l| l.device == d.id && l.mode == LcdMode::Web);
        Some(Z3WebState {
            stage: active.map_or(Stage::Idle, |s| s.playback.stage),
            url: config.map(|l| l.url.clone()),
            images: active.map_or(0, |s| s.playback.images),
            fps_limit: config.map_or(MAX_FPS, |l| l.fps.clamp(1, MAX_FPS)),
            fps: active.map_or(0.0, |s| s.playback.fps(Instant::now())),
            error: self.z3_web_error.clone(),
        })
    }

    pub(super) fn z3_action(&mut self, action: Action, running: &HashSet<String>) -> Result<()> {
        let slots = match action {
            Action::Stop => {
                self.stop_z3_web(None);
                if let Some(e) = &self.z3_web_error {
                    bail!("{e}");
                }
                return Ok(());
            }
            Action::Preview(policy) | Action::Live(policy) => policy,
        };
        ensure!(
            self.cfg.api.enabled && self.cfg_error.is_none() && self.scan.is_none() && !self.has_critical_liquid(),
            "Check cooling and configuration first."
        );
        ensure!(
            !running.is_empty() && !running.contains("nzxt cam.exe"),
            "Quit CAM from the tray first."
        );
        if matches!(action, Action::Live(_)) {
            let session = self.z3_web.as_mut().context("Preview the page first.")?;
            session.playback.live(Instant::now(), slots)?;
            session.next = Instant::now();
            return Ok(());
        }
        let s = self.z3_slot(running)?;
        ensure!(available(s), "Connect one Z3 on firmware 5.11.0 and check cooling.");
        let id = s.id().to_owned();
        let lcd = self
            .cfg
            .lcds
            .iter()
            .find(|l| l.device == id && l.mode == LcdMode::Web)
            .context("Select Web page and wait for the service to load the settings.")?;
        let page = web::Page {
            url: lcd.url.clone(),
            // Render at the ceiling so moving the live slider never reloads
            // the page. Only the newest available frame goes to the cooler.
            fps: MAX_FPS,
            width: z3::SIDE,
            height: z3::SIDE,
            round: true,
        };
        let (tx, rx) = sync_channel(usize::from(MAX_FPS) + 1);
        let renderer = web::Renderer::start_rotated(&id, page, lcd.angle_tenths(), self.shared.clone(), tx);
        self.z3_web_error = None;
        let now = Instant::now();
        let mut playback = Playback::new(now, slots);
        playback.fps_limit = lcd.fps.clamp(1, MAX_FPS);
        self.z3_web = Some(Session {
            next: now,
            device: id,
            renderer,
            frames: rx,
            playback,
        });
        Ok(())
    }

    // Updating only the FPS limit does not change any on-device setting.
    // Keep consent tied to this renderer, address, orientation and brightness.
    pub(super) fn adjust_z3_rate(&mut self, lcds: &[super::Lcd]) -> bool {
        let Some(session) = self.z3_web.as_mut() else {
            return false;
        };
        let Some(new) = lcds.iter().find(|l| l.device == session.device) else {
            return false;
        };
        let mut old = self.cfg.lcds.clone();
        let Some(page) = old.iter_mut().find(|l| l.device == session.device) else {
            return false;
        };
        page.fps = new.fps;
        if old != lcds {
            return false;
        }
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id() == session.device) {
            if let Some(sent) = &mut slot.lcd_sent {
                sent.fps = new.fps;
            }
        }
        let playback = &mut session.playback;
        playback.fps_limit = new.fps.clamp(1, MAX_FPS);
        if playback.stage == Stage::Live {
            session.next = playback.last_sent.map_or_else(Instant::now, |t| t + playback.gap());
        }
        true
    }

    // Cooling ticks only check session health. The frame timer also supplies
    // the start time, so checking for CAM counts towards the frame interval.
    pub(super) fn step_z3_web(&mut self, critical: bool, running: &HashSet<String>, started: Option<Instant>) {
        let Some(session) = &mut self.z3_web else { return };
        let result = (|| {
            ensure!(
                !critical && self.scan.is_none() && self.cfg_error.is_none(),
                "Cooling or configuration changed."
            );
            ensure!(
                !running.is_empty() && !running.contains("nzxt cam.exe"),
                "Could not confirm CAM stayed closed."
            );
            let mut candidates = self.slots.iter_mut().filter(|s| s.found.model.slug == "kraken-z3");
            let s = candidates.next().context("Z3 disconnected")?;
            ensure!(
                candidates.next().is_none() && s.id() == session.device && available(s),
                "Check the Z3 connection and cooling readings."
            );
            if let Some(now) = started {
                session.step(s.dev.as_mut().unwrap().as_mut(), now)?;
            }
            Ok::<_, anyhow::Error>(())
        })();
        if let Err(e) = result {
            self.stop_z3_web(Some(format!("{e:#}")));
        }
    }

    pub(super) fn stop_z3_web(&mut self, reason: Option<String>) {
        let Some(mut session) = self.z3_web.take() else { return };
        let restored = if session.playback.restore {
            let dev = self
                .slots
                .iter_mut()
                .find(|s| s.id() == session.device)
                .and_then(|s| s.dev.as_mut());
            match dev {
                Some(dev) => session.playback.restore(dev.as_mut()),
                None => Err(anyhow::anyhow!("Z3 disconnected. Check the LCD and cooling.")),
            }
        } else {
            Ok(())
        };
        self.z3_web_error = match restored {
            Ok(()) => reason,
            Err(e) => Some(format!("{} {e:#}", reason.unwrap_or_default()).trim().to_owned()),
        };
        if let Some(e) = &self.z3_web_error {
            self.log(&format!("Z3 page stopped: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::{kraken3, FanReading, Found, Reading};
    use camless_core::{
        config::{Config, Lcd},
        lighting::Lighting,
        status::Unit,
    };
    use std::{cell::RefCell, ffi::CString, rc::Rc};
    use SlotPolicy::{KeepExisting, ReplaceMatching};

    #[derive(Default)]
    struct Sim {
        images: Vec<Vec<u8>>,
        policies: Vec<SlotPolicy>,
        restored: u32,
        lost: bool,
        refuse: bool,
    }
    struct Fake(Rc<RefCell<Sim>>);
    impl Driver for Fake {
        fn describe(&self) -> Device {
            Device {
                id: "kraken-z3".into(),
                firmware: Some("5.11.0".into()),
                ..Default::default()
            }
        }
        fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
            vec![("liquid", "Liquid", Unit::Celsius)]
        }
        fn poll(&mut self) -> Result<Reading> {
            ensure!(!self.0.borrow().lost, "device path");
            Ok(Reading {
                sensors: vec![("liquid", 35.0)],
                fans: vec![(
                    "pump",
                    FanReading {
                        rpm: Some(1600),
                        ..Default::default()
                    },
                )],
            })
        }
        fn set_duties(&mut self, _: &[(&str, u8)]) -> Result<()> {
            Ok(())
        }
        fn set_lighting(&mut self, _: &str, _: &Lighting) -> Result<()> {
            unreachable!()
        }
        fn z3_screen(&mut self, select: Option<Screen>) -> Result<Screen> {
            assert_eq!(select, Some(Screen::Liquid));
            self.0.borrow_mut().restored += 1;
            Ok(Screen::Liquid)
        }
        fn z3_page_frame(&mut self, payload: Vec<u8>, policy: SlotPolicy) -> Result<()> {
            let mut s = self.0.borrow_mut();
            s.policies.push(policy);
            s.images.push(payload);
            ensure!(!s.refuse, "missing ACK");
            Ok(())
        }
    }

    fn fixture() -> (Daemon, Rc<RefCell<Sim>>) {
        let state = Rc::new(RefCell::new(Sim::default()));
        let mut dev = Fake(state.clone());
        let mut slot = Slot::new(Found {
            model: &kraken3::Z3,
            id: "kraken-z3".into(),
            path: CString::new("test").unwrap(),
        });
        slot.info = dev.describe();
        slot.sensors = dev.sensors();
        slot.reading = Some(dev.poll().unwrap());
        slot.dev = Some(Box::new(dev));
        slot.applied = true;
        slot.lights_applied = true;
        let mut cfg = Config::default();
        cfg.lcds.push(Lcd {
            device: "kraken-z3".into(),
            mode: LcdMode::Web,
            brightness: 100,
            orientation: 0.0,
            url: "http://127.0.0.1:30640/".into(),
            fps: 10,
        });
        let mut d = crate::daemon::tests::test_daemon(cfg);
        d.slots.push(slot);
        (d, state)
    }

    fn frame(c: u16) -> Option<Arc<[u8]>> {
        Some(q565::encode(320, 320, &vec![c; 320 * 320]).into())
    }

    #[test]
    fn config_or_live_request_alone_cannot_start_the_page() {
        let (mut d, state) = fixture();
        let running = HashSet::from(["camless.exe".to_owned()]);
        d.render_pages();
        assert!(d.pages.is_empty());
        assert_eq!(d.z3_web_status(&d.slots[0].info).unwrap().stage, Stage::Idle);
        assert!(d.z3_action(Action::Live(ReplaceMatching), &running).is_err());
        assert!(d
            .z3_action(
                Action::Preview(ReplaceMatching),
                &HashSet::from(["nzxt cam.exe".to_owned()])
            )
            .is_err());
        d.slots[0].info.firmware = Some("5.0.0".into());
        assert!(d.z3_action(Action::Preview(ReplaceMatching), &running).is_err());
        assert!(d.z3_web_status(&d.slots[0].info).is_none());
        d.slots[0].info.firmware = Some("5.11.0".into());
        d.cfg.lcds[0].mode = LcdMode::Frames;
        assert!(d.z3_action(Action::Preview(ReplaceMatching), &running).is_err());
        assert!(d.z3_web.is_none());
        assert!(state.borrow().images.is_empty());
    }

    #[test]
    fn two_images_then_liquid_then_only_verified_live_updates() {
        let mut dev = Fake(Default::default());
        let t = Instant::now() + Duration::from_secs(30);
        let mut p = Playback::new(t, KeepExisting);
        let sec = Duration::from_secs;
        assert!(p.live(t, KeepExisting).is_err());
        p.update(&mut dev, t, frame(0xf800)).unwrap();
        p.update(&mut dev, t + sec(1), frame(0x001f)).unwrap();
        assert_eq!(p.images, 1);
        p.update(&mut dev, t + sec(2), frame(0x001f)).unwrap();
        p.update(&mut dev, t + sec(4), frame(0xffff)).unwrap();
        assert_eq!(p.images, 2);
        assert_eq!(dev.0.borrow().images[0].len(), 103424);
        assert_eq!(&dev.0.borrow().images[0][4..8], &[255, 0, 0, 255]);
        assert_eq!(&dev.0.borrow().images[1][4..8], &[0, 0, 255, 255]);
        assert!(p.live(t + sec(4), KeepExisting).is_err());
        p.update(&mut dev, t + sec(5), None).unwrap();
        assert_eq!(dev.0.borrow().restored, 1);
        assert_eq!(p.stage, Stage::Ready);
        p.update(&mut dev, t + sec(10), frame(0xffff)).unwrap();
        assert_eq!(p.images, 2);
        p.live(t + sec(11), KeepExisting).unwrap();
        p.update(&mut dev, t + sec(12), frame(0xffff)).unwrap();
        p.update(&mut dev, t + sec(14), frame(0xffff)).unwrap();
        assert_eq!(p.images, 3);
        assert!(p.update(&mut dev, t + sec(19), None).is_err());
        p.restore(&mut dev).unwrap();
        assert_eq!(dev.0.borrow().restored, 2);
    }

    #[test]
    fn replacing_existing_images_requires_the_same_confirmation_for_preview_and_live() {
        for (preview, other) in [(ReplaceMatching, KeepExisting), (KeepExisting, ReplaceMatching)] {
            let mut dev = Fake(Default::default());
            let t = Instant::now() + Duration::from_secs(30);
            let mut p = Playback::new(t, preview);
            p.update(&mut dev, t, None).unwrap();
            assert!(dev.0.borrow().policies.is_empty());
            p.update(&mut dev, t, frame(1)).unwrap();
            p.update(&mut dev, t + PREVIEW, frame(2)).unwrap();
            assert!(p.live(t + PREVIEW, other).is_err());
            assert_eq!(p.stage, Stage::Ready);
            assert_eq!(dev.0.borrow().policies, [preview]);
            p.live(t + PREVIEW, preview).unwrap();
            p.update(&mut dev, t + PREVIEW, frame(2)).unwrap();
            p.update(&mut dev, t + PREVIEW + Duration::from_secs(1), frame(2))
                .unwrap();
            assert_eq!(dev.0.borrow().policies, [preview, preview]);
        }
    }

    #[test]
    fn live_limit_tracks_the_slider_without_bursts_or_repeating_a_still() {
        let mut dev = Fake(Default::default());
        let t = Instant::now() + Duration::from_secs(60);
        let mut p = Playback::new(t, KeepExisting);
        p.stage = Stage::Ready;
        p.live(t, KeepExisting).unwrap();
        let gap = Duration::from_nanos(66_666_667);
        let a = frame(1);
        let b = frame(2);
        for i in 0..15 {
            let now = t + gap * i;
            p.update(&mut dev, now, if i % 2 == 0 { a.clone() } else { b.clone() })
                .unwrap();
            p.update(&mut dev, now + Duration::from_millis(60), frame(3)).unwrap();
            assert_eq!(p.images, i + 1);
        }
        let last = t + gap * 14;
        p.fps_limit = 1;
        p.update(&mut dev, last + Duration::from_millis(999), b.clone())
            .unwrap();
        assert_eq!(p.images, 15);
        p.update(&mut dev, last + Duration::from_secs(1), b.clone()).unwrap();
        p.update(&mut dev, last + Duration::from_secs(2), b.clone()).unwrap();
        assert_eq!(p.images, 16);
        assert_eq!(p.fps(last + Duration::from_secs(2)), 0.5);
        p.fps_limit = 5;
        let resume = last + Duration::from_secs(3);
        p.update(&mut dev, resume, a).unwrap();
        p.update(&mut dev, resume + Duration::from_millis(199), b.clone())
            .unwrap();
        assert_eq!(p.images, 17);
        p.update(&mut dev, resume + Duration::from_millis(200), b).unwrap();
        assert_eq!(p.images, 18);
        assert_eq!(p.fps(resume + Duration::from_secs(3)), 0.0);
    }

    #[test]
    fn z3_caps_the_configured_rate_without_changing_other_displays() {
        let (mut d, _) = fixture();
        for (request, limit) in [(1, 1), (12, 12), (15, 15), (30, 15)] {
            d.cfg.lcds[0].fps = request;
            assert_eq!(d.z3_web_status(&d.slots[0].info).unwrap().fps_limit, limit);
            assert_eq!(d.cfg.lcds[0].fps, request);
        }
        d.slots[0].info.id = "kraken-elite-v2".into();
        assert!(d.z3_web_status(&d.slots[0].info).is_none());
    }

    #[test]
    fn invalid_frame_lost_cooling_and_expired_confirmation_do_not_write() {
        let mut dev = Fake(Default::default());
        let t = Instant::now();
        let mut p = Playback::new(t, KeepExisting);
        assert!(p.update(&mut dev, t, Some(q565::encode(1, 1, &[0]).into())).is_err());
        dev.0.borrow_mut().lost = true;
        let err = p.update(&mut dev, t, frame(1)).unwrap_err();
        assert!(!format!("{err:#}").contains("device path"));
        assert!(dev.0.borrow().images.is_empty());
        dev.0.borrow_mut().lost = false;
        p.update(&mut dev, t, frame(1)).unwrap();
        p.update(&mut dev, t + Duration::from_secs(6), frame(1)).unwrap();
        assert!(p.live(t + Duration::from_secs(100), KeepExisting).is_err());
    }

    #[test]
    fn preview_without_page_keepalives_cannot_go_live() {
        let mut dev = Fake(Default::default());
        let t = Instant::now() + Duration::from_secs(1);
        let mut p = Playback::new(t, KeepExisting);
        p.update(&mut dev, t, frame(1)).unwrap();
        let now = t + PREVIEW;
        assert!(p.update(&mut dev, now, None).is_err());
        assert!(p.live(now, KeepExisting).is_err());
        p.restore(&mut dev).unwrap();
        assert_eq!(dev.0.borrow().restored, 1);
    }

    #[test]
    fn upload_failure_arms_recovery_even_if_no_ack_arrives() {
        let mut dev = Fake(Default::default());
        dev.0.borrow_mut().refuse = true;
        let t = Instant::now();
        let mut p = Playback::new(t, KeepExisting);
        assert!(p.update(&mut dev, t, frame(1)).is_err());
        assert_eq!(p.images, 0);
        p.restore(&mut dev).unwrap();
        p.restore(&mut dev).unwrap();
        assert_eq!(dev.0.borrow().restored, 1);
    }
}
