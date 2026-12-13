//! The graphics card's fans, with `[devices] gpu` on. The card's own curve keeps every
//! fan until camless gives it a curve, and gets it back when camless lets go or
//! stops.
//!
//! On Windows, NVIDIA cards through NVML (`nvml.dll`, from the driver), the library
//! Nexus and CoolerControl use on Linux: `nvmlDeviceSetFanSpeed_v2` for a duty and
//! `nvmlDeviceSetDefaultFanSpeed_v2` to give the fan back. Setting a fan needs
//! administrator rights. On Linux, AMD cards through amdgpu's hwmon files, as the
//! motherboard's headers (`board.rs`); NVML needs root there, which the service is
//! not. On Windows AMD cards need direct fan support through ADL2 Overdrive5.
//!
//! Experimental. See #111 for lost control on an RTX 5070 Ti.

#[cfg(windows)]
mod amd;
#[cfg(any(windows, test))]
mod control;

use super::{Bus, Driver, Found, Model, Vendor};
use anyhow::Result;
use hidapi::HidApi;

pub const MODEL: Model = Model { bus: Bus::Host, experimental: true, vendor: Some(&GPU_APPS), ..Model::hid(0, 0, "gpu", "GPU", open) };

/// Other programs that set the card's fans: the motherboard's (`board::FAN_APPS`)
/// and MSI Afterburner.
pub static GPU_APPS: Vendor = Vendor {
    name: "Fan control",
    app: "Another fan control program (FanControl, MSI Afterburner, LibreHardwareMonitor, CoolerControl)",
    processes: &[
        "fancontrol.exe",
        "msiafterburner.exe",
        "librehardwaremonitor.exe",
        "openhardwaremonitor.exe",
        "argusmonitor.exe",
        "speedfan.exe",
        "coolercontrold",
        "thinkfan",
    ],
};

/// Gives back the fans a camless that stopped without giving them back had set,
/// whatever the settings say now. On Linux `board::hand_back_abandoned` does, for
/// amdgpu's files.
pub fn hand_back_abandoned() {
    #[cfg(windows)]
    {
        nvidia::hand_back_abandoned();
        amd::hand_back_abandoned();
    }
}

/// The graphics cards with fans camless can set.
pub fn found(_sensors: &crate::sensors::Sensors) -> Vec<Found> {
    #[cfg(windows)]
    {
        let mut cards = nvidia::found();
        cards.extend(_sensors.wddm_pci().and_then(amd::found));
        return cards;
    }
    #[cfg(target_os = "linux")]
    return super::board::os::found_where(
        std::path::Path::new("/sys/class/hwmon"),
        &MODEL,
        |name, bus| name == "amdgpu" && bus == "pci",
        |_| MODEL.slug.to_string(),
    );
}

fn open(_api: &HidApi, found: &Found) -> Result<Box<dyn Driver>> {
    #[cfg(windows)]
    {
        if found.id.starts_with("gpu-amd-") {
            return Ok(Box::new(control::Controlled::new(amd::Amd::open(found)?)));
        }
        return Ok(Box::new(control::Controlled::new(nvidia::Nvidia::open(found)?)));
    }
    #[cfg(target_os = "linux")]
    return Ok(Box::new(super::board::os::Board::open(found, "AMD GPU (amdgpu)".to_string())?));
}

// ADL_DL_FANCTRL_SUPPORTS_PERCENT_READ and _WRITE. Never guess a range.
#[cfg(any(windows, test))]
fn amd_supported(flags: i32, min: i32, max: i32) -> bool {
    flags & 3 == 3 && min >= 0 && min < max && max <= 100
}

/// Why NVML refused, by its return code (`nvml.h`).
#[cfg_attr(not(windows), allow(dead_code))]
fn nvml_error(code: i32, what: &str) -> String {
    match code {
        3 => format!("{what}: this card does not let NVML set its fans (NVML_ERROR_NOT_SUPPORTED)"),
        4 => format!("{what}: NVML needs administrator rights for this; run the service as administrator"),
        _ => format!("{what} failed with NVML error {code}"),
    }
}

