//! The motherboard's Super I/O chip, read through its I/O ports: the fan speeds of the
//! board's own headers on Windows, where no kernel driver reads the chip for camless
//! as Linux's `nct6775` and `it87` do.
//!
//! Read only. camless finds the chip, finds its hardware monitor, and reads the fan
//! tachometers. It sets no duty and no fan mode here.
//!
//! The ports are reached through PawnIO's signed `LpcIO` module (namazso's
//! PawnIO.Modules, `LpcIO.p`), which lets a caller touch the chip's two configuration
//! ports and the eight ports of each base address the chip reports, and nothing else.
//! `LpcIO` keeps one chip per loaded module, so each slot gets its own.
//!
//! Every byte follows LibreHardwareMonitor, which FanControl runs on (`LpcIO.cs`,
//! `Nct677X.cs`, `IT87XX.cs`, `KernelDriver/PawnIo/LpcPort.cs` and
//! `RawSuperIoRegister.cs`, at 920c782):
//! - **Finding the chip.** At the configuration ports `2E/2F`, then `4E/4F`: enter
//!   with `87 87` (Winbond, Nuvoton, Fintek), read the id at `20` and the revision at
//!   `21`. No Nuvoton camless knows: enter with `87 01 55 55` (ITE) and read the id as
//!   a word at `20`. A configuration register is read and written with the module's
//!   `ioctl_superio_inb`, `_inw` and `_outb`, index and data port in one call.
//! - **SMSC.** ITE's key ends with `55`, which is an SMSC chip's whole key. So after an
//!   id camless does not know and ITE's way out, it asks once more with `55` and
//!   leaves what still answers with `AA` (`DetectSmsc`).
//! - **Finding the monitor.** `ioctl_find_bars`, select the monitor's logical device
//!   (`07` = `0B` on Nuvoton, `04` on ITE), read its base address at `60` twice, 1 ms
//!   apart, and take it only when both reads agree. Leave with `AA` (Nuvoton) or
//!   `02` to the index port and `02` to the data port (ITE).
//! - **Nuvoton's lock.** From the NCT6791D on, bit `10` of configuration register `28`
//!   locks the monitor's ports, and the BIOS may leave it set. LibreHardwareMonitor
//!   and Linux's `nct6775` (`nct6791_enable_io_mapping`) clear it; so does camless,
//!   and it is the one bit camless changes on the chip.
//! - **Reading.** The monitor has an index port at base + 5 and a data port at
//!   base + 6. Nuvoton's registers are in banks: write the bank to register `4E`
//!   first. Its vendor id is `5CA3`, the high byte in bank `80` and the low in bank
//!   `00`, both at `4F`. ITE's vendor id is `90` or `7F` at `58`, and bit `10` of its
//!   configuration register `00` is always set.
//! - **Fan speeds.** Nuvoton: a 13-bit count in two registers from `4B0`, `4B2`,
//!   `4B4`, `4B6`, `4B8`, `4BA`, `4CC`: `high << 5 | low & 1F`, and
//!   `rpm = 1350000 / count`. ITE: a 16-bit count, low byte at `0D 0E 0F 80 82 4C`,
//!   high at `18 19 1A 81 83 4D`, and `rpm = 1350000 / (count * 2)`; register `0C`
//!   says which of fans 4 to 6 have a 16-bit counter. The IT8625E on the N7 Z390
//!   (#122, untested) has its sixth counter at 93/94 instead of 4C/4D.
//!
//! Other programs read the same chip. They all take the mutex
//! `Global\Access_ISABUS.HTP.Method` around their port access, and so does camless
//! (`sensors/windows.rs`).
//!
//! Not read yet: Nuvoton's NCT668x and NCT6701D, which are reached another way; ITE
//! chips at `4E`, the second chip of some Gigabyte boards, which LibreHardwareMonitor
//! leaves in configuration mode; ITE's IT8655E and IT8665E, which need a bank selected
//! with a write first; Fintek and the older Winbond chips. For those camless only says
//! which chip it found.
//!
//! Experimental. Run on one board: a Gigabyte B450 AORUS ELITE (IT8686E at `2E`,
//! IT8792E at `4E`), where fan1 read within about 1% of the pump speed the Kraken on
//! that header reports over USB. No Nuvoton chip has been read on hardware yet: that
//! side follows LibreHardwareMonitor and runs in the tests only. See
//! `docs/protocol.md`.

#![cfg_attr(not(windows), allow(dead_code))]

use anyhow::{bail, Result};
use std::time::Duration;

/// The chip's ports, as PawnIO's `LpcIO` module gives them.
pub trait Ports {
    /// The configuration ports to use: 0 for `2E/2F`, 1 for `4E/4F`. Forgets the base
    /// addresses found before.
    fn select_slot(&mut self, slot: u8) -> Result<()>;
    /// Reads the base addresses of the chip in configuration mode, which opens their
    /// ports.
    fn find_bars(&mut self) -> Result<()>;
    fn inb(&mut self, port: u16) -> Result<u8>;
    fn outb(&mut self, port: u16, value: u8) -> Result<()>;
    /// A configuration register of the chip at the slot. The module writes the index
    /// port and reads the data port in one call, so nothing gets between the two.
    fn config_read(&mut self, register: u8) -> Result<u8>;
    /// Two configuration registers as a word, the first one high.
    fn config_word(&mut self, register: u8) -> Result<u16>;
    fn config_write(&mut self, register: u8, value: u8) -> Result<()>;
}

/// Who made the chip, which is how it is entered and read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Nuvoton,
    Ite,
}

/// A chip camless reads fan speeds from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chip {
    pub name: &'static str,
    pub family: Family,
    /// Fan tachometers on the chip. A board wires some of them to headers.
    pub fans: usize,
    /// Nuvoton: the monitor's ports can be locked, from the NCT6791D on.
    io_lock: bool,
    /// ITE: reading the index port back gives the register just read, except on the
    /// IT8688E.
    reads_back: bool,
    /// IT87XX.cs: _hasAlt6thFanReg. No bank change on the IT8625E.
    alt_fan6: bool,
    /// Fan outputs camless can set: a Nuvoton's, one for each tachometer as
    /// LibreHardwareMonitor counts them. None on an ITE, which camless only reads.
    pub controls: usize,
    /// Nuvoton: the sixth and seventh output's duty is read at `A09` and `B09`, not
    /// `017` and `029`.
    late_outputs: bool,
    /// What the board prints at a tachometer's header, by its index: only what someone
    /// saw on that board (`on_board`).
    labels: &'static [(usize, &'static str)],
}

impl Chip {
    pub fn label(&self, fan: usize) -> Option<&'static str> {
        self.labels.iter().find(|(i, _)| *i == fan).map(|(_, l)| *l)
    }
}

const fn nuvoton(name: &'static str, fans: usize, io_lock: bool) -> Chip {
    Chip { name, family: Family::Nuvoton, fans, io_lock, reads_back: false, alt_fan6: false, controls: fans, late_outputs: false, labels: &[] }
}

/// A Nuvoton from the NCT6797D on.
const fn nuvoton_late(name: &'static str) -> Chip {
    Chip { late_outputs: true, ..nuvoton(name, 7, true) }
}

const fn ite(name: &'static str, fans: usize) -> Chip {
    Chip { name, family: Family::Ite, fans, io_lock: false, reads_back: true, alt_fan6: false, controls: 0, late_outputs: false, labels: &[] }
}

/// LibreHardwareMonitor's `DetectWinbondFintek`, for the Nuvoton chips whose fan
/// counts are at `4B0`.
pub fn nuvoton_chip(id: u8, revision: u8) -> Option<Chip> {
    Some(match (id, revision) {
        (0xc5, r) if r & 0xf0 == 0x60 => nuvoton("NCT6779D", 5, false),
        (0xc8, 0x03) => nuvoton("NCT6791D", 6, true),
        (0xc9, 0x11) => nuvoton("NCT6792D", 6, true),
        (0xc9, 0x13) => nuvoton("NCT6792D-A", 6, true),
        (0xd1, 0x21) => nuvoton("NCT6793D", 6, true),
        (0xd3, 0x52) => nuvoton("NCT6795D", 6, true),
        (0xd4, 0x23) => nuvoton("NCT6796D", 6, true),
        // On an ASRock X870E Nova WiFi LibreHardwareMonitor calls this id NCT5585D and
        // clears its lock only once the monitor does not answer, which is when it is set.
        // There it also reads the duty of outputs six and seven at `A09` and `B09`:
        // see `on_board`.
        (0xd4, 0x2a) => nuvoton("NCT6796D-R", 7, true),
        (0xd4, 0x51) => nuvoton_late("NCT6797D"),
        (0xd4, 0x2b) => nuvoton_late("NCT6798D"),
        // The NCT6796D-S of two ASRock boards has the same id, registers and fans.
        (0xd8, 0x02) => nuvoton_late("NCT6799D"),
        _ => return None,
    })
}

