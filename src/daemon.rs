//! `camless run`: finds NZXT devices, applies the config, and keeps fans on their
//! curves once per `interval_ms`.
//!
//! A curve a device can run by itself (a fixed duty, or a graph on the device's own
//! sensor, like a Kraken's liquid temperature) is stored on it and needs no host.
//! The curve engine drives everything else from host and device sensors.
//!
//! The config file is watched: a valid change applies within one interval, an
//! invalid one is reported in the status and the previous config keeps running.

mod z3_test;
mod z3_web;
pub use z3_web::Action as Z3Action;

use crate::drivers::{self, Driver, Found, Reading};
use crate::games::Games;
use crate::history::History;
use crate::liquid_face;
use crate::q565;
use crate::scan::{self, Scan};
use crate::sensors::{Readings, Sensors, CPU_CLOCK};
use crate::web;
use camless_core::config::{self, Config, Lcd, LcdMode};
use camless_core::curve::{DeviceCurve, Duty, Engine};
use camless_core::lighting::Light;
use camless_core::status::{
    CurveValue, Device, FanChannel, FanValue, HeaderScan, Requirement, Sensor, ServiceInfo, Status, Unit, Unsupported, WebState,
};
use hidapi::HidApi;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RESCAN_EVERY: Duration = Duration::from_secs(5);
/// When every discovered device is open, bus rescans back off to this interval so
/// idle ticks skip full HID/USB enumeration; vendor app checks still run every 5 s.
const HEALTHY_RESCAN_EVERY: Duration = Duration::from_secs(30);
/// How often the service looks for software from elsewhere it needs: a few file
/// checks.
const REQUIREMENTS_EVERY: Duration = Duration::from_secs(5);
/// Tries at CPU temperature after the list changed, one per check: 30 s.
const CPU_RETRIES: u8 = 6;
/// Duties are sent again now and then, in case a device reset without a USB event.
const RESEND_EVERY: Duration = Duration::from_secs(60);
/// An LCD in frames or web mode goes back to its own screen when frames stop for
/// this long.
const FRAME_STALE: Duration = Duration::from_secs(5);
/// How long frames are dropped after the LCD fails.
const LCD_BACKOFF: Duration = Duration::from_secs(10);
/// The shortest time between two pictures of the liquid temperature. Below the default
/// interval, so a tick that comes a little early does not skip one.
const LIQUID_EVERY: Duration = Duration::from_millis(900);
/// Liquid at or above this sends every managed fan and pump to full speed.
const LIQUID_CRITICAL_C: f32 = 55.0;
/// Polls that may fail in a row before a device is reopened.
const MAX_FAILURES: u32 = 3;

pub enum Event {
    /// One diagnostic request, serialized with polling on the same HID handle.
    Z3Memory { deadline: Instant, reply: SyncSender<anyhow::Result<camless_core::status::Z3Sample>> },
    Z3Web { action: Z3Action, deadline: Instant, reply: SyncSender<anyhow::Result<()>> },
    Z3Test { deadline: Instant, reply: SyncSender<anyhow::Result<String>> },
    /// One Q565-encoded frame for the LCD of `device`, which must be in frames or web
    /// mode.
    Frame { device: String, q565: Vec<u8> },
    /// One Q565-encoded frame shared with its producer, optionally pre-rotated for
    /// the LCD's orientation.
    ReadyFrame { device: String, q565: Arc<[u8]>, rotated: bool },
}

impl Event {
    fn device(&self) -> Option<&str> {
        match self {
            Event::Frame { device, .. } | Event::ReadyFrame { device, .. } => Some(device),
            Event::Z3Memory { .. } | Event::Z3Test { .. } | Event::Z3Web { .. } => None,
        }
    }
}

/// What the API serves.
#[derive(Clone, Default)]
pub struct Snapshot {
    pub status: Status,
    pub readings: Readings,
    pub cpu_name: String,
    pub gpu_name: Option<String>,
    /// The connected LCD in frames mode: (device id, width, height, clockwise tenths of a degree).
    pub frame_target: Option<(String, u16, u16, u16)>,
}

struct Slot {
    found: Found,
    dev: Option<Box<dyn Driver>>,
    /// The last `describe()`, with readings filled in.
    info: Device,
    sensors: Vec<(&'static str, &'static str, Unit)>,
    reading: Option<Reading>,
    next_try: Instant,
    last_error: Option<String>,
    failures: u32,
    applied: bool,
    lights_applied: bool,
    /// Fans running a curve stored on the device.
    on_device: HashSet<String>,
    /// What the device was last given, so a config change only resends what it
    /// changes: resent lighting restarts effects and takes 150 ms per packet.
    lights_sent: HashMap<String, Light>,
    lcd_sent: Option<Lcd>,
    curves_sent: HashMap<String, DeviceCurve>,
    sent: HashMap<String, (u8, Instant)>,
    last_frame: Option<Instant>,
    /// When camless last drew the liquid temperature, on a screen that needs it to.
    liquid_drawn: Option<Instant>,
    lcd_error_at: Option<Instant>,
    /// Why the last frame was not taken, until one is. The service on Windows keeps no
    /// log, so the app and `camless report` show it (#136).
    lcd_error: Option<String>,
    /// The last error of `release_unused`, logged once.
    release_error: Option<String>,
    /// The driver sets a channel only after a scan saw a fan follow it.
    needs_scan: bool,
}

impl Slot {
    fn new(found: Found) -> Slot {
        let info = Device { id: found.id.clone(), name: found.model.name.into(), ..Default::default() };
        Slot {
            found,
            dev: None,
            info,
            sensors: Vec::new(),
            reading: None,
            next_try: Instant::now(),
            last_error: None,
            failures: 0,
            applied: false,
            lights_applied: false,
            on_device: HashSet::new(),
            lights_sent: HashMap::new(),
            lcd_sent: None,
            curves_sent: HashMap::new(),
            sent: HashMap::new(),
            last_frame: None,
            liquid_drawn: None,
            lcd_error_at: None,
            lcd_error: None,
            release_error: None,
            needs_scan: false,
        }
    }

    fn id(&self) -> &str {
        &self.found.id
    }

    /// One picture for the LCD; a line for the log if the cooler did not take it.
    /// Pictures share the thread with the fans, so a device that stops answering LCD
    /// commands gets a rest instead of a timeout on every picture.
    fn send_frame(&mut self, q565: &[u8], rotated: bool) -> Option<String> {
        if self.lcd_error_at.is_some_and(|t| t.elapsed() < LCD_BACKOFF) {
            return None;
        }
        let lcd = self.dev.as_mut()?.lcd()?;
        let res = if rotated { lcd.frame_preturned(q565) } else { lcd.frame(q565) };
        self.lcd_error = res.as_ref().err().map(|e| format!("{e:#}"));
        let e = res.err()?;
        self.lcd_error_at = Some(Instant::now());
        Some(format!("{}: lcd frame: {e:#}; dropping frames for {} s", self.found.id, LCD_BACKOFF.as_secs()))
    }

    /// The liquid temperature on the LCD, as a picture, at most once a second.
    fn draw_liquid(&mut self) -> Option<String> {
        if self.liquid_drawn.is_some_and(|t| t.elapsed() < LIQUID_EVERY) {
            return None;
        }
        let (w, h) = self.dev.as_mut()?.lcd()?.size();
        // Every screen that needs this is square.
        if w != h {
            return None;
        }
        self.liquid_drawn = Some(Instant::now());
        let liquid = self.reading.as_ref().and_then(|r| r.sensors.iter().find(|(id, _)| *id == "liquid")).map(|(_, t)| *t);
        self.send_frame(&q565::encode(w, h, &liquid_face::draw(w, liquid)), false)
    }
}

/// The channel part of `<device>/<channel>` if it is on device `id`. A free function,
/// so it borrows only the id while the driver is borrowed mutably.
fn local<'a>(id: &str, channel: &'a str) -> Option<&'a str> {
    channel.split_once('/').filter(|(d, _)| *d == id).map(|(_, c)| c)
}

/// The duties of a device's host-driven fans among `duties`.
fn host_batch<'a>(s: &Slot, duties: &'a [(String, Duty)]) -> Vec<(&'a str, u8)> {
    duties
        .iter()
        .filter_map(|(c, d)| Some((local(&s.found.id, c)?, d.value()?)))
        .filter(|(f, _)| !s.on_device.contains(*f) && s.info.fans.iter().any(|x| x.id == *f && drivable(x)))
        .collect()
}

/// Whether camless may give this channel a duty: not one it only reads, and on a
/// device that needs a scan of its headers, only one a scan saw a fan follow.
fn drivable(f: &FanChannel) -> bool {
    !f.read_only && (!f.needs_scan || f.scan.as_ref().is_some_and(|s| s.moved))
}

/// Fills in what the scans found for a device's channels, and which of them wait
/// for one. A result is the device's only under the name it had then.
fn mark_scans(info: &mut Device, needs_scan: bool, scans: &scan::Stored) {
    let found = scans.get(&info.id).filter(|(name, _)| *name == info.name).map(|(_, channels)| channels);
    for f in &mut info.fans {
        f.needs_scan = needs_scan && !f.read_only;
        f.scan = found.and_then(|c| c.get(&f.id)).cloned();
    }
}

pub struct Daemon {
    cfg: Config,
    cfg_path: PathBuf,
    cfg_stamp: Vec<Option<SystemTime>>,
    cfg_error: Option<String>,
    engine: Engine,
    /// None in a demo, which touches no HID device.
    api: Option<HidApi>,
    sensors: Sensors,
    /// Runs with administrator rights; read once, it cannot change.
    elevated: bool,
    slots: Vec<Slot>,
    z3_test: Option<z3_test::Active>,
    z3_web: Option<z3_web::Session>,
    z3_web_error: Option<String>,
    z3_auto: z3_web::Auto,
    unsupported: Vec<Unsupported>,
    first_scan: bool,
    next_scan: Instant,
    next_yield: Instant,
    /// The failsafe duties of the config before the one that turned other brands off,
    /// for the hubs camless lets go of then: the new engine has none yet.
    yield_duties: Option<Vec<(String, Duty)>>,
    last_tick: Option<Instant>,
    shared: Arc<Mutex<Snapshot>>,
    start: Instant,
    verbose: bool,
    /// Curves already reported as missing their sensor, so a reload does not repeat it.
    warned: HashSet<String>,
    /// Where renderers send their frames: the same queue as the API's.
    frames: SyncSender<Event>,
    /// Web pages being rendered, by device.
    pages: HashMap<String, Rendering>,
    /// Sensors and fan speeds over time, for the API.
    history: Arc<Mutex<History>>,
    /// The game in front and its frame rate.
    games: Games,
    /// Software from elsewhere this PC needs, as last checked.
    requirements: Vec<Requirement>,
    next_requirements: Instant,
    /// Tries at CPU temperature left since the list last changed.
    cpu_retries: u8,
    /// The scan of a device's fan headers that runs now.
    scan: Option<Scan>,
    /// How the last scan goes or went, for the API.
    scan_status: Option<HeaderScan>,
    /// What the scans found, and the file they are kept in: none in a demo.
    scans: scan::Stored,
    scans_file: Option<PathBuf>,
}

