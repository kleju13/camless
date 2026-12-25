//! One Web Integration session, started by hand or, if the person turned that on,
//! with the service. The renderer has a private queue so public frame posts and old
//! renderer jobs can never reach the Z3.
use super::{z3_test::healthy, Daemon, Event, Lcd, LcdMode, Slot, FRAME_STALE};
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
use std::time::{Duration, Instant, SystemTime};

const MAX_FPS: u8 = 15;
const PREVIEW_GAP: Duration = Duration::from_millis(1200);
const PREVIEW: Duration = Duration::from_secs(5);
const CONFIRM: Duration = Duration::from_secs(90);
/// Between tries to start the page without a click.
const AUTO_RETRY: Duration = Duration::from_secs(10);
/// How long the cooler, and a session that lived through it, get after sleep.
const AUTO_SETTLE: Duration = Duration::from_secs(15);
/// A gap this long between ticks means the PC slept.
const ASLEEP: Duration = Duration::from_secs(30);
/// A page seen this shortly before sleep was running then. Signing out for a shutdown
/// with Windows fast startup closes the browser a little before the PC goes down.
const LIVE_BEFORE_SLEEP: Duration = Duration::from_secs(60);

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
    /// Started without a click.
    auto: bool,
}

impl Session {
    /// Waiting for a page server that may start after the service. Nothing has been
    /// sent to the cooler, so waiting on, and trying again, writes nothing.
    fn waiting(&self) -> bool {
        self.auto && self.playback.images == 0 && !self.playback.restore
    }
}

/// `autostart`: the page goes on once when the service starts, and again after sleep if
/// it was on before. A page that stopped for any other reason waits for a click, so a
/// cooler that refuses images is not sent more of them.
pub(super) struct Auto {
    armed: bool,
    next_try: Instant,
    /// Wall-clock time goes on while the PC sleeps.
    last_tick: SystemTime,
    last_live: Option<SystemTime>,
}

fn wants_autostart(l: &Lcd) -> bool {
    l.autostart && l.mode == LcdMode::Web && l.device.split('#').next() == Some("kraken-z3")
}

