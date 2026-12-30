//! `GET /v1/status`: what the daemon knows, in the shape the GUI reads.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Status {
    pub version: String,
    pub config_path: String,
    /// Why the config file on disk was not applied; the previous one still runs.
    pub config_error: Option<String>,
    pub devices: Vec<Device>,
    /// NZXT devices camless has no driver for yet.
    pub unsupported: Vec<Unsupported>,
    pub sensors: Vec<Sensor>,
    pub curves: Vec<CurveValue>,
    pub fans: Vec<FanValue>,
    /// How the service itself runs; services before 0.3 leave it out.
    #[serde(default)]
    pub service: Option<ServiceInfo>,
    /// The game being played, while a session is open.
    #[serde(default)]
    pub game: Option<Game>,
    /// The last scan of a device's fan headers since the service started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_scan: Option<HeaderScan>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ServiceInfo {
    pub pid: u32,
    /// Has administrator rights, which CPU temperature and power need.
    pub elevated: bool,
    /// Why there is no CPU temperature, when there is none.
    pub cpu_sensor_error: Option<String>,
    /// Why there are no GPU readings, when there are none.
    #[serde(default)]
    pub gpu_sensor_error: Option<String>,
    /// Why a GPU that is read has no power, when that is known.
    #[serde(default)]
    pub gpu_power_error: Option<String>,
    /// The ways the GPU's power is read, in order, up to the one GPU power shows, or
    /// all of them when it shows none: an AMD card's on Windows. Each one before it
    /// says why it gave nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpu_power_sources: Vec<PowerSource>,
    /// Why games have no frame rates, when they have none.
    #[serde(default)]
    pub fps_error: Option<String>,
    /// Software camless uses that Windows or the Linux desktop may not come with,
    /// and whether this PC has it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requirements: Vec<Requirement>,
}

/// The motherboard's own fan headers as its Super I/O chip counts them, which the
/// service reads on Windows when asked: `GET /v1/board`. Read only.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct BoardFans {
    /// The board's maker and model, as its firmware names them.
    #[serde(default)]
    pub board: Option<String>,
    /// The chips read.
    #[serde(default)]
    pub chips: Vec<BoardChip>,
    /// Chips that answered and are not read, and why.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Why nothing was read, when nothing was.
    #[serde(default)]
    pub error: Option<String>,
}

/// One Super I/O chip's fan tachometers, in the chip's order.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct BoardChip {
    /// The chip, its revision and where its monitor is: `NCT6798D (revision 0x2b, monitor at 0x0290)`.
    pub name: String,
    /// Each tachometer's rpm: 0 with nothing turning on it, none without a reading.
    pub fans: Vec<Option<u32>>,
}

/// A program or file camless needs from elsewhere for one thing it does.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Requirement {
    /// Stable, for the app to remember that it asked about it: `pawnio`.
    pub id: String,
    pub name: String,
    /// What camless does with it: "CPU temperature and power".
    pub used_for: String,
    /// What camless found that needs it, such as the CPU's maker; none when nothing
    /// on this PC needs it now.
    pub needed_because: Option<String>,
    pub installed: bool,
    /// How to get it, in a sentence or two.
    pub how: String,
    /// A page the app opens for it, by a name the app knows: `pawnio`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// The file goes in camless's own folder, which the app can open.
    #[serde(default)]
    pub in_app_folder: bool,
}

impl Requirement {
    /// Needed on this PC, and not there.
    pub fn missing(&self) -> bool {
        self.needed_because.is_some() && !self.installed
    }
}

/// One way of reading the GPU's power, and what it read over the last minute.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct PowerSource {
    /// The library call it reads through.
    pub name: String,
    /// What it reads, such as the sensor and how often the driver fills it.
    pub detail: Option<String>,
    /// Why it reads nothing, when it could not start.
    pub error: Option<String>,
    /// GPU power shows this one now.
    pub shown: bool,
    /// Its readings in a row that gave nothing: a source that stopped keeps its
    /// last minute.
    #[serde(default)]
    pub missed: u32,
    /// None before its first reading.
    pub stats: Option<PowerStats>,
}