struct Rendering {
    renderer: web::Renderer,
    logged: Option<String>,
    shown: bool,
}

/// What curves can follow: every reading but the CPU's speed. A curve that names that
/// one has no reading, so its fans hold the failsafe duty.
fn curve_values(sensors: &[Sensor]) -> HashMap<&str, f32> {
    sensors.iter().filter(|s| s.id != CPU_CLOCK).filter_map(|s| Some((s.id.as_str(), s.value?))).collect()
}

impl Daemon {
    /// `cfg_error` says why the file at `cfg_path` is not what `cfg` came from.
    pub fn new(
        cfg_path: PathBuf,
        cfg: Config,
        cfg_error: Option<String>,
        sensors: Sensors,
        shared: Arc<Mutex<Snapshot>>,
        history: Arc<Mutex<History>>,
        games: Games,
        frames: SyncSender<Event>,
        verbose: bool,
        demo: bool,
    ) -> anyhow::Result<Daemon> {
        let daemon = Daemon {
            engine: Engine::new(&cfg),
            z3_auto: z3_web::Auto::new(&cfg.lcds),
            cfg_stamp: config::stamp(&cfg_path, cfg.profile.as_deref()),
            cfg_path,
            cfg,
            cfg_error,
            api: if demo { None } else { Some(HidApi::new()?) },
            sensors,
            elevated: web::is_elevated(),
            slots: Vec::new(),
            z3_test: None,
            z3_web: None,
            z3_web_error: None,
            unsupported: Vec::new(),
            first_scan: true,
            next_scan: Instant::now(),
            next_yield: Instant::now(),
            yield_duties: None,
            last_tick: None,
            shared,
            start: Instant::now(),
            verbose,
            warned: HashSet::new(),
            frames,
            pages: HashMap::new(),
            history,
            games,
            requirements: Vec::new(),
            next_requirements: Instant::now(),
            cpu_retries: 0,
            scan: None,
            scan_status: None,
            scans: scan::Stored::new(),
            scans_file: (!demo).then(|| crate::state::dir().join("header-scans.json")),
        };
        let mut daemon = daemon;
        if let Some(file) = &daemon.scans_file {
            daemon.scans = scan::load(file);
        }
        daemon.warn_missing_sensors();
        Ok(daemon)
    }

    fn log(&self, msg: &str) {
        eprintln!("[{:>6}s] {msg}", self.start.elapsed().as_secs());
    }

    fn warn_missing_sensors(&mut self) {
        let host = self.sensors_now(&Readings::default());
        let mut warned = HashSet::new();
        for c in &self.cfg.curves {
            let Some(sensor) = c.sensor() else { continue };
            let is_host = host.iter().any(|s| s.id == sensor);
            let why = if sensor == "cpu.temp" && !self.sensors.has_cpu_temp() {
                crate::sensors::NO_CPU_TEMP
            } else if sensor == CPU_CLOCK {
                "a curve cannot follow the CPU's speed"
            } else if sensor.starts_with("gpu.") && !is_host {
                if cfg!(windows) { "no GPU sensors" } else { "no NVIDIA or AMD GPU sensors" }
            } else {
                continue;
            };
            let key = format!("{} on {sensor}", c.name());
            if !self.warned.contains(&key) {
                self.log(&format!("curve {:?}: {why}; its fans hold {} %", c.name(), self.cfg.failsafe_duty));
            }
            warned.insert(key);
        }
        self.warned = warned;
    }