#[cfg(windows)]
mod nvidia {
    use super::control::{Card, Sample};
    use super::{nvml_error, MODEL};
    use crate::drivers::{static_id, FanReading, Found};
    use anyhow::{bail, Context, Result};
    use camless_core::status::{Device, FanChannel};
    use libloading::Library;
    use std::collections::HashMap;
    use std::ffi::{c_void, CString};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    type Dev = *mut c_void;

    type GetFan = unsafe extern "C" fn(Dev, u32, *mut u32) -> i32;

    /// NVML's functions camless uses, from `nvml.h`.
    struct Api {
        _lib: Library,
        shutdown: unsafe extern "C" fn() -> i32,
        count: unsafe extern "C" fn(*mut u32) -> i32,
        by_index: unsafe extern "C" fn(u32, *mut Dev) -> i32,
        name: unsafe extern "C" fn(Dev, *mut u8, u32) -> i32,
        num_fans: unsafe extern "C" fn(Dev, *mut u32) -> i32,
        min_max: unsafe extern "C" fn(Dev, *mut u32, *mut u32) -> i32,
        speed: GetFan,
        target: Option<GetFan>,
        policy: Option<GetFan>,
        version: Option<unsafe extern "C" fn(*mut u8, u32) -> i32>,
        set_speed: unsafe extern "C" fn(Dev, u32, u32) -> i32,
        set_default: unsafe extern "C" fn(Dev, u32) -> i32,
        /// From driver R520 on; without it there is no rpm.
        rpm: Option<unsafe extern "C" fn(Dev, *mut FanSpeedInfo) -> i32>,
    }

    /// `nvmlFanSpeedInfo_t`, version 1: `NVML_STRUCT_VERSION` is its size | 1 << 24.
    #[repr(C)]
    struct FanSpeedInfo {
        version: u32,
        fan: u32,
        speed: u32,
    }

    impl Api {
        fn open() -> Result<Api> {
            unsafe {
                // By its full path, so no `nvml.dll` beside camless loads instead.
                let lib = crate::sensors::nvml_library()?;
                let init: unsafe extern "C" fn() -> i32 = *lib.get(b"nvmlInit_v2\0")?;
                // Every function first, so a missing one returns before NVML starts.
                let shutdown = *lib.get(b"nvmlShutdown\0")?;
                let count = *lib.get(b"nvmlDeviceGetCount_v2\0")?;
                let by_index = *lib.get(b"nvmlDeviceGetHandleByIndex_v2\0")?;
                let name = *lib.get(b"nvmlDeviceGetName\0")?;
                let num_fans = *lib.get(b"nvmlDeviceGetNumFans\0")?;
                let min_max = *lib.get(b"nvmlDeviceGetMinMaxFanSpeed\0")?;
                let speed = *lib.get(b"nvmlDeviceGetFanSpeed_v2\0")?;
                let target = lib.get(b"nvmlDeviceGetTargetFanSpeed\0").ok().map(|f| *f);
                let policy = lib.get(b"nvmlDeviceGetFanControlPolicy_v2\0").ok().map(|f| *f);
                let version = lib.get(b"nvmlSystemGetDriverVersion\0").ok().map(|f| *f);
                let set_speed = *lib.get(b"nvmlDeviceSetFanSpeed_v2\0")?;
                let set_default = *lib.get(b"nvmlDeviceSetDefaultFanSpeed_v2\0")?;
                let rpm = lib.get(b"nvmlDeviceGetFanSpeedRPM\0").ok().map(|f| *f);
                let code = init();
                if code != 0 {
                    // `lib` drops cleanly here without calling `nvmlShutdown`.
                    bail!(nvml_error(code, "nvmlInit"));
                }
                Ok(Api {
                    _lib: lib,
                    shutdown,
                    count,
                    by_index,
                    name,
                    num_fans,
                    min_max,
                    speed,
                    target,
                    policy,
                    version,
                    set_speed,
                    set_default,
                    rpm,
                })
            }
        }

        fn device(&self, index: u32) -> Result<Dev> {
            let mut dev = std::ptr::null_mut();
            let code = unsafe { (self.by_index)(index, &mut dev) };
            if code != 0 {
                bail!(nvml_error(code, "nvmlDeviceGetHandleByIndex"));
            }
            Ok(dev)
        }