/// The last minute of one source's readings, in watts.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct PowerStats {
    pub last: f32,
    pub mean: f32,
    pub min: f32,
    pub max: f32,
    /// The standard deviation: a steady draw has a small one, spikes a large one.
    pub sd: f32,
    pub readings: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Game {
    pub name: String,
    /// The program's file name.
    pub exe: String,
    /// The Steam app id, for a game in a Steam library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam: Option<u32>,
    /// When the session started, in Unix milliseconds.
    pub start: i64,
    /// Seconds in front so far.
    pub played: u32,
    /// In front now. A game in the background keeps its session for 3 minutes.
    pub in_front: bool,
    /// Frames in one second, measured 2 s ago; none in the background or without a
    /// capture.
    pub fps: Option<f64>,
    /// The session's average frame rate and 1 % low so far.
    pub avg_fps: Option<f64>,
    pub low1: Option<f64>,
}

/// One device and what it can do. Drivers fill in everything but the readings.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Device {
    /// Stable id used in the config: the model slug, `#2` for a second one.
    pub id: String,
    pub name: String,
    pub firmware: Option<String>,
    /// Tested on real hardware by someone. Unverified drivers follow other projects'
    /// documentation or captures of CAM.
    pub verified: bool,
    /// Not verified, and no other program drives it the way camless does: its driver
    /// follows liquidctl alone, or a program that calls its own support experimental.
    #[serde(default)]
    pub experimental: bool,
    pub connected: bool,
    pub error: Option<String>,
    pub fans: Vec<FanChannel>,
    pub lights: Vec<LightChannel>,
    pub lcd: Option<LcdInfo>,
    /// The web page camless renders on the LCD, and how that goes.
    #[serde(default)]
    pub web: Option<WebState>,
    /// Why the LCD did not take the last frame sent to it. Gone once it takes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lcd_error: Option<String>,
    /// A separately armed Kraken Z3 page, on Windows only. This is not a general frame target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z3_web: Option<Z3WebState>,
    /// What the driver saw that a hardware report should carry, such as a reply it
    /// did not expect. `camless report` prints them; the app does not show them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Z3WebState {
    pub stage: Z3Stage,
    pub url: Option<String>,
    pub images: u32,
    pub fps_limit: u8,
    /// Confirmed live image transfers over the last two seconds.
    pub fps: f32,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Z3Stage {
    Idle,
    Preview,
    Ready,
    Live,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct WebState {
    pub url: String,
    pub browser: Option<String>,
    /// Frames per second reaching the screen; 0 while the page does not change.
    pub fps: f32,
    /// Why the page is not shown; the screen is on its own display meanwhile.
    pub error: Option<String>,
    /// Frames of the background the page handed over, which camless plays under it;
    /// 0 while the page draws its own.
    #[serde(default)]
    pub background_frames: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct FanChannel {
    pub id: String,
    pub name: String,
    pub pump: bool,
    /// The device does not go below this.
    pub min_duty: u8,
    /// The device can run a curve on its own sensors (or a fixed duty) without camless.
    pub device_curves: bool,
    /// The first curve stored on this channel puts the device's other channels on a
    /// default curve until they get their own: the device needs them all on the same
    /// temperatures. Until then it runs the curves it had. A Kraken X2.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resets_others: bool,
    /// Something is plugged in, when the device can tell.
    pub connected: Option<bool>,
    pub rpm: Option<u16>,
    pub duty: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_control: Option<GpuControl>,
    /// camless reads this channel's speed and cannot set it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// camless sets this channel only after a scan saw a fan follow it: a motherboard
    /// header on Windows, where camless writes the board's fan chip itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_scan: bool,
    /// What the last scan of the device's headers saw on this channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan: Option<ChannelScan>,
}

/// One channel in a scan of a device's fan headers: camless ran it at full speed,
/// then at half, and looked at which speed reading followed.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct ChannelScan {
    /// A speed reading followed the channel.
    pub moved: bool,
    /// The speed at full and at half duty, of the reading that followed, or of the
    /// channel's own when none did.
    pub full_rpm: Option<u16>,
    pub half_rpm: Option<u16>,
    /// The channel whose speed reading followed, when that was not this one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<String>,
}

/// A scan of a device's fan headers, while it runs and after it ended.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct HeaderScan {
    pub device: String,
    /// The channel being run now; `None` once the scan ended.
    pub channel: Option<String>,
    /// The duty that channel is held at now.
    pub duty: Option<u8>,
    /// Channels done, and channels in all.
    pub done: usize,
    pub of: usize,
    pub running: bool,
    /// Why the scan ended early.
    pub error: Option<String>,
}

