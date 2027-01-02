//! Device drivers.
//!
//! Each supported model is one module with its protocol and a `Driver`. Adding a
//! device means adding a module and listing its `Model` in `MODELS`; the daemon,
//! the config and the GUI pick it up from `describe()`. See CONTRIBUTING.md.
//!
//! Other brands' fan and lighting hubs are listed here too, with their `Vendor`.
//! camless opens them only with `[devices] other_brands` on, and only on their
//! vendor-defined HID collection or their serial port: never a keyboard, mouse or
//! other input device.
//!
//! Devices inside the PC, such as the motherboard's fan headers, are not on USB.
//! They have their own setting and their own scan, `scan_host`.

pub mod control_hub;
pub mod corsair_cpro;
pub mod corsair_link;
pub mod demo;
pub mod gpu;
pub mod asetek;
pub mod board;
pub mod aura;
mod aura_fx;
pub mod hid;
#[cfg(target_os = "linux")]
pub mod hidraw;
pub mod hue2;
pub mod hyte;
pub mod hyte_np50;
pub mod ibuypower_minihub;
pub mod kraken2;
pub mod kraken3;
mod kraken3_memory;
pub mod kraken_elite_v2;
pub mod lianli;
pub mod lianli_galahad2;
pub mod lianli_tl;
pub mod nollie;
pub mod serial;
pub mod smart_device;
pub mod smart_device2;
pub mod strimer;
pub mod superio;
pub mod umbra;
pub mod usb;
pub mod vendor;
#[cfg(windows)]
pub mod winhid;

use anyhow::Result;
use camless_core::config::Devices;
use camless_core::lighting::Lighting;
use camless_core::status::{Device, Unit, Unsupported};
use hidapi::HidApi;
use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::CString;
pub use vendor::Vendor;

pub const NZXT_VID: u16 = 0x1e71;

/// Every model camless can drive.
pub const MODELS: &[Model] = &[
    kraken_elite_v2::MODEL,
    kraken_elite_v2::PLUS,
    kraken3::ELITE_2023,
    kraken3::KRAKEN_2023,
    kraken3::Z3,
    kraken3::X3,
    kraken3::X3_2014,
    kraken2::X2,
    kraken2::M22,
    asetek::KRAKEN_X,
    control_hub::MODEL,
    smart_device::SMART_DEVICE,
    smart_device::GRID_V3,
    smart_device2::SMART_DEVICE_V2,
    smart_device2::SMART_DEVICE_V2_200D,
    smart_device2::SMART_DEVICE_V2_200F,
    smart_device2::RGB_FAN_CONTROLLER,
    smart_device2::RGB_FAN_CONTROLLER_200E,
    smart_device2::RGB_FAN_CONTROLLER_2010,
    smart_device2::RGB_FAN_CONTROLLER_6,
    smart_device2::RGB_FAN_CONTROLLER_6_2019,
    smart_device2::RGB_FAN_CONTROLLER_6_201F,
    smart_device2::RGB_FAN_CONTROLLER_6_2020,
    smart_device2::HUE_2,
    smart_device2::HUE_2_AMBIENT,
    smart_device2::RGB_CONTROLLER,
    smart_device2::RGB_CONTROLLER_2021,
    smart_device2::NZXT_MOTHERBOARD,
    smart_device2::N7_Z390,
    lianli::UNI_HUB,
    lianli::UNI_HUB_SL,
    lianli::UNI_HUB_AL,
    lianli::UNI_HUB_SL_INFINITY,
    lianli::UNI_HUB_SL_V2,
    lianli::UNI_HUB_AL_V2,
    lianli::UNI_HUB_SL_V2_A105,
    lianli::UNI_HUB_SL_REDRAGON,
    lianli_tl::MODEL,
    lianli_galahad2::TRINITY,
    lianli_galahad2::PERFORMANCE,
    lianli_galahad2::LCD,
    strimer::MODEL,
    umbra::MODEL,
    corsair_link::MODEL,
    corsair_cpro::COMMANDER_PRO,
    corsair_cpro::OBSIDIAN_1000D,
    nollie::N32,
    nollie::N16,
    nollie::N8,
    nollie::N1,
    nollie::N28_12,
    nollie::N28_L1,
    nollie::N28_L2,
    nollie::N32_OS2,
    nollie::N16_OS2,
    nollie::N8_OS2,
    nollie::N1_OS2,
    nollie::N32_OS2_1,
    nollie::N16_OS2_1,
    nollie::N8_OS2_1,
    nollie::PRISM8,
    nollie::N1_OS2_1,
    hyte::SMART_HUB,
    hyte_np50::NP50,
    ibuypower_minihub::MINIHUB,
];

