//! NZXT's Hue 2 controllers besides the Control Hub, as liquidctl's `smart_device.py`
//! drives them:
//! - Smart Device V2 (`1e71:2006`, `200d`, `200f`) and RGB & Fan Controller (`2009`,
//!   `200e`, `2010`; the 3+6 channel one `2011`, `2019`, `201f`, `2020`): three fan
//!   ports and two or six LED channels. The Smart Device V2 came in NZXT's cases from
//!   mid-2019, such as the H510 Elite, H510i, H710i and H210i (liquidctl).
//! - HUE 2 (`2001`) and HUE 2 Ambient (`2002`): four and two LED channels, no fans.
//! - RGB Controller (`2012`, `2021`): three LED channels, no fan speed control.
//!   An H5 Flow owner confirmed F140 and F120 lighting on the RGB channels
//!   of the `2012` with firmware 1.5.0 (camless #121).
//! - NZXT Motherboard (`201d`, reported on an N7 Z790 in #105): six lighting channels
//!   (four NZXT RGB headers `led1`..`led4` and two 5V ARGB headers `led5`..`led6`, as
//!   reported by byte 14 of `21 03`), no fans (the board's fan headers are on its Super
//!   I/O chip). Its HID descriptor has the RGB Controller's output reports (`10 12 20 22
//!   24 26 2a f2 fe e2 f4`, no `28` and no fan reports), so it gets `2A 04`.
//! - N7 Z390 (`2005`, #122): six USB fan ports and three independent
//!   Hue 2 channels. The board's firmware 1.6 implements the SmartDevice2 reports
//!   below, but fan detection also sets every port to 50%. Skip it on this board.
//!
//! The fans and accessories work as on the Control Hub: the same `67 02` fan report,
//! `62 01` duties and `21 03` accessory report, which `control_hub.rs` and `hue2.rs`
//! build and parse. The rest is older: the fan reports start after `60 03` where the
//! hub takes `66 01`, the firmware comes from `10 01`, and LED channels are bits,
//! `1 << i`. The lights take the `28 03` layout (`SmartDevice2`), except on the RGB
//! Controller and the 3+6 channel `2019` and `2020`, which take `2A 04` with a fixed LED
//! count (`Nzxt2023RgbController`).
//!
//! The 3+6 channel controllers `2011` and `201f` get no lighting: they ignore `28 03`,
//! and liquidctl disabled their lights for it (#541). Their fans work.
//!
//! The `2020` is in `SmartDevice2` with six LED channels, but one with firmware 1.7.0
//! has no output report `28` in its report descriptor, and its lights did not change
//! on `28 03` while its fans followed `62 01`. Its output reports are the RGB
//! Controller's, `10 12 20 22 24 26 2a f2 fe e2 f4 2c 1c`, plus the fans' `60 62 66`,
//! so it gets the RGB Controller's `2A 04`. No source has those bytes, but that
//! `2020`'s lights took them.
//!
//! The `2019` (firmware 1.7.0, #126) has no report `28` either. Its output reports are
//! `10 12 20 22 24 26 2a 60 62 66 f2 fe e2 f4`: the ones the N7 Z790 (`201d`) has, whose
//! lights took `2A 04`, and the fans'. It takes `2A 04` too: its owner saw the right
//! colors on four channels on 0.6.3-beta.15. The descriptors of a `2011` and a `201f`
//! are not known.
//!
//! Sources: liquidctl `smart_device.py` (`SmartDevice2`, `Nzxt2023RgbController`) with
//! #541, which logged liquidctl's writes to a `2011` and its replies, and #690, the RGB
//! Controller, run on one; the Linux `nzxt-smart2` driver; and the `camless report` of
//! a `2020` (firmware 1.7.0) and a `2021` (1.5.0) on one PC. Nexus drives none of them,
//! so they start out experimental. A Reddit user verified the `2020`'s fans and
//! lights and the `2021`'s lights on camless 0.5.1-beta.1 and beta.2. Another
//! owner verified lighting on a HUE 2 Ambient (firmware 2.6.0) and a second
//! `2020` (#68, 0.5.1). On an N7 Z790 (`201d`, firmware 1.1.0), colors and effects
//! worked on all four channels and the header numbers matched CAM (#105,
//! 0.6.2-beta.2). On an N7 Z390 (`2005`, firmware 1.6.0), three PWM fans took fixed
//! speeds and curves on the headers with their numbers, and effects ran on two LED
//! channels (#122, 0.6.3-beta.11). See hardware/verified.toml for the full list.

use super::control_hub::{self, duties_report, Status};
use super::{hid, hue2, Driver, Found, Model, Reading, NZXT_VID};
use anyhow::{bail, Context, Result};
use camless_core::lighting::Lighting;
use camless_core::status::{Device, FanChannel, LightChannel, Unit};
use hidapi::{HidApi, HidDevice};
use std::time::{Duration, Instant};

const fn model(pid: u16, slug: &'static str, name: &'static str) -> Model {
    Model { experimental: true, ..Model::hid(NZXT_VID, pid, slug, name, open) }
}

