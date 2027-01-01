//! `camless.toml` and profiles.
//!
//! Curves are named and reusable, as in FanControl: a graph or trigger on one sensor,
//! a fixed duty, or a mix of other curves. A fan channel picks a curve by name and
//! adds its own limits. Channels are `<device>/<channel>`, with device ids from
//! `camless status`, e.g. `kraken-elite-v2/pump` or `control-hub/fan1`.
//!
//! A profile is a whole setup (curves, fans, lights, LCDs) in `profiles/<name>.toml`
//! next to `camless.toml`, which then keeps only the service settings and
//! `profile = "<name>"`. Without a profile the setup is in `camless.toml` itself.

use crate::lighting::Light;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// How often sensors are read and host-driven fans are adjusted.
    #[serde(default = "default_interval_ms")]
    pub interval_ms: u64,
    /// Duty for fans whose curve has no reading (a sensor that is missing or failed),
    /// and for every host-driven fan when camless stops.
    #[serde(default = "default_failsafe_duty")]
    pub failsafe_duty: u8,
    /// Brightness of every light and LCD, 0 to 100 %, on top of each one's own. A service
    /// setting, so switching profiles keeps it.
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    pub light_brightness: u8,
    /// The profile with the curves, fans, lights and LCDs, in `profiles/<name>.toml`.
    /// Without one they are in this file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Signed PawnIO module for CPU temperature and power. Defaults to `IntelMSR.bin`
    /// on Intel and `AMDFamily17.bin` on AMD, next to camless.exe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pawnio_module: Option<PathBuf>,
    /// Which releases the app offers as updates.
    #[serde(default, skip_serializing_if = "Updates::is_stable")]
    pub updates: Updates,
    #[serde(default, skip_serializing_if = "Api::is_default")]
    pub api: Api,
    #[serde(default, skip_serializing_if = "Games::is_default")]
    pub games: Games,
    #[serde(default, skip_serializing_if = "Devices::is_default")]
    pub devices: Devices,
    #[serde(default, rename = "curve", skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<CurveSpec>,
    #[serde(default, rename = "fan", skip_serializing_if = "Vec::is_empty")]
    pub fans: Vec<Fan>,
    #[serde(default, rename = "light", skip_serializing_if = "Vec::is_empty")]
    pub lights: Vec<Light>,
    #[serde(default, rename = "lcd", skip_serializing_if = "Vec::is_empty")]
    pub lcds: Vec<Lcd>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            interval_ms: default_interval_ms(),
            failsafe_duty: default_failsafe_duty(),
            light_brightness: hundred(),
            profile: None,
            pawnio_module: None,
            updates: Updates::Stable,
            api: Api::default(),
            games: Games::default(),
            devices: Devices::default(),
            curves: Vec::new(),
            fans: Vec::new(),
            lights: Vec::new(),
            lcds: Vec::new(),
        }
    }
}

/// What a profile holds: everything but the service settings.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    #[serde(default, rename = "curve", skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<CurveSpec>,
    #[serde(default, rename = "fan", skip_serializing_if = "Vec::is_empty")]
    pub fans: Vec<Fan>,
    #[serde(default, rename = "light", skip_serializing_if = "Vec::is_empty")]
    pub lights: Vec<Light>,
    #[serde(default, rename = "lcd", skip_serializing_if = "Vec::is_empty")]
    pub lcds: Vec<Lcd>,
}

impl Setup {
    pub fn is_empty(&self) -> bool {
        self.curves.is_empty() && self.fans.is_empty() && self.lights.is_empty() && self.lcds.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        validate_setup(&self.curves, &self.fans, &self.lights, &self.lcds)
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string(self)?)
    }
}

fn default_interval_ms() -> u64 {
    1000
}

fn default_failsafe_duty() -> u8 {
    70
}

/// The loopback API the GUI and LCD pages read.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Api {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "default_listen")]
    pub listen: String,
}

impl Default for Api {
    fn default() -> Api {
        Api { enabled: true, listen: default_listen() }
    }
}

impl Api {
    fn is_default(&self) -> bool {
        *self == Api::default()
    }
}

/// Which releases the app offers. A version that changes only the last number, such
/// as 0.4.1, comes out as a beta, a GitHub pre-release, until it is promoted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Updates {
    /// Releases only.
    #[default]
    Stable,
    /// Betas too.
    Beta,
}

impl Updates {
    fn is_stable(&self) -> bool {
        *self == Updates::Stable
    }
}

/// Game sessions, off until turned on: the service then follows the program in front.
/// `add` lists programs that count as games besides those from Steam, Epic Games and
/// Xbox, and `skip` programs that never do. An entry is a program's file name,
/// `javaw.exe`, or a folder, `D:\Emulators`, for everything in it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Games {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<String>,
}

impl Games {
    fn is_default(&self) -> bool {
        *self == Games::default()
    }
}

/// Which devices camless opens besides NZXT's.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Devices {
    /// Fan and lighting hubs of other brands that camless has a driver for. Off
    /// unless turned on: their own apps drive them too. camless never opens
    /// keyboards, mice or other input devices, and leaves a device alone while its
    /// brand's app runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other_brands: bool,
    /// The motherboard's fan headers. Off unless turned on: the BIOS drives them
    /// until camless gives one a curve, and gets each one back when camless stops.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub motherboard: bool,
    /// ASUS Aura through OpenRGB. None disables the bridge. Zero only disables the external ARGB strip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asus_argb: Option<u16>,
    /// The graphics card's fans. Off unless turned on: the card's own curve drives
    /// them until camless gives one a curve, and gets each one back when camless
    /// stops.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gpu: bool,
}

impl Devices {
    fn is_default(&self) -> bool {
        *self == Devices::default()
    }
}

fn yes() -> bool {
    true
}

fn default_listen() -> String {
    crate::DEFAULT_API.into()
}

/// A point of a graph curve: (sensor value, duty %).
pub type Point = (f32, u8);

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum CurveSpec {
    Graph(Graph),
    Fixed(Fixed),
    Mix(Mix),
    Trigger(Trigger),
}

impl CurveSpec {
    pub fn name(&self) -> &str {
        match self {
            CurveSpec::Graph(c) => &c.name,
            CurveSpec::Fixed(c) => &c.name,
            CurveSpec::Mix(c) => &c.name,
            CurveSpec::Trigger(c) => &c.name,
        }
    }

    pub fn set_name(&mut self, name: String) {
        match self {
            CurveSpec::Graph(c) => c.name = name,
            CurveSpec::Fixed(c) => c.name = name,
            CurveSpec::Mix(c) => c.name = name,
            CurveSpec::Trigger(c) => c.name = name,
        }
    }