pub type Open = fn(&HidApi, &Found) -> Result<Box<dyn Driver>>;

pub struct Model {
    pub vid: u16,
    pub pid: u16,
    /// The HID interface to open, for devices that have several.
    pub interface: Option<i32>,
    /// The device id in the config and the API; a second one gets `#2`.
    pub slug: &'static str,
    pub name: &'static str,
    pub bus: Bus,
    /// No other program drives this model the way camless does: Nexus leaves it out
    /// and the driver follows liquidctl alone, or Nexus calls its own support
    /// experimental. Experimental until someone reports it working.
    pub experimental: bool,
    /// Another brand's device, opened only with `[devices] other_brands` on.
    pub vendor: Option<&'static Vendor>,
    /// The HID collection to open. Another brand's HID model needs one on a
    /// vendor-defined page, so no input device of that brand matches.
    pub usage: Option<Usage>,
    pub open: Open,
}

/// Which HID collection of a device a driver opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Usage {
    /// This (usage page, usage).
    Exact(u16, u16),
    /// Any collection on a vendor-defined page with output reports of at least
    /// `output` bytes, as Windows counts them (`Caps`), and with `input`, input
    /// reports too: what the driver writes and reads. Of a device's collections that
    /// fit, the scan takes the one with the shortest output reports. For devices whose
    /// usage no source names.
    Vendor { output: usize, input: bool },
    /// Any collection on a vendor-defined page whose output reports are exactly this
    /// long, as Windows counts them: for a device camless only writes, whose usage no
    /// source names.
    VendorOutput(usize),
}

impl Usage {
    /// Whether the collection `usage` with its report lengths, read only if needed,
    /// is this one. Never one off the vendor-defined pages.
    fn matches(self, usage: (u16, u16), caps: &dyn Fn() -> Option<hid::Caps>) -> bool {
        usage.0 >= VENDOR_USAGE_PAGES
            && match self {
                Usage::Exact(page, id) => usage == (page, id),
                Usage::Vendor { output, input } => {
                    caps().is_some_and(|c| c.output >= output && (!input || c.input > 0))
                }
                Usage::VendorOutput(output) => caps().is_some_and(|c| c.output == output),
            }
    }
}

/// HID usage pages from here up are vendor-defined: not a keyboard, mouse or game
/// controller.
const VENDOR_USAGE_PAGES: u16 = 0xff00;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    Hid,
    /// A vendor-class USB device, reached through WinUSB.
    Usb,
    /// A USB serial port (CDC ACM): COM on Windows, `/dev/ttyACM*` on Linux.
    Serial,
    /// Inside the PC, not on USB: the motherboard's fan headers, the graphics card's
    /// fans. No USB id.
    Host,
}

impl Model {
    /// A HID device on any interface, not experimental.
    pub const fn hid(vid: u16, pid: u16, slug: &'static str, name: &'static str, open: Open) -> Model {
        Model { vid, pid, interface: None, slug, name, bus: Bus::Hid, experimental: false, vendor: None, usage: None, open }
    }

    /// A vendor-class USB device, not experimental.
    pub const fn usb(vid: u16, pid: u16, slug: &'static str, name: &'static str, open: Open) -> Model {
        Model { bus: Bus::Usb, ..Model::hid(vid, pid, slug, name, open) }
    }

    /// Another brand's HID hub on the collection `usage`: experimental.
    pub const fn vendor_hid(
        vid: u16,
        pid: u16,
        slug: &'static str,
        name: &'static str,
        vendor: &'static Vendor,
        usage: Usage,
        open: Open,
    ) -> Model {
        Model { experimental: true, vendor: Some(vendor), usage: Some(usage), ..Model::hid(vid, pid, slug, name, open) }
    }