/// The card's feedback, separate from the curve's requested duty.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct GpuControl {
    pub manual: Option<bool>,
    pub target: Option<u8>,
    pub retried: bool,
    pub paused: bool,
    pub reset_failed: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct LightChannel {
    pub id: String,
    pub name: String,
    pub leds: u16,
    /// What the device reports on this channel, e.g. accessory ids.
    pub accessories: Vec<String>,
    /// The device named what is on its other channels and nothing on this one. False
    /// when it named nothing at all, which says little: some fans and strips have no id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub empty: bool,
    /// The modes it takes, by config name; empty for every NZXT Hue 2 effect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<String>,
    /// The effects that show the device's own colors here, though they take some on
    /// other devices. camless sends them none, so it cannot dim them either.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub own_colors: Vec<String>,
    /// The effects that run one way only here, though they have a direction elsewhere.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub one_way: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct LcdInfo {
    pub width: u16,
    pub height: u16,
    pub round: bool,
    /// camless can stream web pages and frames without risking writes to flash.
    #[serde(default = "yes")]
    pub frames: bool,
    /// The cooler cannot go back to its own liquid screen after a picture, so the
    /// service draws the temperature, and the screen is black when it stops (#136).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draws_liquid: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Celsius,
    Percent,
    Watt,
    Megahertz,
}

impl Unit {
    pub fn symbol(self) -> &'static str {
        match self {
            Unit::Celsius => "°C",
            Unit::Percent => "%",
            Unit::Watt => "W",
            Unit::Megahertz => "MHz",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Sensor {
    /// What curves name, e.g. `cpu.temp` or `kraken-elite-v2.liquid`.
    pub id: String,
    pub name: String,
    pub unit: Unit,
    pub value: Option<f32>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct CurveValue {
    pub name: String,
    /// The sensor value the curve acted on, after smoothing and hysteresis.
    pub input: Option<f32>,
    pub duty: Option<f32>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct FanValue {
    pub channel: String,
    /// What camless asks for; the device may report a little less.
    pub duty: Option<u8>,
    /// The curve runs on the device itself.
    pub on_device: bool,
    /// The curve has no reading, so the fan is at the failsafe duty.
    pub failsafe: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Unsupported {
    pub vid: u16,
    pub pid: u16,
    pub product: String,
}

/// Only the LCD fields needed for the Z3 power-cycle diagnostic. The USB
/// replies also contain a device identifier, which must stay in the driver.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Z3Memory {
    pub firmware: [u8; 3],
    pub usable_kib: u32,
    pub max_flash_size: u16,
    pub slots: [Option<Z3Slot>; 16],
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Z3Slot {
    pub asset: u8,
    pub status: u8,
    pub start_kib: u16,
    pub size_kib: u16,
    pub asset_type: u8,
    pub graphics: u8,
}

/// Only for the local comparison. The shared ZIP contains Z3Memory alone.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Z3Sample {
    pub device_hash: [u8; 32],
    pub memory: Z3Memory,
}