    pub fn sensor(&self) -> Option<&str> {
        match self {
            CurveSpec::Graph(c) => Some(&c.sensor),
            CurveSpec::Trigger(c) => Some(&c.sensor),
            _ => None,
        }
    }
}

/// Duty from a sensor through points, linear in between and flat beyond the ends.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub name: String,
    /// A sensor id from `camless status`, e.g. `cpu.temp` or `kraken-elite-v2.liquid`.
    pub sensor: String,
    pub points: Vec<Point>,
    /// The sensor must move this far from the value the duty was last set at.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hysteresis: f32,
    /// Seconds to cover about two thirds of a rise; 0 follows at once.
    #[serde(default = "default_response_up", skip_serializing_if = "is_default_up")]
    pub response_up: f32,
    /// The same for a fall. Slower than the rise by default, so a short dip in load
    /// does not make the fans surge and settle.
    #[serde(default = "default_response_down", skip_serializing_if = "is_default_down")]
    pub response_down: f32,
}

impl Graph {
    pub fn response(&self) -> Response {
        Response { hysteresis: self.hysteresis, response_up: self.response_up, response_down: self.response_down }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fixed {
    pub name: String,
    pub duty: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MixFunction {
    Max,
    Min,
    Average,
    Sum,
}

/// Combines other curves, e.g. the higher of a CPU and a GPU curve.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mix {
    pub name: String,
    pub curves: Vec<String>,
    pub function: MixFunction,
}

/// Two duties: `load_duty` once the sensor reaches `load_at`, back to `idle_duty`
/// only when it falls to `idle_at`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Trigger {
    pub name: String,
    pub sensor: String,
    pub idle_duty: u8,
    pub load_duty: u8,
    pub idle_at: f32,
    pub load_at: f32,
    #[serde(default = "default_response_up", skip_serializing_if = "is_default_up")]
    pub response_up: f32,
    #[serde(default = "default_response_down", skip_serializing_if = "is_default_down")]
    pub response_down: f32,
}

impl Trigger {
    pub fn response(&self) -> Response {
        Response { hysteresis: 0.0, response_up: self.response_up, response_down: self.response_down }
    }
}

/// How a curve follows its sensor. This happens on the host only: curves the cooler
/// runs by itself see the raw liquid temperature.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Response {
    pub hysteresis: f32,
    pub response_up: f32,
    pub response_down: f32,
}

impl Default for Response {
    fn default() -> Response {
        Response { hysteresis: 0.0, response_up: default_response_up(), response_down: default_response_down() }
    }
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn default_response_up() -> f32 {
    2.0
}

fn default_response_down() -> f32 {
    10.0
}

fn is_default_up(v: &f32) -> bool {
    *v == default_response_up()
}

fn is_default_down(v: &f32) -> bool {
    *v == default_response_down()
}

/// One fan or pump channel and the curve that drives it.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fan {
    pub channel: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The curve by name. Without one, camless leaves the channel alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<String>,
    /// Added to the curve's duty before the limits.
    #[serde(default, skip_serializing_if = "is_zero_i8")]
    pub offset: i8,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub min: u8,
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    pub max: u8,
    /// Fastest change in % per second, up and down; 0 means no limit.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub step_up: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub step_down: f32,
}

impl Fan {
    pub fn new(channel: &str) -> Fan {
        Fan { channel: channel.into(), name: String::new(), curve: None, offset: 0, min: 0, max: 100, step_up: 0.0, step_down: 0.0 }
    }
}

fn is_zero_i8(v: &i8) -> bool {
    *v == 0
}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

fn hundred() -> u8 {
    100
}

impl Lcd {
    /// Clockwise rotation of host-rendered frames, in tenths of a degree.
    pub fn angle_tenths(&self) -> u16 {
        (self.orientation * 10.0).round() as u16
    }

    /// The cooler can only turn its own screen in 90-degree steps.
    pub fn builtin_turns(&self) -> u8 {
        ((self.angle_tenths() + 450) / 900 % 4) as u8
    }

    /// This screen with `light_brightness`, the brightness of every light, folded into
    /// its own: 50 % of 80 % is 40 %.
    pub fn at(&self, all: u8) -> Lcd {
        let b = (u32::from(self.brightness.min(100)) * u32::from(all.min(100)) + 50) / 100;
        Lcd { brightness: b as u8, ..self.clone() }
    }
}

fn is_hundred(v: &u8) -> bool {
    *v == 100
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LcdMode {
    /// The device's own screen (liquid temperature on a Kraken); no host work at all.
    #[default]
    Liquid,
    /// Frames posted to `POST /v1/lcd/frame`.
    Frames,
    /// A web page, rendered by camless the way CAM's Web Integration does.
    Web,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lcd {
    pub device: String,
    #[serde(default)]
    pub mode: LcdMode,
    #[serde(default = "hundred")]
    pub brightness: u8,
    /// Clockwise degrees. Keep the precise angle when switching to the built-in screen.
    #[serde(default, serialize_with = "serialize_orientation")]
    pub orientation: f64,
    /// For `mode = "web"`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// For `mode = "web"`: frames per second, 1 to 30.
    #[serde(default = "default_fps")]
    pub fps: u8,
    /// Kraken Z3 only: show the web page when the service starts, without a preview.
    /// Written only when on, as older versions refuse a file with a name they don't know.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub autostart: bool,
}

// Keep existing presets as integers so older versions can still read those profiles.
fn serialize_orientation<S: serde::Serializer>(angle: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if angle.fract() == 0.0 {
        serializer.serialize_u16(*angle as u16)
    } else {
        serializer.serialize_f64(*angle)
    }
}

fn default_fps() -> u8 {
    10
}

/// `camless.toml` next to camless.exe if there is one (a portable setup), else
/// `%APPDATA%\camless\camless.toml`, on Linux `~/.config/camless/camless.toml`.
pub fn default_path() -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("camless.toml")));
    if let Some(p) = beside.filter(|p| p.exists()) {
        return p;
    }
    app_config_dir().join("camless").join("camless.toml")
}

/// Where apps keep their settings: `%APPDATA%`, or `$XDG_CONFIG_HOME` and else
/// `~/.config` on Linux.
pub fn app_config_dir() -> PathBuf {
    #[cfg(windows)]
    return std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    #[cfg(not(windows))]
    return xdg_dir("XDG_CONFIG_HOME", ".config");
}

/// An XDG base directory: the variable if it holds an absolute path, else `fallback`
/// in the home folder.
#[cfg(not(windows))]
pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => dir,
        _ => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(fallback),
    }
}