    /// Another brand's hub on a USB serial port: experimental.
    pub const fn vendor_serial(
        vid: u16,
        pid: u16,
        slug: &'static str,
        name: &'static str,
        vendor: &'static Vendor,
        open: Open,
    ) -> Model {
        Model { bus: Bus::Serial, experimental: true, vendor: Some(vendor), ..Model::hid(vid, pid, slug, name, open) }
    }

    /// Someone ran camless on it and reported it working: `hardware/verified.toml`.
    pub fn verified(&self) -> bool {
        camless_core::hardware::is_verified(self.vid, self.pid)
    }

    /// Experimental until it is verified.
    pub fn is_experimental(&self) -> bool {
        self.experimental && !self.verified()
    }
}

/// One supported device on the bus.
pub struct Found {
    pub model: &'static Model,
    pub id: String,
    /// The HID path, for a USB device its bus and address, for a serial port its
    /// device (`\\.\COM3`, `/dev/ttyACM0`).
    pub path: CString,
}

impl Found {
    /// Opens the device, unless it is another brand's and that brand's app runs.
    pub fn open(&self, api: &HidApi) -> Result<Box<dyn Driver>> {
        self.open_with_running(api, None)
    }

    /// Opens the device, reusing `running` when checking whether another brand's app
    /// is active so opening several slots does not rescan processes for each one.
    pub fn open_with_running(&self, api: &HidApi, running: Option<&HashSet<String>>) -> Result<Box<dyn Driver>> {
        if let Some(vendor) = self.model.vendor {
            let why = match running {
                Some(procs) => vendor.busy(procs),
                None => vendor.busy(&vendor::running_processes()),
            };
            if let Some(why) = why {
                anyhow::bail!(why);
            }
        }
        (self.model.open)(api, self)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FanReading {
    pub rpm: Option<u16>,
    pub duty: Option<u8>,
    /// Something is plugged in, when the device can tell.
    pub connected: Option<bool>,
}

/// One poll: sensor values and fan readings, by the driver's own ids.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    pub sensors: Vec<(&'static str, f32)>,
    pub fans: Vec<(&'static str, FanReading)>,
}

pub trait Driver {
    /// Channels and what they can do; `id` and the readings are filled in by the caller.
    fn describe(&self) -> Device;

    /// Sensors this device has: (id, name, unit). They appear as `<device>.<id>`.
    fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)>;

    fn poll(&mut self) -> Result<Reading>;

    /// A one-shot CLI status reading. Drivers with asynchronous discovery may
    /// wait for a bounded initial result here, but ordinary service polls must not.
    fn poll_status(&mut self) -> Result<Reading> {
        self.poll()
    }

    /// Whether `describe` says more than when it was last read, such as accessories a
    /// device named after it opened. Asking clears it.
    fn changed(&mut self) -> bool {
        false
    }

    /// Feedback after writes and handbacks, which can change after poll().
    fn update_status(&self, _device: &mut Device) {}

    /// The device lost a setting before the periodic refresh.
    fn needs_duty(&self, _channel: &str) -> bool {
        false
    }

    /// Whether camless sets a channel of this device only after a scan of its headers
    /// saw a fan follow it. For a board whose fan chip camless writes itself: nothing
    /// else says which of the chip's outputs a header is wired to.
    fn needs_scan(&self) -> bool {
        false
    }

    /// Host-driven duties, by fan id.
    fn set_duties(&mut self, duties: &[(&str, u8)]) -> Result<()>;

    /// Stores a curve the device runs by itself, on one of its own sensors (`None`
    /// for a fixed duty). Returns false if this fan or sensor can't do that, and the
    /// host drives the fan instead.
    fn store_curve(&mut self, _fan: &str, _sensor: Option<&str>, _duty_at: &dyn Fn(f32) -> u8) -> Result<bool> {
        Ok(false)
    }

    fn set_lighting(&mut self, light: &str, lighting: &Lighting) -> Result<()>;
    /// Software effects need brightness even for modes with no user colors.
    fn apply_light(&mut self, id: &str, config: &camless_core::lighting::Light) -> Result<()> {
        self.set_lighting(id, &config.to_lighting()?)
    }
    /// Stop a host animation without sending another color.
    fn leave_light(&mut self, _id: &str) {}

    /// Hands the fans camless drives back to the device's own control, such as a
    /// hub's motherboard PWM input, before camless closes it for another app or for
    /// good. Most devices keep their last duty instead.
    fn release(&mut self) -> Result<()> {
        Ok(())
    }

    /// Whether the fans keep the last duty they got after `release`, with nothing to
    /// hand them back to: the daemon then sets the failsafe duty first. Another brand's
    /// hub only.
    fn keeps_duty(&self) -> bool {
        false
    }

    /// Hands back, as `release` does, the fans camless drove and has no duty for
    /// now, such as one whose curve was removed. `used` are the fans it still drives.
    fn release_unused(&mut self, _used: &[&str]) -> Result<()> {
        Ok(())
    }

    fn z3_memory(&mut self) -> Result<camless_core::status::Z3Sample> {
        anyhow::bail!("not a Kraken Z3")
    }

    /// A bounded, fresh cooling reading before and after a Z3 screen test.
    fn z3_test_poll(&mut self) -> Result<Reading> {
        self.poll()
    }

    /// Only for the opt-in Z3 page renderer, never the public frame endpoint.
    fn z3_page_frame(&mut self, _payload: Vec<u8>, _policy: kraken3::SlotPolicy) -> Result<()> {
        anyhow::bail!("not a Kraken Z3")
    }

    /// The one-shot Windows beta diagnostic can select an existing Z3 image.
    fn z3_screen(&mut self, _select: Option<kraken3::Screen>) -> Result<kraken3::Screen> {
        anyhow::bail!("not a Kraken Z3")
    }

    fn lcd(&mut self) -> Option<&mut dyn Lcd> {
        None
    }
}

pub trait Lcd {
    fn settings(&mut self, brightness: u8, quarter_turns: u8) -> Result<()>;
    /// The device's own screen (liquid temperature on a Kraken).
    fn show_builtin(&mut self) -> Result<()>;
    /// One Q565-encoded frame of `size()`.
    fn frame(&mut self, q565: &[u8]) -> Result<()>;
    /// One Q565-encoded frame of `size()`, already turned to the screen's orientation.
    fn frame_preturned(&mut self, q565: &[u8]) -> Result<()> {
        self.frame(q565)
    }
    fn is_streaming(&self) -> bool;
    fn size(&self) -> (u16, u16);
}

/// A channel id made at run time, such as a fan found on a chain, for `Reading`,
/// which takes `&'static str`. Each distinct id is kept once, for good.
pub fn static_id(id: &str) -> &'static str {
    static IDS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = ids.iter().find(|known| **known == id) {
        return known;
    }
    let new: &'static str = Box::leak(id.to_owned().into_boxed_str());
    ids.push(new);
    new
}

