//! Host sensors without CAM: GPU through NVML, other cards through amdgpu on Linux
//! and on Windows through what Windows keeps for Task Manager;
//! CPU temperature and power through PawnIO on Windows, the one LibreHardwareMonitor
//! and FanControl already install, and through hwmon and RAPL on Linux; CPU load and
//! memory from the system. [`os`] holds what differs.

use anyhow::{bail, Result};
use camless_core::status::{PowerSource, Sensor, Unit};
use libloading::Library;
use serde::Serialize;
use std::ffi::c_void;

#[cfg(target_os = "linux")]
#[path = "sensors/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "sensors/windows.rs"]
mod os;
#[cfg(windows)]
pub(crate) use os::Adl;
#[cfg(windows)]
pub use os::{cpu_maker, nvml as nvml_library, pawnio_lib_path, pawnio_module_file, reg_dword, reg_string};
pub use os::{cpu_name, NO_CPU_TEMP};
#[cfg(windows)]
pub use os::{IsaBus, LpcIo, LPC_MODULE_FILE};

/// Maximum size of a signed PawnIO module file (1 MiB).
#[cfg(any(windows, test))]
const MAX_PAWNIO_MODULE: u64 = 1 << 20;

/// Whether `path` starts with a UNC or Win32 device prefix (`\\...`, `//...`, etc.).
#[cfg(any(windows, test))]
pub fn is_unc_or_device_path(path: &std::path::Path) -> bool {
    camless_core::config::is_unc_or_device_path(path)
}

/// Where camless reads the signed PawnIO module from: the config's path, or the
/// module for this CPU next to camless.exe. The installed service, running as
/// administrator from Program Files, ignores `configured` and reads only next to
/// `camless.exe`, where only administrators write.
#[cfg(windows)]
pub fn pawnio_module_path(configured: Option<&std::path::PathBuf>) -> std::path::PathBuf {
    let configured = if crate::state::own().is_some() { None } else { configured };
    configured.cloned().unwrap_or_else(|| {
        let file = pawnio_module_file();
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(file)))
            .unwrap_or_else(|| file.into())
    })
}

/// Whether a PawnIO module exists at `path` as a plain local file within
/// [`MAX_PAWNIO_MODULE`], without touching network/device paths or following links.
#[cfg(windows)]
pub fn pawnio_module_present(path: &std::path::Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    if camless_core::config::check_no_link_ancestors(path).is_err() {
        return false;
    }
    std::fs::symlink_metadata(path).is_ok_and(|m| {
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 && m.is_file() && m.len() <= MAX_PAWNIO_MODULE
    })
}