/// Whether `path` is below the folder `dir`, as Windows compares names: without
/// regard to case, and with either slash. A path that climbs back out with `..` is not.
pub fn is_inside(path: &Path, dir: &Path) -> bool {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase().replace('/', "\\");
    let (path, dir) = (lower(path), lower(dir));
    let dir = dir.trim_end_matches('\\');
    !dir.is_empty()
        && path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('\\') && !rest.contains("\\..\\") && !rest.ends_with("\\.."))
}

/// Maximum size of a config or profile file (1 MiB).
const MAX_CONFIG_BYTES: u64 = 1 << 20;

/// Formats a TOML parse error with its line number and message, without quoting
/// raw lines from the file (the error is surfaced through `GET /v1/status`).
fn toml_error(text: &str, e: &toml::de::Error) -> String {
    match e.span() {
        Some(span) => {
            let offset = span.start.min(text.len());
            let line = text.as_bytes()[..offset].iter().filter(|&&b| b == b'\n').count() + 1;
            format!("line {line}: {}", e.message())
        }
        None => e.message().to_string(),
    }
}

/// Whether a `\\?\`-stripped DOS path points to a UNC share (`UNC\...`), without
/// slicing at a byte index that could fall inside a multibyte UTF-8 character.
#[cfg(any(windows, test))]
fn is_unc_dos_path(actual: &str) -> bool {
    actual.as_bytes().get(..4).is_some_and(|b| b.eq_ignore_ascii_case(br"UNC\"))
}

/// Whether `path` starts with a UNC or Win32 device prefix (`\\...`, `//...`, etc.).
pub fn is_unc_or_device_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let b = raw.as_bytes();
    b.len() >= 2 && matches!(b[0], b'\\' | b'/') && matches!(b[1], b'\\' | b'/')
}

#[cfg(windows)]
mod win_path {
    use anyhow::{bail, Result};
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    const VOLUME_NAME_DOS: u32 = 0x0000_0000;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetFullPathNameW(name: *const u16, len: u32, buf: *mut u16, file_part: *mut *mut u16) -> u32;
        fn GetLongPathNameW(short: *const u16, long: *mut u16, len: u32) -> u32;
        fn GetFinalPathNameByHandleW(file: *mut std::ffi::c_void, path: *mut u16, len: u32, flags: u32) -> u32;
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    fn full_path(path: &Path) -> Result<PathBuf> {
        let w = wide(path);
        let need = unsafe { GetFullPathNameW(w.as_ptr(), 0, std::ptr::null_mut(), std::ptr::null_mut()) };
        if need == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut buf = vec![0u16; need as usize];
        let got = unsafe { GetFullPathNameW(w.as_ptr(), buf.len() as u32, buf.as_mut_ptr(), std::ptr::null_mut()) };
        if got == 0 || got as usize >= buf.len() {
            return Err(std::io::Error::last_os_error().into());
        }
        buf.truncate(got as usize);
        Ok(PathBuf::from(OsString::from_wide(&buf)))
    }

    fn long_path(path: &Path) -> Result<String> {
        let w = wide(path);
        let need = unsafe { GetLongPathNameW(w.as_ptr(), std::ptr::null_mut(), 0) };
        if need == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut buf = vec![0u16; need as usize];
        let got = unsafe { GetLongPathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        if got == 0 || got as usize >= buf.len() {
            return Err(std::io::Error::last_os_error().into());
        }
        buf.truncate(got as usize);
        Ok(OsString::from_wide(&buf).to_string_lossy().into_owned())
    }

    fn final_path_by_handle(file: &std::fs::File) -> Result<String> {
        let h = file.as_raw_handle();
        let need = unsafe { GetFinalPathNameByHandleW(h, std::ptr::null_mut(), 0, VOLUME_NAME_DOS) };
        if need == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut buf = vec![0u16; need as usize];
        let got = unsafe { GetFinalPathNameByHandleW(h, buf.as_mut_ptr(), buf.len() as u32, VOLUME_NAME_DOS) };
        if got == 0 || got as usize >= buf.len() {
            return Err(std::io::Error::last_os_error().into());
        }
        buf.truncate(got as usize);
        Ok(OsString::from_wide(&buf).to_string_lossy().into_owned())
    }

    pub(super) fn check_no_link_ancestors(path: &Path) -> Result<PathBuf> {
        if super::is_unc_or_device_path(path) {
            bail!("network and device paths are not allowed");
        }
        let full = full_path(path)?;
        if super::is_unc_or_device_path(&full) {
            bail!("network and device paths are not allowed");
        }
        for ancestor in full.ancestors().skip(1) {
            if ancestor.as_os_str().is_empty() || ancestor.parent().is_none() {
                continue;
            }
            match std::fs::symlink_metadata(ancestor) {
                Ok(meta) if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                    bail!("refusing to read through a link in {}", ancestor.display());
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(full)
    }

    pub(super) fn open_plain_local_file(path: &Path) -> Result<std::fs::File> {
        let full = check_no_link_ancestors(path)?;
        let file = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&full)?;
        let meta = file.metadata()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !meta.is_file() {
            bail!("must be a regular file, not a link");
        }
        let final_raw = final_path_by_handle(&file)?;
        let Some(actual) = final_raw.strip_prefix(r"\\?\") else {
            bail!("refusing to read a non-local path");
        };
        if super::is_unc_dos_path(actual) {
            bail!("network and device paths are not allowed");
        }
        let expected = long_path(&full)?;
        if actual.to_lowercase() != expected.to_lowercase() {
            bail!("refusing to read through a redirected path");
        }
        Ok(file)
    }
}

/// Rejects UNC/device paths and, on Windows, verifies that no ancestor directory of
/// `path` is a reparse point (junction or symbolic link).
pub fn check_no_link_ancestors(path: &Path) -> Result<()> {
    if is_unc_or_device_path(path) {
        bail!("network and device paths are not allowed");
    }
    #[cfg(windows)]
    {
        win_path::check_no_link_ancestors(path)?;
    }
    Ok(())
}

/// Opens a regular local file without following links or reparse points on Windows.
/// Binds the opened handle back to the verified path via `GetFinalPathNameByHandleW`
/// so replacing an ancestor directory with a junction between the check and the open
/// cannot redirect the read.
pub fn open_plain_local_file(path: &Path) -> Result<std::fs::File> {
    if is_unc_or_device_path(path) {
        bail!("network and device paths are not allowed");
    }
    #[cfg(windows)]
    {
        win_path::open_plain_local_file(path)
    }
    #[cfg(not(windows))]
    {
        let pre = std::fs::metadata(path)?;
        if !pre.is_file() {
            bail!("must be a regular file");
        }
        let file = std::fs::File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            bail!("must be a regular file");
        }
        Ok(file)
    }
}

/// Reads a config or profile file safely: rejects UNC/device paths and reparse
/// points (including ancestors and races) on Windows, refuses non-regular files,
/// and caps reads at [`MAX_CONFIG_BYTES`].
fn read_config_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let file = open_plain_local_file(path)?;
    let known_len = file.metadata()?.len();
    if known_len > MAX_CONFIG_BYTES {
        bail!("file is larger than {MAX_CONFIG_BYTES} bytes");
    }
    let mut buf = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_CONFIG_BYTES {
        bail!("file is larger than {MAX_CONFIG_BYTES} bytes");
    }
    String::from_utf8(buf).context("file is not valid UTF-8")
}

fn split_channel(channel: &str) -> Option<(&str, &str)> {
    channel.split_once('/').filter(|(d, c)| !d.is_empty() && !c.is_empty() && !c.contains('/'))
}

impl Config {
    /// Reads `path` and, if it names one, the profile it selects.
    pub fn load(path: &Path) -> Result<Config> {
        let text = read_config_file(path).with_context(|| format!("reading {}", path.display()))?;
        let mut cfg = Config::parse_unchecked(&text).with_context(|| format!("in {}", path.display()))?;
        cfg.validate_service().with_context(|| format!("in {}", path.display()))?;
        match cfg.profile.clone() {
            Some(name) => {
                if !cfg.setup().is_empty() {
                    bail!(
                        "{} selects profile {name:?} and also has curves, fans, lights or LCDs of its own; move them into the profile",
                        path.display()
                    );
                }
                cfg.set_setup(load_profile(path, &name)?);
            }
            None => cfg.setup().validate().with_context(|| format!("in {}", path.display()))?,
        }
        Ok(cfg)
    }

    /// One file on its own; a profile it names is not read.
    pub fn parse(text: &str) -> Result<Config> {
        let cfg = Config::parse_unchecked(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn parse_unchecked(text: &str) -> Result<Config> {
        toml::from_str(text).map_err(|e| {
            let msg = toml_error(text, &e);
            let old = ["pump", "radiator", "hub_fan", "hub_led", "ring", "external"];
            if old.iter().any(|k| text.lines().any(|l| l.trim_start().trim_start_matches('[').starts_with(k))) {
                anyhow::anyhow!("{msg}\nThis is a camless 0.1 config; `camless import-cam` writes the new format.")
            } else {
                anyhow::anyhow!("{msg}")
            }
        })
    }

    /// Writes through temporary files, so the daemon never reads half a config. With
    /// a profile, the setup goes to the profile's file and `path` keeps the rest.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        match &self.profile {
            Some(name) => {
                let prof_path = profile_path(path, name)?;
                let prof_toml = self.setup().to_toml()?;
                check_config_size(&prof_toml)?;
                let mut service = self.clone();
                service.set_setup(Setup::default());
                let service_toml = service.to_toml()?;
                check_config_size(&service_toml)?;
                write_file(&prof_path, &prof_toml)?;
                write_file(path, &service_toml)
            }
            None => {
                let text = self.to_toml()?;
                check_config_size(&text)?;
                write_file(path, &text)
            }
        }
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string(self)?)
    }

    pub fn setup(&self) -> Setup {
        Setup { curves: self.curves.clone(), fans: self.fans.clone(), lights: self.lights.clone(), lcds: self.lcds.clone() }
    }

    pub fn set_setup(&mut self, s: Setup) {
        (self.curves, self.fans, self.lights, self.lcds) = (s.curves, s.fans, s.lights, s.lcds);
    }

    pub fn curve(&self, name: &str) -> Option<&CurveSpec> {
        self.curves.iter().find(|c| c.name() == name)
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_service()?;
        validate_setup(&self.curves, &self.fans, &self.lights, &self.lcds)
    }

    fn validate_service(&self) -> Result<()> {
        if self.devices.asus_argb.is_some_and(|n| n > 500) {
            bail!("ASUS ARGB length must be 0 to 500 LEDs");
        }
        if !(100..=10_000).contains(&self.interval_ms) {
            bail!("interval_ms must be 100 to 10000");
        }
        if self.failsafe_duty > 100 {
            bail!("failsafe_duty must be 0 to 100");
        }
        if self.light_brightness > 100 {
            bail!("light_brightness must be 0 to 100");
        }
        if let Some(name) = &self.profile {
            check_profile_name(name)?;
        }
        let addr: std::net::SocketAddr =
            self.api.listen.parse().with_context(|| format!("api listen {:?} is not ip:port", self.api.listen))?;
        if !addr.ip().is_loopback() {
            bail!("api listen must be a loopback address; {} would expose the devices to the network", self.api.listen);
        }
        if self.games.add.iter().chain(&self.games.skip).any(|e| e.trim().is_empty()) {
            bail!("an entry in [games] is empty");
        }
        Ok(())
    }
}