        fn fans(&self, dev: Dev) -> u32 {
            let mut n = 0;
            if unsafe { (self.num_fans)(dev, &mut n) } == 0 {
                n
            } else {
                0
            }
        }
    }

    /// Each start of NVML ends with its own shutdown, before the library goes.
    impl Drop for Api {
        fn drop(&mut self) {
            unsafe { (self.shutdown)() };
        }
    }

    /// The fans this process has set and not given back yet.
    static TAKEN: AtomicUsize = AtomicUsize::new(0);
    // Keep the marker if one card failed to release while another was active.
    static RECOVERY_PENDING: AtomicBool = AtomicBool::new(false);

    /// There while camless may have left a fan at a duty: a camless that was killed
    /// or crashed has no Drop to give the fans back, and the card keeps a duty NVML
    /// set. The next one gives every fan back to the card first.
    ///
    /// It is in one place whatever config the service runs, so that the next camless
    /// finds it: with the installed service's own files, and else in `%APPDATA%\camless`.
    fn marker() -> PathBuf {
        crate::state::own().map_or_else(old_marker, |own| own.join("taken-gpu-fans"))
    }

    /// Where a camless from before 0.6.0-beta.7 left it, and where one outside
    /// Program Files still does.
    fn old_marker() -> PathBuf {
        camless_core::config::app_config_dir().join("camless").join("taken-gpu-fans")
    }

    /// Gives every fan of every card back to its curve after a camless that did not,
    /// whatever the settings say now. When the installed service runs elevated from
    /// Program Files, it checks and removes only its own marker there, never one in
    /// the user-writable `%APPDATA%` folder.
    pub fn hand_back_abandoned() {
        let m = marker();
        if TAKEN.load(Ordering::SeqCst) > 0 || !m.exists() {
            return;
        }
        let Ok(api) = Api::open() else { return };
        let mut count = 0;
        if unsafe { (api.count)(&mut count) } != 0 {
            return;
        }
        let mut all = true;
        for i in 0..count {
            let Ok(dev) = api.device(i) else {
                all = false;
                continue;
            };
            let mut fans = 0;
            if unsafe { (api.num_fans)(dev, &mut fans) } != 0 {
                all = false;
                continue;
            }
            for f in 0..fans {
                all &= unsafe { (api.set_default)(dev, f) } == 0;
            }
        }
        if all {
            RECOVERY_PENDING.store(false, Ordering::SeqCst);
            let _ = std::fs::remove_file(&m);
        }
    }

    /// Cached NVIDIA cards with fans: `(probed_at, [(id, nvml index)])`. Cached for
    /// [`PROBE_TTL`] so 5 s scans do not load, initialize and shut down `nvml.dll` on
    /// every tick, while still picking up newly added cards periodically and re-probing
    /// immediately if a live card stops answering.
    const PROBE_TTL: std::time::Duration = std::time::Duration::from_secs(60);
    static PROBED: Mutex<Option<(std::time::Instant, Vec<(String, CString)>)>> = Mutex::new(None);