    pub fn run(&mut self, events: &Receiver<Event>, stop: &AtomicBool) {
        let mut next = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if self.z3_test.as_ref().is_some_and(|t| now >= t.until) {
                self.finish_z3_test(None);
                continue;
            }
            if now >= next {
                self.tick();
                next = Instant::now() + Duration::from_millis(self.cfg.interval_ms.max(250));
                if self.z3_test.is_some() || self.z3_web.is_some() {
                    next = next.min(Instant::now() + Duration::from_secs(1));
                }
                continue;
            }
            let wake = self.z3_test.as_ref().map_or(next, |t| next.min(t.until));
            let wake = self.z3_web.as_ref().map_or(wake, |s| wake.min(s.next));
            match events.recv_timeout(wake.saturating_duration_since(now).min(Duration::from_millis(250))) {
                Ok(first) => {
                    for ev in drain_latest_frames(first, events) {
                        match ev {
                            Event::Z3Web { action, deadline, reply } => {
                                if Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
                                    let result = self.z3_action(action, &drivers::vendor::running_processes());
                                    let _ = reply.send(result);
                                    next = Instant::now();
                                }
                            }
                            Event::Z3Test { deadline, reply } => {
                                if Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
                                    self.start_z3_test(&drivers::vendor::running_processes(), reply);
                                    if self.z3_test.is_some() {
                                        next = next.min(Instant::now() + Duration::from_secs(1));
                                    }
                                }
                            }
                            Event::Z3Memory { deadline, reply } => {
                                if Instant::now() < deadline {
                                    let _ = reply.send(self.z3_memory(&drivers::vendor::running_processes()));
                                }
                            }
                            Event::Frame { device, q565 } => self.frame(&device, &q565, false),
                            Event::ReadyFrame { device, q565, rotated } => self.frame(&device, &q565, rotated),
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(250)),
            }
            // Cooling and queued Stop commands take priority. Send one image
            // between ticks on the same thread that owns the cooler's HID.
            let now = Instant::now();
            if now < next && self.z3_web.as_ref().is_some_and(|s| now >= s.next) && !stop.load(Ordering::Relaxed) {
                let running = drivers::vendor::running_processes();
                if Instant::now() < next && !stop.load(Ordering::Relaxed) {
                    self.step_z3_web(self.has_critical_liquid(), &running, Some(now));
                }
            }
        }
        self.shutdown();
    }

    fn z3_slot(&mut self, running: &HashSet<String>) -> anyhow::Result<&mut Slot> {
        anyhow::ensure!(self.z3_test.is_none(), "LCD test already running");
        anyhow::ensure!(self.z3_web.is_none(), "stop the Z3 web page first");
        anyhow::ensure!(self.scan.is_none(), "fan scan running");
        anyhow::ensure!(!running.is_empty(), "service could not check whether CAM is running");
        anyhow::ensure!(!running.contains("nzxt cam.exe"), "quit NZXT CAM from the tray first");
        let mut found = self.slots.iter_mut().filter(|s| s.found.model.slug == drivers::kraken3::Z3.slug);
        let Some(slot) = found.next() else { anyhow::bail!("no Z3") };
        anyhow::ensure!(found.next().is_none(), "multiple Kraken Z3 devices detected");
        // publish() sets connected on a copy of info. The open driver is the source of truth.
        anyhow::ensure!(slot.dev.is_some(), "Z3 disconnected");
        Ok(slot)
    }

    fn z3_memory(&mut self, running: &HashSet<String>) -> anyhow::Result<camless_core::status::Z3Sample> {
        self.z3_slot(running)?.dev.as_mut().unwrap().z3_memory()
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let interval = Duration::from_millis(self.cfg.interval_ms).as_secs_f32();
        let dt = self.last_tick.map_or(interval, |t| now.duration_since(t).as_secs_f32()).min(5.0);
        self.last_tick = Some(now);
        self.reload();
        self.check_requirements();
        let mut running = None;
        let scanned = self.scan();
        self.yield_other_brands(&mut running);
        self.open_devices(&mut running);
        if scanned {
            let healthy = !self.slots.is_empty() && self.slots.iter().all(|s| s.dev.is_some());
            self.next_scan = Instant::now() + if healthy { HEALTHY_RESCAN_EVERY } else { RESCAN_EVERY };
        }
        for i in 0..self.slots.len() {
            self.poll(i);
            if self.slots[i].dev.is_some() && !self.slots[i].applied {
                self.apply_cooling_and_lcd(i);
            }
        }
        self.step_scan();
        let readings = self.sensors.read();
        let sensors = self.sensors_now(&readings);
        let values = curve_values(&sensors);
        let critical = self.has_critical_liquid();
        self.engine.step(&|id| values.get(id).copied(), dt, critical);
        self.drive(false);
        if self.z3_test.is_some() {
            self.check_z3_test(critical, &drivers::vendor::running_processes());
        }
        if self.z3_web.is_some() {
            self.step_z3_web(critical, &drivers::vendor::running_processes(), None);
        }
        self.autostart_z3_web(SystemTime::now(), Instant::now(), drivers::vendor::running_processes);
        self.render_pages();
        self.lcd_watchdog();
        if self.verbose {
            let shown: Vec<String> = sensors.iter().filter_map(|s| Some(format!("{} {:.1}", s.id, s.value?))).collect();
            let duties: Vec<String> =
                self.engine.duties().iter().filter_map(|(c, d)| Some(format!("{c} {} %", d.value()?))).collect();
            self.log(&format!("{} | {}", shown.join(", "), duties.join(", ")));
        }
        let fps = if self.cfg.games.enabled {
            self.games.tick(dt, &sensors, &self.cfg.games)
        } else {
            // Off, or just turned off: an open session ends, and the ETW session with it.
            self.games.finish();
            None
        };
        for n in self.games.notes() {
            self.log(&n);
        }
        self.record(&sensors, fps);
        self.publish(readings, sensors);
        // Slow Hue 2 lighting writes run after fans are driven and status is published,
        // so startup cooling and `/v1/status` are live without waiting on lighting sleeps.
        for i in 0..self.slots.len() {
            if self.slots[i].dev.is_some() && !self.slots[i].lights_applied {
                self.apply_lighting(i);
            }
        }
    }

    /// Looks again for what camless needs from elsewhere. When something changed and
    /// CPU temperature is off, it tries PawnIO again for a while: the setup may still be
    /// starting the driver when its files appear.
    fn check_requirements(&mut self) {
        let now = Instant::now();
        if now < self.next_requirements {
            return;
        }
        self.next_requirements = now + REQUIREMENTS_EVERY;
        let found = crate::requirements::check(&self.cfg);
        if found != self.requirements {
            let first = self.requirements.is_empty();
            self.requirements = found;
            for r in self.requirements.iter().filter(|r| r.missing()) {
                self.log(&format!("missing {}, for {}", r.name, r.used_for));
            }
            if !first {
                self.cpu_retries = CPU_RETRIES;
            }
        }
        if self.cpu_retries == 0 || self.sensors.has_cpu_temp() {
            self.cpu_retries = 0;
            return;
        }
        self.cpu_retries -= 1;
        if self.sensors.retry_cpu(crate::sensors::pawnio_module(self.cfg.pawnio_module.as_ref())) {
            self.cpu_retries = 0;
            self.log("cpu temperature on");
            self.warn_missing_sensors();
        } else if self.cpu_retries == 0 {
            if let Some(e) = &self.sensors.cpu_error {
                self.log(&format!("cpu temperature still off: {e}"));
            }
        }
    }

    /// Every sensor, the speed and duty of every fan on a device that answers, and the
    /// frame rate of the game in front.
    fn record(&self, sensors: &[Sensor], fps: Option<f32>) {
        let mut values: Vec<(String, f32)> = sensors.iter().filter_map(|s| Some((s.id.clone(), s.value?))).collect();
        values.extend(fps.map(|f| ("fps".to_string(), f)));
        for s in self.slots.iter().filter(|s| s.dev.is_some() && s.reading.is_some()) {
            for f in &s.info.fans {
                if let Some(rpm) = f.rpm {
                    values.push((format!("{}/{}.rpm", s.id(), f.id), rpm.into()));
                }
                if let Some(duty) = f.duty {
                    values.push((format!("{}/{}.duty", s.id(), f.id), duty.into()));
                }
            }
        }
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        self.history.lock().unwrap_or_else(|e| e.into_inner()).record(ms, &values);
    }

    fn apply_config(&mut self, cfg: Config) {
        self.finish_z3_test(Some("configuration changed"));
        if cfg.light_brightness != self.cfg.light_brightness || cfg.api != self.cfg.api
            || (cfg.lcds != self.cfg.lcds && !self.adjust_z3_rate(&cfg.lcds))
        {
            self.stop_z3_web(None);
        }
        if self.cfg.devices.other_brands && !cfg.devices.other_brands {
            self.yield_duties = Some(self.safe_duties());
        }
        let cooling_changed = cfg.curves != self.cfg.curves
            || cfg.fans != self.cfg.fans
            || cfg.failsafe_duty != self.cfg.failsafe_duty;
        if cooling_changed {
            self.engine = Engine::new(&cfg);
        }
        if cfg.devices != self.cfg.devices {
            // Other brands' devices come and go with the setting at once.
            let now = Instant::now();
            self.next_scan = now;
            self.next_yield = now;
        }
        self.cfg = cfg;
        self.cfg_error = None;
        for s in &mut self.slots {
            s.applied = false;
            s.lights_applied = false;
            if cooling_changed {
                s.sent.clear();
            }
        }
        if cooling_changed {
            self.warn_missing_sensors();
        }
    }

    fn reload(&mut self) {
        let now = config::stamp(&self.cfg_path, self.cfg.profile.as_deref());
        if now == self.cfg_stamp {
            return;
        }
        self.cfg_stamp = now;
        match Config::load(&self.cfg_path) {
            Ok(cfg) if cfg == self.cfg => self.cfg_error = None,
            Ok(cfg) => {
                match &cfg.profile {
                    Some(p) if cfg.profile != self.cfg.profile => {
                        self.log(&format!("profile {p:?}, applying it"));
                        // From now on the new profile's file is the one to watch.
                        self.cfg_stamp = config::stamp(&self.cfg_path, Some(p));
                    }
                    _ => self.log("config changed, applying it"),
                }
                self.apply_config(cfg);
            }
            Err(e) => {
                let msg = format!("{e:#}");
                if self.cfg_error.as_ref() != Some(&msg) {
                    self.log(&format!("config not applied, the previous one keeps running: {msg}"));
                }
                self.cfg_error = Some(msg);
            }
        }
    }

    fn scan(&mut self) -> bool {
        if Instant::now() < self.next_scan {
            return false;
        }
        let (found, unsupported) = match &mut self.api {
            None => (drivers::demo::found(), Vec::new()),
            Some(api) => {
                if self.first_scan {
                    // HidApi::new() just enumerated the bus moments earlier.
                    self.first_scan = false;
                } else {
                    let _ = api.refresh_devices();
                }
                // Keep Bus::Usb discovery enabled (Asetek Kraken X31/X41/X61 is always
                // eligible even without other_brands); healthy scans already back off to 30 s.
                let (mut found, unsupported) = drivers::scan_with_usb(api, self.cfg.devices.other_brands, true);
                drivers::gpu::hand_back_abandoned();
                found.extend(drivers::scan_host(&self.cfg.devices, &self.sensors));
                (found, unsupported)
            }
        };
        for f in found {
            match self.slots.iter_mut().find(|s| s.found.id == f.id) {
                Some(s) if s.dev.is_none() => s.found = f,
                Some(_) => {}
                None => {
                    self.log(&format!("{}: found {}", f.id, f.model.name));
                    self.slots.push(Slot::new(f));
                }
            }
        }
        for u in &unsupported {
            if !self.unsupported.iter().any(|o| o.pid == u.pid) {
                self.log(&format!("{:04x}:{:04x} {}: no driver yet", u.vid, u.pid, u.product));
            }
        }
        self.unsupported = unsupported;
        self.next_yield = Instant::now();
        true
    }

    /// Lets go of other brands' devices while their brand's app runs, which would
    /// fight camless over them, and for good with `other_brands` off; the same for
    /// the motherboard's headers, with another fan program or `motherboard` off. They
    /// go back to how they run without camless. `Found::open` keeps them closed while
    /// the app runs.
    fn yield_other_brands(&mut self, running: &mut Option<HashSet<String>>) {
        let now = Instant::now();
        if now < self.next_yield {
            return;
        }
        self.next_yield = now + RESCAN_EVERY;
        if !self.slots.iter().any(|s| s.found.model.vendor.is_some()) {
            return;
        }
        let need_procs = self.slots.iter().any(|s| {
            s.dev.is_some() && s.found.model.vendor.is_some() && drivers::allowed(s.found.model, &self.cfg.devices)
        });
        let procs = need_procs.then(|| running.get_or_insert_with(drivers::vendor::running_processes));
        let duties = match self.yield_duties.take() {
            Some(d) if !self.cfg.devices.other_brands => d,
            _ => self.safe_duties(),
        };
        let mut notes = Vec::new();
        let mut yielded = false;
        for s in &mut self.slots {
            let Some(vendor) = s.found.model.vendor else { continue };
            let why = if drivers::allowed(s.found.model, &self.cfg.devices) {
                procs.as_deref().and_then(|r| vendor.busy(r))
            } else if s.found.model.slug == drivers::gpu::MODEL.slug {
                Some("GPU fans are off".to_string())
            } else if s.found.model.bus == drivers::Bus::Host {
                Some("motherboard fans are off".to_string())
            } else {
                Some("other brands are off".to_string())
            };
            let batch = host_batch(s, &duties);
            let (Some(why), Some(dev)) = (why, s.dev.as_mut()) else { continue };
            // A hub with nothing to hand back to keeps these, as when the service stops.
            // The others go back to their own control, which the brand's app may have
            // taken already: they get nothing first.
            let failsafe = match (dev.keeps_duty() && !batch.is_empty()).then(|| dev.set_duties(&batch)) {
                Some(Ok(())) => "; its fans left at the failsafe duty".to_string(),
                Some(Err(e)) => format!("; its fans not set to the failsafe duty, they keep the last one ({e:#})"),
                None => String::new(),
            };
            let released = match dev.release() {
                Ok(()) => format!("handed back{failsafe}"),
                Err(e) => format!("not handed back ({e:#}){failsafe}"),
            };
            notes.push(format!("{}: {why}; {released}", s.found.id));
            s.dev = None;
            s.reading = None;
            s.last_error = Some(why);
            s.next_try = Instant::now() + RESCAN_EVERY;
            yielded = true;
        }
        if yielded {
            self.next_scan = self.next_scan.min(Instant::now() + RESCAN_EVERY);
        }
        let devices = self.cfg.devices.clone();
        self.slots.retain(|s| drivers::allowed(s.found.model, &devices));
        for n in notes {
            self.log(&n);
        }
    }

    fn open_devices(&mut self, running: &mut Option<HashSet<String>>) {
        let now = Instant::now();
        for i in 0..self.slots.len() {
            let s = &mut self.slots[i];
            if s.dev.is_some() || now < s.next_try {
                continue;
            }
            s.next_try = now + RESCAN_EVERY;
            let opened = match &self.api {
                Some(api) => {
                    let procs = s.found.model.vendor.map(|_| running.get_or_insert_with(drivers::vendor::running_processes) as &HashSet<String>);
                    s.found.open_with_running(api, procs)
                }
                None => drivers::demo::open(&s.found),
            };
            match opened {
                Ok(dev) => {
                    let mut info = dev.describe();
                    info.id = s.found.id.clone();
                    s.needs_scan = dev.needs_scan();
                    mark_scans(&mut info, s.needs_scan, &self.scans);
                    s.sensors = dev.sensors();
                    s.info = info;
                    s.dev = Some(dev);
                    s.applied = false;
                    s.lights_applied = false;
                    s.failures = 0;
                    s.last_error = None;
                    s.sent.clear();
                    s.lights_sent.clear();
                    s.lcd_sent = None;
                    s.curves_sent.clear();
                    let fw = s.info.firmware.clone().unwrap_or_else(|| "?".into());
                    let id = s.found.id.clone();
                    self.log(&format!("{id}: ready, firmware {fw}"));
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    // A device held by CAM fails the same way every few seconds; say it once.
                    if s.last_error.as_ref() != Some(&msg) {
                        s.last_error = Some(msg.clone());
                        let id = s.found.id.clone();
                        self.log(&format!("{id}: {msg}; retrying every {} s", RESCAN_EVERY.as_secs()));
                    }
                }
            }
        }
    }

    fn poll(&mut self, i: usize) {
        let s = &mut self.slots[i];
        let Some(dev) = s.dev.as_mut() else { return };
        match dev.poll() {
            Ok(r) => {
                s.failures = 0;
                if dev.changed() {
                    let mut info = dev.describe();
                    info.id = s.found.id.clone();
                    mark_scans(&mut info, s.needs_scan, &self.scans);
                    s.info = info;
                }
                for f in &mut s.info.fans {
                    let got = r.fans.iter().find(|(id, _)| *id == f.id).map(|(_, x)| *x).unwrap_or_default();
                    (f.rpm, f.duty, f.connected) = (got.rpm, got.duty, got.connected);
                }
                s.reading = Some(r);
            }
            Err(e) => {
                s.failures += 1;
                if s.failures >= MAX_FAILURES {
                    s.dev = None;
                    s.reading = None;
                    s.last_error = Some(format!("{e:#}"));
                    let id = s.found.id.clone();
                    self.next_scan = self.next_scan.min(Instant::now() + RESCAN_EVERY);
                    self.log(&format!("{id}: lost ({e:#}), reopening"));
                }
            }
        }
    }

    /// LCD settings and stored curves for one device, as far as they differ from what
    /// it was last given. Runs before `drive()` and `publish()` because it does not
    /// sleep.
    fn apply_cooling_and_lcd(&mut self, i: usize) {
        let mut notes = Vec::new();
        let s = &mut self.slots[i];
        let id = s.found.id.clone();
        let Some(dev) = s.dev.as_mut() else { return };
        // The screen dims with every light, so the global brightness goes into its own.
        let lcd_config = self.cfg.lcds.iter().find(|c| c.device == id).map(|c| c.at(self.cfg.light_brightness));
        let frames = s.info.lcd.as_ref().is_some_and(|l| l.frames);
        let draws_liquid = s.info.lcd.as_ref().is_some_and(|l| l.draws_liquid);
        if let Some(c) = lcd_config.as_ref().filter(|c| s.lcd_sent.as_ref() != Some(*c)) {
            match dev.lcd() {
                None => notes.push(format!("lcd {id}: this device has no screen")),
                Some(lcd) => {
                    let shown = lcd.settings(c.brightness, c.builtin_turns()).and_then(|_| match c.mode {
                        // `lcd_watchdog` draws it.
                        LcdMode::Liquid if draws_liquid => Ok(()),
                        LcdMode::Liquid => lcd.show_builtin(),
                        LcdMode::Web if z3_web::supported(&s.info) => lcd.show_builtin(),
                        LcdMode::Frames | LcdMode::Web if !frames => {
                            notes.push(format!(
                                "lcd {id}: streaming could write to flash on this cooler, so camless keeps the built-in display"
                            ));
                            lcd.show_builtin()
                        }
                        // The stream takes over when the first frame arrives.
                        LcdMode::Frames | LcdMode::Web => Ok(()),
                    });
                    match shown {
                        Ok(()) => s.lcd_sent = Some(c.clone()),
                        // A screen that refuses a mode is not worth losing fan control over.
                        // The settings may have gone through, so the next apply sends them
                        // whatever it compares against.
                        Err(e) => {
                            s.lcd_sent = None;
                            notes.push(format!("lcd {id}: {e:#}"));
                        }
                    }
                }
            }
        }
        if lcd_config.is_none() {
            s.lcd_sent = None;
            // Without an entry the watchdog no longer looks at this screen, so a stream
            // that stopped would leave its last frame up for good.
            if let Some(lcd) = dev.lcd().filter(|l| l.is_streaming() && !draws_liquid) {
                if let Err(e) = lcd.show_builtin() {
                    notes.push(format!("lcd {id}: {e:#}"));
                }
            }
        }
        let before = std::mem::take(&mut s.on_device);
        let mut stored = HashMap::new();
        for f in &self.cfg.fans {
            let Some(fan) = local(&s.found.id, &f.channel) else { continue };
            if !s.info.fans.iter().any(|x| x.id == fan) {
                notes.push(format!("fan {}: this device has no {fan:?}", f.channel));
                continue;
            }
            let Some(curve) = self.engine.device_curve(&f.channel) else { continue };
            // The device can only use its own sensors.
            let local = match &curve.sensor {
                None => Some(None),
                Some(sensor) => sensor.strip_prefix(&format!("{id}.")).map(Some),
            };
            let Some(local) = local else { continue };
            if s.curves_sent.get(fan) == Some(&curve) && before.contains(fan) {
                s.on_device.insert(fan.to_string());
                stored.insert(fan.to_string(), curve);
                continue;
            }
            match dev.store_curve(fan, local, &|v| curve.duty_at(v)) {
                Ok(true) => {
                    s.on_device.insert(fan.to_string());
                    stored.insert(fan.to_string(), curve);
                }
                Ok(false) => {}
                Err(e) => notes.push(format!("fan {}: storing its curve: {e:#}", f.channel)),
            }
        }
        s.curves_sent = stored;
        // Fans that left the device are driven from the host from now on.
        for fan in before.difference(&s.on_device) {
            s.sent.remove(fan);
        }
        s.applied = true;
        if s.on_device != before {
            let mut on_device: Vec<String> = s.on_device.iter().map(|f| format!("{id}/{f}")).collect();
            on_device.sort();
            if on_device.is_empty() {
                notes.push(format!("{id}: no curves run on the device"));
            } else {
                notes.push(format!("running on the device: {}", on_device.join(", ")));
            }
        }
        for n in notes {
            self.log(&n);
        }
    }

    /// Lighting for one device, as far as it differs from what it was last given.
    /// Runs after `drive()` and `publish()` because Hue 2 packets space out by 150 ms.
    fn apply_lighting(&mut self, i: usize) {
        let mut notes = Vec::new();
        let s = &mut self.slots[i];
        let Some(dev) = s.dev.as_mut() else { return };
        for l in self.cfg.lights.iter().filter(|l| l.managed()) {
            let Some(light) = local(&s.found.id, &l.channel) else { continue };
            // A new name alone changes nothing on the device. The brightness of every
            // light goes into the channel's, so a change to it sends the light again.
            let sent = Light { name: String::new(), ..l.at(self.cfg.light_brightness) };
            if s.lights_sent.get(light) == Some(&sent) {
                continue;
            }
            if !s.info.lights.iter().any(|x| x.id == light) {
                notes.push(format!("light {}: this device has no {light:?}", l.channel));
                continue;
            }
            match sent.to_lighting().and_then(|lighting| dev.set_lighting(light, &lighting)) {
                Ok(()) => {
                    s.lights_sent.insert(light.to_string(), sent);
                }
                Err(e) => notes.push(format!("light {}: {e:#}", l.channel)),
            }
        }
        s.lights_applied = true;
        for n in notes {
            self.log(&n);
        }
    }

    fn drive(&mut self, force: bool) {
        let duties = self.engine.duties();
        // The header a scan holds now has the scan's duty, whatever its curve says.
        let hold = self.scan.as_ref().and_then(|sc| sc.holds().map(|(c, d)| (sc.device.clone(), c.to_string(), d)));
        let mut notes = Vec::new();
        let mut waiting = Vec::new();
        for i in 0..self.slots.len() {
            let s = &mut self.slots[i];
            let Some(dev) = s.dev.as_mut() else { continue };
            let mut batch: Vec<(String, u8)> = Vec::new();
            let mut used: Vec<&str> = Vec::new();
            let held = hold.as_ref().filter(|(device, _, _)| *device == s.found.id).map(|(_, c, d)| (c.as_str(), *d));
            let wanted = duties
                .iter()
                .filter_map(|(channel, duty)| Some((local(&s.found.id, channel)?, duty.value()?)))
                .filter(|(fan, _)| held.map_or(true, |(c, _)| c != *fan))
                .chain(held);
            for (fan, d) in wanted {
                // A channel camless only reads, or a header no scan saw move, keeps
                // what it has: it is not camless's to set.
                let scanned = held.is_some_and(|(c, _)| c == fan);
                if !scanned && s.info.fans.iter().any(|x| x.id == fan && !drivable(x)) {
                    // A header that becomes writable again needs its curve immediately,
                    // even if the last duty sent before the interruption was the same.
                    s.sent.remove(fan);
                    waiting.push(format!("{}/{fan}", s.found.id));
                    continue;
                }
                used.push(fan);
                if s.on_device.contains(fan) || !s.info.fans.iter().any(|x| x.id == fan) {
                    continue;
                }
                let fresh = s.sent.get(fan).is_some_and(|(sent, at)| *sent == d && at.elapsed() < RESEND_EVERY);
                if force || !fresh || dev.needs_duty(fan) {
                    batch.push((fan.to_string(), d));
                }
            }
            // A fan whose curve is gone goes back to the device's own control, on
            // devices that have one. One that does not go back is tried again next
            // time; its error is logged once.
            match dev.release_unused(&used) {
                Ok(()) => s.release_error = None,
                Err(e) => {
                    let e = format!("{e:#}");
                    if s.release_error.as_ref() != Some(&e) {
                        notes.push(format!("{}: handing back a fan without a curve: {e}", s.found.id));
                        s.release_error = Some(e);
                    }
                }
            }
            // A scan takes no header while one before it has not gone back: two
            // would be held at once. `step_scan` ends the scan at the next tick.
            if let Some((scanned, _)) = held.filter(|_| s.release_error.is_some()) {
                batch.retain(|(fan, _)| fan != scanned);
            }
            if batch.is_empty() {
                continue;
            }
            let refs: Vec<(&str, u8)> = batch.iter().map(|(f, d)| (f.as_str(), *d)).collect();
            match dev.set_duties(&refs) {
                Ok(()) => {
                    for (f, d) in batch {
                        s.sent.insert(f, (d, Instant::now()));
                    }
                }
                Err(e) => {
                    s.dev = None;
                    s.reading = None;
                    s.last_error = Some(format!("{e:#}"));
                    let id = s.found.id.clone();
                    self.next_scan = self.next_scan.min(Instant::now() + RESCAN_EVERY);
                    self.log(&format!("{id}: write failed ({e:#}), reopening"));
                }
            }
        }
        for n in notes {
            self.log(&n);
        }
        for channel in waiting {
            if self.warned.insert(format!("scan:{channel}")) {
                self.log(&format!(
                    "{channel}: has a curve, but camless only reads it or no scan of the headers saw a fan follow it; it keeps what it has"
                ));
            }
        }
    }

    /// Takes what the API asked for and moves the running scan of a device's fan
    /// headers one step: `drive` then holds the header the scan is at.
    fn step_scan(&mut self) {
        match scan::take() {
            Some(scan::Request::Start(device)) => self.start_scan(&device),
            Some(scan::Request::Stop) if self.scan.is_some() => self.end_scan(Some("stopped".into())),
            _ => {}
        }
        self.step_scan_at(Instant::now());
    }

    fn step_scan_at(&mut self, at: Instant) {
        let Some(device) = self.scan.as_ref().map(|sc| sc.device.clone()) else { return };
        let Some(i) = self.slots.iter().position(|s| s.found.id == device && s.dev.is_some()) else {
            return self.end_scan(Some("the device stopped answering".into()));
        };
        if self.has_critical_liquid() {
            return self.end_scan(Some("the liquid is too hot for a scan".into()));
        }
        if self.scan.as_ref().is_some_and(|sc| sc.stalled(at)) {
            return self.end_scan(Some("the computer slept, or the board gave no reading, while a header was held".into()));
        }
        let s = &self.slots[i];
        if let Some(e) = &s.release_error {
            return self.end_scan(Some(format!("a header did not go back to the BIOS: {e}")));
        }
        // A read that failed left the speeds of the one before, which are no reading
        // of this hold. A scan that gets none for long ends as stalled.
        if s.failures > 0 {
            return;
        }
        let speeds: scan::Speeds = s.info.fans.iter().map(|f| (f.id.clone(), scan::Seen { rpm: f.rpm, duty: f.duty })).collect();
        let Some(sc) = self.scan.as_mut() else { return };
        let was = sc.holds().map(|(c, _)| c.to_string());
        // A header whose last write failed, or that the BIOS took back, did not have
        // the scan's duty when it was read.
        let without = was.as_deref().is_some_and(|c| s.dev.as_ref().is_some_and(|dev| dev.needs_duty(c)));
        let finished = if without { sc.hold_again(at) } else { sc.step(&speeds, at) };
        let now = sc.holds().map(|(c, d)| (c.to_string(), d));
        let (done, of) = (sc.done(), sc.of());
        // The header the scan left goes back to the BIOS or to its curve: what it was
        // last sent is the scan's, and no reason to send a curve's duty later.
        if let Some(was) = was.filter(|w| now.as_ref().map(|(c, _)| c) != Some(w)) {
            self.slots[i].sent.remove(&was);
        }
        if finished {
            return self.end_scan(None);
        }
        self.scan_status = Some(HeaderScan {
            device,
            channel: now.as_ref().map(|(c, _)| c.clone()),
            duty: now.map(|(_, d)| d),
            done,
            of,
            running: true,
            error: None,
        });
    }

    fn start_scan(&mut self, device: &str) {
        self.start_scan_at(device, Instant::now());
    }

    fn start_scan_at(&mut self, device: &str, at: Instant) {
        if self.scan.is_some() {
            return;
        }
        let refuse = |why: &str| HeaderScan { device: device.into(), error: Some(why.into()), ..HeaderScan::default() };
        let Some(s) = self.slots.iter().find(|s| s.found.id == device && s.dev.is_some()) else {
            self.scan_status = Some(refuse("no such device is connected"));
            return;
        };
        if s.found.model.slug != drivers::board::MODEL.slug {
            self.scan_status = Some(refuse("only a motherboard's fan headers are scanned"));
            return;
        }
        if s.release_error.is_some() {
            self.scan_status = Some(refuse("a header of this board did not go back to the BIOS yet"));
            return;
        }
        let channels: Vec<String> =
            s.info.fans.iter().filter(|f| !f.read_only && !s.on_device.contains(&f.id)).map(|f| f.id.clone()).collect();
        if channels.is_empty() {
            self.scan_status = Some(refuse("camless only reads this board's fan speeds and cannot set a header"));
            return;
        }
        self.log(&format!("{device}: scanning {} fan headers, each at {} % and then {} %", channels.len(), scan::FULL, scan::HALF));
        let of = channels.len();
        let sc = Scan::new(device.into(), channels, at);
        self.scan_status = Some(HeaderScan {
            device: device.into(),
            channel: sc.holds().map(|(c, _)| c.to_string()),
            duty: sc.holds().map(|(_, d)| d),
            done: 0,
            of,
            running: true,
            error: None,
        });
        self.scan = Some(sc);
    }

    /// Ends the scan: with what it found when it reached its last header, with
    /// nothing kept when it ended early. `drive` hands the header it held back.
    fn end_scan(&mut self, error: Option<String>) {
        let Some(sc) = self.scan.take() else { return };
        let (done, of) = (sc.done(), sc.of());
        if let Some(s) = self.slots.iter_mut().find(|s| s.found.id == sc.device) {
            if let Some((held, _)) = sc.holds() {
                s.sent.remove(held);
            }
            if error.is_none() {
                self.scans.insert(sc.device.clone(), (s.info.name.clone(), sc.results.clone()));
                mark_scans(&mut s.info, s.needs_scan, &self.scans);
            }
        }
        match &error {
            Some(why) => self.log(&format!("{}: scan of the fan headers ended early: {why}", sc.device)),
            None => {
                let moved: Vec<&str> = sc.results.iter().filter(|(_, r)| r.moved).map(|(c, _)| c.as_str()).collect();
                self.log(&format!("{}: scan done, a fan followed {} of {of} headers ({})", sc.device, moved.len(), moved.join(", ")));
                if let Some(file) = &self.scans_file {
                    if let Err(e) = scan::save(file, &self.scans) {
                        self.log(&format!("{}: the scan's result is not kept: {e:#}", sc.device));
                    }
                }
                // A header that just got its result may have a curve waiting.
                self.warned.retain(|w| !w.starts_with("scan:"));
            }
        }
        self.scan_status =
            Some(HeaderScan { device: sc.device, channel: None, duty: None, done, of, running: false, error });
    }

    fn frame(&mut self, device: &str, q565: &[u8], rotated: bool) {
        if !self.cfg.lcds.iter().any(|c| c.device == device && matches!(c.mode, LcdMode::Frames | LcdMode::Web)) {
            return;
        }
        let Some(s) = self.slots.iter_mut().find(|s| s.found.id == device) else { return };
        s.last_frame = Some(Instant::now());
        if let Some(e) = s.send_frame(q565, rotated) {
            self.log(&e);
        }
    }

    /// Puts the liquid screen back where frames stopped, and draws it on the screens
    /// that cannot show it themselves.
    fn lcd_watchdog(&mut self) {
        let mut errors: Vec<String> = Vec::new();
        for s in &mut self.slots {
            if !s.info.lcd.as_ref().is_some_and(|l| l.draws_liquid) {
                continue;
            }
            let mode = self.cfg.lcds.iter().find(|c| c.device == s.found.id).map(|c| c.mode);
            let wanted = match mode {
                Some(LcdMode::Liquid) => true,
                Some(LcdMode::Frames | LcdMode::Web) => s.last_frame.is_none_or(|t| t.elapsed() > FRAME_STALE),
                // A screen without an entry is left alone, unless camless drew on it.
                None => s.dev.as_mut().and_then(|d| d.lcd()).is_some_and(|l| l.is_streaming()),
            };
            if wanted {
                errors.extend(s.draw_liquid());
            }
        }
        for c in self.cfg.lcds.iter().filter(|c| matches!(c.mode, LcdMode::Frames | LcdMode::Web)) {
            let Some(s) = self.slots.iter_mut().find(|s| s.found.id == c.device) else { continue };
            if s.info.lcd.as_ref().is_some_and(|l| l.draws_liquid) {
                continue;
            }
            let stale = s.last_frame.is_none_or(|t| t.elapsed() > FRAME_STALE);
            let Some(lcd) = s.dev.as_mut().and_then(|d| d.lcd()) else { continue };
            if stale && lcd.is_streaming() {
                if let Err(e) = lcd.show_builtin() {
                    errors.push(format!("{}: lcd: {e:#}", c.device));
                }
            }
        }
        for e in errors {
            self.log(&e);
        }
    }

    /// A renderer for every connected LCD in web mode, restarted when its page changes.
    fn render_pages(&mut self) {
        let mut want = HashMap::new();
        for c in self.cfg.lcds.iter().filter(|c| c.mode == LcdMode::Web) {
            let Some(s) = self.slots.iter().find(|s| s.found.id == c.device && s.dev.is_some()) else { continue };
            let Some(lcd) = s.info.lcd.as_ref().filter(|l| l.frames) else { continue };
            let page = web::Page { url: c.url.clone(), fps: c.fps, width: lcd.width, height: lcd.height, round: lcd.round };
            want.insert(c.device.clone(), (page, c.angle_tenths()));
        }
        self.pages.retain(|device, r| want.get(device).is_some_and(|(page, _)| *page == r.renderer.page));
        let mut notes = Vec::new();
        for (device, (page, angle_tenths)) in want {
            if let Some(r) = self.pages.get(&device) {
                r.renderer.set_angle(angle_tenths);
            } else {
                notes.push(format!("{device}: opening {} for the LCD", page.url));
                let renderer = web::Renderer::start_rotated(&device, page, angle_tenths, self.shared.clone(), self.frames.clone());
                self.pages.insert(device, Rendering { renderer, logged: None, shown: false });
            }
        }
        for (device, r) in &mut self.pages {
            let state = r.renderer.state();
            if state.error != r.logged {
                if let Some(e) = &state.error {
                    notes.push(format!("{device}: web page: {e}; trying again every 10 s"));
                }
                r.logged = state.error.clone();
            }
            if state.fps > 0.0 && !r.shown {
                r.shown = true;
                let browser = state.browser.unwrap_or_default();
                notes.push(format!("{device}: showing {} ({browser}, up to {} fps)", r.renderer.page.url, r.renderer.page.fps));
            }
        }
        for n in notes {
            self.log(&n);
        }
    }

    /// Whether any connected device currently reports liquid at or above the critical threshold.
    fn has_critical_liquid(&self) -> bool {
        self.slots.iter().any(|s| {
            s.dev.is_some()
                && s.reading.as_ref().is_some_and(|r| r.sensors.iter().any(|&(id, v)| id == "liquid" && v >= LIQUID_CRITICAL_C))
        })
    }

    /// Host sensors, then every device sensor as `<device>.<sensor>`.
    fn sensors_now(&self, readings: &Readings) -> Vec<Sensor> {
        let mut out = readings.list(self.sensors.gpu_name.is_some());
        for s in &self.slots {
            for &(id, name, unit) in &s.sensors {
                let value = s.dev.as_ref().and(s.reading.as_ref()).and_then(|r| r.sensors.iter().find(|(x, _)| *x == id).map(|(_, v)| *v));
                out.push(Sensor { id: format!("{}.{id}", s.id()), name: format!("{name} ({})", s.info.name), unit, value });
            }
        }
        out
    }

    fn publish(&self, readings: Readings, sensors: Vec<Sensor>) {
        let devices = self
            .slots
            .iter()
            .map(|s| {
                let mut d = s.info.clone();
                d.connected = s.dev.is_some();
                if let Some(dev) = &s.dev {
                    dev.update_status(&mut d);
                }
                d.error = if s.dev.is_some() { None } else { s.last_error.clone() };
                d.lcd_error = s.lcd_error.clone();
                d.z3_web = self.z3_web_status(&d);
                d.web = self.pages.get(s.id()).map(|r| {
                    let state = r.renderer.state();
                    WebState {
                        url: r.renderer.page.url.clone(),
                        browser: state.browser,
                        fps: state.fps,
                        error: state.error,
                        background_frames: state.background as u32,
                    }
                });
                d
            })
            .collect();
        let fans = self
            .engine
            .duties()
            .into_iter()
            .map(|(channel, duty)| FanValue {
                on_device: self.slots.iter().any(|s| local(&s.found.id, channel).is_some_and(|f| s.on_device.contains(f))),
                failsafe: matches!(duty, Duty::Failsafe(_)),
                duty: duty.value(),
                channel: channel.to_string(),
            })
            .collect();
        let curves = self
            .cfg
            .curves
            .iter()
            .map(|c| CurveValue {
                name: c.name().to_string(),
                input: self.engine.curve_input(c.name()),
                duty: self.engine.curve_value(c.name()),
            })
            .collect();
        let status = Status {
            version: env!("CARGO_PKG_VERSION").into(),
            config_path: self.cfg_path.display().to_string(),
            config_error: self.cfg_error.clone(),
            devices,
            unsupported: self.unsupported.clone(),
            sensors,
            curves,
            fans,
            service: Some(ServiceInfo {
                pid: std::process::id(),
                elevated: self.elevated,
                cpu_sensor_error: self.sensors.cpu_error.clone(),
                gpu_sensor_error: self.sensors.gpu_error.clone(),
                gpu_power_error: self.sensors.gpu_power_error.clone(),
                gpu_power_sources: self.sensors.gpu_power_sources(),
                fps_error: if self.cfg.games.enabled { self.games.error() } else { None },
                requirements: self.requirements.clone(),
            }),
            game: self.games.now(),
            header_scan: self.scan_status.clone(),
        };
        let frame_target = self.cfg.lcds.iter().filter(|c| c.mode == LcdMode::Frames).find_map(|c| {
            let s = self.slots.iter().find(|s| s.found.id == c.device && s.dev.is_some())?;
            let lcd = s.info.lcd.as_ref().filter(|l| l.frames)?;
            Some((c.device.clone(), lcd.width, lcd.height, c.angle_tenths()))
        });
        let mut snap = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        *snap = Snapshot {
            status,
            readings,
            cpu_name: self.sensors.cpu_name.clone(),
            gpu_name: self.sensors.gpu_name.clone(),
            frame_target,
        };
    }

    /// What every channel is left at without camless: the failsafe duty, or a fixed
    /// curve's own.
    fn safe_duties(&self) -> Vec<(String, Duty)> {
        let failsafe = self.cfg.failsafe_duty;
        let fixed: HashMap<String, u8> = self
            .engine
            .duties()
            .iter()
            .filter_map(|(c, d)| {
                let curve = self.engine.device_curve(c)?;
                Some((c.to_string(), curve.sensor.is_none().then_some(d.value()?)?))
            })
            .collect();
        self.engine
            .duties()
            .into_iter()
            .map(|(c, d)| (c.to_string(), if d == Duty::Unmanaged { d } else { Duty::Set(*fixed.get(c).unwrap_or(&failsafe)) }))
            .collect()
    }

    /// Leaves the devices in a state that is safe without camless running: host-driven
    /// fans at the failsafe duty (fixed ones at theirs), LCDs on their own screen.
    fn shutdown(&mut self) {
        self.finish_z3_test(Some("service stopping"));
        self.stop_z3_web(None);
        // Browsers close first, so no frame comes after the LCD's own screen.
        self.pages.clear();
        self.games.finish();
        for n in self.games.notes() {
            self.log(&n);
        }
        self.history.lock().unwrap_or_else(|e| e.into_inner()).finish();
        let failsafe = self.cfg.failsafe_duty;
        let duties = self.safe_duties();
        let (mut set, mut handed) = (0, 0);
        for s in &mut self.slots {
            let batch = host_batch(s, &duties);
            let Some(dev) = s.dev.as_mut() else { continue };
            let sent = if !batch.is_empty() && dev.set_duties(&batch).is_ok() { batch.len() } else { 0 };
            // Another brand's hub goes back to its own control or the motherboard's,
            // and a motherboard header to the BIOS, as when camless lets go of them;
            // the failsafe duties stay if that fails.
            if s.found.model.vendor.is_some() && dev.release().is_ok() && !dev.keeps_duty() {
                handed += 1;
            } else {
                set += sent;
            }
            if let Some(lcd) = dev.lcd() {
                if lcd.is_streaming() {
                    let _ = lcd.show_builtin();
                }
            }
        }
        let mut note = "stopped".to_string();
        if set > 0 {
            note += &format!("; {set} host-driven fans left at {failsafe} % or their fixed duty");
        }
        if handed > 0 {
            note += &format!("; {handed} devices handed back to their own control");
        }
        self.log(&note);
    }
}