fn validate_setup(curves: &[CurveSpec], fans: &[Fan], lights: &[Light], lcds: &[Lcd]) -> Result<()> {
    let names: HashSet<&str> = curves.iter().map(|c| c.name()).collect();
    if names.len() != curves.len() {
        bail!("two curves share a name");
    }
    for c in curves {
        check_curve(c, &names).with_context(|| format!("curve {:?}", c.name()))?;
    }
    curve_order(curves)?;
    let mut seen = HashSet::new();
    for f in fans {
        if split_channel(&f.channel).is_none() {
            bail!("fan channel {:?} is not <device>/<channel>", f.channel);
        }
        if !seen.insert(&f.channel) {
            bail!("fan {} is listed twice", f.channel);
        }
        if let Some(c) = &f.curve {
            if !names.contains(c.as_str()) {
                bail!("fan {} uses curve {c:?}, which does not exist", f.channel);
            }
        }
        if f.min > f.max || f.max > 100 {
            bail!("fan {}: limits must be 0 ≤ min ≤ max ≤ 100", f.channel);
        }
        if !(f.step_up >= 0.0 && f.step_down >= 0.0 && f.step_up.is_finite() && f.step_down.is_finite()) {
            bail!("fan {}: steps are % per second, 0 or more", f.channel);
        }
    }
    let mut seen = HashSet::new();
    for l in lights {
        if split_channel(&l.channel).is_none() {
            bail!("light channel {:?} is not <device>/<channel>", l.channel);
        }
        if !seen.insert(&l.channel) {
            bail!("light {} is listed twice", l.channel);
        }
        if l.managed() {
            l.to_lighting().with_context(|| format!("light {}", l.channel))?;
        } else if l.name.is_empty() {
            bail!("light {} has neither a mode nor a name", l.channel);
        }
    }
    let mut seen = HashSet::new();
    for l in lcds {
        if !seen.insert(&l.device) {
            bail!("lcd {} is listed twice", l.device);
        }
        if !(0.0..360.0).contains(&l.orientation) || f64::from(l.angle_tenths()) / 10.0 != l.orientation {
            bail!("lcd {}: orientation must be 0 to 359.9 degrees in 0.1 degree steps", l.device);
        }
        if l.brightness > 100 {
            bail!("lcd {}: brightness is 0 to 100", l.device);
        }
        if !(1..=30).contains(&l.fps) {
            bail!("lcd {}: fps must be 1 to 30", l.device);
        }
        if l.mode == LcdMode::Web && !(l.url.starts_with("http://") || l.url.starts_with("https://")) {
            bail!("lcd {}: web mode needs an http or https url", l.device);
        }
    }
    Ok(())
}