/// Windows lists each top-level collection of a HID interface as its own path, so
/// one device is one serial number and interface. Without a serial, the path.
fn device_key(d: &hidapi::DeviceInfo) -> String {
    match d.serial_number().filter(|s| !s.is_empty()) {
        Some(serial) => format!("{:04x}:{:04x}:{}:{serial}", d.vendor_id(), d.product_id(), d.interface_number()),
        None => d.path().to_string_lossy().to_ascii_lowercase(),
    }
}

/// The model of a HID collection. Another brand's model matches only with
/// `other_brands` on, and only its own collection on a vendor-defined usage page;
/// `caps` reads the collection's report lengths, for the models that need them.
fn hid_model(
    vid: u16,
    pid: u16,
    usage: (u16, u16),
    other_brands: bool,
    caps: &dyn Fn() -> Option<hid::Caps>,
) -> Option<&'static Model> {
    MODELS.iter().find(|m| {
        m.bus == Bus::Hid
            && (m.vid, m.pid) == (vid, pid)
            && (m.vendor.is_none() || other_brands && m.usage.is_some_and(|u| u.matches(usage, caps)))
    })
}

/// The report lengths of the collection at a hidapi path.
fn caps(path: &std::ffi::CStr) -> Option<hid::Caps> {
    #[cfg(windows)]
    return winhid::caps(path);
    #[cfg(target_os = "linux")]
    return hidraw::caps(path);
}