    /// Every NVIDIA card with a fan, by NVML's index.
    pub fn found() -> Vec<Found> {
        if let Some((at, cached)) = PROBED.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            if at.elapsed() < PROBE_TTL {
                return cached.iter().map(|(id, path)| Found { model: &MODEL, id: id.clone(), path: path.clone() }).collect();
            }
        }
        // Only cache a complete, successful probe so a transient NVML startup
        // failure or partial device lookup is retried on the next scan.
        let Some((probed, complete)) = probe() else {
            return Vec::new();
        };
        let out = probed.iter().map(|(id, path)| Found { model: &MODEL, id: id.clone(), path: path.clone() }).collect();
        if complete {
            *PROBED.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), probed));
        }
        out
    }

    fn probe() -> Option<(Vec<(String, CString)>, bool)> {
        let api = Api::open().ok()?;
        let mut count = 0;
        if unsafe { (api.count)(&mut count) } != 0 {
            return None;
        }
        let mut out = Vec::new();
        let mut complete = true;
        for i in 0..count {
            let Ok(dev) = api.device(i) else {
                complete = false;
                continue;
            };
            if api.fans(dev) == 0 {
                continue;
            }
            let id = if out.is_empty() { MODEL.slug.to_string() } else { format!("{}#{}", MODEL.slug, out.len() + 1) };
            out.push((id, CString::new(i.to_string()).unwrap_or_default()));
        }
        Some((out, complete))
    }

    /// Fans NVML would not let camless set, by card and fan, with why: left out when
    /// the card is opened again, rather than closing it over and over.
    static REFUSED: Mutex<Option<HashMap<(u32, u32), String>>> = Mutex::new(None);

    pub struct Nvidia {
        api: Api,
        dev: Dev,
        index: u32,
        name: String,
        version: Option<String>,
        /// NVML's fan numbers camless can set, with their ids.
        fans: Vec<(u32, &'static str)>,
        min: u8,
        max: u8,
        /// The fans camless set, which go back to the card's curve.
        taken: Vec<bool>,
    }

    impl Nvidia {
        pub fn open(found: &Found) -> Result<Nvidia> {
            let index: u32 = found.path.to_str().ok().and_then(|s| s.parse().ok()).context("no GPU index")?;
            let api = Api::open()?;
            let dev = match api.device(index) {
                Ok(dev) => dev,
                Err(e) => {
                    *PROBED.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    return Err(e);
                }
            };
            let n = api.fans(dev);
            if n == 0 {
                bail!("the card reports no fans");
            }
            let mut buf = [0u8; 96];
            let name = if unsafe { (api.name)(dev, buf.as_mut_ptr(), buf.len() as u32) } == 0 {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..len]).into_owned()
            } else {
                "NVIDIA GPU".to_string()
            };
            let version = api.version.and_then(|get| {
                let mut buf = [0u8; 96];
                (unsafe { get(buf.as_mut_ptr(), buf.len() as u32) } == 0)
                    .then(|| String::from_utf8_lossy(&buf[..buf.iter().position(|&b| b == 0).unwrap_or(buf.len())]).into_owned())
            });
            let (mut min, mut max) = (0u32, 100u32);
            if unsafe { (api.min_max)(dev, &mut min, &mut max) } != 0 {
                (min, max) = (0, 100);
            }
            let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default();
            let fans: Vec<(u32, &'static str)> =
                (0..n).filter(|f| !refused.contains_key(&(index, *f))).map(|f| (f, static_id(&format!("fan{}", f + 1)))).collect();
            if fans.is_empty() {
                let why = refused.get(&(index, 0)).cloned().unwrap_or_default();
                bail!("{why}");
            }
            let taken = vec![false; fans.len()];
            let (min, max) = (min.min(100) as u8, max.clamp(1, 100) as u8);
            let min = min.min(max);
            Ok(Nvidia { api, dev, index, name, version, fans, min, max, taken })
        }
    }

    impl Card for Nvidia {
        fn describe(&self) -> Device {
            Device {
                name: self.name.clone(),
                notes: self.version.iter().map(|v| format!("NVIDIA driver {v}")).collect(),
                verified: false,
                experimental: MODEL.is_experimental(),
                fans: self
                    .fans
                    .iter()
                    .map(|(f, id)| FanChannel {
                        id: id.to_string(),
                        name: format!("Fan {}", f + 1),
                        min_duty: self.min,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            }
        }

        fn max(&self) -> u8 {
            self.max
        }

        fn read(&self, i: usize) -> Result<Sample> {
            let f = self.fans[i].0;
            let query = |get: GetFan| {
                let mut value = 0;
                let code = unsafe { get(self.dev, f, &mut value) };
                if code == 0 {
                    Ok(value)
                } else {
                    Err(code)
                }
            };
            let speed = query(self.api.speed).map_err(|c| {
                *PROBED.lock().unwrap_or_else(|e| e.into_inner()) = None;
                anyhow::anyhow!(nvml_error(c, "nvmlDeviceGetFanSpeed_v2"))
            })?;
            let target = self.api.target.and_then(|get| query(get).ok()).map(|v| v.min(100) as u8);
            let manual = match self.api.policy.and_then(|get| query(get).ok()) {
                Some(0) => Some(false),
                Some(1) => Some(true),
                _ => None,
            };
            let rpm = self.api.rpm.and_then(|get| {
                let mut info = FanSpeedInfo { version: std::mem::size_of::<FanSpeedInfo>() as u32 | 1 << 24, fan: f, speed: 0 };
                (unsafe { get(self.dev, &mut info) } == 0).then(|| info.speed.min(u16::MAX as u32) as u16)
            });
            Ok(Sample { fan: FanReading { rpm, duty: Some(speed.min(100) as u8), connected: None }, manual, target })
        }

        fn set(&mut self, i: usize, duty: u8) -> Result<()> {
            let newly_taken = !self.taken[i];
            let had_marker = newly_taken && marker().exists();
            if newly_taken {
                // Written down before the call so a crash mid-call still hands
                // the fan back on the next start.
                let m = marker();
                if let Some(dir) = m.parent() {
                    std::fs::create_dir_all(dir).with_context(|| format!("writing {}", m.display()))?;
                }
                std::fs::write(&m, "").with_context(|| format!("writing {}", m.display()))?;
                self.taken[i] = true;
                TAKEN.fetch_add(1, Ordering::SeqCst);
            }
            let code = unsafe { (self.api.set_speed)(self.dev, self.fans[i].0, u32::from(duty)) };
            if code != 0 {
                let why = nvml_error(code, "nvmlDeviceSetFanSpeed_v2");
                // The fan, or every fan without administrator rights, is left out
                // until the service starts again, rather than taken over and over.
                let mut guard = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
                let refused = guard.get_or_insert_with(HashMap::new);
                let all: Vec<u32> = if code == 4 { self.fans.iter().map(|(f, _)| *f).collect() } else { vec![self.fans[i].0] };
                for f in all {
                    refused.insert((self.index, f), why.clone());
                }
                drop(guard);
                // Codes 3 (NOT_SUPPORTED) and 4 (NO_PERMISSION) mean NVML never
                // switched the fan to manual. For any other error, restore default
                // before clearing ownership, and never delete a pre-existing crash
                // marker that may cover another card.
                if newly_taken && (code == 3 || code == 4) {
                    self.taken[i] = false;
                    if TAKEN.fetch_sub(1, Ordering::SeqCst) == 1 && !had_marker && !RECOVERY_PENDING.load(Ordering::SeqCst) {
                        let _ = std::fs::remove_file(marker());
                    }
                } else {
                    if had_marker {
                        RECOVERY_PENDING.store(true, Ordering::SeqCst);
                    }
                    let _ = self.reset(i);
                }
                bail!(why);
            }
            Ok(())
        }

        fn reset(&mut self, i: usize) -> Result<()> {
            if !self.taken[i] {
                return Ok(());
            }
            let code = unsafe { (self.api.set_default)(self.dev, self.fans[i].0) };
            if code != 0 {
                bail!(nvml_error(code, "nvmlDeviceSetDefaultFanSpeed_v2"));
            }
            self.taken[i] = false;
            if TAKEN.fetch_sub(1, Ordering::SeqCst) == 1 && !RECOVERY_PENDING.load(Ordering::SeqCst) {
                let _ = std::fs::remove_file(marker());
            }
            Ok(())
        }
    }

    impl Drop for Nvidia {
        fn drop(&mut self) {
            for i in 0..self.taken.len() {
                if self.reset(i).is_err() {
                    RECOVERY_PENDING.store(true, Ordering::SeqCst);
                    TAKEN.fetch_sub(1, Ordering::SeqCst);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amd_needs_read_write_and_a_valid_range() {
        assert!(amd_supported(3, 30, 100));
        assert!(amd_supported(7, 0, 95));
        for (flags, low, high) in [(0, 20, 100), (5, 20, 100), (6, 20, 100), (3, -1, 100), (3, 40, 40), (3, 60, 101)] {
            assert!(!amd_supported(flags, low, high));
        }
    }

    #[test]
    fn nvml_errors_say_what_to_do() {
        assert!(nvml_error(4, "set").contains("administrator"));
        assert!(nvml_error(3, "set").contains("NOT_SUPPORTED"));
        assert_eq!(nvml_error(999, "set"), "set failed with NVML error 999");
    }
}