/// The chip as it is on this board, by the board's name as Windows gives it.
/// LibreHardwareMonitor takes the id `d42a` for an NCT5585D on a board whose model
/// is `X870E Nova WiFi`, and reads the duty of its sixth and seventh output at `A09`
/// and `B09`; on every other board the id is the NCT6796D-R's.
/// The second tachometer of the N7 Z390's IT8625E is its `AIO_PUMP` header: its owner
/// saw it follow the Kraken's pump (#122). The other five are not known yet.
pub fn on_board(chip: Chip, board: Option<&str>) -> Chip {
    let nova = board.is_some_and(|b| b.trim().to_ascii_lowercase().ends_with("x870e nova wifi"));
    if nova && chip.name == "NCT6796D-R" {
        return Chip { name: "NCT5585D", late_outputs: true, ..chip };
    }
    if chip.name == "IT8625E" && board.is_some_and(|b| b.trim().eq_ignore_ascii_case("NZXT N7 Z390")) {
        return Chip { labels: &[(0, "CPU_FAN"), (1, "AIO_PUMP")], ..chip };
    }
    chip
}

/// LibreHardwareMonitor's `DetectIT87`, for the chips with 16-bit fan counters that
/// need no bank selected.
pub fn ite_chip(id: u16) -> Option<Chip> {
    Some(match id {
        0x8613 => ite("IT8613E", 5),
        0x8620 => ite("IT8620E", 5),
        0x8625 => Chip { alt_fan6: true, ..ite("IT8625E", 6) },
        0x8628 => ite("IT8628E", 6),
        0x8631 => ite("IT8631E", 2),
        0x8638 => ite("IT8638E", 2),
        0x8686 => ite("IT8686E", 6),
        0x8688 => Chip { reads_back: false, ..ite("IT8688E", 6) },
        0x8689 => ite("IT8689E", 6),
        0x8696 => ite("IT8696E", 6),
        0x8716 => ite("IT8716F", 5),
        0x8718 => ite("IT8718F", 5),
        0x8720 => ite("IT8720F", 5),
        0x8721 => ite("IT8721F", 5),
        0x8726 => ite("IT8726F", 5),
        0x8728 => ite("IT8728F", 5),
        0x8771 => ite("IT8771E", 5),
        0x8772 => ite("IT8772E", 5),
        0x8790 => ite("IT8790E", 5),
        _ => return None,
    })
}

/// An ITE id for the report, including chips left alone on the second port.
fn ite_name(id: u16) -> String {
    let name = match id {
        0x8625 => "IT8625E",
        0x8655 => "IT8655E",
        0x8665 => "IT8665E",
        0x8695 => "IT87952E",
        0x8705 => "IT8705F",
        0x8712 => "IT8712F",
        0x8733 => "IT8792E",
        _ => return format!("{id:04x}"),
    };
    format!("{name} ({id:04x})")
}

/// What is at a pair of configuration ports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    /// A chip camless reads, with its hardware monitor.
    Monitor(Monitor),
    /// A chip answered, but camless does not read it: its id as the report gives it,
    /// and why.
    Unread { id: String, why: String },
    /// Nothing answered.
    Empty,
}

/// A chip's hardware monitor: where its index and data ports are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub chip: Chip,
    pub revision: u8,
    /// The monitor's base address; the index port is at + 5, the data port at + 6.
    pub base: u16,
}

const CHIP_ID: u8 = 0x20;
const CHIP_REVISION: u8 = 0x21;
const LOGICAL_DEVICE: u8 = 0x07;
const BASE_ADDRESS: u8 = 0x60;
const NUVOTON_MONITOR: u8 = 0x0b;
const NUVOTON_OPTIONS: u8 = 0x28;
const NUVOTON_IO_LOCK: u8 = 0x10;
const ITE_MONITOR: u8 = 0x04;
const ITE_VERSION: u8 = 0x22;

/// The selected device's base address, when two reads 1 ms apart agree and it is one
/// a monitor can have.
fn base(io: &mut dyn Ports) -> Result<std::result::Result<u16, String>> {
    let address = io.config_word(BASE_ADDRESS)?;
    std::thread::sleep(Duration::from_millis(1));
    let verify = io.config_word(BASE_ADDRESS)?;
    Ok(if address != verify {
        Err(format!("its base address read as {address:#06x}, then {verify:#06x}"))
    } else if address < 0x100 || address & 0xf007 != 0 {
        Err(format!("its base address is {address:#06x}"))
    } else {
        Ok(address)
    })
}

/// A Nuvoton in configuration mode: its monitor's base address, with the lock on the
/// monitor's ports cleared when the chip has one and it is set.
fn nuvoton_monitor(io: &mut dyn Ports, chip: Chip, id: u16) -> Result<std::result::Result<u16, String>> {
    io.find_bars()?;
    io.config_write(LOGICAL_DEVICE, NUVOTON_MONITOR)?;
    let base = base(io)?;
    if base.is_ok() && chip.io_lock && io.config_word(CHIP_ID)? == id {
        let options = io.config_read(NUVOTON_OPTIONS)?;
        if options & NUVOTON_IO_LOCK != 0 {
            io.config_write(NUVOTON_OPTIONS, options & !NUVOTON_IO_LOCK)?;
        }
    }
    Ok(base)
}

/// An ITE in configuration mode: its monitor's base address and the chip's version.
fn ite_monitor(io: &mut dyn Ports) -> Result<(std::result::Result<u16, String>, u8)> {
    io.find_bars()?;
    io.config_write(LOGICAL_DEVICE, ITE_MONITOR)?;
    let base = base(io)?;
    Ok((base, io.config_read(ITE_VERSION)? & 0x0f))
}

/// ITE's way out of configuration mode: `02` to register `02`, as two port writes.
fn ite_leave(io: &mut dyn Ports, port: u16) -> Result<()> {
    io.outb(port, 0x02)?;
    io.outb(port + 1, 0x02)
}

