//! Windows Radeon fans. ADL SDK, overdrive5.h, adl_structures.h and
//! adl_defines.h. Use only a direct percentage controller with its own reset.
//! No Adrenalin tuning table or GPU-wide settings are written.
use super::control::{Card, Sample};
use super::MODEL;
use crate::drivers::{FanReading, Found};
use crate::sensors::Adl;
use anyhow::{bail, Context, Result};
use camless_core::status::{Device, FanChannel};
use std::ffi::{c_void, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

#[repr(C)]
#[derive(Default)]
struct Info {
    size: i32,
    flags: i32,
    min: i32,
    max: i32,
    min_rpm: i32,
    max_rpm: i32,
}

#[repr(C)]
#[derive(Default)]
struct Value {
    size: i32,
    kind: i32,
    speed: i32,
    flags: i32,
}

const PERCENT: i32 = 1;
const RPM: i32 = 2;
const USER_DEFINED: i32 = 1;
const RPM_READ: i32 = 4;
type Speed = unsafe extern "C" fn(*mut c_void, i32, i32, *mut Value) -> i32;
type DefaultSpeed = unsafe extern "C" fn(*mut c_void, i32, i32) -> i32;

pub(super) struct Amd {
    adl: Adl,
    index: i32,
    name: String,
    pci: [u32; 3],
    info: Info,
    get: Speed,
    set: Speed,
    reset: DefaultSpeed,
    taken: bool,
}

static TAKEN: AtomicBool = AtomicBool::new(false);
static REFUSED: AtomicBool = AtomicBool::new(false);

fn marker() -> PathBuf {
    crate::state::own().map_or_else(|| camless_core::config::app_config_dir().join("camless"), PathBuf::from).join("taken-amd-fan")
}

pub(super) fn hand_back_abandoned() {
    if TAKEN.load(Ordering::SeqCst) {
        return;
    }
    let Ok(data) = std::fs::read(marker()) else { return };
    let Ok(pci) = serde_json::from_slice::<[u32; 3]>(&data) else { return };
    if let Ok(mut card) = Amd::at(pci) {
        card.taken = true;
        let _ = card.reset(0);
    }
}

// Use the PCI address that supplies gpu.temp. Never inherit gpu/fan1 from a
// previously installed NVIDIA card. ADL may list one GPU per display output.
pub(super) fn found(pci: [u32; 3]) -> Option<Found> {
    let card = Amd::at(pci).ok()?;
    card.read(0).ok()?;
    let [bus, device, function] = pci;
    let id = format!("gpu-amd-{bus}-{device}-{function}");
    Some(Found { model: &MODEL, id, path: CString::new(serde_json::to_vec(&pci).ok()?).ok()? })
}

impl Amd {
    pub fn open(found: &Found) -> Result<Self> {
        if REFUSED.load(Ordering::SeqCst) {
            bail!("AMD fan control failed. Check Adrenalin and restart the service.");
        }
        Self::at(serde_json::from_slice(found.path.as_bytes())?)
    }

    fn at(pci: [u32; 3]) -> Result<Self> {
        let (adl, list) = Adl::open()?;
        let (query, get, set, reset) = unsafe {
            type Query = unsafe extern "C" fn(*mut c_void, i32, i32, *mut Info) -> i32;
            (
                *adl.lib.get::<Query>(b"ADL2_Overdrive5_FanSpeedInfo_Get\0")?,
                *adl.lib.get::<Speed>(b"ADL2_Overdrive5_FanSpeed_Get\0")?,
                *adl.lib.get::<Speed>(b"ADL2_Overdrive5_FanSpeed_Set\0")?,
                *adl.lib.get::<DefaultSpeed>(b"ADL2_Overdrive5_FanSpeedToDefault_Set\0")?,
            )
        };
        for a in list {
            if a.vendor != 1002 || a.present == 0 || [a.bus as u32, a.device as u32, a.function as u32] != pci {
                continue;
            }
            let mut info = Info { size: size_of::<Info>() as i32, ..Default::default() };
            if unsafe { query(adl.context, a.index, 0, &mut info) } != 0 || !super::amd_supported(info.flags, info.min, info.max) {
                continue;
            }
            let end = a.name.iter().position(|&b| b == 0).unwrap_or(a.name.len());
            let name = String::from_utf8_lossy(&a.name[..end]).trim().to_owned();
            return Ok(Self { adl, index: a.index, name, pci, info, get, set, reset, taken: false });
        }
        bail!("AMD driver has no direct fan control for this GPU")
    }

    fn speed(&self, kind: i32) -> Result<Value> {
        let mut v = Value { size: size_of::<Value>() as i32, kind, ..Default::default() };
        let code = unsafe { (self.get)(self.adl.context, self.index, 0, &mut v) };
        if code != 0 || v.kind != kind || v.speed < 0 {
            bail!("ADL2_Overdrive5_FanSpeed_Get failed ({code})");
        }
        Ok(v)
    }
}

impl Card for Amd {
    fn describe(&self) -> Device {
        Device {
            name: self.name.clone(),
            experimental: true,
            fans: vec![FanChannel { id: "fan1".into(), name: "GPU fans".into(), min_duty: self.info.min as u8, ..Default::default() }],
            notes: vec!["AMD ADL2 Overdrive5, shared fan control".into()],
            ..Default::default()
        }
    }

    fn max(&self) -> u8 {
        self.info.max as u8
    }

    fn read(&self, _: usize) -> Result<Sample> {
        let percent = self.speed(PERCENT)?;
        if percent.speed > 100 {
            bail!("AMD fan percentage above 100");
        }
        let rpm = if self.info.flags & RPM_READ != 0 { self.speed(RPM).ok().and_then(|v| u16::try_from(v.speed).ok()) } else { None };
        Ok(Sample {
            fan: FanReading { rpm, duty: Some(percent.speed as u8), connected: None },
            // Some drivers return no flags even after a successful manual set.
            manual: (percent.flags & USER_DEFINED != 0).then_some(true),
            target: None,
        })
    }

    fn set(&mut self, _: usize, duty: u8) -> Result<()> {
        if !self.taken {
            if self.speed(PERCENT)?.flags & USER_DEFINED != 0 {
                bail!("AMD GPU fan is already under manual control");
            }
            let path = marker();
            std::fs::create_dir_all(path.parent().context("missing AMD recovery folder")?)?;
            let mut file = std::fs::File::create_new(&path)?;
            use std::io::Write;
            let data = serde_json::to_vec(&self.pci)?;
            if let Err(e) = file.write_all(&data).and_then(|_| file.sync_all()) {
                drop(file);
                let _ = std::fs::remove_file(&path);
                return Err(e.into());
            }
            self.taken = true;
            TAKEN.store(true, Ordering::SeqCst);
        }
        let mut v = Value { size: size_of::<Value>() as i32, kind: PERCENT, speed: duty.into(), flags: USER_DEFINED };
        let code = unsafe { (self.set)(self.adl.context, self.index, 0, &mut v) };
        if code != 0 {
            REFUSED.store(true, Ordering::SeqCst);
            self.reset(0)?;
            bail!("ADL2_Overdrive5_FanSpeed_Set failed ({code})");
        }
        Ok(())
    }

    fn reset(&mut self, _: usize) -> Result<()> {
        if !self.taken {
            return Ok(());
        }
        let code = unsafe { (self.reset)(self.adl.context, self.index, 0) };
        if code != 0 {
            bail!("ADL2_Overdrive5_FanSpeedToDefault_Set failed ({code})");
        }
        self.taken = false;
        TAKEN.store(false, Ordering::SeqCst);
        let _ = std::fs::remove_file(marker());
        Ok(())
    }
}

impl Drop for Amd {
    fn drop(&mut self) {
        if self.reset(0).is_err() {
            TAKEN.store(false, Ordering::SeqCst);
        }
    }
}