/// Whether camless may drive a device of this model with these settings: another
/// brand's with `other_brands` on, the motherboard's headers with `motherboard`, the
/// graphics card's fans with `gpu`.
pub fn allowed(model: &Model, devices: &Devices) -> bool {
    match model.bus {
        Bus::Host if model.slug == aura::MODEL.slug => devices.asus_argb.is_some(),
        Bus::Host if model.slug == gpu::MODEL.slug => devices.gpu,
        Bus::Host => model.slug == board::MODEL.slug && devices.motherboard,
        _ => model.vendor.is_none() || devices.other_brands,
    }
}

/// The devices inside the PC that the settings turn on.
pub fn scan_host(devices: &Devices, sensors: &crate::sensors::Sensors) -> Vec<Found> {
    board::hand_back_abandoned();
    let mut found = Vec::new();
    if let Some(count) = devices.asus_argb {
        found.push(aura::found(count));
    }
    if devices.motherboard {
        found.extend(board::found());
    }
    if devices.gpu {
        found.extend(gpu::found(sensors));
    }
    found
}

/// The id of the next device of a model: its slug, then `#2`, `#3`. Models that
/// share a slug count together.
fn next_id(found: &[Found], m: &Model) -> String {
    let n = found.iter().filter(|f| f.model.slug == m.slug).count();
    if n == 0 {
        m.slug.to_string()
    } else {
        format!("{}#{}", m.slug, n + 1)
    }
}

/// What a device without a driver is called. The USB device's own name comes first, as
/// in `camless report`: on Windows the HID one of NZXT's keyboard `1e71:2131` was a
/// string of 32 hex digits, not its name (#122).
fn product_name(usb: Option<&str>, hid: Option<&str>) -> String {
    [usb, hid].into_iter().flatten().map(str::trim).find(|s| !s.is_empty()).unwrap_or("?").to_string()
}

/// Supported devices with their ids, and NZXT devices without a driver. Other
/// brands' devices are looked for only with `other_brands` on.
pub fn scan(api: &HidApi, other_brands: bool) -> (Vec<Found>, Vec<Unsupported>) {
    scan_with_usb(api, other_brands, true)
}