/// Finds the chip at a slot's configuration ports and its hardware monitor. Call with
/// the ISA bus mutex held.
///
/// A chip that was entered is left again whatever goes wrong in between: the way out
/// is sent before an error is returned.
pub fn detect(io: &mut dyn Ports, slot: u8) -> Result<Slot> {
    let port = match slot {
        0 => 0x2e,
        1 => 0x4e,
        _ => bail!("no Super I/O slot {slot}"),
    };
    io.select_slot(slot)?;

    io.outb(port, 0x87)?;
    io.outb(port, 0x87)?;
    let ids = io.config_read(CHIP_ID).and_then(|id| Ok((id, io.config_read(CHIP_REVISION)?)));
    let (id, revision) = match ids {
        Ok(ids) => ids,
        Err(e) => {
            let _ = io.outb(port, 0xaa);
            return Err(e);
        }
    };
    if let Some(chip) = nuvoton_chip(id, revision) {
        let found = nuvoton_monitor(io, chip, u16::from(id) << 8 | u16::from(revision));
        let left = io.outb(port, 0xaa);
        let base = found?;
        left?;
        return Ok(match base {
            Ok(base) => Slot::Monitor(Monitor { chip, revision, base }),
            Err(why) => Slot::Unread { id: format!("{} ({id:02x}{revision:02x})", chip.name), why },
        });
    }
    // An ITE chip answers the Nuvoton key only when something left it in configuration
    // mode: its id starts with 86 or 87, which no Winbond, Nuvoton or Fintek id does.
    let ite_open = matches!(id, 0x86 | 0x87);
    if !ite_open && id != 0x00 && id != 0xff {
        io.outb(port, 0xaa)?;
        return Ok(Slot::Unread {
            id: format!("{id:02x}{revision:02x}"),
            why: "a Winbond, Nuvoton or Fintek chip camless does not read yet".into(),
        });
    }

    // The second ITE chip of some Gigabyte boards sits at 4E, already in configuration
    // mode. LibreHardwareMonitor works around that state and leaves the chip in it;
    // camless names the chip and sends it nothing more.
    if slot != 0 {
        return Ok(if ite_open {
            let id = u16::from(id) << 8 | u16::from(revision);
            Slot::Unread { id: ite_name(id), why: "the board's second ITE chip, which camless does not read yet".into() }
        } else {
            Slot::Empty
        });
    }
    for key in [0x87, 0x01, 0x55, 0x55] {
        io.outb(port, key)?;
    }
    let id = match io.config_word(CHIP_ID) {
        Ok(id) => id,
        Err(e) => {
            let _ = ite_leave(io, port);
            return Err(e);
        }
    };
    if let Some(chip) = ite_chip(id) {
        let found = ite_monitor(io);
        let left = ite_leave(io, port);
        let (base, revision) = found?;
        left?;
        return Ok(match base {
            Ok(base) => Slot::Monitor(Monitor { chip, revision, base }),
            Err(why) => Slot::Unread { id: format!("{} ({id:04x})", chip.name), why },
        });
    }
    if id == 0x0000 || id == 0xffff {
        return Ok(Slot::Empty);
    }
    ite_leave(io, port)?;
    // The `55` that ends ITE's key is the whole key of an SMSC chip, which is then in
    // configuration mode and does not know ITE's way out. LibreHardwareMonitor asks
    // next with SMSC's key and leaves with `AA` what still answers (`DetectSmsc`).
    io.outb(port, 0x55)?;
    let smsc = match io.config_word(CHIP_ID) {
        Ok(id) => id,
        Err(e) => {
            let _ = io.outb(port, 0xaa);
            return Err(e);
        }
    };
    Ok(match smsc {
        0x0000 | 0xffff => Slot::Unread { id: ite_name(id), why: "an ITE chip camless does not read yet".into() },
        smsc => {
            io.outb(port, 0xaa)?;
            Slot::Unread { id: format!("{smsc:04x}"), why: "an SMSC chip, which camless does not read".into() }
        }
    })
}

const NUVOTON_BANK: u8 = 0x4e;
const NUVOTON_VENDOR: u16 = 0x5ca3;
/// The 13-bit fan counts, high byte first.
const NUVOTON_FAN_COUNT: [u16; 7] = [0x4b0, 0x4b2, 0x4b4, 0x4b6, 0x4b8, 0x4ba, 0x4cc];

/// A Nuvoton output's mode. LibreHardwareMonitor writes `00` for a duty of its own
/// (`SetControl`); the Linux driver `nct6775` keeps the mode in the high four bits,
/// 0 for manual.
const NUVOTON_MODE: [u16; 7] = [0x102, 0x202, 0x302, 0x802, 0x902, 0xa02, 0xb02];
/// The duty a Nuvoton output gets in manual mode, 0 to 255.
const NUVOTON_COMMAND: [u16; 7] = [0x109, 0x209, 0x309, 0x809, 0x909, 0xa09, 0xb09];
/// The duty a Nuvoton output has now, whoever set it.
const NUVOTON_OUTPUT: [u16; 7] = [0x001, 0x003, 0x011, 0x013, 0x015, 0x017, 0x029];
const NUVOTON_OUTPUT_LATE: [u16; 7] = [0x001, 0x003, 0x011, 0x013, 0x015, 0xa09, 0xb09];
const NUVOTON_MANUAL: u8 = 0x00;
/// How far a duty may read back from the one written and still be the one written.
const DUTY_SLACK: u8 = 4;

/// What an output had before camless took it: its mode and its manual duty, as
/// LibreHardwareMonitor's `SaveDefaultFanControl` keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Before {
    pub mode: u8,
    pub duty: u8,
}

const ITE_CONFIGURATION: u8 = 0x00;
const ITE_VENDOR_REGISTER: u8 = 0x58;
const ITE_VENDORS: [u8; 2] = [0x90, 0x7f];
const ITE_FAN_16BIT: u8 = 0x0c;
const ITE_FAN_LOW: [u8; 6] = [0x0d, 0x0e, 0x0f, 0x80, 0x82, 0x4c];
const ITE_FAN_HIGH: [u8; 6] = [0x18, 0x19, 0x1a, 0x81, 0x83, 0x4d];

/// A Nuvoton 13-bit fan count as rpm: `None` for a count too low to be a fan, 0 for
/// a header with nothing turning on it.
pub fn nuvoton_rpm(high: u8, low: u8) -> Option<u32> {
    let count = u32::from(high) << 5 | u32::from(low & 0x1f);
    match count {
        0x1fff.. => Some(0),
        0x15.. => Some((1_350_000.0 / count as f32).round() as u32),
        _ => None,
    }
}

/// An ITE 16-bit fan count as rpm, as [`nuvoton_rpm`].
pub fn ite_rpm(count: u16) -> Option<u32> {
    match count {
        0xffff => Some(0),
        0x40.. => Some((1_350_000.0 / (f32::from(count) * 2.0)).round() as u32),
        _ => None,
    }
}

impl Monitor {
    fn index(&self) -> u16 {
        self.base + 5
    }

    fn data(&self) -> u16 {
        self.base + 6
    }

    fn read(&self, io: &mut dyn Ports, register: u8) -> Result<u8> {
        io.outb(self.index(), register)?;
        io.inb(self.data())
    }

    /// Selects a Nuvoton register bank.
    fn bank(&self, io: &mut dyn Ports, bank: u8) -> Result<()> {
        io.outb(self.index(), NUVOTON_BANK)?;
        io.outb(self.data(), bank)
    }

    /// A Nuvoton register by bank and index, `0x4b0` for `b0` in bank 4.
    fn banked(&self, io: &mut dyn Ports, address: u16) -> Result<u8> {
        self.bank(io, (address >> 8) as u8)?;
        self.read(io, address as u8)
    }

    /// Writes a Nuvoton register by bank and index.
    fn write_banked(&self, io: &mut dyn Ports, address: u16, value: u8) -> Result<()> {
        self.bank(io, (address >> 8) as u8)?;
        io.outb(self.index(), address as u8)?;
        io.outb(self.data(), value)
    }

    /// Runs `f` on a Nuvoton and selects bank 0 again, the bank the BIOS and other
    /// readers expect, after an `f` that failed too.
    fn with_banks<T>(&self, io: &mut dyn Ports, f: impl FnOnce(&mut dyn Ports) -> Result<T>) -> Result<T> {
        let out = f(io);
        let bank = self.bank(io, 0);
        let out = out?;
        bank?;
        Ok(out)
    }

    fn output(&self, header: usize) -> Result<()> {
        if self.chip.family != Family::Nuvoton || header >= self.chip.controls {
            bail!("the {} has no fan output {} camless can set", self.chip.name, header + 1);
        }
        Ok(())
    }

    /// Each output's duty now, 0 to 255, whoever set it. Call with the ISA bus mutex
    /// held, as every method below.
    pub fn duties(&self, io: &mut dyn Ports) -> Result<Vec<u8>> {
        if self.chip.family != Family::Nuvoton {
            return Ok(Vec::new());
        }
        let at = if self.chip.late_outputs { NUVOTON_OUTPUT_LATE } else { NUVOTON_OUTPUT };
        self.with_banks(io, |io| at[..self.chip.controls].iter().map(|&r| self.banked(io, r)).collect())
    }

    /// What an output has now, to give back later.
    pub fn before(&self, io: &mut dyn Ports, header: usize) -> Result<Before> {
        self.output(header)?;
        self.with_banks(io, |io| {
            Ok(Before { mode: self.banked(io, NUVOTON_MODE[header])?, duty: self.banked(io, NUVOTON_COMMAND[header])? })
        })
    }

    /// Whether an output is in manual mode, where it keeps the duty it was given.
    pub fn manual(&self, io: &mut dyn Ports, header: usize) -> Result<bool> {
        self.output(header)?;
        self.with_banks(io, |io| Ok(self.banked(io, NUVOTON_MODE[header])? & 0xf0 == NUVOTON_MANUAL))
    }