fn check_config_size(text: &str) -> Result<()> {
    if text.len() as u64 > MAX_CONFIG_BYTES {
        bail!("config is larger than {MAX_CONFIG_BYTES} bytes");
    }
    Ok(())
}

/// Replaces `path` through a temporary file. An unchanged file is left alone, so its
/// modification time only moves when something did change.
fn write_file(path: &Path, text: &str) -> Result<()> {
    check_config_size(text)?;
    check_no_link_ancestors(path)?;
    if read_config_file(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
}

/// Modification times of the files a config is read from, to notice edits.
pub fn stamp(path: &Path, profile: Option<&str>) -> Vec<Option<SystemTime>> {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut out = vec![mtime(path)];
    if let Some(p) = profile.and_then(|name| profile_path(path, name).ok()) {
        out.push(mtime(&p));
    }
    out
}

/// `profiles/` next to the config file.
pub fn profiles_dir(config_path: &Path) -> PathBuf {
    config_path.parent().unwrap_or(Path::new("")).join("profiles")
}

pub fn profile_path(config_path: &Path, name: &str) -> Result<PathBuf> {
    check_profile_name(name)?;
    Ok(profiles_dir(config_path).join(format!("{name}.toml")))
}

/// A profile's name is its file name, so it must be one Windows accepts and must not
/// lead out of `profiles/`.
pub fn check_profile_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        bail!("a profile needs a name");
    }
    if name.chars().any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c)) {
        bail!(r#"{name:?} cannot be a profile name: it may not contain < > : " / \ | ? *"#);
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    if name.trim() != name || name.ends_with('.') || name.chars().count() > 60 || device {
        bail!("{name:?} cannot be a profile name: no spaces at the ends, no dot at the end, at most 60 characters");
    }
    Ok(())
}

/// Whether two names point at the same profile file: Windows ignores case, also in
/// letters such as Ł and ł.
pub fn same_profile_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The profiles in `profiles/`, by name.
pub fn list_profiles(config_path: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(profiles_dir(config_path)) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension()? != "toml" {
                return None;
            }
            let name = p.file_stem()?.to_str()?.to_string();
            check_profile_name(&name).is_ok().then_some(name)
        })
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

pub fn load_profile(config_path: &Path, name: &str) -> Result<Setup> {
    let p = profile_path(config_path, name)?;
    let text = read_config_file(&p).with_context(|| format!("reading profile {name:?} from {}", p.display()))?;
    let setup: Setup =
        toml::from_str(&text).map_err(|e| anyhow::anyhow!("{}", toml_error(&text, &e))).with_context(|| format!("in {}", p.display()))?;
    setup.validate().with_context(|| format!("in {}", p.display()))?;
    Ok(setup)
}

pub fn save_profile(config_path: &Path, name: &str, setup: &Setup) -> Result<()> {
    setup.validate()?;
    write_file(&profile_path(config_path, name)?, &setup.to_toml()?)
}

/// Like `save_profile`, but fails if the profile exists.
pub fn create_profile(config_path: &Path, name: &str, setup: &Setup) -> Result<()> {
    if profile_path(config_path, name)?.exists() {
        bail!("there is already a profile called {name:?}");
    }
    save_profile(config_path, name, setup)
}

pub fn delete_profile(config_path: &Path, name: &str) -> Result<()> {
    let p = profile_path(config_path, name)?;
    std::fs::remove_file(&p).with_context(|| format!("deleting {}", p.display()))
}

/// `base`, or `base 2`, `base 3`… if that profile exists.
pub fn unused_profile_name(config_path: &Path, base: &str) -> String {
    let taken = list_profiles(config_path);
    let free = |n: &str| !taken.iter().any(|t| same_profile_name(t, n));
    if free(base) {
        return base.to_string();
    }
    (2..).map(|i| format!("{base} {i}")).find(|n| free(n)).unwrap_or_default()
}

fn check_curve(c: &CurveSpec, names: &HashSet<&str>) -> Result<()> {
    if c.name().trim().is_empty() {
        bail!("a curve needs a name");
    }
    let check_response = |r: &Response| -> Result<()> {
        for v in [r.hysteresis, r.response_up, r.response_down] {
            if !(v.is_finite() && v >= 0.0) {
                bail!("hysteresis and response times are 0 or more");
            }
        }
        Ok(())
    };
    match c {
        CurveSpec::Graph(g) => {
            if g.points.is_empty() {
                bail!("needs at least one point");
            }
            if g.points.iter().any(|p| !p.0.is_finite() || p.1 > 100) {
                bail!("points are (value, duty 0 to 100)");
            }
            check_response(&g.response())?;
        }
        CurveSpec::Fixed(f) => {
            if f.duty > 100 {
                bail!("duty is 0 to 100");
            }
        }
        CurveSpec::Mix(m) => {
            if m.curves.is_empty() {
                bail!("mixes no curves");
            }
            if let Some(missing) = m.curves.iter().find(|n| !names.contains(n.as_str())) {
                bail!("mixes {missing:?}, which does not exist");
            }
        }
        CurveSpec::Trigger(t) => {
            if t.idle_duty > 100 || t.load_duty > 100 {
                bail!("duties are 0 to 100");
            }
            if !(t.idle_at.is_finite() && t.load_at.is_finite() && t.idle_at < t.load_at) {
                bail!("idle_at must be below load_at");
            }
            check_response(&t.response())?;
        }
    }
    Ok(())
}