/// Like [`scan`], optionally skipping `nusb::list_devices()` when healthy periodic
/// rescans have no USB-bus devices to look for.
pub fn scan_with_usb(api: &HidApi, other_brands: bool, scan_usb: bool) -> (Vec<Found>, Vec<Unsupported>) {
    let mut entries: Vec<_> = api
        .device_list()
        .map(|d| {
            let usage = (d.usage_page(), d.usage());
            let cached_caps = Cell::new(None);
            let get_caps = || {
                if let Some(c) = cached_caps.get() {
                    return c;
                }
                let c = caps(d.path());
                cached_caps.set(Some(c));
                c
            };
            let model = hid_model(d.vendor_id(), d.product_id(), usage, other_brands, &get_caps);
            (d, model, cached_caps.get())
        })
        .filter(|(d, m, _)| d.vendor_id() == NZXT_VID || m.is_some())
        .collect();
    entries.sort_by_key(|(d, _, _)| d.path().to_owned());
    let bus: Vec<_> = if scan_usb { nusb::list_devices().into_iter().flatten().collect() } else { Vec::new() };
    let (mut found, mut unsupported, mut keys) = (Vec::<Found>::new(), Vec::<Unsupported>::new(), Vec::new());
    // Of the collections of one device that fit a model by their report lengths, the
    // one with the shortest output reports, as Nexus picks them: the key, the index
    // in `found`, and that length.
    let mut shortest: Vec<(String, usize, usize)> = Vec::new();
    let output = |d: &hidapi::DeviceInfo, cached: Option<Option<hid::Caps>>| {
        cached.unwrap_or_else(|| caps(d.path())).map_or(usize::MAX, |c| c.output)
    };
    for (d, model, cached_caps) in entries {
        let key = device_key(d);
        if keys.contains(&key) {
            if let Some((_, i, len)) = shortest.iter_mut().find(|(k, _, _)| *k == key) {
                if model.is_some_and(|m| std::ptr::eq(m, found[*i].model)) {
                    let this = output(d, cached_caps);
                    if this < *len {
                        found[*i].path = d.path().to_owned();
                        *len = this;
                    }
                }
            }
            continue;
        }
        match model {
            Some(m) if m.interface.is_some_and(|i| i != d.interface_number()) => continue,
            Some(m) => {
                if matches!(m.usage, Some(Usage::Vendor { .. })) {
                    shortest.push((key.clone(), found.len(), output(d, cached_caps)));
                }
                let id = next_id(&found, m);
                found.push(Found { model: m, id, path: d.path().to_owned() });
            }
            None if unsupported.iter().any(|u| u.pid == d.product_id()) => continue,
            None => unsupported.push(Unsupported {
                vid: d.vendor_id(),
                pid: d.product_id(),
                product: product_name(
                    bus.iter().find(|u| (u.vendor_id(), u.product_id()) == (d.vendor_id(), d.product_id())).and_then(|u| u.product_string()),
                    d.product_string(),
                ),
            }),
        }
        keys.push(key);
    }
    let usb: Vec<_> = MODELS.iter().filter(|m| m.bus == Bus::Usb && (m.vendor.is_none() || other_brands)).collect();
    for d in &bus {
        let Some(m) = usb.iter().find(|m| m.vid == d.vendor_id() && m.pid == d.product_id()) else { continue };
        let id = next_id(&found, m);
        let path = CString::new(usb::location(d)).unwrap_or_default();
        found.push(Found { model: m, id, path });
    }
    let serial: Vec<_> = MODELS.iter().filter(|m| m.bus == Bus::Serial && other_brands).collect();
    if !serial.is_empty() {
        let mut ports = serial::ports();
        ports.sort_by(|a, b| a.path.cmp(&b.path));
        for p in ports {
            let Some(m) = serial.iter().find(|m| (m.vid, m.pid) == (p.vid, p.pid)) else { continue };
            let id = next_id(&found, m);
            let Ok(path) = CString::new(p.path) else { continue };
            found.push(Found { model: m, id, path });
        }
    }
    (found, unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_without_a_driver_goes_by_its_usb_name() {
        let hex = "0123456789ABCDEF0123456789ABCDEF";
        assert_eq!(product_name(Some("NZXT GAMING KEYBOARD"), Some(hex)), "NZXT GAMING KEYBOARD");
        assert_eq!(product_name(None, Some("NZXT H1 V2")), "NZXT H1 V2");
        assert_eq!(product_name(Some(" "), Some("NZXT H1 V2")), "NZXT H1 V2");
        assert_eq!(product_name(None, None), "?");
    }

    #[test]
    fn experimental_models_are_the_ones_nexus_leaves_out_or_calls_experimental() {
        let mut nzxt: Vec<_> = MODELS.iter().filter(|m| m.experimental && m.vendor.is_none()).map(|m| m.slug).collect();
        nzxt.dedup();
        assert_eq!(
            nzxt,
            [
                "kraken-x2",
                "kraken-m22",
                "kraken-x-asetek",
                "smart-device",
                "grid-v3",
                "smart-device-v2",
                "rgb-fan-controller",
                "rgb-fan-controller-6",
                "hue2",
                "hue2-ambient",
                "rgb-controller",
                "nzxt-motherboard",
                "nzxt-n7-z390"
            ]
        );
        // Nexus badges its Lian Li support experimental.
        assert!(MODELS.iter().filter(|m| m.vendor.is_some()).all(|m| m.experimental));
        assert!(MODELS.iter().filter(|m| m.bus == Bus::Usb).all(|m| m.interface.is_none()));
    }

    /// linux/71-camless.rules gives the user every model's hidraw nodes and USB
    /// device, and nothing else: no keyboard or mouse of the same brands.
    #[test]
    fn the_udev_rules_name_every_model_and_nothing_else() {
        use std::collections::BTreeSet;
        let (mut hidraw, mut usb, mut tty) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let rules = include_str!("../../linux/71-camless.rules");
        for line in rules.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            assert!(line.ends_with(r#"TAG+="uaccess""#), "{line}");
            let value = |key: &str| {
                let rest = line.split(&format!("{key}==\"")).nth(1).unwrap_or_else(|| panic!("no {key} in {line}"));
                rest.split('"').next().unwrap()
            };
            let (set, attr) = match value("SUBSYSTEM") {
                "hidraw" => (&mut hidraw, "ATTRS"),
                "usb" => (&mut usb, "ATTR"),
                // ModemManager would probe a serial hub with modem commands.
                "tty" if line.contains(r#"ENV{ID_MM_DEVICE_IGNORE}="1""#) => (&mut tty, "ATTRS"),
                other => panic!("subsystem {other} in {line}"),
            };
            let vid = u16::from_str_radix(value(&format!("{attr}{{idVendor}}")), 16).unwrap();
            for pid in value(&format!("{attr}{{idProduct}}")).split('|') {
                set.insert((vid, u16::from_str_radix(pid, 16).unwrap()));
            }
        }
        let ids = |bus: Option<Bus>| -> BTreeSet<_> { MODELS.iter().filter(|m| bus.is_none_or(|b| m.bus == b)).map(|m| (m.vid, m.pid)).collect() };
        assert_eq!(hidraw, ids(Some(Bus::Hid)));
        assert_eq!(tty, ids(Some(Bus::Serial)));
        assert_eq!(usb, ids(None));
    }

    #[test]
    fn slugs_are_unique() {
        for (i, m) in MODELS.iter().enumerate() {
            assert!(MODELS[..i].iter().all(|o| (o.vid, o.pid) != (m.vid, m.pid)));
            // Two ids of one product, as Lian Li's SL v2 hub has, share the slug.
            assert!(MODELS[..i].iter().all(|o| o.slug != m.slug || o.name == m.name), "{}", m.slug);
            assert!(m.slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
        }
    }

    #[test]
    fn other_brands_open_only_their_vendor_collection() {
        let none = || None;
        for m in MODELS.iter().filter(|m| m.vendor.is_some()) {
            let caps = match m.usage {
                Some(Usage::VendorOutput(output)) => hid::Caps { input: 0, output },
                _ => hid::Caps { input: 1025, output: 1025 },
            };
            let fits = move || Some(caps);
            assert_ne!(m.vid, NZXT_VID);
            if m.bus == Bus::Serial {
                assert!(m.usage.is_none() && hid_model(m.vid, m.pid, (0xff00, 1), true, &fits).is_none());
                continue;
            }
            assert_eq!(m.bus, Bus::Hid, "{}", m.slug);
            let usage = match m.usage.expect("another brand's HID model names its collection") {
                Usage::Exact(page, usage) => (page, usage),
                Usage::Vendor { .. } | Usage::VendorOutput(_) => (0xff00, 1),
            };
            assert!(usage.0 >= VENDOR_USAGE_PAGES);
            assert!(hid_model(m.vid, m.pid, usage, true, &fits).is_some());
            assert!(hid_model(m.vid, m.pid, usage, false, &fits).is_none());
            // The same device's keyboard, mouse or consumer-control collections.
            for input in [(0x01, 0x06), (0x01, 0x02), (0x0c, 0x01), (0xfeff, 1)] {
                assert!(hid_model(m.vid, m.pid, input, true, &fits).is_none());
            }
            match m.usage {
                Some(Usage::Exact(page, usage)) => {
                    assert!(hid_model(m.vid, m.pid, (page, usage + 1), true, &fits).is_none())
                }
                // Without its report lengths, or with too short ones, it is not the one.
                _ => {
                    assert!(hid_model(m.vid, m.pid, usage, true, &none).is_none());
                    let short = || Some(hid::Caps { input: 0, output: 8 });
                    assert!(hid_model(m.vid, m.pid, usage, true, &short).is_none());
                }
            }
        }
        // NZXT's own devices need neither the setting nor a usage.
        assert!(hid_model(NZXT_VID, 0x2022, (0x01, 0x06), false, &none).is_some());
    }
}