    /// Gives an output a duty of camless's, 0 to 255: manual mode, then the duty, as
    /// LibreHardwareMonitor's `SetControl`. False when the chip did not keep manual
    /// mode, with the output in whatever mode it has then. An error when the duty
    /// reads back as another: a write that went elsewhere, as when the board's own
    /// code moved the bank in between, which the next try puts right.
    pub fn set(&self, io: &mut dyn Ports, header: usize, duty: u8) -> Result<bool> {
        self.output(header)?;
        self.with_banks(io, |io| {
            self.write_banked(io, NUVOTON_MODE[header], NUVOTON_MANUAL)?;
            self.write_banked(io, NUVOTON_COMMAND[header], duty)?;
            let mode = self.banked(io, NUVOTON_MODE[header])?;
            if mode & 0xf0 != NUVOTON_MANUAL {
                return Ok(false);
            }
            // An output that drives by voltage may keep fewer bits of the duty.
            let kept = self.banked(io, NUVOTON_COMMAND[header])?;
            if kept.abs_diff(duty) > DUTY_SLACK {
                bail!("fan output {} of the {} reads back a duty of {kept:#04x} after {duty:#04x} was written", header + 1, self.chip.name);
            }
            Ok(true)
        })
    }

    /// Gives an output back what it had: its mode, then its duty, as
    /// LibreHardwareMonitor's `RestoreDefaultFanControl`. An error when the output
    /// then reads back as still camless's: in manual mode when it had another, or in
    /// manual mode at another duty than it had. Those writes went elsewhere, and the
    /// output is to be given back again.
    pub fn restore(&self, io: &mut dyn Ports, header: usize, before: Before) -> Result<()> {
        self.output(header)?;
        self.with_banks(io, |io| {
            self.write_banked(io, NUVOTON_MODE[header], before.mode)?;
            self.write_banked(io, NUVOTON_COMMAND[header], before.duty)?;
            let manual = |mode: u8| mode & 0xf0 == NUVOTON_MANUAL;
            let mode = self.banked(io, NUVOTON_MODE[header])?;
            if manual(mode) != manual(before.mode) {
                bail!("fan output {} of the {} reads back mode {mode:#04x} after {:#04x} was written", header + 1, self.chip.name, before.mode);
            }
            if manual(mode) {
                let kept = self.banked(io, NUVOTON_COMMAND[header])?;
                if kept.abs_diff(before.duty) > DUTY_SLACK {
                    bail!("fan output {} of the {} reads back a duty of {kept:#04x} after {:#04x} was written", header + 1, self.chip.name, before.duty);
                }
            }
            Ok(())
        })
    }

    /// An ITE register, or `None` when the index port does not read back as the
    /// register: something else moved it between the two port accesses.
    fn checked(&self, io: &mut dyn Ports, register: u8) -> Result<Option<u8>> {
        let value = self.read(io, register)?;
        Ok((!self.chip.reads_back || io.inb(self.index())? == register).then_some(value))
    }

    /// Whether the monitor answers as its maker's: the check LibreHardwareMonitor makes
    /// before it trusts a reading. Call with the ISA bus mutex held.
    pub fn answers(&self, io: &mut dyn Ports) -> Result<bool> {
        Ok(match self.chip.family {
            Family::Nuvoton => {
                let id = (|| Ok::<_, anyhow::Error>(u16::from(self.banked(io, 0x804f)?) << 8 | u16::from(self.banked(io, 0x004f)?)))();
                if id.is_err() {
                    // The second read selects bank 0; a failed one may not have.
                    let _ = self.bank(io, 0);
                }
                id? == NUVOTON_VENDOR
            }
            Family::Ite => {
                let vendor = self.checked(io, ITE_VENDOR_REGISTER)?;
                let configuration = self.checked(io, ITE_CONFIGURATION)?;
                vendor.is_some_and(|v| ITE_VENDORS.contains(&v)) && configuration.is_some_and(|c| c & 0x10 != 0)
            }
        })
    }

    /// Every tachometer's speed in rpm, in the chip's order: 0 for nothing turning,
    /// `None` for one that gave no reading. Call with the ISA bus mutex held.
    pub fn fans(&self, io: &mut dyn Ports) -> Result<Vec<Option<u32>>> {
        let mut out = Vec::with_capacity(self.chip.fans);
        match self.chip.family {
            Family::Nuvoton => {
                self.with_banks(io, |io| {
                    for &register in &NUVOTON_FAN_COUNT[..self.chip.fans] {
                        let high = self.banked(io, register)?;
                        let low = self.banked(io, register + 1)?;
                        out.push(nuvoton_rpm(high, low));
                    }
                    Ok(())
                })?;
            }
            Family::Ite => {
                // Fans 4, 5 and 6 count in 16 bits only with their bit set.
                let modes = self.checked(io, ITE_FAN_16BIT)?;
                for i in 0..self.chip.fans {
                    let on = match (i, modes) {
                        (0..=2, _) => true,
                        (3, Some(m)) => m & 1 << 4 != 0,
                        (4, Some(m)) => m & 1 << 5 != 0,
                        (5, Some(m)) => m & 1 << 2 != 0,
                        _ => false,
                    };
                    if !on {
                        out.push(None);
                        continue;
                    }
                    let (lo, hi) = if i == 5 && self.chip.alt_fan6 { (0x93, 0x94) } else { (ITE_FAN_LOW[i], ITE_FAN_HIGH[i]) };
                    let low = self.checked(io, lo)?;
                    let high = self.checked(io, hi)?;
                    out.push(match (low, high) {
                        (Some(low), Some(high)) => ite_rpm(u16::from(high) << 8 | u16::from(low)),
                        _ => None,
                    });
                }
            }
        }
        Ok(out)
    }
}

/// The board's chips camless reads, each through its own copy of `LpcIO`.
#[cfg(windows)]
pub struct Board {
    chips: Vec<(crate::sensors::LpcIo, Monitor)>,
    /// What answered and is not read, and why.
    pub notes: Vec<String>,
}

/// Runs `f` with the ISA bus held. The mutex is opened for this access only: camless
/// keeps no handle to an object other programs share.
#[cfg(windows)]
fn on_bus<T>(wait_ms: u32, f: impl FnOnce() -> Result<T>) -> Result<T> {
    use anyhow::Context;
    let bus = crate::sensors::IsaBus::open()?;
    let _held = bus.hold(wait_ms).context("another program holds the ISA bus")?;
    f()
}

#[cfg(windows)]
impl Board {
    /// Finds the chips at both pairs of configuration ports. `module` is the signed
    /// `LpcIO.bin`.
    pub fn open(module: &[u8]) -> Result<Board> {
        let mut chips = Vec::new();
        let mut notes = Vec::new();
        for slot in 0..2u8 {
            let at = if slot == 0 { "2e" } else { "4e" };
            let mut io = crate::sensors::LpcIo::open(module)?;
            let found = on_bus(200, || match detect(&mut io, slot)? {
                Slot::Monitor(m) if !m.answers(&mut io)? => Ok(Slot::Unread {
                    id: m.chip.name.into(),
                    why: format!("its monitor at {:#06x} does not answer as its maker's", m.base),
                }),
                found => Ok(found),
            })?;
            match found {
                Slot::Monitor(mut m) => {
                    m.chip = on_board(m.chip, crate::sensors::board_name().as_deref());
                    chips.push((io, m));
                }
                Slot::Unread { id, why } => notes.push(format!("{id} at {at}: {why}")),
                Slot::Empty => {}
            }
        }
        Ok(Board { chips, notes })
    }

    pub fn monitors(&self) -> impl Iterator<Item = &Monitor> {
        self.chips.iter().map(|(_, m)| m)
    }