pub const SMART_DEVICE_V2: Model = model(0x2006, "smart-device-v2", "Smart Device V2");
pub const SMART_DEVICE_V2_200D: Model = model(0x200d, "smart-device-v2", "Smart Device V2");
pub const SMART_DEVICE_V2_200F: Model = model(0x200f, "smart-device-v2", "Smart Device V2");
pub const RGB_FAN_CONTROLLER: Model = model(0x2009, "rgb-fan-controller", "RGB & Fan Controller");
pub const RGB_FAN_CONTROLLER_200E: Model = model(0x200e, "rgb-fan-controller", "RGB & Fan Controller");
pub const RGB_FAN_CONTROLLER_2010: Model = model(0x2010, "rgb-fan-controller", "RGB & Fan Controller");
pub const RGB_FAN_CONTROLLER_6: Model = model(0x2011, "rgb-fan-controller-6", "RGB & Fan Controller (3+6 channels)");
pub const RGB_FAN_CONTROLLER_6_2019: Model = model(0x2019, "rgb-fan-controller-6", "RGB & Fan Controller (3+6 channels)");
pub const RGB_FAN_CONTROLLER_6_201F: Model = model(0x201f, "rgb-fan-controller-6", "RGB & Fan Controller (3+6 channels)");
pub const RGB_FAN_CONTROLLER_6_2020: Model = model(0x2020, "rgb-fan-controller-6", "RGB & Fan Controller (3+6 channels)");
pub const HUE_2: Model = model(0x2001, "hue2", "HUE 2");
pub const HUE_2_AMBIENT: Model = model(0x2002, "hue2-ambient", "HUE 2 Ambient");
pub const RGB_CONTROLLER: Model = model(0x2012, "rgb-controller", "RGB Controller");
pub const RGB_CONTROLLER_2021: Model = model(0x2021, "rgb-controller", "RGB Controller");
pub const NZXT_MOTHERBOARD: Model = model(0x201d, "nzxt-motherboard", "NZXT Motherboard");
pub const N7_Z390: Model = model(0x2005, "nzxt-n7-z390", "NZXT N7 Z390");
const Z390_PORTS: usize = 6;

/// How a model's lights take colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// `28 03`, liquidctl's `SmartDevice2`.
    Hue2,
    /// `2A 04` with 8 for the LED count, liquidctl's `Nzxt2023RgbController`; also
    /// for the `2019` and the `2020`.
    Rgb2023,
}

/// The fan ports and LED channels camless drives on a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channels {
    pub fans: usize,
    pub lights: usize,
    pub layout: Layout,
}

/// liquidctl's `_MATCHES`, with the motherboards and the lights of the `2019` and `2020`.
pub fn channels(pid: u16) -> Option<Channels> {
    let (fans, lights, layout) = match pid {
        0x2006 | 0x200d | 0x200f | 0x2009 | 0x200e | 0x2010 => (3, 2, Layout::Hue2),
        // Six on the board, but they ignore `28 03` (liquidctl#541).
        0x2011 | 0x201f => (3, 0, Layout::Hue2),
        // Their descriptors have no report `28`, but the RGB Controller's `2a`.
        0x2019 | 0x2020 => (3, 6, Layout::Rgb2023),
        0x2001 => (0, 4, Layout::Hue2),
        0x2002 => (0, 2, Layout::Hue2),
        0x2005 => (Z390_PORTS, 3, Layout::Hue2),
        0x2012 | 0x2021 => (0, 3, Layout::Rgb2023),
        // N7 Z790 motherboard's USB RGB controller (#105): six channels (`21 03` [14] = 6:
        // four NZXT_RGB headers `led1`..`led4` and two 5V_ARGB headers `led5`..`led6`),
        // no fan reports, and the RGB Controller's `2a` output report (no `28`).
        0x201d => (0, 6, Layout::Rgb2023),
        _ => return None,
    };
    Some(Channels { fans, lights, layout })
}

/// Fan reports every 0.5 s in both slots, then fan detection: liquidctl's
/// `initialize` for a model with fans, as logged in liquidctl#541. The Linux driver
/// sends the two the other way round.
const REPORT_INTERVAL: &[u8] = &[0x60, 0x02, 0x01, 0xe8, 0x01, 0x01, 0xe8, 0x01];
const INIT: [&[u8]; 2] = [REPORT_INTERVAL, &[0x60, 0x03]];

/// What goes out before the firmware request: nothing to a model without fans, as
/// liquidctl starts fan reports only on a fan controller (its #331).
fn init(pid: u16) -> &'static [&'static [u8]] {
    if pid == N7_Z390.pid {
        // Firmware 1.6 detects on power-up. Asking again resets all six duties.
        &[REPORT_INTERVAL]
    } else if channels(pid).is_some_and(|c| c.fans > 0) {
        &INIT
    } else {
        &[]
    }
}

/// `11 01`: the version at [0x11..0x13].
pub fn parse_firmware(msg: &[u8]) -> Option<String> {
    (msg.len() > 0x13 && msg[..2] == [0x11, 0x01]).then(|| format!("{}.{}.{}", msg[0x11], msg[0x12], msg[0x13]))
}

/// LED channel `i` (from 0) as liquidctl's channel byte.
fn channel_bit(i: usize) -> u8 {
    1 << i
}

/// Firmware 1.6 puts the port count at byte 14 of `67 02`. Only let a curve
/// reach a motor the board reports as DC or PWM. The LED channels stay usable
/// even if this firmware never sends a compatible fan report.
struct Z390Fans {
    last: Option<Status>,
    problem: Option<String>,
    retry_at: Instant,
}

impl Z390Fans {
    const TIMEOUT: Duration = Duration::from_secs(3);

    fn new() -> Self {
        Self { last: None, problem: None, retry_at: Instant::now() + Self::TIMEOUT }
    }