/// Reads a signed PawnIO module safely: rejects UNC/device paths and symlinks/reparse
/// points (including ancestors and races on Windows), and caps reads at [`MAX_PAWNIO_MODULE`].
#[cfg(any(windows, test))]
fn read_pawnio_module(path: &std::path::Path) -> std::result::Result<Vec<u8>, String> {
    use std::io::Read;
    if is_unc_or_device_path(path) {
        return Err(format!("{}: network and device paths are not allowed", path.display()));
    }
    #[cfg(windows)]
    let (file, len) = {
        let file = camless_core::config::open_plain_local_file(path)
            .map_err(|e| format!("{}: {e:#}", path.display()))?;
        let meta = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
        (file, meta.len())
    };
    #[cfg(unix)]
    let (file, len) = {
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let meta = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
        if !meta.file_type().is_file() {
            return Err(format!("{}: must be a regular file", path.display()));
        }
        (file, meta.len())
    };
    #[cfg(not(any(windows, unix)))]
    let (file, len) = {
        let sym = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if sym.file_type().is_symlink() || !sym.file_type().is_file() {
            return Err(format!("{}: must be a regular file, not a link", path.display()));
        }
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        (file, sym.len())
    };
    if len > MAX_PAWNIO_MODULE {
        return Err(format!("{}: larger than {MAX_PAWNIO_MODULE} bytes", path.display()));
    }
    let mut buf = Vec::new();
    file.take(MAX_PAWNIO_MODULE + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_PAWNIO_MODULE {
        return Err(format!("{}: larger than {MAX_PAWNIO_MODULE} bytes", path.display()));
    }
    Ok(buf)
}

/// The signed PawnIO module's bytes, or why there are none.
#[cfg(windows)]
pub fn pawnio_module(configured: Option<&std::path::PathBuf>) -> std::result::Result<Vec<u8>, String> {
    read_pawnio_module(&pawnio_module_path(configured))
}

/// The signed `LpcIO` module's bytes, read next to camless.exe, where only
/// administrators write, or why there are none.
#[cfg(windows)]
pub fn lpc_module() -> std::result::Result<Vec<u8>, String> {
    if !lpc_module_present() {
        return Err(format!("{LPC_MODULE_FILE} is not next to camless.exe"));
    }
    read_pawnio_module(&lpc_module_path())
}

/// Whether `LpcIO.bin` is next to camless.exe. Putting it there is how the board's
/// fan speeds are asked for: without it camless touches no Super I/O port.
#[cfg(windows)]
pub fn lpc_module_present() -> bool {
    pawnio_module_present(&lpc_module_path())
}

#[cfg(windows)]
fn lpc_module_path() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(LPC_MODULE_FILE)))
        .unwrap_or_else(|| LPC_MODULE_FILE.into())
}