/// Curves in an order where every mix comes after the curves it uses.
pub fn curve_order(curves: &[CurveSpec]) -> Result<Vec<usize>> {
    let index: HashMap<&str, usize> = curves.iter().enumerate().map(|(i, c)| (c.name(), i)).collect();
    // 0 unvisited, 1 in progress, 2 done
    let mut state = vec![0u8; curves.len()];
    let mut order = Vec::with_capacity(curves.len());
    fn visit(i: usize, curves: &[CurveSpec], index: &HashMap<&str, usize>, state: &mut [u8], order: &mut Vec<usize>) -> Result<()> {
        match state[i] {
            2 => return Ok(()),
            1 => bail!("curve {:?} mixes itself, directly or through other mixes", curves[i].name()),
            _ => {}
        }
        state[i] = 1;
        if let CurveSpec::Mix(m) = &curves[i] {
            for n in &m.curves {
                if let Some(&j) = index.get(n.as_str()) {
                    visit(j, curves, index, state, order)?;
                }
            }
        }
        state[i] = 2;
        order.push(i);
        Ok(())
    }
    for i in 0..curves.len() {
        visit(i, curves, &index, &mut state, &mut order)?;
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aura_is_opt_in_and_zero_pauses_only_the_strip() {
        assert_eq!(Config::parse("").unwrap().devices.asus_argb, None);
        for n in [0, 8, 500] {
            let config = Config::parse(&format!("[devices]\nasus_argb = {n}")).unwrap();
            assert_eq!(config.devices.asus_argb, Some(n));
        }
        assert!(Config::parse("[devices]\nasus_argb = 501").is_err());
    }

    #[test]
    fn the_brightness_of_every_light_is_full_unless_set() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.light_brightness, 100);
        assert!(!c.to_toml().unwrap().contains("light_brightness"));
        let c = Config::parse("light_brightness = 40\n").unwrap();
        assert_eq!(c.light_brightness, 40);
        assert!(c.to_toml().unwrap().contains("light_brightness = 40"));
        assert!(Config::parse("light_brightness = 101\n").is_err());
    }

    #[test]
    fn autostart_is_off_and_written_only_when_on() {
        // Versions before 0.6.3-beta.16 refuse a file that names it.
        let parse = |v: &str| Config::parse(&format!("[[lcd]]\ndevice = \"kraken-z3\"\nmode = \"web\"\nurl = \"http://127.0.0.1/\"\n{v}")).unwrap();
        for (line, on) in [("", false), ("autostart = false\n", false), ("autostart = true\n", true)] {
            let c = parse(line);
            assert_eq!(c.lcds[0].autostart, on);
            assert_eq!(toml::to_string(&c.lcds[0]).unwrap().contains("autostart"), on);
        }
    }

    #[test]
    fn precise_lcd_angles_survive_profiles_and_round_only_for_the_cooler() {
        let parse = |v: &str| Config::parse(&format!("[[lcd]]\ndevice = \"kraken\"\nmode = \"frames\"\norientation = {v}\n"));
        for (v, tenths, turns) in [
            ("0", 0, 0), ("37.6", 376, 0), ("45", 450, 1), ("90", 900, 1),
            ("180", 1800, 2), ("270", 2700, 3), ("314.9", 3149, 3), ("359.9", 3599, 0),
        ] {
            let c = parse(v).unwrap();
            assert_eq!(c.lcds[0].angle_tenths(), tenths);
            assert_eq!(c.lcds[0].builtin_turns(), turns);
            let profile = c.setup().to_toml().unwrap();
            assert!(profile.lines().any(|line| line == format!("orientation = {v}")));
            assert_eq!(Config::parse(&profile).unwrap(), c);
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(serde_json::from_str::<Config>(&json).unwrap(), c);
        }
        for v in ["-0.1", "37.65", "360", "nan", "inf"] {
            assert!(parse(v).is_err(), "{v}");
        }
    }

    #[test]
    fn the_screen_dims_with_every_light() {
        let c = Config::parse("light_brightness = 50\n[[lcd]]\ndevice = \"kraken\"\nbrightness = 80\n").unwrap();
        assert_eq!(c.lcds[0].at(c.light_brightness).brightness, 40);
        assert_eq!(c.lcds[0].at(100), c.lcds[0]);
        assert_eq!(c.lcds[0].at(0).brightness, 0);
    }

    #[test]
    fn a_path_is_inside_a_folder_the_way_windows_compares() {
        let pf = Path::new(r"C:\Program Files");
        assert!(is_inside(Path::new(r"C:\Program Files\camless\camless-gui.exe"), pf));
        assert!(is_inside(Path::new(r"c:\program files/camless/camless-gui.exe"), Path::new(r"C:\Program Files\")));
        // A folder of the user's, a look-alike next to Program Files, and a way back out.
        assert!(!is_inside(Path::new(r"C:\Users\A\AppData\Local\Programs\camless\camless-gui.exe"), pf));
        assert!(!is_inside(Path::new(r"C:\Program Files Evil\camless-gui.exe"), pf));
        assert!(!is_inside(Path::new(r"C:\Program Files\..\Users\A\camless-gui.exe"), pf));
        assert!(!is_inside(Path::new(r"C:\Program Files\.."), pf));
        assert!(!is_inside(Path::new(r"C:\Program Files\camless\.."), pf));
        assert!(is_inside(Path::new(r"C:\Program Files\camless\a..b"), pf));
        assert!(!is_inside(Path::new(r"C:\Program Files"), pf));
        assert!(!is_inside(Path::new(r"C:\x.exe"), Path::new("")));
    }

    pub const SAMPLE: &str = r#"
interval_ms = 1000
failsafe_duty = 70

[[curve]]
kind = "graph"
name = "CPU"
sensor = "cpu.temp"
points = [[30, 25], [60, 45], [80, 100]]
hysteresis = 2

[[curve]]
kind = "graph"
name = "GPU"
sensor = "gpu.temp"
points = [[45, 25], [80, 80]]

[[curve]]
kind = "mix"
name = "Case"
curves = ["CPU", "GPU"]
function = "max"

[[curve]]
kind = "fixed"
name = "Quiet"
duty = 30

[[curve]]
kind = "trigger"
name = "Boost"
sensor = "gpu.temp"
idle_duty = 30
load_duty = 70
idle_at = 55
load_at = 65

[[fan]]
channel = "kraken-elite-v2/pump"
name = "Pump"
curve = "CPU"
min = 40

[[fan]]
channel = "control-hub/fan1"
curve = "Case"
step_down = 5

[[light]]
channel = "kraken-elite-v2/ring"
mode = "tai-chi"
colors = ["3232de", "ffffff"]

[[lcd]]
device = "kraken-elite-v2"
mode = "web"
url = "http://127.0.0.1:30640/lcd"
"#;

    #[test]
    fn parses_sample() {
        let c = Config::parse(SAMPLE).unwrap();
        assert_eq!(c.curves.len(), 5);
        assert!(c.api.enabled);
        assert_eq!(c.api.listen, crate::DEFAULT_API);
        let CurveSpec::Graph(g) = c.curve("CPU").unwrap() else { panic!() };
        assert_eq!(g.hysteresis, 2.0);
        assert_eq!(g.response_down, 10.0);
        assert_eq!(c.fans[0].max, 100);
        assert_eq!(c.lcds[0].fps, 10);
    }

    #[test]
    fn round_trips_through_toml() {
        let c = Config::parse(SAMPLE).unwrap();
        let again = Config::parse(&c.to_toml().unwrap()).unwrap();
        assert_eq!(again, c);
    }

    #[test]
    fn mixes_come_after_their_inputs() {
        let c = Config::parse(SAMPLE).unwrap();
        let order = curve_order(&c.curves).unwrap();
        let pos = |name: &str| order.iter().position(|&i| c.curves[i].name() == name).unwrap();
        assert!(pos("Case") > pos("CPU") && pos("Case") > pos("GPU"));
    }

    #[test]
    fn rejects_mix_cycles_and_dangling_names() {
        let cyc = "[[curve]]\nkind = \"mix\"\nname = \"A\"\ncurves = [\"B\"]\nfunction = \"max\"\n\
                   [[curve]]\nkind = \"mix\"\nname = \"B\"\ncurves = [\"A\"]\nfunction = \"max\"\n";
        assert!(Config::parse(cyc).unwrap_err().to_string().contains("mixes itself"));
        let dangling = "[[fan]]\nchannel = \"control-hub/fan1\"\ncurve = \"Nope\"\n";
        assert!(Config::parse(dangling).is_err());
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(Config::parse("intervall_ms = 5\n").is_err());
        assert!(Config::parse("[[fan]]\nchannel = \"a/b\"\nspeed = 3\n").is_err());
        let extra = "[[curve]]\nkind = \"fixed\"\nname = \"F\"\nduty = 5\nsensor = \"cpu.temp\"\n";
        assert!(Config::parse(extra).is_err());
    }

    #[test]
    fn points_at_old_configs() {
        let err = Config::parse("[pump]\nsource = \"cpu\"\n").unwrap_err();
        assert!(format!("{err:#}").contains("import-cam"));
    }

    #[test]
    fn other_brands_are_off_unless_turned_on() {
        let c = Config::default();
        assert!(!c.devices.other_brands && !c.to_toml().unwrap().contains("[devices]"));
        let on = Config::parse("[devices]\nother_brands = true\n").unwrap();
        assert!(on.devices.other_brands);
        assert!(!on.devices.motherboard);
        let board = Config::parse("[devices]\nmotherboard = true\n").unwrap();
        assert!(board.devices.motherboard && !board.devices.other_brands);
        assert!(board.to_toml().unwrap().contains("[devices]\nmotherboard = true\n"));
        let gpu = Config::parse("[devices]\ngpu = true\n").unwrap();
        assert!(gpu.devices.gpu && !gpu.devices.motherboard);
        assert_eq!(Config::parse(&on.to_toml().unwrap()).unwrap(), on);
        assert!(Config::parse("[devices]\nkeyboards = true\n").is_err());
    }

    #[test]
    fn games_lists_round_trip_and_refuse_empty_entries() {
        let c = Config::parse("[games]\nadd = [\"javaw.exe\", 'D:\\Emulators']\nskip = [\"wallpaper64.exe\"]\n").unwrap();
        assert_eq!(c.games.add, ["javaw.exe", r"D:\Emulators"]);
        assert_eq!(Config::parse(&c.to_toml().unwrap()).unwrap(), c);
        assert!(!Config::default().to_toml().unwrap().contains("games"));
        assert!(Config::parse("[games]\nskip = [\" \"]\n").is_err());
    }

    #[test]
    fn games_are_off_until_turned_on() {
        assert!(!Config::default().games.enabled);
        let c = Config::parse("[games]\nenabled = true\n").unwrap();
        assert!(c.games.enabled);
        assert!(c.to_toml().unwrap().contains("enabled = true"));
    }

    #[test]
    fn the_update_channel_is_stable_unless_set() {
        assert_eq!(Config::default().updates, Updates::Stable);
        assert!(!Config::default().to_toml().unwrap().contains("updates"));
        let c = Config::parse("updates = \"beta\"\n[api]\nenabled = false\n").unwrap();
        assert_eq!(c.updates, Updates::Beta);
        assert_eq!(Config::parse(&c.to_toml().unwrap()).unwrap(), c);
        assert!(Config::parse("updates = \"nightly\"\n").is_err());
    }

    #[test]
    fn a_light_can_be_only_named() {
        let c = Config::parse("[[light]]\nchannel = \"control-hub/led1\"\nname = \"Front\"\n").unwrap();
        assert!(!c.lights[0].managed());
        let text = c.to_toml().unwrap();
        assert!(text.contains("Front") && !text.contains("mode"));
        assert_eq!(Config::parse(&text).unwrap(), c);
        assert!(Config::parse("[[light]]\nchannel = \"control-hub/led1\"\n").is_err());
        let named = Config::parse("[[light]]\nchannel = \"x/ring\"\nname = \"Top\"\nmode = \"fixed\"\ncolors = [\"ffffff\"]\n").unwrap();
        assert!(named.lights[0].managed());
    }

    #[test]
    fn channels_need_a_device() {
        assert!(Config::parse("[[fan]]\nchannel = \"pump\"\n").is_err());
        assert!(Config::parse("[[fan]]\nchannel = \"kraken/pump\"\n").is_ok());
    }

    fn temp_config(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("camless-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("camless.toml")
    }

    #[test]
    fn a_profile_holds_the_setup_and_the_config_the_rest() {
        let path = temp_config("split");
        let mut c = Config::parse(SAMPLE).unwrap();
        c.profile = Some("Quiet nights".into());
        c.save(&path).unwrap();

        let main = std::fs::read_to_string(&path).unwrap();
        assert!(main.contains("profile = \"Quiet nights\"") && !main.contains("[[curve]]"));
        let profile = std::fs::read_to_string(profiles_dir(&path).join("Quiet nights.toml")).unwrap();
        assert!(profile.contains("[[curve]]") && !profile.contains("interval_ms"));
        assert_eq!(Config::load(&path).unwrap(), c);
        assert_eq!(list_profiles(&path), vec!["Quiet nights"]);
        assert_eq!(unused_profile_name(&path, "quiet NIGHTS"), "quiet NIGHTS 2");
    }

    #[test]
    fn a_profile_and_its_own_setup_do_not_mix() {
        let path = temp_config("both");
        save_profile(&path, "A", &Setup::default()).unwrap();
        std::fs::write(&path, format!("profile = \"A\"\n{SAMPLE}")).unwrap();
        assert!(format!("{:#}", Config::load(&path).unwrap_err()).contains("move them into the profile"));
        std::fs::write(&path, "profile = \"Missing\"\n").unwrap();
        assert!(format!("{:#}", Config::load(&path).unwrap_err()).contains("Missing"));
    }

    #[test]
    fn profile_names_stay_in_the_profiles_folder() {
        for bad in ["", " A", "a/b", "..\\x", "..", "x.", "CON", "com1.txt", "a:b", "tab\there"] {
            assert!(check_profile_name(bad).is_err(), "{bad:?}");
        }
        for ok in ["NZXT CAM", "Quiet 2", "gaming.v2", "Cisza 🌙", "Console"] {
            assert!(check_profile_name(ok).is_ok(), "{ok:?}");
        }
        assert!(Config::parse("profile = \"../camless\"\n").is_err());
        assert!(same_profile_name("Łagodny É", "łAGODNY é"));
        assert!(!same_profile_name("Łagodny", "Lagodny"));
    }

    #[test]
    fn api_listen_must_be_loopback() {
        assert!(Config::parse("[api]\nlisten = \"127.0.0.1:30641\"\n").is_ok());
        assert!(Config::parse("[api]\nlisten = \"[::1]:30641\"\n").is_ok());
        for bad in ["0.0.0.0:30641", "192.168.1.5:30641", "localhost:30641", "127.0.0.1:30641/v1", "not-an-addr"] {
            let err = format!("{:#}", Config::parse(&format!("[api]\nlisten = \"{bad}\"\n")).unwrap_err());
            assert!(err.contains("loopback") || err.contains("ip:port"), "{bad}: {err}");
        }
    }

    #[test]
    fn toml_errors_do_not_quote_source_lines() {
        let secret = "SUPER_SECRET_PASSWORD_LINE_98765";
        let err = format!("{:#}", Config::parse(&format!("interval_ms = 1000\n{secret}\n")).unwrap_err());
        assert!(err.contains("line 2:"), "{err}");
        assert!(!err.contains(secret), "parse error leaked raw source line: {err}");

        let path = temp_config("redact-profile");
        let prof = profiles_dir(&path).join("Bad.toml");
        std::fs::create_dir_all(prof.parent().unwrap()).unwrap();
        std::fs::write(&prof, format!("\n\n{secret}\n")).unwrap();
        let err = format!("{:#}", load_profile(&path, "Bad").unwrap_err());
        assert!(err.contains("line 3:"), "{err}");
        assert!(!err.contains(secret), "profile error leaked raw source line: {err}");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn config_and_profile_reads_are_capped() {
        let path = temp_config("cap");
        let big = "#".repeat(MAX_CONFIG_BYTES as usize + 1);
        std::fs::write(&path, &big).unwrap();
        let err = format!("{:#}", Config::load(&path).unwrap_err());
        assert!(err.contains("larger than"), "{err}");

        std::fs::write(&path, "profile = \"Huge\"\n").unwrap();
        let prof = profiles_dir(&path).join("Huge.toml");
        std::fs::create_dir_all(prof.parent().unwrap()).unwrap();
        std::fs::write(&prof, &big).unwrap();
        let err = format!("{:#}", Config::load(&path).unwrap_err());
        assert!(err.contains("larger than"), "{err}");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn config_and_profile_saves_enforce_size_limit_before_replacing() {
        let path = temp_config("save-cap");
        let mut base = Config::parse(SAMPLE).unwrap();
        base.profile = Some("Daily".into());
        base.save(&path).unwrap();
        let orig_cfg = std::fs::read_to_string(&path).unwrap();
        let prof_path = profiles_dir(&path).join("Daily.toml");
        let orig_prof = std::fs::read_to_string(&prof_path).unwrap();

        // A valid fixed curve with a 1 MiB+ name serializes past MAX_CONFIG_BYTES.
        // Config::save must reject it before overwriting either file.
        let mut huge = base.clone();
        huge.curves.push(CurveSpec::Fixed(Fixed { name: "x".repeat(MAX_CONFIG_BYTES as usize), duty: 50 }));
        let err = format!("{:#}", huge.save(&path).unwrap_err());
        assert!(err.contains("larger than"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), orig_cfg);
        assert_eq!(std::fs::read_to_string(&prof_path).unwrap(), orig_prof);

        // Same when saving a single-file config with no profile.
        let mut huge_single = Config::parse(SAMPLE).unwrap();
        huge_single.curves.push(CurveSpec::Fixed(Fixed { name: "y".repeat(MAX_CONFIG_BYTES as usize), duty: 50 }));
        let err = format!("{:#}", huge_single.save(&path).unwrap_err());
        assert!(err.contains("larger than"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), orig_cfg);

        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn unc_dos_prefix_check_handles_multibyte_paths() {
        assert!(is_unc_dos_path(r"UNC\server\share\camless.toml"));
        assert!(is_unc_dos_path(r"unc\server\share"));
        assert!(!is_unc_dos_path(r"D:\游戏\camless\camless.toml"));
        assert!(!is_unc_dos_path(r"D:\Łódź\camless.toml"));
        assert!(!is_unc_dos_path("UN"));
    }

    #[cfg(windows)]
    #[test]
    fn config_and_profile_reject_junction_ancestors() {
        let root = std::env::temp_dir().join(format!("camless-junction-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real_dir = root.join("real");
        let link_dir = root.join("link");
        std::fs::create_dir_all(real_dir.join("profiles")).unwrap();
        std::fs::write(real_dir.join("camless.toml"), "interval_ms = 1000\n").unwrap();
        std::fs::write(real_dir.join("profiles").join("Work.toml"), "").unwrap();

        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_dir)
            .arg(&real_dir)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");

        assert!(Config::load(&link_dir.join("camless.toml")).is_err());
        assert!(load_profile(&link_dir.join("camless.toml"), "Work").is_err());
        assert!(save_profile(&link_dir.join("camless.toml"), "New", &Setup::default()).is_err());
        assert!(Config::load(&real_dir.join("camless.toml")).is_ok());

        // Multibyte UTF-8 directory names near byte 4 must not panic on the UNC prefix check.
        let utf8_dir = root.join("游戏").join("Łódź");
        std::fs::create_dir_all(&utf8_dir).unwrap();
        let utf8_cfg = utf8_dir.join("camless.toml");
        std::fs::write(&utf8_cfg, "interval_ms = 1000\n").unwrap();
        assert!(Config::load(&utf8_cfg).is_ok());

        let _ = std::fs::remove_dir(&link_dir);
        let _ = std::fs::remove_dir_all(&root);
    }
}