    fn observe(&mut self, msg: &[u8], now: Instant) {
        if !msg.starts_with(&[0x67, 0x02]) {
            return;
        }
        self.last = control_hub::parse_status(msg, Z390_PORTS)
            .filter(|s| msg[14] == Z390_PORTS as u8 && s.fans.iter().all(|p| p.duty <= 100));
        self.problem = self.last.is_none().then(|| {
            let count = msg.get(14).map_or_else(|| "missing".into(), u8::to_string);
            let duties = msg.get(40..46).unwrap_or_default();
            format!("unexpected 67 02 ({} bytes, fan count {count}, duties {duties:?}), fan control paused", msg.len())
        });
        self.retry_at = now + Self::TIMEOUT;
    }

    /// Restart just the reports after sleep. Never request fan detection.
    fn retry_due(&mut self, now: Instant) -> bool {
        if now < self.retry_at {
            return false;
        }
        self.last = None;
        self.retry_at = now + Duration::from_secs(30);
        true
    }

    fn can_set(&self, port: usize) -> bool {
        use control_hub::FanMode;
        self.last.as_ref().and_then(|s| s.fans.get(port)).is_some_and(|p| matches!(p.mode, FanMode::Pwm | FanMode::Dc))
    }

    fn writable(&self) -> [bool; Z390_PORTS] {
        std::array::from_fn(|i| self.can_set(i))
    }

    fn check(&self, port: usize, now: Instant) -> Result<()> {
        if !self.can_set(port) || now >= self.retry_at {
            bail!("no current DC or PWM reading for N7 Z390 fan {}", port + 1);
        }
        Ok(())
    }

    fn note(&self) -> String {
        let Some(status) = &self.last else {
            return self.problem.clone().unwrap_or_else(|| "no recent 67 02 fan report, fan control paused".into());
        };
        let ports = status.fans.iter().enumerate()
            .map(|(i, p)| format!("{} {:?} {} rpm {}%", i + 1, p.mode, p.rpm, p.duty))
            .collect::<Vec<_>>();
        format!("67 02 USB fans: {}", ports.join(", "))
    }
}

pub struct SmartDevice2 {
    model: &'static Model,
    channels: Channels,
    hid: HidDevice,
    firmware: Option<String>,
    accessories: Vec<hue2::ChannelAccessories>,
    /// For `camless report`: what `21 03` held when it named no accessory, how it came
    /// after a try went unanswered, or why it has not come.
    accessory_notes: Vec<String>,
    /// Until the accessory report comes.
    asking: Option<Asking>,
    /// `describe` has changed since the daemon read it.
    changed: bool,
    last: Option<(Status, Instant)>,
    z390: Option<Z390Fans>,
}

fn open(api: &HidApi, found: &Found) -> Result<Box<dyn Driver>> {
    let channels = channels(found.model.pid).context("not a Hue 2 controller camless knows")?;
    let hid = hid::open(api, &found.path)?;
    hid::drain(&hid);
    for msg in init(found.model.pid) {
        hid::write(&hid, msg)?;
    }
    let firmware = parse_firmware(&hid::request(&hid, &[0x10, 0x01], &[0x11, 0x01])?);
    let lights = channels.lights;
    let mut dev = SmartDevice2 {
        model: found.model,
        channels,
        hid,
        firmware,
        accessories: vec![Default::default(); lights],
        accessory_notes: Vec::new(),
        asking: None,
        changed: false,
        last: None,
        z390: (found.model.pid == N7_Z390.pid).then(Z390Fans::new),
    };
    if lights > 0 {
        dev.ask_at_open();
    }
    if let Some(board) = &mut dev.z390 {
        // Give a one-shot `camless status` a chance to see the first broadcast.
        if board.last.is_none() && dev.asking.is_none() {
            if let Ok(msg) = hid::read_prefix_within(&dev.hid, &[0x67, 0x02], Duration::from_millis(750)) {
                board.observe(&msg, Instant::now());
            }
        }
    }
    Ok(Box::new(dev))
}

/// The accessory request.
const ASK: [u8; 2] = [0x20, 0x03];

/// How many times `20 03` goes out, and how long each waits for `21 03`. OpenRGB sends
/// it up to 10 times, 1 s apart.
const TRIES: u32 = 3;
const TRY_WAIT: Duration = hid::REPLY_TIMEOUT;

/// Asking for the accessory report until it comes. A Smart Device V2 `200f` with
/// firmware 1.13.0, in an H510 Elite, left `20 03` unanswered for 3 s when it opened
/// (camless #88), while a `200f` on 1.12.0, in an H210i, answered it (liquidctl #364).
/// The first `20 03` goes out right after `60 03` starts fan detection, and these
/// devices drop what comes in a burst (`hue2::send`), so `poll` asks again and takes a
/// reply that comes late. What the device sent meanwhile goes into the report's note.
#[derive(Debug)]
struct Asking {
    /// How many times `20 03` went out.
    tries: u32,
    /// When the last one went out; `None` once it went unanswered.
    sent: Option<Instant>,
    /// Reports since then, by their first two bytes, in the order they first came.
    seen: Vec<([u8; 2], u32)>,
    /// A line for each try that went unanswered.
    log: Vec<String>,
    gave_up: bool,
}

#[derive(Debug, PartialEq)]
enum Next {
    Wait,
    Ask,
    GaveUp,
}

impl Asking {
    fn new(sent: Instant) -> Self {
        Asking { tries: 1, sent: Some(sent), seen: Vec::new(), log: Vec::new(), gave_up: false }
    }

    /// The reply, if `msg` is it. Anything else is counted.
    fn see(&mut self, msg: &[u8]) -> Option<Vec<u8>> {
        if msg.starts_with(&[0x21, 0x03]) {
            return Some(msg.to_vec());
        }
        if let [a, b, ..] = *msg {
            match self.seen.iter_mut().find(|(k, _)| *k == [a, b]) {
                Some((_, n)) => *n += 1,
                None => self.seen.push(([a, b], 1)),
            }
        }
        None
    }