/// Drains queued frame events, keeping only the newest frame per device so two LCDs
/// never overwrite each other's frames.
fn drain_latest_frames(first: Event, events: &Receiver<Event>) -> Vec<Event> {
    let mut latest = vec![first];
    while let Ok(ev) = events.try_recv() {
        let Some(dev) = ev.device() else {
            latest.push(ev);
            continue;
        };
        if let Some(slot) = latest.iter_mut().find(|e| e.device() == Some(dev)) {
            *slot = ev;
        } else {
            latest.push(ev);
        }
    }
    latest
}

#[cfg(test)]
mod tests {
    use super::*;
    use camless_core::config::{CurveSpec, Fan, Graph};
    use camless_core::status::FanChannel;
    use std::ffi::CString;
    use std::sync::mpsc::sync_channel;

    struct FailingWriteDriver;

    impl Driver for FailingWriteDriver {
        fn describe(&self) -> Device {
            Device {
                name: "Test Cooler".into(),
                fans: vec![FanChannel { id: "fan".into(), name: "Fan".into(), ..Default::default() }],
                ..Default::default()
            }
        }

        fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
            vec![("liquid", "Liquid", Unit::Celsius)]
        }

        fn poll(&mut self) -> anyhow::Result<Reading> {
            Ok(Reading { sensors: vec![("liquid", 35.0)], fans: Vec::new() })
        }