/// The motherboard's maker and model, as its firmware names them.
#[cfg(windows)]
pub fn board_name() -> Option<String> {
    const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
    let parts: Vec<String> = ["BaseBoardManufacturer", "BaseBoardProduct"]
        .iter()
        .filter_map(|v| reg_string(BIOS, v))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// PawnIO is Windows only; Linux reads CPU temperature from hwmon.
#[cfg(not(windows))]
pub fn pawnio_module(_configured: Option<&std::path::PathBuf>) -> std::result::Result<Vec<u8>, String> {
    Err("PawnIO is for Windows".into())
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Readings {
    pub cpu_temp_c: Option<f32>,
    pub cpu_load_pct: Option<f32>,
    pub cpu_power_w: Option<f32>,
    /// How fast the CPU runs now, averaged over its cores.
    pub cpu_mhz: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub gpu_load_pct: Option<f32>,
    pub gpu_power_w: Option<f32>,
    pub ram_used_pct: Option<f32>,
    pub ram_used_gb: Option<f32>,
    pub ram_total_gb: Option<f32>,
}

/// The CPU's speed, shown and recorded but never followed by a curve: it jumps with
/// every burst of load and says little about heat.
pub const CPU_CLOCK: &str = "cpu.clock";

impl Readings {
    /// Host sensors by the ids curves use. CPU temperature is listed even without a
    /// reading, so a curve can name it before PawnIO is set up. The CPU's speed is only
    /// listed with one: not every PC has it.
    pub fn list(&self, gpu: bool) -> Vec<Sensor> {
        let s = |id: &str, name: &str, unit, value| Sensor { id: id.into(), name: name.into(), unit, value };
        let mut out = vec![
            s("cpu.temp", "CPU temperature", Unit::Celsius, self.cpu_temp_c),
            s("cpu.load", "CPU load", Unit::Percent, self.cpu_load_pct),
            s("cpu.power", "CPU power", Unit::Watt, self.cpu_power_w),
        ];
        if self.cpu_mhz.is_some() {
            out.push(s(CPU_CLOCK, "CPU speed", Unit::Megahertz, self.cpu_mhz));
        }
        if gpu {
            out.extend([
                s("gpu.temp", "GPU temperature", Unit::Celsius, self.gpu_temp_c),
                s("gpu.load", "GPU load", Unit::Percent, self.gpu_load_pct),
                s("gpu.power", "GPU power", Unit::Watt, self.gpu_power_w),
            ]);
        }
        out.push(s("ram.load", "Memory in use", Unit::Percent, self.ram_used_pct));
        out
    }
}

/// The GPU the `gpu.*` sensors read.
enum Gpu {
    Nvidia(Nvml),
    #[cfg(target_os = "linux")]
    Amd(os::AmdGpu),
    /// Any card NVML does not read, AMD's and Intel's: temperature and load, no power.
    #[cfg(windows)]
    Wddm(os::WddmGpu),
}

impl Gpu {
    fn open() -> Result<Gpu> {
        let nvml = match Nvml::open() {
            Ok(n) => return Ok(Gpu::Nvidia(n)),
            Err(e) => e,
        };
        #[cfg(target_os = "linux")]
        return os::AmdGpu::open().map(Gpu::Amd).map_err(|amd| anyhow::anyhow!("{nvml:#}; {amd:#}"));
        #[cfg(windows)]
        return os::WddmGpu::open().map(Gpu::Wddm).map_err(|wddm| anyhow::anyhow!("{nvml:#}; {wddm:#}"));
    }

    fn name(&self) -> Option<String> {
        match self {
            Gpu::Nvidia(n) => n.name().ok(),
            #[cfg(target_os = "linux")]
            Gpu::Amd(a) => Some(a.name.clone()),
            #[cfg(windows)]
            Gpu::Wddm(w) => Some(w.name.clone()),
        }
    }

    fn read(&mut self, r: &mut Readings) {
        match self {
            Gpu::Nvidia(n) => {
                r.gpu_temp_c = n.temperature().ok();
                r.gpu_load_pct = n.utilization().ok();
                r.gpu_power_w = n.power_w().ok();
            }
            #[cfg(target_os = "linux")]
            Gpu::Amd(a) => {
                r.gpu_temp_c = a.temperature();
                r.gpu_load_pct = a.utilization();
                r.gpu_power_w = a.power_w();
            }
            #[cfg(windows)]
            Gpu::Wddm(w) => {
                r.gpu_temp_c = w.temperature();
                r.gpu_load_pct = w.utilization();
                r.gpu_power_w = w.power_w();
            }
        }
    }
}

pub struct Sensors {
    pub cpu_name: String,
    pub gpu_name: Option<String>,
    /// Why CPU temperature and power are off, when they are.
    pub cpu_error: Option<String>,
    /// Why there is no GPU to read, when there is none.
    pub gpu_error: Option<String>,
    /// Why a GPU that is read has no power, when that is known.
    pub gpu_power_error: Option<String>,
    gpu: Option<Gpu>,
    cpu: Option<os::Cpu>,
    clock: Option<os::CpuClock>,
    times: Option<(u64, u64)>,
}

impl Sensors {
    #[cfg(windows)]
    pub fn wddm_pci(&self) -> Option<[u32; 3]> {
        match &self.gpu {
            Some(Gpu::Wddm(card)) => card.pci(),
            _ => None,
        }
    }

    /// `pawnio_module` is the signed `IntelMSR.bin` or `AMDFamily17.bin`, or why it
    /// could not be read; without it, or without admin rights, CPU temperature and
    /// power are absent on Windows. Linux reads hwmon, which needs neither.
    pub fn open(pawnio_module: std::result::Result<Vec<u8>, String>) -> Sensors {
        let (gpu, gpu_error) = match Gpu::open() {
            Ok(gpu) => (Some(gpu), None),
            Err(e) => {
                eprintln!("gpu sensors off: {e:#}");
                (None, Some(format!("{e:#}")))
            }
        };
        let (cpu, cpu_error) = match os::cpu(pawnio_module) {
            Ok(cpu) => (Some(cpu), None),
            Err(e) => {
                eprintln!("cpu temperature off: {e}");
                (None, Some(e))
            }
        };
        let gpu_name = gpu.as_ref().and_then(Gpu::name);
        let gpu_power_error = match &gpu {
            #[cfg(windows)]
            Some(Gpu::Wddm(w)) => w.power_error.clone(),
            _ => None,
        };
        Sensors { cpu_name: os::cpu_name().unwrap_or_else(|| "CPU".into()), gpu_name, cpu_error, gpu_error, gpu_power_error, gpu, cpu, clock: os::CpuClock::open(), times: None }
    }

    /// Each way the GPU's power is read, where there is more than one.
    pub fn gpu_power_sources(&self) -> Vec<PowerSource> {
        match &self.gpu {
            #[cfg(windows)]
            Some(Gpu::Wddm(w)) => w.power_sources(),
            _ => Vec::new(),
        }
    }

    /// Opens CPU temperature again, after what it needs was installed. Keeps it if it
    /// already reads.
    pub fn retry_cpu(&mut self, pawnio_module: std::result::Result<Vec<u8>, String>) -> bool {
        if self.cpu.is_some() {
            return true;
        }
        match os::cpu(pawnio_module) {
            Ok(cpu) => {
                self.cpu = Some(cpu);
                self.cpu_error = None;
                true
            }
            Err(e) => {
                self.cpu_error = Some(e);
                false
            }
        }
    }

    pub fn has_cpu_temp(&self) -> bool {
        self.cpu.is_some()
    }

    pub fn read(&mut self) -> Readings {
        let mut r = Readings::default();
        if let Some(g) = &mut self.gpu {
            g.read(&mut r);
        }
        if let Some(c) = &mut self.cpu {
            r.cpu_temp_c = c.temperature().ok();
            r.cpu_power_w = c.package_power_w();
        }
        r.cpu_load_pct = self.cpu_load();
        r.cpu_mhz = self.clock.as_mut().and_then(os::CpuClock::mhz);
        if let Some((total, used, pct)) = os::memory() {
            let gb = |b: u64| b as f32 / (1u64 << 30) as f32;
            r.ram_total_gb = Some(gb(total));
            r.ram_used_gb = Some(gb(used));
            r.ram_used_pct = Some(pct);
        }
        r
    }

    fn cpu_load(&mut self) -> Option<f32> {
        let (idle, busy_and_idle) = os::cpu_times()?;
        let prev = self.times.replace((idle, busy_and_idle));
        let (pi, pt) = prev?;
        let total = busy_and_idle.checked_sub(pt)?;
        (total > 0).then(|| 100.0 * (1.0 - idle.saturating_sub(pi) as f32 / total as f32))
    }
}

type NvmlDevice = *mut c_void;

struct Nvml {
    _lib: Library,
    device: NvmlDevice,
    get_temperature: unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> i32,
    get_utilization: unsafe extern "C" fn(NvmlDevice, *mut [u32; 2]) -> i32,
    get_power: unsafe extern "C" fn(NvmlDevice, *mut u32) -> i32,
    get_name: unsafe extern "C" fn(NvmlDevice, *mut u8, u32) -> i32,
}

// The device handle is an opaque pointer that NVML allows using from any thread.
unsafe impl Send for Nvml {}

fn nvml_ok(code: i32, what: &str) -> Result<()> {
    if code != 0 {
        bail!("{what} failed with NVML error {code}");
    }
    Ok(())
}

impl Nvml {
    fn open() -> Result<Nvml> {
        unsafe {
            let lib = os::nvml()?;
            let init: unsafe extern "C" fn() -> i32 = *lib.get(b"nvmlInit_v2\0")?;
            nvml_ok(init(), "nvmlInit")?;
            let by_index: unsafe extern "C" fn(u32, *mut NvmlDevice) -> i32 =
                *lib.get(b"nvmlDeviceGetHandleByIndex_v2\0")?;
            let mut device = std::ptr::null_mut();
            nvml_ok(by_index(0, &mut device), "nvmlDeviceGetHandleByIndex")?;
            Ok(Nvml {
                get_temperature: *lib.get(b"nvmlDeviceGetTemperature\0")?,
                get_utilization: *lib.get(b"nvmlDeviceGetUtilizationRates\0")?,
                get_power: *lib.get(b"nvmlDeviceGetPowerUsage\0")?,
                get_name: *lib.get(b"nvmlDeviceGetName\0")?,
                device,
                _lib: lib,
            })
        }
    }

    fn name(&self) -> Result<String> {
        let mut buf = [0u8; 96];
        nvml_ok(unsafe { (self.get_name)(self.device, buf.as_mut_ptr(), buf.len() as u32) }, "name")?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Ok(String::from_utf8_lossy(&buf[..len]).into_owned())
    }

    fn temperature(&self) -> Result<f32> {
        let mut t = 0;
        nvml_ok(unsafe { (self.get_temperature)(self.device, 0, &mut t) }, "temperature")?;
        Ok(t as f32)
    }

    fn utilization(&self) -> Result<f32> {
        let mut u = [0u32; 2];
        nvml_ok(unsafe { (self.get_utilization)(self.device, &mut u) }, "utilization")?;
        Ok(u[0] as f32)
    }

    fn power_w(&self) -> Result<f32> {
        let mut mw = 0;
        nvml_ok(unsafe { (self.get_power)(self.device, &mut mw) }, "power")?;
        Ok(mw as f32 / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn cpu_speed_is_listed_only_with_a_reading() {
        let mut r = Readings::default();
        assert!(r.list(true).iter().all(|s| s.id != CPU_CLOCK));
        r.cpu_mhz = Some(4849.6);
        let clock = r.list(false).into_iter().find(|s| s.id == CPU_CLOCK).unwrap();
        assert_eq!((clock.unit, clock.value), (Unit::Megahertz, Some(4849.6)));
    }

    #[test]
    fn pawnio_module_rejects_unc_and_device_paths() {
        for bad in [
            r"\\attacker\share\IntelMSR.bin",
            "//attacker/share/IntelMSR.bin",
            r"\\?\C:\IntelMSR.bin",
            r"\\.\pipe\camless",
            r"\/attacker\share\IntelMSR.bin",
        ] {
            assert!(is_unc_or_device_path(Path::new(bad)), "{bad}");
            let err = read_pawnio_module(Path::new(bad)).unwrap_err();
            assert!(err.contains("network and device paths"), "{bad}: {err}");
        }
        assert!(!is_unc_or_device_path(Path::new(r"C:\Program Files\camless\IntelMSR.bin")));
        assert!(!is_unc_or_device_path(Path::new("/tmp/IntelMSR.bin")));
    }

    #[test]
    fn pawnio_module_caps_file_size_and_rejects_links() {
        let dir = std::env::temp_dir().join(format!("camless-pawnio-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ok_file = dir.join("ok.bin");
        std::fs::write(&ok_file, b"pawnio-bytes").unwrap();
        assert_eq!(read_pawnio_module(&ok_file).unwrap(), b"pawnio-bytes");

        let big_file = dir.join("big.bin");
        std::fs::write(&big_file, vec![0u8; MAX_PAWNIO_MODULE as usize + 1]).unwrap();
        assert!(read_pawnio_module(&big_file).unwrap_err().contains("larger than"));
        #[cfg(windows)]
        {
            assert!(pawnio_module_present(&ok_file));
            assert!(!pawnio_module_present(&big_file));
            let link_dir = dir.join("junc");
            let target_dir = dir.join("real");
            std::fs::create_dir_all(&target_dir).unwrap();
            std::fs::write(target_dir.join("IntelMSR.bin"), b"pawnio-bytes").unwrap();
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link_dir)
                .arg(&target_dir)
                .status()
                .unwrap();
            assert!(status.success(), "mklink /J failed");
            assert!(!pawnio_module_present(&link_dir.join("IntelMSR.bin")));
            assert!(read_pawnio_module(&link_dir.join("IntelMSR.bin")).is_err());
            let _ = std::fs::remove_dir(&link_dir);
        }

        #[cfg(unix)]
        {
            let link = dir.join("link.bin");
            std::os::unix::fs::symlink(&ok_file, &link).unwrap();
            assert!(read_pawnio_module(&link).is_err());
        }

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