    /// What to do at `now`: an unanswered try is logged, and the next one is due.
    fn next(&mut self, now: Instant) -> Next {
        if self.gave_up {
            return Next::Wait;
        }
        let Some(sent) = self.sent else { return Next::Ask };
        let waited = now.duration_since(sent);
        if waited < TRY_WAIT {
            return Next::Wait;
        }
        self.log.push(format!("try {}: no reply in {} ms, saw {}", self.tries, waited.as_millis(), seen_text(&self.seen)));
        self.seen.clear();
        self.sent = None;
        if self.tries < TRIES {
            Next::Ask
        } else {
            self.gave_up = true;
            Next::GaveUp
        }
    }

    fn asked(&mut self, now: Instant) {
        self.tries += 1;
        self.sent = Some(now);
    }

    /// The note while there is no reply.
    fn note(&self) -> String {
        let log = self.log.join("; ");
        if self.gave_up {
            format!("accessory report: no reply to {} tries; {log}", self.tries)
        } else {
            format!("accessory report: asking again; {log}")
        }
    }

    /// The note for a reply at `now`, if a try went unanswered before it.
    fn came(&self, now: Instant) -> Option<String> {
        if self.log.is_empty() {
            return None;
        }
        let when = match self.sent {
            _ if self.gave_up => format!("late, after {} tries", self.tries),
            Some(t) => format!("on try {}, {} ms after it", self.tries, now.duration_since(t).as_millis()),
            None => format!("after try {}", self.tries),
        };
        Some(format!("accessory report came {when}; {}", self.log.join("; ")))
    }
}

/// `67 02 ×6, 61 03 ×1`.
fn seen_text(seen: &[([u8; 2], u32)]) -> String {
    if seen.is_empty() {
        return "nothing".into();
    }
    seen.iter().map(|([a, b], n)| format!("{a:02x} {b:02x} ×{n}")).collect::<Vec<_>>().join(", ")
}

impl SmartDevice2 {
    /// The first `20 03`, waited for here, as liquidctl does in `initialize`.
    fn ask_at_open(&mut self) {
        if let Err(e) = hid::write(&self.hid, &ASK) {
            self.accessory_notes = vec![format!("accessory report: {e:#}")];
            return;
        }
        let mut asking = Asking::new(Instant::now());
        let end = Instant::now() + TRY_WAIT;
        let mut buf = [0u8; hid::REPORT_LEN];
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match self.hid.read_timeout(&mut buf, left.as_millis().max(1) as i32) {
                Ok(n) => {
                    if let Some(board) = &mut self.z390 {
                        board.observe(&buf[..n], Instant::now());
                    }
                    if let Some(reply) = asking.see(&buf[..n]) {
                        self.took(&reply, None);
                        return;
                    }
                }
                Err(e) => {
                    self.accessory_notes = vec![format!("accessory report: {e:#}")];
                    return;
                }
            }
        }
        // The next try goes out from `poll`, once fan detection is done.
        asking.next(Instant::now());
        self.accessory_notes = vec![asking.note()];
        self.asking = Some(asking);
    }

    /// Looks for the accessory report in what came, and asks again when it is due.
    fn watch(&mut self, pending: &[Vec<u8>]) {
        let Some(asking) = self.asking.as_mut() else { return };
        let now = Instant::now();
        for msg in pending {
            if let Some(reply) = asking.see(msg) {
                let came = asking.came(now);
                self.took(&reply, came);
                return;
            }
        }
        match asking.next(now) {
            Next::Wait => return,
            // A failed write goes out again at the next poll.
            Next::Ask => {
                if hid::write(&self.hid, &ASK).is_ok() {
                    asking.asked(now);
                }
            }
            Next::GaveUp => {}
        }
        let note = asking.note();
        if self.accessory_notes != [note.as_str()] {
            self.accessory_notes = vec![note];
            self.changed = true;
        }
    }

    fn took(&mut self, reply: &[u8], came: Option<String>) {
        self.accessories = hue2::parse_accessories(reply, self.channels.lights);
        self.accessory_notes = came.into_iter().collect();
        if self.z390.is_some() {
            // Bytes 2..14 are the controller's unique id. Keep only the count and
            // the three six-byte accessory lists, including any unknown ids.
            self.accessory_notes.push(z390_led_note(reply));
        } else if self.accessories.iter().all(|a| a.ids.is_empty()) {
            self.accessory_notes.push(accessory_note(reply));
        }
        self.asking = None;
        self.changed = true;
    }
}

fn z390_led_note(msg: &[u8]) -> String {
    let layout = msg.get(14..).unwrap_or_default();
    format!("21 03 LED layout: {:02x?}", &layout[..layout.len().min(19)])
}

fn accessory_note(msg: &[u8]) -> String {
    let bytes: Vec<String> = msg.iter().map(|b| format!("{b:02x}")).collect();
    format!("accessory report named nothing: {}", bytes.join(" "))
}

fn light_channels(pid: u16, layout: Layout, accessories: &[hue2::ChannelAccessories]) -> Vec<LightChannel> {
    let modes = match layout {
        Layout::Hue2 => hue2::modes_28(),
        Layout::Rgb2023 => hue2::modes_2023(),
    };
    accessories
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let argb_header = pid == NZXT_MOTHERBOARD.pid && i >= 4;
            LightChannel {
                id: format!("led{}", i + 1),
                name: if argb_header { format!("5V ARGB {}", i - 3) } else { format!("LED {}", i + 1) },
                leds: a.leds(),
                accessories: a.names(),
                // 3-pin 5V ARGB headers have no NZXT accessory-ID detection wire,
                // so an empty slot in `21 03` does not mean nothing is plugged in.
                empty: !argb_header && hue2::nothing_on(accessories, i),
                modes: modes.clone(),
                ..Default::default()
            }
        })
        .collect()
}