    /// Whether every chip still answers as it did when it was found.
    pub fn answers(&mut self) -> Result<bool> {
        on_bus(50, || {
            for (io, m) in &mut self.chips {
                if !m.answers(io)? {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }

    /// Each chip's fan speeds, in the order of [`Board::monitors`].
    pub fn fans(&mut self) -> Result<Vec<Vec<Option<u32>>>> {
        on_bus(50, || self.chips.iter_mut().map(|(io, m)| m.fans(io)).collect())
    }
}

/// The board as this process found it, and the last answer for the report.
#[cfg(windows)]
struct State {
    board: Option<Board>,
    last: Option<(std::time::Instant, camless_core::status::BoardFans)>,
}

#[cfg(windows)]
static STATE: std::sync::Mutex<State> = std::sync::Mutex::new(State { board: None, last: None });

#[cfg(windows)]
fn found(kept: &mut Option<Board>) -> Result<&mut Board> {
    if kept.is_none() {
        *kept = Some(Board::open(&crate::sensors::lpc_module().map_err(anyhow::Error::msg)?)?);
    }
    Ok(kept.as_mut().expect("just found"))
}

/// The chips camless reads, in the board's order, each with its monitor's address.
/// Finds them if this process has not yet; after that it touches no port.
#[cfg(windows)]
pub fn chips() -> Result<Vec<(Chip, u16)>> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    Ok(found(&mut state.board)?.monitors().map(|m| (m.chip, m.base)).collect())
}

/// Whether [`chips`] are all the chips that answered: false when one answered and is
/// not read, as a chip camless does not know, or one whose monitor did not answer as
/// its maker's just then.
#[cfg(windows)]
pub fn all_read() -> Result<bool> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    Ok(found(&mut state.board)?.notes.is_empty())
}

/// Finds the chips again, as after one stopped answering: a Nuvoton does when the
/// BIOS locks its ports again after sleep.
#[cfg(windows)]
pub fn find_again() -> Result<()> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.board = None;
    found(&mut state.board).map(drop)
}

/// How long the service waits for the ISA bus: other monitoring programs hold it for
/// a few tens of milliseconds at a time.
#[cfg(windows)]
const BUS_WAIT_MS: u32 = 150;

/// Runs `f` on the one of [`chips`] whose monitor is at `base`, with the ISA bus held.
#[cfg(windows)]
pub fn with_chip<T>(base: u16, f: impl FnOnce(&Monitor, &mut dyn Ports) -> Result<T>) -> Result<T> {
    use anyhow::Context;
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    // Found again if a read for the report lost it: an output camless holds must
    // not wait for that.
    let board = found(&mut state.board)?;
    let (io, m) = board.chips.iter_mut().find(|(_, m)| m.base == base).context("the board's fan chip is gone")?;
    on_bus(BUS_WAIT_MS, || f(m, io))
}

/// The board's fan speeds, for the report: read, and read again a second later, since
/// a tachometer counts over about that long.
///
/// At most once in ten seconds, whoever asks: a program on this PC that asks the
/// service again and again gets the same answer and causes no port access. And the
/// chips are found once for as long as camless runs, as LibreHardwareMonitor does at
/// its start: a later read touches only the monitor's own two ports. They are found
/// again when one stops answering, as a Nuvoton does when the BIOS locks its ports
/// again after sleep.
#[cfg(windows)]
pub fn snapshot() -> camless_core::status::BoardFans {
    use camless_core::status::{BoardChip, BoardFans};
    use std::time::Instant;

    fn names_of(board: &Board) -> Vec<String> {
        board.monitors().map(|m| format!("{} (revision {:#04x}, monitor at {:#06x})", m.chip.name, m.revision, m.base)).collect()
    }

    /// The chips' names and what is not read, after a first read of the speeds.
    fn first(kept: &mut Option<Board>) -> Result<(Vec<String>, Vec<String>)> {
        // Taken out, so that an error on the way leaves no board behind.
        let still = match kept.take() {
            Some(mut board) => board.answers()?.then_some(board),
            None => None,
        };
        let mut none = None;
        let mut board = match still {
            Some(board) => board,
            None => {
                found(&mut none)?;
                none.take().expect("just found")
            }
        };
        let names = names_of(&board);
        if !names.is_empty() {
            board.fans()?;
        }
        let notes = board.notes.clone();
        *kept = Some(board);
        Ok((names, notes))
    }

    fn read() -> Result<BoardFans> {
        let lock = || STATE.lock().unwrap_or_else(|e| e.into_inner());
        let (names, notes) = first(&mut lock().board)?;
        let mut fans = Vec::new();
        if !names.is_empty() {
            // Not with the state held: the service sets its fans meanwhile.
            std::thread::sleep(Duration::from_secs(1));
            let mut state = lock();
            let board = found(&mut state.board)?;
            // Found again meanwhile, with other chips answering: the speeds would
            // go under the wrong names.
            if names != names_of(board) {
                anyhow::bail!("the board's chips were found again while their speeds were read");
            }
            fans = board.fans()?;
        }
        let chips = names.into_iter().zip(fans).map(|(name, fans)| BoardChip { name, fans }).collect();
        Ok(BoardFans { board: None, chips, notes, error: None })
    }

    // One reader at a time, so that the answer kept for ten seconds is the only read.
    static READING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, fans)) = &STATE.lock().unwrap_or_else(|e| e.into_inner()).last {
        if at.elapsed() < Duration::from_secs(10) {
            return fans.clone();
        }
    }
    let mut fans = read().unwrap_or_else(|e| BoardFans { error: Some(format!("{e:#}")), ..BoardFans::default() });
    fans.board = crate::sensors::board_name();
    STATE.lock().unwrap_or_else(|e| e.into_inner()).last = Some((Instant::now(), fans.clone()));
    fans
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A chip behind its ports: configuration mode by its key, logical devices with
    /// base addresses, and a monitor with banked or plain registers. Every port write
    /// is kept, to check that nothing but the sourced ones is sent.
    #[derive(Default)]
    struct Fake {
        /// The key that opens configuration mode.
        key: Vec<u8>,
        typed: Vec<u8>,
        open: bool,
        config_index: u8,
        global: HashMap<u8, u8>,
        device: u8,
        bases: HashMap<u8, u16>,
        monitor_base: u16,
        banked: bool,
        bank: u8,
        monitor_index: u8,
        registers: HashMap<u16, u8>,
        bars: Vec<u16>,
        slot: Option<u8>,
        /// The slot the chip is at.
        at: u8,
        writes: Vec<(u16, u8)>,
        /// `ioctl_find_bars` fails, as when the driver refuses it.
        no_bars: bool,
        /// A read of this port fails, as when the driver stops answering.
        dead: Option<u16>,
        /// The monitor's registers that take a write. One to any other is a mistake.
        writable: Vec<u16>,
        /// The chip puts this back into a register whatever is written to it.
        stuck: Option<(u16, u8)>,
    }

    const NUVOTON_KEY: [u8; 2] = [0x87, 0x87];
    const ITE_KEY: [u8; 4] = [0x87, 0x01, 0x55, 0x55];
    const SMSC_KEY: [u8; 1] = [0x55];

    impl Fake {
        fn here(&self) -> bool {
            self.slot == Some(self.at)
        }

        fn config_port(&self) -> u16 {
            if self.slot == Some(1) { 0x4e } else { 0x2e }
        }

        fn allowed(&self, port: u16) -> bool {
            let config = self.config_port();
            port == config || port == config + 1 || self.bars.contains(&(port & 0xfff8))
        }
    }

    impl Ports for Fake {
        fn select_slot(&mut self, slot: u8) -> Result<()> {
            self.slot = Some(slot);
            self.bars.clear();
            Ok(())
        }

        fn find_bars(&mut self) -> Result<()> {
            if !(self.here() && self.open) || self.no_bars {
                bail!("no base addresses");
            }
            self.bars = self.bases.values().copied().collect();
            Ok(())
        }

        // As the module does them: the index port, then the data port.
        fn config_read(&mut self, register: u8) -> Result<u8> {
            let port = self.config_port();
            self.outb(port, register)?;
            self.inb(port + 1)
        }

        fn config_word(&mut self, register: u8) -> Result<u16> {
            Ok(u16::from(self.config_read(register)?) << 8 | u16::from(self.config_read(register + 1)?))
        }

        fn config_write(&mut self, register: u8, value: u8) -> Result<()> {
            let port = self.config_port();
            self.outb(port, register)?;
            self.outb(port + 1, value)
        }

        fn inb(&mut self, port: u16) -> Result<u8> {
            if !self.allowed(port) {
                bail!("port {port:#x} is not allowed");
            }
            if self.dead == Some(port) {
                bail!("port {port:#x} gave no answer");
            }
            let config = self.config_port();
            Ok(if port == config + 1 {
                if !(self.here() && self.open) {
                    0xff
                } else if self.config_index == LOGICAL_DEVICE {
                    self.device
                } else if self.config_index == BASE_ADDRESS {
                    (self.bases.get(&self.device).copied().unwrap_or(0) >> 8) as u8
                } else if self.config_index == BASE_ADDRESS + 1 {
                    self.bases.get(&self.device).copied().unwrap_or(0) as u8
                } else {
                    self.global.get(&self.config_index).copied().unwrap_or(0)
                }
            } else if port == self.monitor_base + 5 {
                self.monitor_index
            } else if port == self.monitor_base + 6 {
                let bank = if self.banked { u16::from(self.bank) << 8 } else { 0 };
                if self.banked && self.monitor_index == NUVOTON_BANK {
                    self.bank
                } else {
                    self.registers.get(&(bank | u16::from(self.monitor_index))).copied().unwrap_or(0)
                }
            } else {
                0xff
            })
        }

        fn outb(&mut self, port: u16, value: u8) -> Result<()> {
            if !self.allowed(port) {
                bail!("port {port:#x} is not allowed");
            }
            self.writes.push((port, value));
            let config = self.config_port();
            if port == config {
                if !self.here() {
                    return Ok(());
                }
                if self.open {
                    self.config_index = value;
                    // Nuvoton and SMSC leave on AA to the index port.
                    if value == 0xaa && (self.key == NUVOTON_KEY || self.key == SMSC_KEY) {
                        self.open = false;
                        self.typed.clear();
                    }
                } else {
                    self.typed.push(value);
                    if self.typed.ends_with(&self.key) {
                        self.open = true;
                    }
                }
            } else if port == config + 1 {
                if !(self.here() && self.open) {
                    return Ok(());
                }
                match self.config_index {
                    LOGICAL_DEVICE => self.device = value,
                    // ITE leaves on 02 to register 02.
                    0x02 if value == 0x02 && self.key != NUVOTON_KEY && self.key != SMSC_KEY => {
                        self.open = false;
                        self.typed.clear();
                    }
                    r => {
                        self.global.insert(r, value);
                    }
                }
            } else if port == self.monitor_base + 5 {
                self.monitor_index = value;
            } else if port == self.monitor_base + 6 {
                let address = u16::from(self.bank) << 8 | u16::from(self.monitor_index);
                if self.banked && self.monitor_index == NUVOTON_BANK {
                    self.bank = value;
                } else if self.writable.contains(&address) {
                    let kept = self.stuck.filter(|(at, _)| *at == address).map_or(value, |(_, v)| v);
                    self.registers.insert(address, kept);
                } else {
                    panic!("a write to monitor register {address:#x}");
                }
            }
            Ok(())
        }
    }

    /// An NCT6798D at 2E with its monitor at 0x290, locked by the BIOS.
    fn nct6798() -> Fake {
        let mut f = Fake {
            key: NUVOTON_KEY.to_vec(),
            at: 0,
            monitor_base: 0x290,
            banked: true,
            ..Fake::default()
        };
        f.global.extend([(CHIP_ID, 0xd4), (CHIP_REVISION, 0x2b), (NUVOTON_OPTIONS, 0x1f)]);
        f.bases.insert(NUVOTON_MONITOR, 0x290);
        f.registers.extend([(0x804f, 0x5c), (0x004f, 0xa3)]);
        f.writable = NUVOTON_MODE.iter().chain(&NUVOTON_COMMAND).copied().collect();
        f
    }

    /// The writes to the monitor's data port, each with the bank and register it went to.
    fn monitor_writes(f: &Fake, base: u16) -> Vec<(u16, u8)> {
        let (mut bank, mut index, mut out) = (0u8, 0u8, Vec::new());
        for &(port, value) in &f.writes {
            if port == base + 5 {
                index = value;
            } else if port == base + 6 && index == NUVOTON_BANK {
                bank = value;
            } else if port == base + 6 {
                out.push((u16::from(bank) << 8 | u16::from(index), value));
            }
        }
        out
    }

    /// An IT8686E at 2E with its monitor at 0xa40.
    fn it8686() -> Fake {
        let mut f = Fake { key: ITE_KEY.to_vec(), at: 0, monitor_base: 0xa40, ..Fake::default() };
        f.global.extend([(CHIP_ID, 0x86), (CHIP_ID + 1, 0x86), (ITE_VERSION, 0x92)]);
        f.bases.insert(ITE_MONITOR, 0xa40);
        f.registers.extend([(u16::from(ITE_VENDOR_REGISTER), 0x90), (u16::from(ITE_CONFIGURATION), 0x11)]);
        f
    }

    #[test]
    fn a_nuvoton_is_found_unlocked_and_left() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        assert_eq!((m.chip.name, m.chip.fans, m.revision, m.base), ("NCT6798D", 7, 0x2b, 0x290));
        // The one bit camless changes: the lock, and nothing else in the register.
        assert_eq!(f.global[&NUVOTON_OPTIONS], 0x0f);
        assert!(!f.open, "left configuration mode");
        // Every write went to the two configuration ports.
        assert!(f.writes.iter().all(|&(port, _)| port == 0x2e || port == 0x2f));
        assert_eq!(&f.writes[..2], &[(0x2e, 0x87), (0x2e, 0x87)]);
        assert_eq!(f.writes.last(), Some(&(0x2e, 0xaa)));
        assert!(m.answers(&mut f).unwrap());
    }

    #[test]
    fn an_unlocked_nuvoton_gets_no_write_to_its_options() {
        let mut f = nct6798();
        f.global.insert(NUVOTON_OPTIONS, 0x0f);
        detect(&mut f, 0).unwrap();
        let options: Vec<_> = f.writes.windows(2).filter(|w| w[0] == (0x2e, NUVOTON_OPTIONS) && w[1].0 == 0x2f).collect();
        assert!(options.is_empty());
    }

    #[test]
    fn nuvoton_fan_counts_are_13_bits_from_4b0() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        // 1350000 / 1125 = 1200 rpm: high = 1125 >> 5, low = 1125 & 1f.
        f.registers.extend([(0x4b0, 0x23), (0x4b1, 0x05)]);
        // Nothing on the second header: the count at its top.
        f.registers.extend([(0x4b2, 0xff), (0x4b3, 0x1f)]);
        // The seventh fan is at 4CC, not 4BC.
        f.registers.extend([(0x4cc, 0x54), (0x4cd, 0x0c)]);
        f.writes.clear();
        let fans = m.fans(&mut f).unwrap();
        assert_eq!(fans, [Some(1200), Some(0), None, None, None, None, Some(500)]);
        // Reading sends only the register index and the bank, and ends in bank 0.
        assert!(f.writes.iter().all(|&(port, _)| port == 0x295 || port == 0x296));
        assert_eq!(f.bank, 0);
    }

    #[test]
    fn nuvoton_counts_below_a_fans_are_no_reading() {
        assert_eq!(nuvoton_rpm(0x00, 0x14), None);
        assert_eq!(nuvoton_rpm(0x00, 0x15), Some(64286));
        assert_eq!(nuvoton_rpm(0xff, 0x1e), Some(165));
        assert_eq!(nuvoton_rpm(0xff, 0x1f), Some(0));
        // The top three bits of the low byte are not part of the count.
        assert_eq!(nuvoton_rpm(0x23, 0xe5), nuvoton_rpm(0x23, 0x05));
    }

    #[test]
    fn an_ite_is_found_after_the_nuvoton_key_gets_no_answer() {
        let mut f = it8686();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        assert_eq!((m.chip.name, m.chip.fans, m.revision, m.base), ("IT8686E", 6, 0x02, 0xa40));
        assert!(!f.open, "left configuration mode");
        assert!(f.writes.iter().all(|&(port, _)| port == 0x2e || port == 0x2f));
        assert_eq!(&f.writes[f.writes.len() - 2..], &[(0x2e, 0x02), (0x2f, 0x02)]);
        assert!(m.answers(&mut f).unwrap());
    }

    #[test]
    fn ite_fan_counts_are_16_bits_and_halved() {
        let mut f = it8686();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        // 1350000 / (675 * 2) = 1000 rpm on the first header.
        f.registers.extend([(0x0d, 0xa3), (0x18, 0x02)]);
        // Nothing on the second.
        f.registers.extend([(0x0e, 0xff), (0x19, 0xff)]);
        // Fans 4 and 6 count in 16 bits, fan 5 does not.
        f.registers.insert(u16::from(ITE_FAN_16BIT), 1 << 4 | 1 << 2);
        f.registers.extend([(0x80, 0x46), (0x81, 0x05), (0x82, 0x46), (0x83, 0x05), (0x4c, 0x8c), (0x4d, 0x0a)]);
        f.writes.clear();
        let fans = m.fans(&mut f).unwrap();
        assert_eq!(fans, [Some(1000), Some(0), None, Some(500), None, Some(250)]);
        // Reading writes only the index port.
        assert!(f.writes.iter().all(|&(port, _)| port == 0xa45));
    }

    #[test]
    fn it8625_reads_the_alternate_sixth_counter_only_when_enabled() {
        let mut f = it8686();
        f.global.insert(CHIP_ID + 1, 0x25);
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        assert_eq!((m.chip.name, m.chip.fans, m.chip.controls), ("IT8625E", 6, 0));
        assert!(!f.open);
        assert!(m.answers(&mut f).unwrap());
        f.writes.clear();
        f.registers.extend([(0x0c, 0x34), (0x80, 0x46), (0x81, 5), (0x82, 0xff), (0x83, 0xff)]);
        f.registers.extend([(0x93, 0xa3), (0x94, 2), (0x4c, 0x8c), (0x4d, 0x0a)]);
        assert_eq!(&m.fans(&mut f).unwrap()[3..], &[Some(500), Some(0), Some(1000)]);
        assert!(f.writes.iter().all(|&(port, reg)| port == 0xa45 && !matches!(reg, 0x4c | 0x4d)));
        f.writes.clear();
        f.registers.insert(0x0c, 0x30);
        assert_eq!(m.fans(&mut f).unwrap()[5], None);
        assert!(!f.writes.iter().any(|&(_, reg)| matches!(reg, 0x93 | 0x94)));
    }

    #[test]
    fn a_monitor_that_does_not_answer_as_its_makers_is_not_trusted() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.registers.insert(0x004f, 0x00);
        assert!(!m.answers(&mut f).unwrap());

        let mut f = it8686();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.registers.insert(u16::from(ITE_CONFIGURATION), 0x01);
        assert!(!m.answers(&mut f).unwrap());
    }

    #[test]
    fn a_chip_camless_does_not_read_is_named_and_left() {
        // An NCT6687D, which MSI boards have: D5 92.
        let mut f = nct6798();
        f.global.extend([(CHIP_ID, 0xd5), (CHIP_REVISION, 0x92)]);
        let Slot::Unread { id, .. } = detect(&mut f, 0).unwrap() else { panic!("read") };
        assert_eq!(id, "d592");
        assert!(!f.open);
        assert_eq!(f.global[&NUVOTON_OPTIONS], 0x1f, "its options are not touched");

        // An IT8665E, which needs a bank selected first.
        let mut f = it8686();
        f.global.extend([(CHIP_ID, 0x86), (CHIP_ID + 1, 0x65)]);
        let Slot::Unread { id, why } = detect(&mut f, 0).unwrap() else { panic!("read") };
        assert_eq!(id, "IT8665E (8665)");
        assert!(why.contains("ITE"), "{why}");
        assert!(!f.open);
        // After its way out it gets SMSC's key, does not answer it, and gets no AA.
        assert_eq!(&f.writes[f.writes.len() - 5..], &[(0x2e, 0x02), (0x2f, 0x02), (0x2e, 0x55), (0x2e, CHIP_ID), (0x2e, CHIP_ID + 1)]);
    }

    #[test]
    fn an_smsc_chip_that_ites_key_opened_is_left_with_its_own_way_out() {
        // ITE's key ends with SMSC's. The id is one LibreHardwareMonitor has no name for.
        let mut f = Fake { key: SMSC_KEY.to_vec(), at: 0, ..Fake::default() };
        f.global.extend([(CHIP_ID, 0xc6), (CHIP_ID + 1, 0x01)]);
        let Slot::Unread { id, why } = detect(&mut f, 0).unwrap() else { panic!("read") };
        assert_eq!(id, "c601");
        assert!(why.contains("SMSC"), "{why}");
        assert!(!f.open, "left configuration mode");
        assert_eq!(f.writes.iter().map(|w| w.1).collect::<Vec<_>>(), [
            0x87, 0x87, CHIP_ID, CHIP_REVISION, // Nuvoton's key: no answer
            0x87, 0x01, 0x55, 0x55, CHIP_ID, CHIP_ID + 1, // ITE's key: an id camless does not know
            0x02, 0x02, // ITE's way out, which this chip does not know
            0x55, CHIP_ID, CHIP_ID + 1, // SMSC's key: it still answers
            0xaa,
        ]);
        assert!(f.writes.iter().all(|&(port, _)| port == 0x2e || port == 0x2f));
    }

    #[test]
    fn a_chip_whose_id_cannot_be_read_is_still_sent_the_way_out() {
        let mut f = nct6798();
        f.dead = Some(0x2f);
        assert!(detect(&mut f, 0).is_err());
        assert_eq!(f.writes, [(0x2e, 0x87), (0x2e, 0x87), (0x2e, CHIP_ID), (0x2e, 0xaa)]);
        assert!(!f.open, "left configuration mode");
    }

    #[test]
    fn a_fan_read_that_fails_leaves_the_nuvoton_on_bank_0() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.writes.clear();
        f.dead = Some(m.base + 6);
        assert!(m.fans(&mut f).is_err());
        assert_eq!(f.bank, 0);
        assert_eq!(f.writes[f.writes.len() - 2..], [(m.base + 5, NUVOTON_BANK), (m.base + 6, 0)]);
    }

    #[test]
    fn a_nuvoton_output_is_set_manual_then_given_its_duty_and_gets_back_what_it_had() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        // The fourth output, under the BIOS's Smart Fan IV at a duty of 0x66.
        f.registers.extend([(0x802, 0x41), (0x809, 0x66), (0x013, 0x66)]);
        assert_eq!(m.duties(&mut f).unwrap()[3], 0x66);
        assert!(!m.manual(&mut f, 3).unwrap());
        let before = m.before(&mut f, 3).unwrap();
        assert_eq!(before, Before { mode: 0x41, duty: 0x66 });

        f.writes.clear();
        assert!(m.set(&mut f, 3, 0xff).unwrap());
        assert_eq!(monitor_writes(&f, m.base), [(0x802, 0x00), (0x809, 0xff)], "LibreHardwareMonitor's SetControl");
        assert!(m.manual(&mut f, 3).unwrap());
        assert_eq!(f.bank, 0, "left on bank 0");

        f.writes.clear();
        m.restore(&mut f, 3, before).unwrap();
        assert_eq!(monitor_writes(&f, m.base), [(0x802, 0x41), (0x809, 0x66)], "RestoreDefaultFanControl");
        assert_eq!(f.bank, 0);
        assert!(f.writes.iter().all(|&(port, _)| port == m.base + 5 || port == m.base + 6));
    }

    #[test]
    fn the_last_two_outputs_of_a_late_nuvoton_read_their_duty_at_a09_and_b09() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.registers.extend([(0x001, 10), (0x015, 50), (0xa09, 60), (0xb09, 70), (0x017, 1), (0x029, 2)]);
        assert_eq!(m.duties(&mut f).unwrap(), [10, 0, 0, 0, 50, 60, 70]);
        assert_eq!(nuvoton_chip(0xd4, 0x23).unwrap().controls, 6);
        assert_eq!(nuvoton_chip(0xc5, 0x62).unwrap().controls, 5);
    }

    #[test]
    fn an_output_the_chip_keeps_out_of_manual_mode_is_not_set() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.registers.insert(0x102, 0x41);
        f.stuck = Some((0x102, 0x41));
        assert!(!m.set(&mut f, 0, 0x80).unwrap());
        assert_eq!(f.bank, 0);
    }

    #[test]
    fn a_duty_that_reads_back_as_another_is_an_error_to_try_again() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        // The write went elsewhere: the register still has the BIOS's duty.
        f.stuck = Some((0x109, 0x66));
        let e = m.set(&mut f, 0, 0xff).unwrap_err();
        assert!(format!("{e:#}").contains("reads back a duty of 0x66 after 0xff"), "{e:#}");
        assert_eq!(f.bank, 0);
        // An output that keeps six bits of the duty has taken it.
        f.stuck = Some((0x109, 0x7c));
        assert!(m.set(&mut f, 0, 0x7f).unwrap());
    }

    #[test]
    fn an_output_that_reads_back_as_still_camless_is_not_given_back() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.registers.extend([(0x102, 0x41), (0x109, 0x66)]);
        let before = m.before(&mut f, 0).unwrap();
        assert!(m.set(&mut f, 0, 0xff).unwrap());
        // The mode's write went elsewhere: the output is still in manual mode.
        f.stuck = Some((0x102, 0x00));
        let e = m.restore(&mut f, 0, before).unwrap_err();
        assert!(format!("{e:#}").contains("reads back mode 0x00 after 0x41"), "{e:#}");
        assert_eq!(f.bank, 0);
        f.stuck = None;
        m.restore(&mut f, 0, before).unwrap();
        // An output the BIOS itself kept in manual mode has its duty back, or is not back.
        let fixed = Before { mode: 0x00, duty: 0x80 };
        f.stuck = Some((0x109, 0xff));
        assert!(m.restore(&mut f, 0, fixed).is_err());
        f.stuck = None;
        m.restore(&mut f, 0, fixed).unwrap();
    }

    #[test]
    fn the_n7_z390_names_the_header_its_owner_saw() {
        let chip = ite_chip(0x8625).unwrap();
        let n7 = on_board(chip, Some("NZXT N7 Z390"));
        assert_eq!((n7.label(0), n7.label(1), n7.label(2)), (Some("CPU_FAN"), Some("AIO_PUMP"), None));
        assert_eq!(Chip { labels: &[], ..n7 }, chip);
        assert_eq!(on_board(chip, Some("NZXT N7 Z490")), chip);
        assert_eq!(on_board(chip, None), chip);
        let other = ite_chip(0x8686).unwrap();
        assert_eq!(on_board(other, Some("NZXT N7 Z390")), other);
    }

    #[test]
    fn the_d42a_of_an_x870e_nova_wifi_reads_its_last_two_duties_at_a09_and_b09() {
        let chip = nuvoton_chip(0xd4, 0x2a).unwrap();
        assert_eq!(on_board(chip, Some("ASRock X870E Taichi")), chip);
        assert_eq!(on_board(chip, None), chip);
        let nova = on_board(chip, Some("ASRock X870E Nova WiFi"));
        assert_eq!((nova.name, nova.late_outputs, nova.controls, nova.fans), ("NCT5585D", true, 7, 7));
        // Only that id: another chip on a board of that name is what it is.
        let other = nuvoton_chip(0xd4, 0x2b).unwrap();
        assert_eq!(on_board(other, Some("ASRock X870E Nova WiFi")), other);

        let mut f = nct6798();
        let Slot::Monitor(mut m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.registers.extend([(0xa09, 60), (0xb09, 70), (0x017, 1), (0x029, 2)]);
        m.chip = chip;
        assert_eq!(m.duties(&mut f).unwrap()[5..], [1, 2]);
        m.chip = nova;
        assert_eq!(m.duties(&mut f).unwrap()[5..], [60, 70]);
    }

    #[test]
    fn a_nuvoton_whose_id_read_fails_is_left_on_bank_0() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.bank = 0;
        f.dead = Some(m.base + 6);
        assert!(m.answers(&mut f).is_err());
        assert_eq!(f.bank, 0);
    }

    #[test]
    fn no_output_past_the_chips_own_and_none_on_an_ite_is_written() {
        let mut f = nct6798();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.writes.clear();
        assert!(m.set(&mut f, 7, 0xff).is_err());
        assert!(f.writes.is_empty());

        let mut f = it8686();
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        f.writes.clear();
        assert_eq!(m.chip.controls, 0);
        assert!(m.set(&mut f, 0, 0xff).is_err() && m.before(&mut f, 0).is_err() && m.restore(&mut f, 0, Before { mode: 0, duty: 0 }).is_err());
        assert!(m.duties(&mut f).unwrap().is_empty());
        assert!(f.writes.is_empty(), "an ITE gets no write");
    }

    #[test]
    fn a_chip_is_left_when_finding_its_monitor_fails() {
        let mut f = nct6798();
        f.no_bars = true;
        assert!(detect(&mut f, 0).is_err());
        assert!(!f.open, "left configuration mode");
        assert_eq!(f.writes.last(), Some(&(0x2e, 0xaa)));
        assert_eq!(f.global[&NUVOTON_OPTIONS], 0x1f, "its options are not touched");

        let mut f = it8686();
        f.no_bars = true;
        assert!(detect(&mut f, 0).is_err());
        assert!(!f.open, "left configuration mode");
        assert_eq!(&f.writes[f.writes.len() - 2..], &[(0x2e, 0x02), (0x2f, 0x02)]);
    }

    #[test]
    fn the_second_ite_chip_at_4e_is_named_and_sent_nothing_more() {
        // An IT8792E as a Gigabyte B450 AORUS ELITE has it: at 4E, in configuration
        // mode before anything was sent.
        let mut f = Fake { key: vec![0x87, 0x01, 0x55, 0xaa], at: 1, open: true, ..Fake::default() };
        f.global.extend([(CHIP_ID, 0x87), (CHIP_ID + 1, 0x33)]);
        let Slot::Unread { id, why } = detect(&mut f, 1).unwrap() else { panic!("read") };
        assert_eq!(id, "IT8792E (8733)");
        assert!(why.contains("second ITE chip"), "{why}");
        // The key and the two reads of its id, and no AA: its state is as it was.
        assert_eq!(f.writes, [(0x4e, 0x87), (0x4e, 0x87), (0x4e, CHIP_ID), (0x4e, CHIP_REVISION)]);
        assert!(f.open);
    }

    #[test]
    fn an_ite_left_in_configuration_mode_at_2e_is_still_read() {
        let mut f = it8686();
        f.open = true;
        let Slot::Monitor(m) = detect(&mut f, 0).unwrap() else { panic!("no monitor") };
        assert_eq!(m.chip.name, "IT8686E");
        assert!(!f.writes.contains(&(0x2e, 0xaa)), "no Nuvoton exit to an ITE chip");
        assert!(!f.open);
    }

    #[test]
    fn an_empty_slot_gets_the_two_keys_at_2e_and_one_at_4e() {
        let mut f = Fake { key: vec![0xde, 0xad], at: 0, ..Fake::default() };
        assert_eq!(detect(&mut f, 0).unwrap(), Slot::Empty);
        assert_eq!(f.writes.iter().filter(|w| w.0 == 0x2e).map(|w| w.1).collect::<Vec<_>>(), [
            0x87, 0x87, CHIP_ID, CHIP_REVISION, 0x87, 0x01, 0x55, 0x55, CHIP_ID, CHIP_ID + 1
        ]);
        f.writes.clear();
        assert_eq!(detect(&mut f, 1).unwrap(), Slot::Empty);
        assert_eq!(f.writes, [(0x4e, 0x87), (0x4e, 0x87), (0x4e, CHIP_ID), (0x4e, CHIP_REVISION)]);
        assert!(detect(&mut f, 2).is_err());
    }

    #[test]
    fn a_base_address_that_changes_between_reads_is_refused() {
        let mut f = nct6798();
        f.bases.insert(NUVOTON_MONITOR, 0x0000);
        let Slot::Unread { id, why } = detect(&mut f, 0).unwrap() else { panic!("read") };
        assert_eq!(id, "NCT6798D (d42b)");
        assert!(why.contains("0x0000"), "{why}");
        assert_eq!(f.global[&NUVOTON_OPTIONS], 0x1f, "no unlock without a monitor");
        assert!(!f.open);
    }

    #[test]
    fn ite_counts_follow_librehardwaremonitor() {
        assert_eq!(ite_rpm(0x3f), None);
        assert_eq!(ite_rpm(0x40), Some(10547));
        assert_eq!(ite_rpm(0xfffe), Some(10));
        assert_eq!(ite_rpm(0xffff), Some(0));
    }
}