        fn set_duties(&mut self, _duties: &[(&str, u8)]) -> anyhow::Result<()> {
            anyhow::bail!("simulated USB disconnect")
        }

        fn set_lighting(&mut self, _light: &str, _lighting: &camless_core::lighting::Lighting) -> anyhow::Result<()> {
            Ok(())
        }
    }

    pub(super) fn test_daemon(cfg: Config) -> Daemon {
        let (tx, _rx) = sync_channel(4);
        let shared = Arc::new(Mutex::new(Snapshot::default()));
        let history = Arc::new(Mutex::new(History::new(None)));
        let games = Games::new(None, false, true);
        let sensors = Sensors::open(Err("test".into()));
        Daemon::new(PathBuf::from("test-camless.toml"), cfg, None, sensors, shared, history, games, tx, false, true).unwrap()
    }

    fn dummy_slot(id: &str) -> Slot {
        let found = Found { model: &drivers::kraken_elite_v2::MODEL, id: id.into(), path: CString::new("test").unwrap() };
        let mut s = Slot::new(found);
        let dev = FailingWriteDriver;
        s.info = dev.describe();
        s.info.id = id.into();
        s.sensors = dev.sensors();
        s.dev = Some(Box::new(dev));
        s
    }

    #[test]
    fn z3_memory_uses_the_open_driver_for_the_device_shown_as_connected() {
        use camless_core::status::{Z3Memory, Z3Sample};

        struct TestZ3;
        impl Driver for TestZ3 {
            fn describe(&self) -> Device {
                Device { firmware: Some("5.11.0".into()), ..Default::default() }
            }
            fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> { vec![] }
            fn poll(&mut self) -> anyhow::Result<Reading> { unreachable!() }
            fn set_duties(&mut self, _: &[(&str, u8)]) -> anyhow::Result<()> { unreachable!() }
            fn set_lighting(&mut self, _: &str, _: &camless_core::lighting::Lighting) -> anyhow::Result<()> { unreachable!() }
            fn z3_memory(&mut self) -> anyhow::Result<Z3Sample> {
                Ok(Z3Sample {
                    device_hash: [42; 32],
                    memory: Z3Memory { firmware: [5, 11, 0], usable_kib: 24320, max_flash_size: 255, slots: [None; 16] },
                })
            }
        }

        let z3 = |id: &str| {
            let mut slot = Slot::new(Found {
                model: &drivers::kraken3::Z3, id: id.into(), path: CString::new("test").unwrap(),
            });
            slot.info = TestZ3.describe();
            slot.info.id = id.into();
            slot.dev = Some(Box::new(TestZ3));
            slot
        };
        let mut d = test_daemon(Config::default());
        let running = HashSet::from(["camless.exe".to_string()]);
        d.slots.push(dummy_slot("other-cooler"));
        assert_eq!(d.z3_memory(&running).unwrap_err().to_string(), "no Z3");
        d.slots.push(z3("kraken-z3"));
        d.publish(Readings::default(), vec![]);
        assert!(d.shared.lock().unwrap().status.devices[1].connected);
        assert!(!d.slots[1].info.connected);
        assert_eq!(d.z3_memory(&running).unwrap().memory.usable_kib, 24320);

        assert!(d.z3_memory(&HashSet::new()).is_err());
        assert!(d.z3_memory(&HashSet::from(["nzxt cam.exe".to_string()])).is_err());
        d.slots.push(z3("kraken-z3#2"));
        assert_eq!(d.z3_memory(&running).unwrap_err().to_string(), "multiple Kraken Z3 devices detected");
        d.slots.pop();
        d.slots[1].dev = None;
        assert_eq!(d.z3_memory(&running).unwrap_err().to_string(), "Z3 disconnected");
    }

    #[test]
    fn a_refused_frame_is_in_the_status_until_one_is_taken() {
        struct Screen(Arc<AtomicBool>);
        impl Driver for Screen {
            fn describe(&self) -> Device { Device::default() }
            fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> { vec![] }
            fn poll(&mut self) -> anyhow::Result<Reading> { unreachable!() }
            fn set_duties(&mut self, _: &[(&str, u8)]) -> anyhow::Result<()> { unreachable!() }
            fn set_lighting(&mut self, _: &str, _: &camless_core::lighting::Lighting) -> anyhow::Result<()> { unreachable!() }
            fn lcd(&mut self) -> Option<&mut dyn drivers::Lcd> { Some(self) }
        }
        impl drivers::Lcd for Screen {
            fn settings(&mut self, _: u8, _: u8) -> anyhow::Result<()> { Ok(()) }
            fn show_builtin(&mut self) -> anyhow::Result<()> { Ok(()) }
            fn frame(&mut self, _: &[u8]) -> anyhow::Result<()> {
                anyhow::ensure!(self.0.load(Ordering::Relaxed), "the cooler refused the frame (code 0x04)");
                Ok(())
            }
            fn is_streaming(&self) -> bool { false }
            fn size(&self) -> (u16, u16) { (240, 240) }
        }

        let mut d = test_daemon(Config::default());
        d.cfg.lcds.push(config::Lcd {
            device: "cooler".into(),
            mode: LcdMode::Web,
            brightness: 100,
            orientation: 0.0,
            url: "http://127.0.0.1:30640/".into(),
            fps: 10,
            autostart: false,
        });
        let takes = Arc::new(AtomicBool::new(false));
        let mut s = dummy_slot("cooler");
        s.dev = Some(Box::new(Screen(takes.clone())));
        d.slots.push(s);
        let shown = |d: &Daemon| {
            d.publish(Readings::default(), vec![]);
            d.shared.lock().unwrap().status.devices[0].lcd_error.clone()
        };
        assert_eq!(shown(&d), None);
        d.frame("cooler", &[], false);
        assert_eq!(shown(&d).as_deref(), Some("the cooler refused the frame (code 0x04)"));
        // Frames dropped during the rest after an error say nothing new.
        takes.store(true, Ordering::Relaxed);
        d.frame("cooler", &[], false);
        assert!(shown(&d).is_some());
        d.slots[0].lcd_error_at = None;
        d.frame("cooler", &[], false);
        assert_eq!(shown(&d), None);
    }

    #[test]
    fn a_cooler_without_its_own_liquid_screen_gets_it_drawn() {
        #[derive(Default)]
        struct Seen {
            frames: Vec<Vec<u8>>,
            builtin: usize,
            streaming: bool,
            refuses: bool,
        }
        struct Plus(Arc<Mutex<Seen>>);
        impl Driver for Plus {
            fn describe(&self) -> Device { Device::default() }
            fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> { vec![] }
            fn poll(&mut self) -> anyhow::Result<Reading> { unreachable!() }
            fn set_duties(&mut self, _: &[(&str, u8)]) -> anyhow::Result<()> { Ok(()) }
            fn set_lighting(&mut self, _: &str, _: &camless_core::lighting::Lighting) -> anyhow::Result<()> { unreachable!() }
            fn lcd(&mut self) -> Option<&mut dyn drivers::Lcd> { Some(self) }
        }
        impl drivers::Lcd for Plus {
            fn settings(&mut self, _: u8, _: u8) -> anyhow::Result<()> { Ok(()) }
            fn show_builtin(&mut self) -> anyhow::Result<()> {
                let mut s = self.0.lock().unwrap();
                s.builtin += 1;
                s.streaming = false;
                Ok(())
            }
            fn frame(&mut self, q565: &[u8]) -> anyhow::Result<()> {
                let mut s = self.0.lock().unwrap();
                anyhow::ensure!(!s.refuses, "no answer");
                s.frames.push(q565.to_vec());
                s.streaming = true;
                Ok(())
            }
            fn is_streaming(&self) -> bool { self.0.lock().unwrap().streaming }
            fn size(&self) -> (u16, u16) { (240, 240) }
        }
        let counts = |seen: &Mutex<Seen>| {
            let s = seen.lock().unwrap();
            (s.frames.len(), s.builtin)
        };
        let face = |t| q565::encode(240, 240, &liquid_face::draw(240, t));
        let start = |mode: Option<LcdMode>, draws_liquid| {
            let mut d = test_daemon(Config::default());
            d.cfg.lcds.extend(mode.map(|mode| config::Lcd {
                device: "cooler".into(),
                mode,
                brightness: 100,
                orientation: 0.0,
                url: String::new(),
                fps: 10,
                autostart: false,
            }));
            let seen = Arc::new(Mutex::new(Seen::default()));
            let mut s = dummy_slot("cooler");
            s.info.lcd = Some(camless_core::status::LcdInfo { width: 240, height: 240, round: true, frames: true, draws_liquid });
            s.reading = Some(Reading { sensors: vec![("liquid", 31.4)], fans: vec![] });
            s.dev = Some(Box::new(Plus(seen.clone())));
            d.slots.push(s);
            (d, seen)
        };

        // Liquid mode: drawn at once, then once a second with the new reading.
        let (mut d, seen) = start(Some(LcdMode::Liquid), true);
        d.apply_cooling_and_lcd(0);
        d.lcd_watchdog();
        d.lcd_watchdog();
        assert_eq!(seen.lock().unwrap().frames, [face(Some(31.4))]);
        d.slots[0].liquid_drawn = None;
        d.slots[0].reading = None;
        d.lcd_watchdog();
        assert_eq!(seen.lock().unwrap().frames[1..], [face(None)]);
        assert_eq!(seen.lock().unwrap().builtin, 0);
        // The entry is gone: the temperature stays current, not frozen.
        d.cfg.lcds.clear();
        d.apply_cooling_and_lcd(0);
        d.slots[0].liquid_drawn = None;
        d.lcd_watchdog();
        assert_eq!(counts(&seen), (3, 0));
        // It says why a picture was not taken, and rests before the next.
        seen.lock().unwrap().refuses = true;
        d.slots[0].liquid_drawn = None;
        d.lcd_watchdog();
        assert_eq!(d.slots[0].lcd_error.as_deref(), Some("no answer"));
        seen.lock().unwrap().refuses = false;
        d.slots[0].liquid_drawn = None;
        d.lcd_watchdog();
        assert_eq!(seen.lock().unwrap().frames.len(), 3);
        d.slots[0].lcd_error_at = None;
        d.slots[0].liquid_drawn = None;
        d.lcd_watchdog();
        assert_eq!(counts(&seen), (4, 0));
        assert_eq!(d.slots[0].lcd_error, None);
        d.shutdown();
        assert_eq!(seen.lock().unwrap().builtin, 1);

        // Web page: only while no page comes.
        let (mut d, seen) = start(Some(LcdMode::Web), true);
        d.lcd_watchdog();
        assert_eq!(seen.lock().unwrap().frames, [face(Some(31.4))]);
        d.frame("cooler", b"page", false);
        d.slots[0].liquid_drawn = None;
        d.lcd_watchdog();
        assert_eq!(seen.lock().unwrap().frames.len(), 2);
        d.slots[0].last_frame = None;
        d.lcd_watchdog();
        assert_eq!(counts(&seen), (3, 0));

        // A screen nobody set up is left alone, and other coolers show their own.
        let (mut d, seen) = start(None, true);
        d.apply_cooling_and_lcd(0);
        d.lcd_watchdog();
        assert!(seen.lock().unwrap().frames.is_empty());
        let (mut d, seen) = start(Some(LcdMode::Liquid), false);
        d.apply_cooling_and_lcd(0);
        d.lcd_watchdog();
        assert_eq!(counts(&seen), (0, 1));
    }

    #[test]
    fn failed_set_duties_clears_reading_and_disconnected_slots_are_ignored() {
        let mut cfg = Config::default();
        cfg.curves.push(CurveSpec::Fixed(config::Fixed { name: "fixed".into(), duty: 60 }));
        cfg.fans.push(Fan {
            channel: "cooler/fan".into(),
            name: String::new(),
            curve: Some("fixed".into()),
            offset: 0,
            min: 0,
            max: 100,
            step_up: 0.0,
            step_down: 0.0,
        });
        let mut d = test_daemon(cfg);
        let mut slot = dummy_slot("cooler");
        slot.reading = Some(Reading { sensors: vec![("liquid", 60.0)], fans: Vec::new() });
        d.slots.push(slot);

        assert!(d.has_critical_liquid());
        assert_eq!(
            d.sensors_now(&Readings::default()).iter().find(|s| s.id == "cooler.liquid").and_then(|s| s.value),
            Some(60.0)
        );

        // Step once so engine produces a duty, then drive: set_duties fails and disconnects.
        d.engine.step(&|_| None, 1.0, false);
        d.drive(true);
        assert!(d.slots[0].dev.is_none());
        assert!(d.slots[0].reading.is_none());
        assert!(!d.has_critical_liquid());
        assert_eq!(
            d.sensors_now(&Readings::default()).iter().find(|s| s.id == "cooler.liquid").and_then(|s| s.value),
            None
        );

        // Even if a stale reading remained on a disconnected slot, sensors_now and critical ignore it.
        d.slots[0].reading = Some(Reading { sensors: vec![("liquid", 60.0)], fans: Vec::new() });
        assert!(!d.has_critical_liquid());
        assert_eq!(
            d.sensors_now(&Readings::default()).iter().find(|s| s.id == "cooler.liquid").and_then(|s| s.value),
            None
        );
    }

    #[test]
    fn a_curve_cannot_follow_the_cpu_speed() {
        let readings = Readings { cpu_load_pct: Some(20.0), cpu_mhz: Some(4800.0), ..Default::default() };
        let sensors = readings.list(false);
        assert!(sensors.iter().any(|s| s.id == CPU_CLOCK));
        assert_eq!(curve_values(&sensors), HashMap::from([("cpu.load", 20.0)]));
    }

    #[test]
    fn unrelated_config_edits_preserve_engine_smoothing_and_sent_duties() {
        let mut cfg = Config::default();
        cfg.curves.push(CurveSpec::Graph(Graph {
            name: "slow".into(),
            sensor: "cpu.temp".into(),
            points: vec![(30.0, 20), (80.0, 100)],
            hysteresis: 0.0,
            response_up: 10.0,
            response_down: 10.0,
        }));
        cfg.fans.push(Fan {
            channel: "cooler/fan".into(),
            name: String::new(),
            curve: Some("slow".into()),
            offset: 0,
            min: 0,
            max: 100,
            step_up: 0.0,
            step_down: 0.0,
        });
        let mut d = test_daemon(cfg.clone());
        let mut slot = dummy_slot("cooler");
        slot.sent.insert("fan".into(), (20, Instant::now()));
        d.slots.push(slot);

        // First reading seeds the smoother at 30 C (20 %); next step jumps sensor to 80 C
        // so smoothing is mid-ramp (well below 100 %).
        d.engine.step(&|id| (id == "cpu.temp").then_some(30.0), 1.0, false);
        assert_eq!(d.engine.curve_value("slow"), Some(20.0));
        d.engine.step(&|id| (id == "cpu.temp").then_some(80.0), 1.0, false);
        let mid = d.engine.curve_value("slow").unwrap();
        assert!(mid > 20.0 && mid < 100.0, "expected smoothed duty between 20 and 100, got {mid}");

        // Editing unrelated settings (games + light_brightness) must preserve Engine and s.sent.
        let mut unrelated = cfg.clone();
        unrelated.games.enabled = true;
        unrelated.light_brightness = 42;
        d.apply_config(unrelated);
        assert!(d.slots[0].sent.contains_key("fan"));
        d.engine.step(&|id| (id == "cpu.temp").then_some(80.0), 1.0, false);
        let after = d.engine.curve_value("slow").unwrap();
        assert!(after > mid && after < 100.0, "smoothing should continue smoothly: mid={mid}, after={after}");

        // Changing a cooling setting (failsafe_duty) rebuilds Engine and clears s.sent.
        let mut cooling_edit = d.cfg.clone();
        cooling_edit.failsafe_duty = 80;
        d.apply_config(cooling_edit);
        assert!(d.slots[0].sent.is_empty());
        // Fresh engine seeds directly at 80 C -> 100 % on its first step.
        d.engine.step(&|id| (id == "cpu.temp").then_some(80.0), 1.0, false);
        assert_eq!(d.engine.curve_value("slow"), Some(100.0));
    }

    #[test]
    fn frame_drain_keeps_newest_frame_per_device() {
        let (tx, rx) = sync_channel(8);
        tx.send(Event::Frame { device: "lcd-a".into(), q565: vec![1] }).unwrap();
        tx.send(Event::Frame { device: "lcd-b".into(), q565: vec![2] }).unwrap();
        tx.send(Event::ReadyFrame { device: "lcd-a".into(), q565: Arc::from([3u8]), rotated: true }).unwrap();
        tx.send(Event::ReadyFrame { device: "lcd-b".into(), q565: Arc::from([4u8]), rotated: true }).unwrap();
        let first = rx.recv().unwrap();
        let drained = drain_latest_frames(first, &rx);
        assert_eq!(drained.len(), 2);
        let bytes: Vec<(&str, &[u8])> = drained
            .iter()
            .map(|e| match e {
                Event::Z3Memory { .. } | Event::Z3Test { .. } | Event::Z3Web { .. } => unreachable!(),
                Event::Frame { device, q565 } => (device.as_str(), q565.as_slice()),
                Event::ReadyFrame { device, q565, .. } => (device.as_str(), q565.as_ref()),
            })
            .collect();
        assert_eq!(bytes, [("lcd-a", &[3u8][..]), ("lcd-b", &[4u8][..])]);
    }

    /// A board with three headers: a fan follows the first, the second has a pump
    /// that takes its speed elsewhere, the third is only read. Everything it was
    /// given is kept, to see what the service sent.
    struct ScanBoard {
        held: [Option<u8>; 3],
        sent: Arc<Mutex<Vec<String>>>,
        trouble: Arc<Mutex<Trouble>>,
    }

    /// What goes wrong on a [`ScanBoard`] now.
    #[derive(Default)]
    struct Trouble {
        /// A read fails.
        read: bool,
        /// The first header did not keep the duty it was sent.
        duty: bool,
        /// A header does not go back.
        back: bool,
    }

    impl Driver for ScanBoard {
        fn describe(&self) -> Device {
            let fan = |n: u8| FanChannel { id: format!("fan{n}"), name: format!("Fan {n}"), read_only: n == 3, ..Default::default() };
            Device { name: "Example Z790 (NCT6798D)".into(), fans: vec![fan(1), fan(2), fan(3)], ..Default::default() }
        }

        fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
            Vec::new()
        }

        fn poll(&mut self) -> anyhow::Result<Reading> {
            if self.trouble.lock().unwrap().read {
                anyhow::bail!("the bus is busy");
            }
            let rpm = [self.held[0].map_or(900, |d| u16::from(d) * 20), 2300, 600];
            let fans = ["fan1", "fan2", "fan3"]
                .into_iter()
                .zip(rpm)
                .map(|(id, rpm)| (id, drivers::FanReading { rpm: Some(rpm), duty: None, connected: None }))
                .collect();
            Ok(Reading { sensors: Vec::new(), fans })
        }

        fn needs_scan(&self) -> bool {
            true
        }

        fn needs_duty(&self, channel: &str) -> bool {
            channel == "fan1" && self.trouble.lock().unwrap().duty
        }

        fn set_duties(&mut self, duties: &[(&str, u8)]) -> anyhow::Result<()> {
            for &(fan, d) in duties {
                let i = ["fan1", "fan2", "fan3"].iter().position(|f| *f == fan).unwrap();
                self.held[i] = Some(d);
                self.sent.lock().unwrap().push(format!("{fan} {d}"));
            }
            Ok(())
        }

        fn set_lighting(&mut self, _light: &str, _lighting: &camless_core::lighting::Lighting) -> anyhow::Result<()> {
            Ok(())
        }

        fn release_unused(&mut self, used: &[&str]) -> anyhow::Result<()> {
            for (i, fan) in ["fan1", "fan2", "fan3"].into_iter().enumerate() {
                if !used.contains(&fan) && self.held[i].is_some() && self.trouble.lock().unwrap().back {
                    anyhow::bail!("{fan} did not go back");
                }
                if !used.contains(&fan) && self.held[i].take().is_some() {
                    self.sent.lock().unwrap().push(format!("{fan} back"));
                }
            }
            Ok(())
        }
    }

    fn scan_daemon() -> (Daemon, Arc<Mutex<Vec<String>>>) {
        let (d, sent, _) = troubled_scan_daemon();
        (d, sent)
    }

    fn troubled_scan_daemon() -> (Daemon, Arc<Mutex<Vec<String>>>, Arc<Mutex<Trouble>>) {
        let mut cfg = Config::default();
        cfg.curves.push(CurveSpec::Fixed(config::Fixed { name: "quiet".into(), duty: 30 }));
        for n in 1..=3 {
            cfg.fans.push(Fan { curve: Some("quiet".into()), ..Fan::new(&format!("motherboard-nct6798d/fan{n}")) });
        }
        let mut d = test_daemon(cfg);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let found = Found { model: &drivers::board::MODEL, id: "motherboard-nct6798d".into(), path: CString::new("0").unwrap() };
        let mut s = Slot::new(found);
        let trouble = Arc::new(Mutex::new(Trouble::default()));
        let dev = ScanBoard { held: [None; 3], sent: sent.clone(), trouble: trouble.clone() };
        s.info = dev.describe();
        s.info.id = s.found.id.clone();
        s.needs_scan = dev.needs_scan();
        mark_scans(&mut s.info, s.needs_scan, &d.scans);
        s.dev = Some(Box::new(dev));
        d.slots.push(s);
        d.engine.step(&|_| None, 1.0, false);
        (d, sent, trouble)
    }

    #[test]
    fn a_hold_counts_only_with_the_scans_duty_and_a_reading_of_its_own() {
        let (mut d, sent, trouble) = troubled_scan_daemon();
        let t = Instant::now();
        let tick = |d: &mut Daemon, secs: u64| {
            d.poll(0);
            d.step_scan_at(t + Duration::from_secs(secs));
            d.drive(false);
        };
        d.start_scan_at("motherboard-nct6798d", t);
        tick(&mut d, 0);
        // The write of 100 % did not take: ten seconds on, the speed is the BIOS's.
        trouble.lock().unwrap().duty = true;
        tick(&mut d, 10);
        assert_eq!(d.scan_status.as_ref().and_then(|h| h.duty), Some(100), "still the full speed's hold");
        trouble.lock().unwrap().duty = false;
        tick(&mut d, 12);
        assert_eq!(d.scan_status.as_ref().and_then(|h| h.duty), Some(100), "the hold began again at 10 s");
        tick(&mut d, 17);
        assert_eq!(d.scan_status.as_ref().and_then(|h| h.duty), Some(50));
        // A read that fails leaves the full speed's reading behind: no verdict from it.
        trouble.lock().unwrap().read = true;
        tick(&mut d, 24);
        assert!(d.scan.as_ref().is_some_and(|sc| sc.results.is_empty()));
        trouble.lock().unwrap().read = false;
        tick(&mut d, 30);
        let fan1 = d.scan.as_ref().and_then(|sc| sc.results.get("fan1").cloned());
        assert_eq!(fan1.map(|r| (r.moved, r.full_rpm, r.half_rpm)), Some((true, Some(2000), Some(1000))));
        assert_eq!(sent.lock().unwrap()[..3], ["fan1 100", "fan1 100", "fan1 50"]);
    }

    #[test]
    fn a_scan_takes_no_header_while_the_one_before_has_not_gone_back() {
        let (mut d, sent, trouble) = troubled_scan_daemon();
        let t = Instant::now();
        d.start_scan_at("motherboard-nct6798d", t);
        trouble.lock().unwrap().back = true;
        for n in 0..=3u32 {
            d.poll(0);
            d.step_scan_at(t + scan::HOLD * n + Duration::from_millis(u64::from(n)));
            d.drive(false);
        }
        assert_eq!(*sent.lock().unwrap(), ["fan1 100", "fan1 50"], "fan2 is not taken with fan1 still held");
        let status = d.scan_status.clone().unwrap();
        assert!(!status.running && status.error.is_some_and(|e| e.contains("did not go back")));
        assert!(d.scans.is_empty());
        // Nor is a new scan started before it went back.
        d.start_scan_at("motherboard-nct6798d", t);
        assert!(d.scan.is_none());
    }

    #[test]
    fn a_fan_gets_its_duty_again_when_it_becomes_writable() {
        let (mut d, sent) = scan_daemon();
        d.slots[0].info.fans[0].needs_scan = false;
        d.drive(false);
        d.slots[0].info.fans[0].read_only = true;
        d.drive(false);
        assert!(host_batch(&d.slots[0], &d.safe_duties()).is_empty());
        d.slots[0].info.fans[0].read_only = false;
        d.drive(false);
        assert_eq!(*sent.lock().unwrap(), ["fan1 30", "fan1 back", "fan1 30"]);
    }

    #[test]
    fn a_header_gets_its_curve_only_after_a_scan_saw_a_fan_follow_it() {
        let (mut d, sent) = scan_daemon();
        let t = Instant::now();
        d.poll(0);
        d.drive(false);
        assert!(sent.lock().unwrap().is_empty(), "no header is set before a scan");
        assert!(d.slots[0].info.fans[0].needs_scan && !d.slots[0].info.fans[2].needs_scan);

        d.start_scan_at("motherboard-nct6798d", t);
        assert_eq!(d.scan_status.as_ref().map(|h| (h.running, h.of, h.channel.as_deref())), Some((true, 2, Some("fan1"))));
        for n in 0..=4u32 {
            d.poll(0);
            d.step_scan_at(t + scan::HOLD * n + Duration::from_millis(u64::from(n)));
            d.drive(false);
        }
        let sent = sent.lock().unwrap().clone();
        assert_eq!(sent, [
            "fan1 100", "fan1 50", "fan1 back", // the scan holds one header, then lets it go
            "fan2 100", "fan2 50", "fan2 back",
            "fan1 30", // the curve, on the header a fan followed
        ]);
        let status = d.scan_status.clone().unwrap();
        assert_eq!((status.running, status.done, status.of, status.error), (false, 2, 2, None));
        let fans = &d.slots[0].info.fans;
        assert_eq!(fans[0].scan, Some(camless_core::status::ChannelScan { moved: true, full_rpm: Some(2000), half_rpm: Some(1000), reading: None }));
        assert_eq!(fans[1].scan.as_ref().map(|s| s.moved), Some(false));
        assert_eq!(fans[2].scan, None, "a reading camless cannot set is not scanned");
        assert!(drivable(&fans[0]) && !drivable(&fans[1]) && !drivable(&fans[2]));
        // Stopping the service leaves nothing at a duty on a header no scan saw move.
        let duties = d.safe_duties();
        assert_eq!(host_batch(&d.slots[0], &duties).iter().map(|(f, _)| *f).collect::<Vec<_>>(), ["fan1"]);
    }

    #[test]
    fn a_scan_that_ends_early_keeps_nothing_and_lets_the_header_go() {
        let (mut d, sent) = scan_daemon();
        let t = Instant::now();
        d.start_scan_at("motherboard-nct6798d", t);
        d.poll(0);
        d.step_scan_at(t);
        d.drive(false);
        d.end_scan(Some("stopped".into()));
        d.drive(false);
        assert_eq!(*sent.lock().unwrap(), ["fan1 100", "fan1 back"]);
        assert!(d.scans.is_empty() && d.slots[0].info.fans[0].scan.is_none());
        assert_eq!(d.scan_status.as_ref().and_then(|h| h.error.as_deref()), Some("stopped"));

        // Only a board's headers, and only a device that is there.
        d.start_scan_at("kraken", t);
        assert_eq!(d.scan_status.as_ref().and_then(|h| h.error.as_deref()), Some("no such device is connected"));
        assert!(d.scan.is_none());
    }

    #[test]
    fn a_result_is_the_devices_only_under_the_name_it_had() {
        let (mut d, _) = scan_daemon();
        let found = camless_core::status::ChannelScan { moved: true, ..Default::default() };
        d.scans.insert("motherboard-nct6798d".into(), ("Another Board (NCT6798D)".into(), [("fan1".to_string(), found.clone())].into()));
        mark_scans(&mut d.slots[0].info, true, &d.scans);
        assert_eq!(d.slots[0].info.fans[0].scan, None);
        d.scans.insert("motherboard-nct6798d".into(), ("Example Z790 (NCT6798D)".into(), [("fan1".to_string(), found.clone())].into()));
        mark_scans(&mut d.slots[0].info, true, &d.scans);
        assert_eq!(d.slots[0].info.fans[0].scan, Some(found));
    }
}