impl Driver for SmartDevice2 {
    fn describe(&self) -> Device {
        Device {
            name: self.model.name.into(),
            firmware: self.firmware.clone(),
            verified: self.model.verified(),
            experimental: self.model.is_experimental(),
            fans: (1..=self.channels.fans)
                .map(|n| FanChannel {
                    id: format!("fan{n}"),
                    name: format!("Fan {n}"),
                    read_only: self.z390.as_ref().is_some_and(|b| !b.can_set(n - 1)),
                    ..Default::default()
                })
                .collect(),
            lights: light_channels(self.model.pid, self.channels.layout, &self.accessories),
            notes: self.accessory_notes.clone(),
            ..Default::default()
        }
    }

    fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
        Vec::new()
    }

    fn poll(&mut self) -> Result<Reading> {
        // Without fans there is no fan report, and nothing else to read once the
        // accessories are in.
        let pending = if self.channels.fans > 0 || self.asking.is_some() { hid::pending(&self.hid) } else { Vec::new() };
        self.watch(&pending);
        if let Some(board) = &mut self.z390 {
            let now = Instant::now();
            let before = board.writable();
            for msg in &pending {
                board.observe(msg, now);
            }
            let retry = board.retry_due(now);
            self.changed |= before != board.writable();
            if retry {
                hid::write(&self.hid, REPORT_INTERVAL)?;
            }
            return Ok(board.last.as_ref().map(control_hub::reading).unwrap_or_default());
        }
        if self.channels.fans == 0 {
            return Ok(Reading::default());
        }
        Ok(control_hub::reading(&control_hub::status_from(&self.hid, &pending, &mut self.last, self.channels.fans)?))
    }

    fn changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    fn update_status(&self, device: &mut Device) {
        if let Some(board) = &self.z390 {
            device.notes.push(board.note());
        }
    }

    fn set_duties(&mut self, duties: &[(&str, u8)]) -> Result<()> {
        let mut ports = Vec::new();
        for &(fan, duty) in duties {
            let port = control_hub::port(fan, "fan", self.channels.fans);
            let port = port.with_context(|| format!("no fan {fan:?} on the {}", self.model.name))?;
            if let Some(board) = &self.z390 {
                board.check(port, Instant::now())?;
            }
            ports.push((port, duty));
        }
        if !ports.is_empty() {
            hid::write(&self.hid, &duties_report(&ports))?;
        }
        Ok(())
    }

    fn set_lighting(&mut self, light: &str, lighting: &Lighting) -> Result<()> {
        let count = self.accessories.len();
        let Some(i) = control_hub::port(light, "led", count) else {
            bail!("no light {light:?} on the {}", self.model.name)
        };
        let packet = match self.channels.layout {
            Layout::Hue2 => hue2::packet_28(channel_bit(i), lighting)?,
            Layout::Rgb2023 => hue2::packet_2023(channel_bit(i), lighting)?,
        };
        hue2::send(&self.hid, vec![packet])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::MODELS;

    /// liquidctl's `SmartDevice2._MATCHES` and `Nzxt2023RgbController._MATCHES`:
    /// (id, fan channels, LED channels, layout).
    const LIQUIDCTL: [(u16, usize, usize, Layout); 14] = [
        (0x2006, 3, 2, Layout::Hue2),
        (0x200d, 3, 2, Layout::Hue2),
        (0x200f, 3, 2, Layout::Hue2),
        (0x2001, 0, 4, Layout::Hue2),
        (0x2002, 0, 2, Layout::Hue2),
        (0x2009, 3, 2, Layout::Hue2),
        (0x200e, 3, 2, Layout::Hue2),
        (0x2010, 3, 2, Layout::Hue2),
        (0x2011, 3, 0, Layout::Hue2),
        (0x2019, 3, 0, Layout::Hue2),
        (0x201f, 3, 0, Layout::Hue2),
        (0x2020, 3, 6, Layout::Hue2),
        (0x2012, 0, 3, Layout::Rgb2023),
        (0x2021, 0, 3, Layout::Rgb2023),
    ];

    #[test]
    fn channels_follow_liquidctl() {
        for (pid, fans, lights, layout) in LIQUIDCTL {
            // Where camless differs: liquidctl has no lights on the `2019` (#126).
            let lights = if pid == 0x2019 { 6 } else { lights };
            let layout = if matches!(pid, 0x2019 | 0x2020) { Layout::Rgb2023 } else { layout };
            assert_eq!(channels(pid), Some(Channels { fans, lights, layout }), "{pid:04x}");
            let m = MODELS.iter().find(|m| (m.vid, m.pid) == (NZXT_VID, pid)).expect("listed in MODELS");
            assert!(m.experimental && m.vendor.is_none(), "{pid:04x}");
        }
        // The Control Hub, H1 V2 and other boards without a driver here.
        for pid in [0x2022, 0x2015, 0x201b, 0x200b] {
            assert_eq!(channels(pid), None);
        }
    }

    #[test]
    fn a_reply_without_accessories_is_noted_whole() {
        let mut msg = vec![0u8; 64];
        msg[..2].copy_from_slice(&[0x21, 0x03]);
        msg[14] = 2;
        let note = accessory_note(&msg);
        assert!(note.starts_with("accessory report named nothing: 21 03 00 00"), "{note}");
        assert_eq!(note.split(": ").nth(1).unwrap().split(' ').count(), 64);
        assert!(hue2::parse_accessories(&msg, 2).iter().all(|a| a.ids.is_empty()));
    }

    #[test]
    fn accessories_are_asked_for_three_times_and_the_wait_is_noted() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut a = Asking::new(t0);
        for msg in [[0x67, 0x02], [0x61, 0x03], [0x67, 0x02]] {
            assert_eq!(a.see(&msg), None);
        }
        assert_eq!(a.next(t0 + s(1)), Next::Wait);
        // Logged, and the next try waits for the caller.
        assert_eq!(a.next(t0 + s(3)), Next::Ask);
        assert_eq!(a.next(t0 + s(4)), Next::Ask);
        assert_eq!(a.note(), "accessory report: asking again; try 1: no reply in 3000 ms, saw 67 02 ×2, 61 03 ×1");
        a.asked(t0 + s(4));
        assert_eq!(a.next(t0 + s(7)), Next::Ask);
        a.asked(t0 + s(8));
        assert_eq!(a.next(t0 + s(10)), Next::Wait);
        assert_eq!(a.next(t0 + s(11)), Next::GaveUp);
        assert_eq!(a.next(t0 + s(30)), Next::Wait);
        assert_eq!(
            a.note(),
            "accessory report: no reply to 3 tries; try 1: no reply in 3000 ms, saw 67 02 ×2, 61 03 ×1; \
             try 2: no reply in 3000 ms, saw nothing; try 3: no reply in 3000 ms, saw nothing"
        );
        // A reply after that is still taken.
        let mut reply = vec![0u8; 64];
        reply[..2].copy_from_slice(&[0x21, 0x03]);
        assert_eq!(a.see(&reply), Some(reply.clone()));
        assert!(a.came(t0 + s(31)).unwrap().starts_with("accessory report came late, after 3 tries; try 1:"));
    }

    #[test]
    fn a_reply_to_the_second_try_says_so() {
        let t0 = Instant::now();
        let mut a = Asking::new(t0);
        assert_eq!(a.came(t0), None, "a first reply needs no note");
        a.next(t0 + TRY_WAIT);
        a.asked(t0 + Duration::from_secs(4));
        let came = a.came(t0 + Duration::from_millis(4140)).unwrap();
        assert_eq!(came, "accessory report came on try 2, 140 ms after it; try 1: no reply in 3000 ms, saw nothing");
    }

    #[test]
    fn init_matches_liquidctls_log() {
        // liquidctl#541: report 60 with 02 01 e8 01 01 e8 01, then 60 03, then 10 01.
        assert_eq!(INIT[0], [0x60, 0x02, 0x01, 0xe8, 0x01, 0x01, 0xe8, 0x01]);
        assert_eq!(INIT[1], [0x60, 0x03]);
        assert_eq!(init(0x2006), INIT);
        for pid in [0x2001, 0x2002, 0x2012, 0x2021] {
            assert!(init(pid).is_empty(), "{pid:04x}");
        }
    }

    #[test]
    fn firmware_from_a_2011() {
        // The `11 01` reply in liquidctl#541, which liquidctl read as 1.7.0; the serial
        // number in bytes 2..14 is zeroed here.
        let mut msg = vec![0u8; 64];
        msg[..2].copy_from_slice(&[0x11, 0x01]);
        msg[14..20].copy_from_slice(&[0x11, 0x20, 0x01, 0x01, 0x07, 0x00]);
        assert_eq!(parse_firmware(&msg).as_deref(), Some("1.7.0"));
        assert_eq!(parse_firmware(&msg[..0x13]), None);
        msg[1] = 0x02;
        assert_eq!(parse_firmware(&msg), None);
    }

    #[test]
    fn accessories_from_a_2011() {
        // The `21 03` reply in liquidctl#541: six channels, three F140 RGB, then three
        // F120 RGB. The serial number in bytes 2..14 is zeroed here.
        let mut msg = vec![0u8; 64];
        msg[..2].copy_from_slice(&[0x21, 0x03]);
        msg[14] = 0x06;
        for (c, id) in [0x14, 0x14, 0x14, 0x13, 0x13, 0x13].into_iter().enumerate() {
            msg[15 + 6 * c] = id;
        }
        let ch = hue2::parse_accessories(&msg, 6);
        assert_eq!(ch[0].names(), ["F140 RGB"]);
        assert_eq!(ch[5].names(), ["F120 RGB"]);
        assert!(ch.iter().all(|c| c.ids.len() == 1));
    }

    #[test]
    fn fan_report_with_three_ports() {
        // The Linux driver's `fan_status_report`: id, type 02, 14 bytes, fan types from
        // 16, rpm LE from 24, duty from 40, the duty again from 48, noise at 56.
        let mut m = vec![0u8; 64];
        m[..2].copy_from_slice(&[0x67, 0x02]);
        m[16..19].copy_from_slice(&[2, 1, 0]);
        m[24..26].copy_from_slice(&1450u16.to_le_bytes());
        m[26..28].copy_from_slice(&700u16.to_le_bytes());
        m[40..43].copy_from_slice(&[60, 40, 35]);
        m[56] = 31;
        let s = control_hub::parse_status(&m, 3).unwrap();
        assert_eq!(s.fans.len(), 3);
        assert_eq!(s.fans[0], control_hub::Port { mode: control_hub::FanMode::Pwm, rpm: 1450, duty: 60 });
        assert_eq!(s.fans[1].mode, control_hub::FanMode::Dc);
        assert_eq!(s.fans[2], control_hub::Port { mode: control_hub::FanMode::None, rpm: 0, duty: 35 });
        assert_eq!(s.noise_db, 31);
        let r = control_hub::reading(&s);
        assert_eq!(r.fans.iter().map(|f| f.0).collect::<Vec<_>>(), ["fan1", "fan2", "fan3"]);
        assert_eq!(r.fans[2].1.connected, Some(false));
        // The voltage report, type 04, is not the fan report.
        m[1] = 0x04;
        assert!(control_hub::parse_status(&m, 3).is_none());
    }

    #[test]
    fn duties_match_liquidctl_and_linux() {
        // liquidctl `_write_fixed_duty(2, 85)`: 62 01 04 00 00 55, padded with zeros;
        // Linux `set_pwm` sends the same with room for eight duties.
        let mut sent = duties_report(&[(2, 85)]);
        sent.resize(hid::REPORT_LEN, 0);
        let mut want = vec![0x62, 0x01, 0x04, 0x00, 0x00, 0x55];
        want.resize(hid::REPORT_LEN, 0);
        assert_eq!(sent, want);
        assert_eq!(control_hub::port("fan3", "fan", 3), Some(2));
        assert_eq!(control_hub::port("fan4", "fan", 3), None);
    }

    #[test]
    fn led_channels_are_bits() {
        // liquidctl: led1 is 1 << 0; led6 went out as 20 in liquidctl#541.
        assert_eq!((0..6).map(channel_bit).collect::<Vec<_>>(), [0x01, 0x02, 0x04, 0x08, 0x10, 0x20]);
    }

    #[test]
    fn the_2019_and_2020_lights_take_2a_04() {
        for pid in [0x2019, 0x2020] {
            let c = channels(pid).unwrap();
            assert_eq!((c.fans, c.lights, c.layout), (3, 6, Layout::Rgb2023), "{pid:04x}");
        }
        // Nobody has reported the descriptor of these two.
        for pid in [0x2011, 0x201f] {
            assert_eq!(channels(pid).unwrap().lights, 0, "{pid:04x}");
        }
        // led6 in red: channel 20 twice, fixed at speed 32 00, red as GRB, 8 LEDs.
        let p = hue2::packet_2023(channel_bit(5), &Lighting::Fixed([0xff, 0x00, 0x00])).unwrap();
        assert_eq!(&p[..10], &[0x2a, 0x04, 0x20, 0x20, 0x00, 0x32, 0x00, 0x00, 0xff, 0x00]);
        assert_eq!(&p[p.len() - 5..], &[0x00, 0x01, 0x00, 0x08, 0x03]);
    }

    #[test]
    fn accessories_from_an_n7_z390() {
        // The LED layout in #122, from [14]: five AER RGB 2, nothing, four strips.
        let mut reply = [0u8; 64];
        reply[..2].copy_from_slice(&[0x21, 3]);
        reply[14..33].copy_from_slice(&[3, 0x0c, 0x0c, 0x0c, 0x0c, 0x0c, 0, 0, 0, 0, 0, 0, 0, 4, 4, 4, 4, 0, 0]);
        let ch = hue2::parse_accessories(&reply, 3);
        assert_eq!(ch.iter().map(|c| c.ids.len()).collect::<Vec<_>>(), [5, 0, 4]);
        assert_eq!((0..3).map(|i| hue2::nothing_on(&ch, i)).collect::<Vec<_>>(), [false, true, false]);
        // A reply that names nothing, or none yet, does not say a channel is empty.
        assert!(!hue2::nothing_on(&vec![hue2::ChannelAccessories::default(); 3], 1));
    }

    #[test]
    fn z390_has_six_usb_fans_and_three_independent_hue2_headers() {
        let m = MODELS.iter().find(|m| (m.vid, m.pid) == (NZXT_VID, 0x2005)).unwrap();
        assert_eq!(m.slug, "nzxt-n7-z390");
        assert!(m.verified() && !m.is_experimental() && m.vendor.is_none());
        let c = channels(m.pid).unwrap();
        assert_eq!((c.fans, c.lights, c.layout), (6, 3, Layout::Hue2));
        // The second Smart Device command would change all six fan speeds.
        assert_eq!(init(m.pid), [&[0x60, 2, 1, 0xe8, 1, 1, 0xe8, 1][..]]);
        assert_eq!(control_hub::port("fan6", "fan", c.fans), Some(5));
        assert_eq!(control_hub::port("fan7", "fan", c.fans), None);
        assert_eq!(duties_report(&[(5, 65), (0, 80)]), [0x62, 1, 0x21, 80, 0, 0, 0, 0, 65]);
        let blue = hue2::packet_28(channel_bit(2), &Lighting::Fixed([0, 0, 255])).unwrap();
        assert_eq!(blue, [0x28, 3, 4, 0, 0, 2, 0, 0, 1, 0, 0, 0, 255]);
        let mut reply = [0; 64];
        reply[..2].copy_from_slice(&[0x21, 3]);
        reply[2..14].fill(0xdd);
        reply[14] = 3;
        reply[27] = 0x13;
        assert_eq!(hue2::parse_accessories(&reply, c.lights)[2].names(), ["F120 RGB"]);
        let note = z390_led_note(&reply);
        assert!(note.contains("13") && !note.contains("dd"), "{note}");
    }

    // Synthetic 1.6 layout, including an empty port, an unknown mode and a
    // stopped PWM fan. No hardware capture is available yet.
    fn z390_report() -> [u8; 64] {
        let mut m = [0; 64];
        m[..2].copy_from_slice(&[0x67, 2]);
        m[2..14].fill(0xdd);
        m[14] = 6;
        m[16..22].copy_from_slice(&[1, 0, 0xff, 2, 0, 2]);
        m[34..36].copy_from_slice(&1530u16.to_le_bytes());
        m[40..46].copy_from_slice(&[80, 50, 50, 0, 50, 65]);
        m
    }

    #[test]
    fn z390_only_drives_dc_or_pwm_ports_with_a_recent_speed_report() {
        let mut board = Z390Fans::new();
        let now = Instant::now();
        assert!(board.check(0, now).is_err());
        let mut msg = z390_report();
        board.observe(&msg, now);
        assert_eq!(board.writable(), [true, false, false, true, false, true]);
        assert!(board.check(5, now).is_ok());
        assert!(board.check(1, now).is_err() && board.check(2, now).is_err());
        let reading = control_hub::reading(board.last.as_ref().unwrap());
        let (id, fan) = reading.fans[5];
        assert_eq!((id, fan.rpm, fan.duty), ("fan6", Some(1530), Some(65)));
        assert!(board.note().contains("1530 rpm 65%"));
        let later = now + Z390Fans::TIMEOUT;
        msg[1] = 4;
        board.observe(&msg, later);
        assert!(board.check(5, later).is_err(), "voltage cannot keep a stale reading alive");
        assert!(board.retry_due(later));
        assert!(!board.retry_due(later + Duration::from_secs(1)));
        assert_eq!(board.writable(), [false; 6]);
        board.observe(&z390_report(), later);
        assert!(board.check(5, later).is_ok());
    }

    #[test]
    fn z390_rejects_malformed_reports_and_does_not_log_the_device_id() {
        let mut board = Z390Fans::new();
        let now = Instant::now();
        let good = z390_report();
        let mut other = good;
        other[14] = 3;
        let mut bad = good;
        bad[45] = 101;
        for msg in [&good[..2], &good[..56], &other[..], &bad[..]] {
            board.observe(&good, now);
            board.observe(msg, now);
            assert!(board.last.is_none() && board.check(5, now).is_err());
            let note = board.note();
            assert!(note.contains("unexpected") && !note.contains("dd") && !note.contains("221"), "{note}");
        }
    }

    #[test]
    fn the_201d_motherboard_has_six_rgb_channels_in_2a_04() {
        let c = channels(0x201d).unwrap();
        assert_eq!((c.fans, c.lights, c.layout), (0, 6, Layout::Rgb2023));
        assert!(init(0x201d).is_empty());
        let m = MODELS.iter().find(|m| (m.vid, m.pid) == (NZXT_VID, 0x201d)).expect("listed in MODELS");
        assert!(m.experimental && m.vendor.is_none());
        assert_eq!(m.slug, "nzxt-motherboard");
        // led4 (NZXT_RGB4) in blue: channel 08 twice, fixed at speed 32 00, blue as GRB, 8 LEDs.
        let p = hue2::packet_2023(channel_bit(3), &Lighting::Fixed([0x00, 0x00, 0xff])).unwrap();
        assert_eq!(&p[..10], &[0x2a, 0x04, 0x08, 0x08, 0x00, 0x32, 0x00, 0x00, 0x00, 0xff]);
        assert_eq!(&p[p.len() - 5..], &[0x00, 0x01, 0x00, 0x08, 0x03]);
        // led5 (5V_ARGB1) in red: channel 10 twice; led6 (5V_ARGB2) in green: channel 20 twice.
        let p5 = hue2::packet_2023(channel_bit(4), &Lighting::Fixed([0xff, 0x00, 0x00])).unwrap();
        assert_eq!(&p5[..10], &[0x2a, 0x04, 0x10, 0x10, 0x00, 0x32, 0x00, 0x00, 0xff, 0x00]);
        assert_eq!(&p5[p5.len() - 5..], &[0x00, 0x01, 0x00, 0x08, 0x03]);
        let p6 = hue2::packet_2023(channel_bit(5), &Lighting::Fixed([0x00, 0xff, 0x00])).unwrap();
        assert_eq!(&p6[..10], &[0x2a, 0x04, 0x20, 0x20, 0x00, 0x32, 0x00, 0xff, 0x00, 0x00]);
        assert_eq!(&p6[p6.len() - 5..], &[0x00, 0x01, 0x00, 0x08, 0x03]);
    }

    #[test]
    fn the_201d_5v_argb_headers_are_named_and_not_marked_empty() {
        // Real 21 03 reply shape from an N7 Z790 (fw 1.1.0): 6 channels at [14],
        // with an F120 RGB on led1 and nothing reported on 5V_ARGB1/2 (led5/led6).
        let mut msg = vec![0u8; 64];
        msg[..2].copy_from_slice(&[0x21, 0x03]);
        msg[14] = 0x06;
        msg[15] = 0x13;
        let acc = hue2::parse_accessories(&msg, 6);
        let lights = light_channels(0x201d, Layout::Rgb2023, &acc);
        assert_eq!(lights.len(), 6);
        assert_eq!(lights[0].name, "LED 1");
        assert_eq!(lights[4].id, "led5");
        assert_eq!(lights[4].name, "5V ARGB 1");
        assert_eq!(lights[5].id, "led6");
        assert_eq!(lights[5].name, "5V ARGB 2");
        assert!(!lights[0].empty && lights[1].empty && !lights[4].empty && !lights[5].empty);
    }
}