impl Auto {
    pub(super) fn new(lcds: &[Lcd]) -> Self {
        Self { armed: lcds.iter().any(wants_autostart), next_try: Instant::now(), last_tick: SystemTime::now(), last_live: None }
    }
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
        // The renderer tries a page that did not load again by itself.
        if let Some(e) = self.renderer.state().error.filter(|_| !self.waiting()) {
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
            error: self.z3_web_error.clone().or_else(|| active.filter(|s| s.waiting()).and_then(|s| s.renderer.state().error)),
        })
    }

    pub(super) fn z3_action(&mut self, action: Action, running: &HashSet<String>) -> Result<()> {
        let slots = match action {
            Action::Stop => {
                self.stop_z3_web(None);
                self.z3_auto.armed = false;
                self.z3_auto.last_live = None;
                if let Some(e) = &self.z3_web_error {
                    bail!("{e}");
                }
                return Ok(());
            }
            Action::Preview(policy) | Action::Live(policy) => policy,
        };
        self.z3_clear_to_start(running)?;
        if matches!(action, Action::Live(_)) {
            let session = self.z3_web.as_mut().context("Preview the page first.")?;
            session.playback.live(Instant::now(), slots)?;
            session.next = Instant::now();
            return Ok(());
        }
        self.open_z3_page(running, slots, false)?;
        self.z3_auto.armed = false;
        Ok(())
    }

    fn z3_clear_to_start(&self, running: &HashSet<String>) -> Result<()> {
        ensure!(
            self.cfg.api.enabled && self.cfg_error.is_none() && self.scan.is_none() && !self.has_critical_liquid(),
            "Check cooling and configuration first."
        );
        ensure!(
            !running.is_empty() && !running.contains("nzxt cam.exe"),
            "Quit CAM from the tray first."
        );
        Ok(())
    }

    /// Opens the page for a preview, or straight for live updates if `auto`.
    fn open_z3_page(&mut self, running: &HashSet<String>, slots: SlotPolicy, auto: bool) -> Result<()> {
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
        #[cfg(not(test))]
        let renderer = web::Renderer::start_rotated(&id, page, lcd.angle_tenths(), self.shared.clone(), tx);
        #[cfg(test)]
        let renderer = {
            drop(tx);
            web::Renderer::idle(page)
        };
        self.z3_web_error = None;
        let now = Instant::now();
        let mut playback = Playback::new(now, slots);
        playback.fps_limit = lcd.fps.clamp(1, MAX_FPS);
        if auto {
            playback.stage = Stage::Live;
        }
        self.z3_web = Some(Session {
            auto,
            next: now,
            device: id,
            renderer,
            frames: rx,
            playback,
        });
        Ok(())
    }

    /// Starts the page without a click where the person asked for it. Runs every tick.
    pub(super) fn autostart_z3_web(&mut self, clock: SystemTime, now: Instant, running: impl Fn() -> HashSet<String>) {
        let auto = &mut self.z3_auto;
        let last = std::mem::replace(&mut auto.last_tick, clock);
        let since = |from: SystemTime, to: SystemTime| to.duration_since(from).unwrap_or_default();
        if since(last, clock) > ASLEEP && auto.last_live.is_some_and(|t| since(t, last) < LIVE_BEFORE_SLEEP) {
            auto.armed = true;
            auto.next_try = now + AUTO_SETTLE;
        }
        if let Some(s) = &self.z3_web {
            if s.playback.stage == Stage::Live && s.playback.images > 0 {
                auto.last_live = Some(clock);
                // It is on, or lived through the sleep.
                auto.armed &= now < auto.next_try;
            }
            return;
        }
        if !auto.armed || now < auto.next_try {
            return;
        }
        if !self.cfg.lcds.iter().any(wants_autostart) {
            // A broken file reads as the config before it, or as none at all.
            auto.armed = self.cfg_error.is_some();
            return;
        }
        auto.next_try = now + AUTO_RETRY;
        let running = running();
        // Turning autostart on took the same consent to reuse image slots as the buttons.
        let started = self
            .z3_clear_to_start(&running)
            .and_then(|()| self.open_z3_page(&running, SlotPolicy::ReplaceMatching, true));
        match started {
            Ok(()) => {
                self.z3_auto.armed = false;
                self.log("Z3 page: starting with the service");
            }
            Err(e) => {
                let why = Some(format!("Waiting to start the page: {e:#}"));
                if self.z3_web_error != why {
                    self.log(&format!("Z3 page: {}", why.as_deref().unwrap_or_default()));
                    self.z3_web_error = why;
                }
            }
        }
    }

    // Updating only the FPS limit or autostart does not change any on-device setting.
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
        page.autostart = new.autostart;
        if old != lcds {
            return false;
        }
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id() == session.device) {
            if let Some(sent) = &mut slot.lcd_sent {
                sent.fps = new.fps;
                sent.autostart = new.autostart;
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
        if session.waiting() {
            self.z3_auto.armed = true;
            self.z3_auto.next_try = Instant::now() + AUTO_RETRY;
        }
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
            autostart: false,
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

    fn quiet() -> HashSet<String> {
        HashSet::from(["camless.exe".to_owned()])
    }

    /// A daemon that starts with autostart on, and its clock.
    fn auto_fixture() -> (Daemon, Rc<RefCell<Sim>>, SystemTime, Instant) {
        let (mut d, state) = fixture();
        d.cfg.lcds[0].autostart = true;
        d.z3_auto = Auto::new(&d.cfg.lcds);
        (d, state, SystemTime::now(), Instant::now() + Duration::from_secs(1))
    }

    /// As if the page had sent a first image that the cooler took.
    fn show(d: &mut Daemon, now: Instant) {
        let s = d.z3_web.as_mut().unwrap();
        let dev = d.slots[0].dev.as_mut().unwrap().as_mut();
        s.playback.update(dev, now, frame(1)).unwrap();
        assert_eq!((s.playback.stage, s.playback.images), (Stage::Live, 1));
    }

    #[test]
    fn nothing_starts_by_itself_unless_asked() {
        let (mut d, state) = fixture();
        let (clock, now) = (SystemTime::now(), Instant::now() + Duration::from_secs(1));
        d.autostart_z3_web(clock, now, quiet);
        assert!(d.z3_web.is_none());
        // Turned on while the service runs: from the next start.
        d.cfg.lcds[0].autostart = true;
        d.autostart_z3_web(clock, now, quiet);
        assert!(d.z3_web.is_none());
        // Another screen, or this one in another mode, has no such start.
        for (device, mode) in [("kraken-elite-v2", LcdMode::Web), ("kraken-z3", LcdMode::Liquid)] {
            let lcd = Lcd { device: device.into(), mode, ..d.cfg.lcds[0].clone() };
            assert!(!Auto::new(&[lcd]).armed, "{device}");
        }
        assert!(state.borrow().images.is_empty());
    }

    #[test]
    fn autostart_waits_for_cam_to_quit_and_goes_live_once() {
        let (mut d, state, clock, now) = auto_fixture();
        d.autostart_z3_web(clock, now, || HashSet::from(["nzxt cam.exe".to_owned()]));
        assert!(d.z3_web.is_none());
        assert!(d.z3_web_error.as_deref().unwrap().contains("Quit CAM"));
        d.autostart_z3_web(clock, now + Duration::from_secs(1), quiet);
        assert!(d.z3_web.is_none(), "too early for another try");
        let now = now + AUTO_RETRY;
        d.autostart_z3_web(clock, now, quiet);
        let s = d.z3_web.as_ref().unwrap();
        assert!(s.waiting() && s.playback.stage == Stage::Live && d.z3_web_error.is_none());
        show(&mut d, now);
        assert_eq!(state.borrow().policies, [ReplaceMatching]);
        d.autostart_z3_web(clock, now, quiet);
        // The cooler or the page gave up: only a click starts it again.
        d.stop_z3_web(Some("missing ACK".into()));
        d.autostart_z3_web(clock, now + Duration::from_secs(600), quiet);
        assert!(d.z3_web.is_none());
        assert_eq!(state.borrow().images.len(), 1);
        assert_eq!(state.borrow().restored, 1);
    }

    #[test]
    fn autostart_tries_again_only_while_nothing_was_sent() {
        let (mut d, state, clock, now) = auto_fixture();
        d.autostart_z3_web(clock, now, quiet);
        d.stop_z3_web(Some("Check the Z3 connection".into()));
        assert!(d.z3_auto.armed);
        d.z3_auto.next_try = now;
        d.autostart_z3_web(clock, now, quiet);
        assert!(d.z3_web.as_ref().unwrap().waiting());
        // An upload that failed may have reached the cooler.
        state.borrow_mut().refuse = true;
        let s = d.z3_web.as_mut().unwrap();
        assert!(s.playback.update(d.slots[0].dev.as_mut().unwrap().as_mut(), now, frame(1)).is_err());
        d.stop_z3_web(Some("missing ACK".into()));
        assert!(!d.z3_auto.armed);
    }

    #[test]
    fn stop_and_a_removed_setting_end_autostart() {
        let (mut d, _, clock, now) = auto_fixture();
        d.autostart_z3_web(clock, now, quiet);
        d.z3_action(Action::Stop, &quiet()).unwrap();
        d.autostart_z3_web(clock, now + Duration::from_secs(600), quiet);
        assert!(d.z3_web.is_none() && !d.z3_auto.armed);
        d.z3_auto.armed = true;
        d.cfg.lcds[0].autostart = false;
        d.autostart_z3_web(clock, now + Duration::from_secs(1200), quiet);
        assert!(d.z3_web.is_none() && !d.z3_auto.armed);
    }

    #[test]
    fn after_sleep_the_page_comes_back_only_if_it_was_on() {
        let sec = Duration::from_secs;
        for stopped in [false, true] {
            let (mut d, _, clock, now) = auto_fixture();
            d.autostart_z3_web(clock, now, quiet);
            show(&mut d, now);
            d.autostart_z3_web(clock + sec(1), now + sec(1), quiet);
            if stopped {
                d.z3_action(Action::Stop, &quiet()).unwrap();
            }
            d.autostart_z3_web(clock + sec(2), now + sec(2), quiet);
            // An hour later the browser and the cooler are gone.
            let (clock, now) = (clock + sec(3600), now + sec(3600));
            d.stop_z3_web(Some("Page stopped sending images.".into()));
            d.autostart_z3_web(clock, now, quiet);
            assert!(d.z3_web.is_none(), "the cooler gets a moment");
            d.autostart_z3_web(clock + AUTO_SETTLE, now + AUTO_SETTLE, quiet);
            assert_eq!(d.z3_web.is_some(), !stopped);
        }
    }

    #[test]
    fn a_page_that_lived_through_sleep_is_not_started_again() {
        let sec = Duration::from_secs;
        let (mut d, _, clock, now) = auto_fixture();
        d.autostart_z3_web(clock, now, quiet);
        show(&mut d, now);
        d.autostart_z3_web(clock + sec(1), now + sec(1), quiet);
        d.autostart_z3_web(clock + sec(3600), now + sec(3600), quiet);
        assert!(d.z3_auto.armed);
        for s in 1..=16 {
            d.autostart_z3_web(clock + sec(3600 + s), now + sec(3600 + s), quiet);
        }
        assert!(!d.z3_auto.armed && d.z3_web.is_some());
    }

    #[test]
    fn turning_autostart_on_keeps_a_live_page_running() {
        let (mut d, state, clock, now) = auto_fixture();
        d.cfg.lcds[0].autostart = false;
        d.slots[0].lcd_sent = Some(d.cfg.lcds[0].clone());
        d.open_z3_page(&quiet(), ReplaceMatching, false).unwrap();
        d.z3_web.as_mut().unwrap().playback.stage = Stage::Live;
        show(&mut d, now);
        let mut lcds = d.cfg.lcds.clone();
        lcds[0].autostart = true;
        assert!(d.adjust_z3_rate(&lcds));
        assert_eq!(d.slots[0].lcd_sent.as_ref(), Some(&lcds[0]));
        assert!(d.z3_web.is_some());
        assert_eq!(state.borrow().restored, 0);
        d.autostart_z3_web(clock, now, quiet);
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
