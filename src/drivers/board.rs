//! The motherboard's fan headers, with `[devices] motherboard` on: a CPU fan, case
//! fans, or a pump that takes its speed from a header, as most AIOs without software
//! do. The BIOS drives every header until camless gives it a curve, and gets it back
//! when camless lets go or stops.
//!
//! On Linux the kernel's Super I/O drivers (`nct6775`, `it87`, `f71882fg`,
//! `w83627ehf`) do the chip's work, and camless writes their hwmon files, as Nexus's
//! `LinuxFanControlProvider` and lm-sensors' `fancontrol` do: `pwmN_enable` 1 for a
//! duty of its own, `pwmN` 0..255, `fanN_input` in rpm. Back to the BIOS is the
//! `pwmN_enable` the header had before.
//!
//! On Windows camless reads and writes the chip's registers itself, through PawnIO's
//! `LpcIO` module (`superio`), and only with `LpcIO.bin` next to camless.exe. It sets
//! the outputs of the Nuvoton chips `superio` lists, as LibreHardwareMonitor does:
//! manual mode and a duty, and back the mode and duty the output had. An ITE chip is
//! read only. Nothing says which output a header is wired to, so a header gets a
//! duty only after a scan of the headers saw a fan follow it (`needs_scan`).
//!
//! Experimental: nobody has run camless on a motherboard yet. On Windows the reading
//! was run on one board with an ITE chip; no output has been set on hardware.

use super::{Bus, Driver, Found, Model, Vendor};
use anyhow::Result;
use hidapi::HidApi;

pub const MODEL: Model =
    Model { bus: Bus::Host, experimental: true, vendor: Some(&FAN_APPS), ..Model::hid(0, 0, "motherboard", "Motherboard", open) };

/// Other programs that set the headers. While one runs, camless leaves them to it, as
/// it leaves another brand's hub to that brand's app.
pub static FAN_APPS: Vendor = Vendor {
    name: "Fan control",
    app: "Another fan control program (FanControl, LibreHardwareMonitor, CoolerControl)",
    processes: &[
        "fancontrol.exe",
        "librehardwaremonitor.exe",
        "openhardwaremonitor.exe",
        "argusmonitor.exe",
        "speedfan.exe",
        "coolercontrold",
        "thinkfan",
    ],
};

/// A duty as the chip's 0..255.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub fn raw(duty: u8) -> u8 {
    ((u32::from(duty.min(100)) * 255 + 50) / 100) as u8
}

/// The chip's 0..255 as a duty.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub fn duty(raw: u8) -> u8 {
    ((u32::from(raw) * 100 + 127) / 255) as u8
}

/// The motherboard's chips with fan headers camless can set, or on Windows read.
pub fn found() -> Vec<Found> {
    #[cfg(target_os = "linux")]
    return os::found(std::path::Path::new("/sys/class/hwmon"));
    #[cfg(windows)]
    return pawn::found();
    #[cfg(not(any(target_os = "linux", windows)))]
    return Vec::new();
}

/// Gives back the headers a camless that stopped without handing them back had
/// taken, whatever the settings say now: a header left at a duty does not speed up
/// when it gets hot.
pub fn hand_back_abandoned() {
    #[cfg(target_os = "linux")]
    os::hand_back_abandoned();
    #[cfg(windows)]
    pawn::hand_back_abandoned();
}

fn open(_api: &HidApi, found: &Found) -> Result<Box<dyn Driver>> {
    #[cfg(target_os = "linux")]
    return Ok(Box::new(os::Board::open(found, os::board_name(found)?)?));
    #[cfg(windows)]
    return pawn::open(found);
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = found;
        anyhow::bail!("camless sets motherboard fan headers on Linux and Windows only")
    }
}

/// A board's fan chip camless reads and writes itself, as on Windows: the headers it
/// has taken, what they had before, and how they go back.
#[cfg(any(windows, test))]
pub mod direct {
    use super::{duty, raw};
    use crate::drivers::superio::Before;
    use crate::drivers::{Driver, FanReading, Model, Reading};
    use anyhow::{bail, Context, Result};
    use camless_core::lighting::Lighting;
    use camless_core::status::{Device, FanChannel, Unit};
    use std::collections::{BTreeMap, HashSet};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// One fan chip: its speed readings and the outputs camless can set.
    pub trait Chip {
        /// What the chip's outputs are kept under: its name and where its monitor
        /// is, `NCT6798D-0290`, which no other chip on the board has.
        fn name(&self) -> &str;
        /// Speed readings on the chip.
        fn readings(&self) -> usize;
        /// Outputs camless can set, the first of the readings.
        fn outputs(&self) -> usize;
        /// What the board prints at a reading's header, where that is known.
        fn label(&self, _reading: usize) -> Option<&str> {
            None
        }
        /// Every reading and output now, and which of `held` are no longer in manual
        /// mode.
        fn read(&mut self, held: &[usize]) -> Result<Sample>;
        fn before(&mut self, output: usize) -> Result<Before>;
        /// False when the chip did not keep the output in manual mode. An error is
        /// one the next try may not meet: the bus was busy, a write went elsewhere.
        fn set(&mut self, output: usize, raw: u8) -> Result<bool>;
        fn restore(&mut self, output: usize, before: Before) -> Result<()>;
    }

    #[derive(Clone, Debug, Default)]
    pub struct Sample {
        pub rpm: Vec<Option<u32>>,
        /// Each output's duty, 0 to 255.
        pub duty: Vec<u8>,
        /// Outputs camless holds that the chip took out of manual mode, as the BIOS
        /// does when the computer wakes up.
        pub lost: Vec<usize>,
    }

    /// The outputs this process's open chips hold, by chip name and output.
    static HELD: Mutex<Option<HashSet<(String, usize)>>> = Mutex::new(None);
    /// Outputs a chip did not keep in manual mode: read only until the service starts
    /// again, so one such output does not close the board over and over.
    static REFUSED: Mutex<Option<HashSet<(String, usize)>>> = Mutex::new(None);

    fn in_set(set: &Mutex<Option<HashSet<(String, usize)>>>, key: &(String, usize)) -> bool {
        set.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(key))
    }

    fn put(set: &Mutex<Option<HashSet<(String, usize)>>>, key: (String, usize), on: bool) {
        let mut set = set.lock().unwrap_or_else(|e| e.into_inner());
        let set = set.get_or_insert_with(HashSet::new);
        if on {
            set.insert(key);
        } else {
            set.remove(&key);
        }
    }

    /// The file's lines: a chip's name, an output, and the mode and duty it had, by
    /// tabs. A line that is not exactly that is not camless's and is left out.
    fn load(file: &Path) -> Result<BTreeMap<(String, usize), Before>> {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            // Not empty, for all camless knows: writing it now would drop its lines.
            Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
        };
        Ok(text
            .lines()
            .filter_map(|l| {
                let p: Vec<&str> = l.split('\t').collect();
                let [chip, output, mode, duty] = p[..] else { return None };
                let named = !chip.is_empty() && chip.len() <= 32 && chip.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
                let output = output.parse::<usize>().ok().filter(|o| *o < 16)?;
                named.then_some(((chip.to_string(), output), Before { mode: mode.parse().ok()?, duty: duty.parse().ok()? }))
            })
            .collect())
    }

    /// Changes the file of taken outputs.
    fn with_taken<T>(file: &Path, change: impl FnOnce(&mut BTreeMap<(String, usize), Before>) -> T) -> Result<T> {
        let what = || format!("writing {}", file.display());
        let mut all = load(file)?;
        let old = all.clone();
        let out = change(&mut all);
        if all == old {
            return Ok(out);
        }
        if all.is_empty() {
            return match fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(what),
                _ => Ok(out),
            };
        }
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).with_context(what)?;
        }
        let text: String = all.iter().map(|((chip, o), b)| format!("{chip}\t{o}\t{}\t{}\n", b.mode, b.duty)).collect();
        let new = file.with_extension("new");
        fs::write(&new, text).and_then(|()| fs::rename(&new, file)).with_context(what)?;
        Ok(out)
    }

    /// Gives back the outputs the file lists that no open chip of this process
    /// holds: a crashed camless's, and this one's that a chip it closed did not take
    /// back. A line for a chip that is not among `chips` is another board's and is
    /// dropped, but only when `all_read`: a chip that answered and was not read this
    /// time may be the line's, and keeps it for the next time.
    pub fn hand_back_abandoned_in(file: &Path, chips: &mut [&mut dyn Chip], all_read: bool) {
        if !file.exists() {
            return;
        }
        let _ = with_taken(file, |all| {
            all.retain(|key, before| {
                if in_set(&HELD, key) {
                    return true;
                }
                match chips.iter_mut().find(|c| c.name() == key.0 && key.1 < c.outputs()) {
                    Some(chip) => chip.restore(key.1, *before).is_err(),
                    None => !all_read,
                }
            });
        });
    }

    /// Settles a file from before the computer last started. The BIOS has set the
    /// chip again since, so what the file says an output had is what it has now, and
    /// the line goes. Except on a board whose BIOS leaves an output as it finds it:
    /// there the output is still in manual mode, at camless's last duty, and gets
    /// back what the file says. An output the BIOS itself keeps at a fixed duty gets
    /// the same, which is what that BIOS gave it at an earlier start.
    ///
    /// A line stays, and is settled as [`hand_back_abandoned_in`] does later, when
    /// the output's mode could not be read, when it did not go back, and when its
    /// chip was not read this time (`all_read` is false).
    pub fn hand_back_stale_in(file: &Path, chips: &mut [&mut dyn Chip], all_read: bool) {
        if !file.exists() {
            return;
        }
        let _ = with_taken(file, |all| {
            for (key, before) in std::mem::take(all) {
                let stays = if in_set(&HELD, &key) {
                    true
                } else {
                    match chips.iter_mut().find(|c| c.name() == key.0 && key.1 < c.outputs()) {
                        None => !all_read,
                        Some(chip) => match chip.read(&[key.1]) {
                            // `lost` is the outputs no longer in manual mode.
                            Ok(sample) if sample.lost.contains(&key.1) => false,
                            Ok(_) => chip.restore(key.1, before).is_err(),
                            Err(_) => true,
                        },
                    }
                };
                if stays {
                    all.insert(key, before);
                }
            }
        });
    }

    /// How many times in a row an output may fail to take a duty before it is read
    /// only: one try each time the service sets its fans.
    const TRIES: u8 = 3;

    struct Header {
        id: &'static str,
        name: String,
        /// Whether camless can set it: an output of the chip, and not one it refused.
        output: bool,
        /// What the output had before camless took it; None while the BIOS has it.
        before: Option<Before>,
        lost: bool,
        /// Tries in a row that failed to give it a duty.
        failed: u8,
    }

    /// The headers of one chip.
    pub struct Board<C: Chip> {
        model: &'static Model,
        name: String,
        chip: C,
        headers: Vec<Header>,
        taken: PathBuf,
    }

    impl<C: Chip> Board<C> {
        /// `name` is the board's, with its chip. Outputs the file lists for this chip
        /// are this board's again, with what they had before.
        pub fn open(model: &'static Model, name: String, chip: C, taken: PathBuf) -> Result<Board<C>> {
            // A file that cannot be read keeps its lines for a later start.
            let kept = load(&taken).unwrap_or_default();
            let headers = (0..chip.readings())
                .map(|i| {
                    let key = (chip.name().to_string(), i);
                    let output = i < chip.outputs() && !in_set(&REFUSED, &key);
                    Header {
                        id: crate::drivers::static_id(&format!("fan{}", i + 1)),
                        name: chip.label(i).map_or_else(|| format!("Fan {}", i + 1), String::from),
                        output,
                        // Also of an output that is read only now: it still gets
                        // back what it had.
                        before: kept.get(&key).copied(),
                        lost: false,
                        failed: 0,
                    }
                })
                .collect::<Vec<_>>();
            if headers.is_empty() {
                bail!("the {name} has no fan reading");
            }
            for i in 0..headers.len() {
                put(&HELD, (chip.name().to_string(), i), true);
            }
            Ok(Board { model, name, chip, headers, taken })
        }

        fn key(&self, i: usize) -> (String, usize) {
            (self.chip.name().to_string(), i)
        }

        /// Hands one output back to the BIOS. It stays camless's until that works.
        fn hand_back(&mut self, i: usize) -> Result<()> {
            let Some(before) = self.headers[i].before else { return Ok(()) };
            self.chip.restore(i, before)?;
            self.headers[i].before = None;
            self.headers[i].lost = false;
            self.headers[i].failed = 0;
            let key = self.key(i);
            // A line left behind gives the output the same mode again later: no harm.
            let _ = with_taken(&self.taken, |all| {
                all.remove(&key);
            });
            Ok(())
        }
    }

    impl<C: Chip> Driver for Board<C> {
        fn describe(&self) -> Device {
            Device {
                name: self.name.clone(),
                verified: false,
                experimental: self.model.is_experimental(),
                fans: self
                    .headers
                    .iter()
                    .map(|h| FanChannel { id: h.id.into(), name: h.name.clone(), read_only: !h.output, ..Default::default() })
                    .collect(),
                ..Default::default()
            }
        }

        fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
            Vec::new()
        }

        fn poll(&mut self) -> Result<Reading> {
            let held: Vec<usize> = (0..self.headers.len()).filter(|&i| self.headers[i].before.is_some()).collect();
            let sample = self.chip.read(&held)?;
            let mut fans = Vec::new();
            for (i, h) in self.headers.iter_mut().enumerate() {
                h.lost = sample.lost.contains(&i);
                let rpm = sample.rpm.get(i).copied().flatten().map(|r| r.min(u32::from(u16::MAX)) as u16);
                let d = sample.duty.get(i).copied().filter(|_| h.output).map(duty);
                fans.push((h.id, FanReading { rpm, duty: d, connected: None }));
            }
            Ok(Reading { sensors: Vec::new(), fans })
        }

        fn needs_duty(&self, channel: &str) -> bool {
            self.headers.iter().any(|h| h.id == channel && (h.lost || h.failed > 0))
        }

        fn needs_scan(&self) -> bool {
            true
        }

        fn set_duties(&mut self, duties: &[(&str, u8)]) -> Result<()> {
            for &(fan, d) in duties {
                let Some(i) = self.headers.iter().position(|h| h.id == fan) else { bail!("no fan {fan:?} on the {}", self.name) };
                // A reading without an output, or an output the chip refused.
                if !self.headers[i].output {
                    continue;
                }
                if self.headers[i].before.is_none() {
                    let before = self.chip.before(i)?;
                    let key = self.key(i);
                    // Written down first: an output camless could not give back after
                    // a crash would keep its last duty however hot it gets.
                    with_taken(&self.taken, |all| {
                        all.insert(key, before);
                    })?;
                    self.headers[i].before = Some(before);
                }
                // Manual mode with every duty, as LibreHardwareMonitor sets it: also
                // what puts back an output the BIOS took when the computer woke up.
                let why = match self.chip.set(i, raw(d)) {
                    Ok(true) => {
                        self.headers[i].lost = false;
                        self.headers[i].failed = 0;
                        continue;
                    }
                    Ok(false) => format!("the {} does not keep fan output {} in manual mode", self.chip.name(), i + 1),
                    Err(e) => {
                        // The bus was busy, or the write went elsewhere: the next
                        // time the service sets its fans this one is set again.
                        self.headers[i].failed += 1;
                        if self.headers[i].failed < TRIES {
                            continue;
                        }
                        format!("{e:#}, {TRIES} times in a row")
                    }
                };
                put(&REFUSED, self.key(i), true);
                let back = self.hand_back(i);
                self.headers[i].output = false;
                let back = match back {
                    Ok(()) => "handed back".to_string(),
                    Err(b) => format!("not handed back yet ({b:#})"),
                };
                bail!("{why}: fan {} is read only from now on, {back}", i + 1);
            }
            Ok(())
        }

        fn set_lighting(&mut self, light: &str, _: &Lighting) -> Result<()> {
            bail!("no light {light:?} on the {}", self.name)
        }

        fn release_unused(&mut self, used: &[&str]) -> Result<()> {
            let mut first = Ok(());
            for i in 0..self.headers.len() {
                if used.contains(&self.headers[i].id) {
                    continue;
                }
                let r = self.hand_back(i);
                if first.is_ok() {
                    first = r;
                }
            }
            first
        }

        fn release(&mut self) -> Result<()> {
            self.release_unused(&[])
        }
    }

    /// Closing for any reason, a lost chip or a crash of the service's thread
    /// included, gives the outputs back.
    impl<C: Chip> Drop for Board<C> {
        fn drop(&mut self) {
            let _ = self.release();
            // One that did not go back is nobody's now: the next scan tries again.
            for i in 0..self.headers.len() {
                put(&HELD, self.key(i), false);
            }
        }
    }
}

#[cfg(test)]
mod direct_tests {
    use super::direct::{hand_back_abandoned_in, hand_back_stale_in, Board, Chip, Sample};
    use super::MODEL;
    use crate::drivers::superio::Before;
    use crate::drivers::Driver;
    use anyhow::{bail, Result};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    /// A chip with four speed readings and three outputs, under the BIOS's mode
    /// 0x41 at a duty of 0x66 until camless takes an output.
    #[derive(Default)]
    struct State {
        mode: [u8; 3],
        duty: [u8; 3],
        /// Outputs the chip does not keep in manual mode.
        keeps: Vec<usize>,
        /// How many of the next tries to set an output fail, as with the bus busy.
        busy: u8,
        /// Giving an output back fails.
        no_restore: bool,
        /// Reading the chip fails.
        no_read: bool,
        writes: Vec<String>,
    }

    #[derive(Clone)]
    struct Fake {
        name: &'static str,
        state: Arc<Mutex<State>>,
    }

    impl Fake {
        /// Each test has a chip of its own name: what is held is kept by name, for
        /// the whole process.
        fn new(name: &'static str) -> Fake {
            Fake { name, state: Arc::new(Mutex::new(State { mode: [0x41; 3], duty: [0x66; 3], ..State::default() })) }
        }

        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap()
        }
    }

    impl Chip for Fake {
        fn name(&self) -> &str {
            self.name
        }

        fn readings(&self) -> usize {
            4
        }

        fn outputs(&self) -> usize {
            3
        }

        fn read(&mut self, held: &[usize]) -> Result<Sample> {
            let s = self.state();
            if s.no_read {
                bail!("the bus is busy");
            }
            Ok(Sample {
                rpm: vec![Some(1200), Some(0), None, Some(70_000)],
                duty: s.duty.to_vec(),
                lost: held.iter().copied().filter(|&i| s.mode[i] & 0xf0 != 0).collect(),
            })
        }

        fn before(&mut self, output: usize) -> Result<Before> {
            let s = self.state();
            Ok(Before { mode: s.mode[output], duty: s.duty[output] })
        }

        fn set(&mut self, output: usize, raw: u8) -> Result<bool> {
            let mut s = self.state();
            if s.busy > 0 {
                s.busy -= 1;
                bail!("another program holds the ISA bus");
            }
            s.writes.push(format!("set {output} {raw}"));
            if s.keeps.contains(&output) {
                return Ok(false);
            }
            (s.mode[output], s.duty[output]) = (0, raw);
            Ok(true)
        }

        fn restore(&mut self, output: usize, before: Before) -> Result<()> {
            let mut s = self.state();
            if s.no_restore {
                bail!("another program holds the ISA bus");
            }
            s.writes.push(format!("restore {output} {} {}", before.mode, before.duty));
            (s.mode[output], s.duty[output]) = (before.mode, before.duty);
            Ok(())
        }
    }

    fn taken(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("camless-direct-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("taken-fans")
    }

    fn open(chip: &Fake, file: &PathBuf) -> Board<Fake> {
        Board::open(&MODEL, format!("Example Z790 ({})", chip.name), chip.clone(), file.clone()).unwrap()
    }

    #[test]
    fn an_output_is_taken_only_when_given_a_duty_and_gets_back_what_it_had() {
        let chip = Fake::new("TAKE1");
        let file = taken("take");
        let mut b = open(&chip, &file);
        assert!(b.needs_scan());
        let d = b.describe();
        assert_eq!(d.fans.iter().map(|f| (f.id.as_str(), f.read_only)).collect::<Vec<_>>(), [
            ("fan1", false),
            ("fan2", false),
            ("fan3", false),
            ("fan4", true),
        ]);
        let r = b.poll().unwrap();
        assert_eq!(r.fans[0].1.rpm, Some(1200));
        assert_eq!(r.fans[0].1.duty, Some(40), "0x66 of 255");
        assert_eq!((r.fans[2].1.rpm, r.fans[3].1.rpm, r.fans[3].1.duty), (None, Some(u16::MAX), None));
        assert!(!file.exists() && chip.state().writes.is_empty(), "reading takes nothing");

        b.set_duties(&[("fan2", 100)]).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "TAKE1\t1\t65\t102\n", "what it had, written down first");
        assert_eq!(chip.state().writes, ["set 1 255"]);
        // A reading without an output takes no duty and no write.
        b.set_duties(&[("fan4", 100)]).unwrap();
        assert_eq!(chip.state().writes.len(), 1);

        b.release_unused(&["fan1"]).unwrap();
        assert_eq!(chip.state().writes[1], "restore 1 65 102");
        assert!(!file.exists(), "nothing taken, no file");
        let now = chip.state();
        assert_eq!((now.mode[1], now.duty[1]), (0x41, 0x66));
    }

    #[test]
    fn closing_the_board_gives_every_output_back() {
        let chip = Fake::new("CLOSE1");
        let file = taken("close");
        let mut b = open(&chip, &file);
        b.set_duties(&[("fan1", 50), ("fan3", 70)]).unwrap();
        drop(b);
        assert_eq!(chip.state().mode, [0x41; 3]);
        assert!(!file.exists());
    }

    #[test]
    fn outputs_of_a_camless_that_crashed_go_back_at_the_next_start() {
        let chip = Fake::new("CRASH1");
        let file = taken("crash");
        let mut b = open(&chip, &file);
        b.set_duties(&[("fan1", 30)]).unwrap();
        // Held by this process: left alone.
        hand_back_abandoned_in(&file, &mut [&mut chip.clone()], true);
        assert_eq!(chip.state().mode[0], 0);
        // The process ends without handing back; the next one holds nothing.
        let text = std::fs::read_to_string(&file).unwrap();
        drop(b);
        {
            let mut now = chip.state();
            (now.mode[0], now.duty[0]) = (0, 77);
        }
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("{text}OTHER\t0\t1\t2\nnot a line\nCRASH1\t9\t1\t2\n")).unwrap();
        hand_back_abandoned_in(&file, &mut [&mut chip.clone()], true);
        let now = chip.state();
        assert_eq!((now.mode[0], now.duty[0]), (0x41, 0x66));
        assert!(!file.exists(), "another board's line and what is not a line are dropped");
        assert!(!now.writes.iter().any(|w| w.starts_with("restore 9")), "no output the chip does not have");
    }

    #[test]
    fn an_output_the_chip_keeps_is_handed_back_and_read_only_from_then_on() {
        let chip = Fake::new("KEEPS1");
        chip.state().keeps.push(2);
        let file = taken("keeps");
        let mut b = open(&chip, &file);
        let e = b.set_duties(&[("fan3", 60)]).unwrap_err();
        assert!(format!("{e:#}").contains("fan 3 is read only from now on, handed back"), "{e:#}");
        assert_eq!(chip.state().writes, ["set 2 153", "restore 2 65 102"]);
        assert!(!file.exists());
        drop(b);
        let b = open(&chip, &file);
        assert!(b.describe().fans[2].read_only && !b.describe().fans[1].read_only);
    }

    #[test]
    fn a_try_that_fails_is_made_again_and_three_in_a_row_make_the_output_read_only() {
        let chip = Fake::new("BUSY1");
        let file = taken("busy");
        let mut b = open(&chip, &file);
        chip.state().busy = 2;
        b.set_duties(&[("fan1", 40)]).unwrap();
        assert!(b.needs_duty("fan1"), "asks for its duty again");
        assert!(file.exists(), "what it had is written down before the first try");
        b.set_duties(&[("fan1", 40)]).unwrap();
        b.set_duties(&[("fan1", 40)]).unwrap();
        assert!(!b.needs_duty("fan1"));
        assert_eq!(chip.state().writes, ["set 0 102"]);
        assert!(!b.describe().fans[0].read_only);

        // The count starts again after a try that worked.
        chip.state().busy = 3;
        b.set_duties(&[("fan1", 50)]).unwrap();
        b.set_duties(&[("fan1", 50)]).unwrap();
        let e = b.set_duties(&[("fan1", 50)]).unwrap_err();
        assert!(format!("{e:#}").contains("3 times in a row: fan 1 is read only from now on, handed back"), "{e:#}");
        assert_eq!(chip.state().writes.last().unwrap(), "restore 0 65 102");
        assert!(!file.exists());
    }

    #[test]
    fn an_output_that_did_not_go_back_is_given_back_by_the_board_opened_next() {
        let chip = Fake::new("STAYS1");
        chip.state().keeps.push(0);
        chip.state().no_restore = true;
        let file = taken("stays");
        let mut b = open(&chip, &file);
        let e = b.set_duties(&[("fan1", 60)]).unwrap_err();
        assert!(format!("{e:#}").contains("not handed back yet"), "{e:#}");
        drop(b);
        assert!(file.exists(), "still written down");
        // Read only now, and still this board's to give back.
        let mut b = open(&chip, &file);
        assert!(b.describe().fans[0].read_only);
        chip.state().no_restore = false;
        b.release_unused(&[]).unwrap();
        assert_eq!(chip.state().writes.last().unwrap(), "restore 0 65 102");
        assert!(!file.exists());
    }

    #[test]
    fn a_file_from_before_the_last_start_gives_back_only_what_is_still_in_manual_mode() {
        let chip = Fake::new("STALE1");
        let file = taken("stale");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "STALE1\t0\t65\t102\nSTALE1\t1\t65\t102\nOTHER\t0\t1\t2\n").unwrap();
        // The BIOS set the first output again; the second it left as camless had it.
        {
            let mut now = chip.state();
            (now.mode[1], now.duty[1]) = (0, 128);
        }
        hand_back_stale_in(&file, &mut [&mut chip.clone()], true);
        assert_eq!(chip.state().writes, ["restore 1 65 102"]);
        assert!(!file.exists());
    }

    #[test]
    fn a_line_stays_while_its_output_cannot_be_read_or_its_chip_was_not_read() {
        let chip = Fake::new("WAIT1");
        let file = taken("wait");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "OTHER\t0\t1\t2\nWAIT1\t0\t65\t102\n").unwrap();
        {
            let mut now = chip.state();
            (now.mode[0], now.no_read) = (0, true);
        }
        // After a start of the computer: the mode is not read, and a chip that
        // answered was not read, which may be OTHER.
        hand_back_stale_in(&file, &mut [&mut chip.clone()], false);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "OTHER\t0\t1\t2\nWAIT1\t0\t65\t102\n");
        assert!(chip.state().writes.is_empty());
        chip.state().no_read = false;
        hand_back_abandoned_in(&file, &mut [&mut chip.clone()], false);
        assert_eq!(chip.state().writes, ["restore 0 65 102"]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "OTHER\t0\t1\t2\n");
        // Every chip that answers is read, and none is OTHER: another board's line.
        hand_back_abandoned_in(&file, &mut [&mut chip.clone()], true);
        assert!(!file.exists());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_written_over_and_nothing_is_taken() {
        let chip = Fake::new("UNREAD1");
        let file = taken("unread");
        // Not a file camless can read: a folder of that name.
        std::fs::create_dir_all(&file).unwrap();
        let mut b = open(&chip, &file);
        assert!(b.set_duties(&[("fan1", 40)]).is_err());
        assert!(chip.state().writes.is_empty() && file.is_dir());
    }

    #[test]
    fn an_output_the_bios_took_back_asks_for_its_duty_again() {
        let chip = Fake::new("LOST1");
        let file = taken("lost");
        let mut b = open(&chip, &file);
        b.set_duties(&[("fan1", 40)]).unwrap();
        b.poll().unwrap();
        assert!(!b.needs_duty("fan1"));
        // As after sleep: the BIOS's mode again.
        chip.state().mode[0] = 0x41;
        b.poll().unwrap();
        assert!(b.needs_duty("fan1") && !b.needs_duty("fan2"));
        b.set_duties(&[("fan1", 40)]).unwrap();
        b.poll().unwrap();
        assert!(!b.needs_duty("fan1"));
        // What it had before camless is still what it gets back, not the BIOS's mode
        // camless found after sleep.
        drop(b);
        assert_eq!(chip.state().writes.last().unwrap(), "restore 0 65 102");
    }
}

/// The board's fan chips on Windows, through PawnIO's `LpcIO` module.
#[cfg(windows)]
mod pawn {
    use super::{direct, MODEL};
    use crate::drivers::superio::{self, Before};
    use crate::drivers::{Driver, Found};
    use anyhow::{bail, Context, Result};
    use std::ffi::CString;
    use std::fs::File;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    /// One of `superio::chips`, by where its monitor is: the same chip however many
    /// of the board's chips answer when they are found again.
    struct Pawn {
        base: u16,
        chip: superio::Chip,
        /// The chip's name and its monitor's address, `NCT6798D-0290`.
        key: String,
    }

    impl Pawn {
        /// Runs `f` on the chip, if it is still the one found and still answers as its
        /// maker's: LibreHardwareMonitor sets nothing on a chip that does not.
        fn on<T>(&self, f: impl FnOnce(&superio::Monitor, &mut dyn superio::Ports) -> Result<T>) -> Result<Option<T>> {
            superio::with_chip(self.base, |m, io| {
                if m.chip.name != self.chip.name {
                    bail!("the board's fan chip is now a {}, not the {}", m.chip.name, self.chip.name);
                }
                if !m.answers(io)? {
                    return Ok(None);
                }
                f(m, io).map(Some)
            })
        }

        fn answering<T>(&self, f: impl FnOnce(&superio::Monitor, &mut dyn superio::Ports) -> Result<T>) -> Result<T> {
            self.on(f)?.with_context(|| format!("the {} stopped answering", self.chip.name))
        }
    }

    impl direct::Chip for Pawn {
        fn name(&self) -> &str {
            &self.key
        }

        fn readings(&self) -> usize {
            self.chip.fans
        }

        fn outputs(&self) -> usize {
            self.chip.controls
        }

        fn label(&self, reading: usize) -> Option<&str> {
            self.chip.label(reading)
        }

        fn read(&mut self, held: &[usize]) -> Result<direct::Sample> {
            let read = |m: &superio::Monitor, io: &mut dyn superio::Ports| {
                let mut lost = Vec::new();
                for &i in held {
                    if !m.manual(io, i)? {
                        lost.push(i);
                    }
                }
                Ok(direct::Sample { rpm: m.fans(io)?, duty: m.duties(io)?, lost })
            };
            if let Some(sample) = self.on(read)? {
                return Ok(sample);
            }
            // A Nuvoton whose ports the BIOS locked again, as after sleep: finding the
            // chips again clears the lock.
            superio::find_again()?;
            self.answering(read)
        }

        fn before(&mut self, output: usize) -> Result<Before> {
            self.answering(|m, io| m.before(io, output))
        }

        fn set(&mut self, output: usize, raw: u8) -> Result<bool> {
            self.answering(|m, io| m.set(io, output, raw))
        }

        fn restore(&mut self, output: usize, before: Before) -> Result<()> {
            self.answering(|m, io| m.restore(io, output, before))
        }
    }

    fn pawns() -> Result<Vec<Pawn>> {
        Ok(superio::chips()?.into_iter().map(|(chip, base)| Pawn { base, chip, key: format!("{}-{base:04x}", chip.name) }).collect())
    }

    /// The board's chips camless reads, by chip: `motherboard-nct6798d`. Only with
    /// `LpcIO.bin` next to camless.exe: without it camless touches no Super I/O port.
    pub fn found() -> Vec<Found> {
        if !crate::sensors::lpc_module_present() {
            return Vec::new();
        }
        let mut out: Vec<Found> = Vec::new();
        for p in pawns().unwrap_or_default() {
            let base = format!("{}-{}", MODEL.slug, p.chip.name.to_ascii_lowercase());
            let same = out.iter().filter(|f| f.id == base || f.id.starts_with(&format!("{base}#"))).count();
            let id = if same == 0 { base } else { format!("{base}#{}", same + 1) };
            let Ok(path) = CString::new(format!("{:04x}", p.base)) else { continue };
            out.push(Found { model: &MODEL, id, path });
        }
        out
    }

    /// The outputs camless has taken, with the mode and duty they had: in the
    /// service's own folder, which only administrators write.
    fn taken_file() -> PathBuf {
        crate::state::dir().join("taken-fans")
    }

    const THIS_BOOT: &str = "SOFTWARE\\camless\\this-boot";

    /// Whether the computer has started since a camless last settled the file of
    /// taken outputs, which the file then predates. A registry key that lives until
    /// Windows shuts down tells: [`settle_boot`] makes it.
    fn new_boot() -> bool {
        use windows_sys::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ};
        const NOT_FOUND: u32 = 2;
        let key: Vec<u16> = THIS_BOOT.encode_utf16().chain([0]).collect();
        let mut handle: HKEY = std::ptr::null_mut();
        let r = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_READ, &mut handle) };
        if r == 0 {
            unsafe { RegCloseKey(handle) };
        }
        // Any other answer and camless cannot tell, and takes the file as this
        // start's: giving an output back what it had is the safer mistake.
        r == NOT_FOUND
    }

    /// Says that the file of taken outputs is this start's from now on.
    fn settle_boot() {
        use windows_sys::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_OPTION_VOLATILE};
        let key: Vec<u16> = THIS_BOOT.encode_utf16().chain([0]).collect();
        let mut handle: HKEY = std::ptr::null_mut();
        let r = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_VOLATILE,
                KEY_READ,
                std::ptr::null(),
                &mut handle,
                std::ptr::null_mut(),
            )
        };
        if r == 0 {
            unsafe { RegCloseKey(handle) };
        }
    }

    /// One camless at a time sets the outputs: the one that holds `taken-fans.lock`
    /// open, which Windows closes when that process ends, however it ends.
    fn lock(file: &std::path::Path) -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        static LOCK: Mutex<Option<File>> = Mutex::new(None);
        let mut lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if lock.is_some() {
            return Ok(());
        }
        let path = file.with_extension("lock");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        }
        match File::options().create(true).truncate(false).write(true).share_mode(0).open(&path) {
            Ok(f) => {
                *lock = Some(f);
                Ok(())
            }
            // ERROR_SHARING_VIOLATION
            Err(e) if e.raw_os_error() == Some(32) => bail!("another camless that runs sets these fans"),
            Err(e) => Err(e).with_context(|| format!("opening {}", path.display())),
        }
    }

    pub fn hand_back_abandoned() {
        /// This process has settled the file since the computer started.
        static SETTLED: AtomicBool = AtomicBool::new(false);
        let settled = || {
            if !SETTLED.swap(true, Ordering::Relaxed) {
                settle_boot();
            }
        };
        let file = taken_file();
        if !file.exists() {
            // Nothing from before this start: what is written from here on is its own.
            return settled();
        }
        if lock(&file).is_err() {
            return;
        }
        // Without the chips the file stays as it is, a file from before this start
        // too: `LpcIO.bin` put there later does not make it this start's.
        let Ok(mut pawns) = pawns() else { return };
        let all_read = superio::all_read().unwrap_or(false);
        let stale = !SETTLED.load(Ordering::Relaxed) && new_boot();
        let mut chips: Vec<&mut dyn direct::Chip> = pawns.iter_mut().map(|p| p as &mut dyn direct::Chip).collect();
        if stale {
            direct::hand_back_stale_in(&file, &mut chips, all_read);
        } else {
            direct::hand_back_abandoned_in(&file, &mut chips, all_read);
        }
        settled();
    }

    pub fn open(found: &Found) -> Result<Box<dyn Driver>> {
        let base = found.path.to_str().ok().and_then(|s| u16::from_str_radix(s, 16).ok()).context("not a chip of this board")?;
        // The chip that was found, where it was found: not another of the board's
        // chips that has its place now.
        let pawn = pawns()?.into_iter().find(|p| p.base == base).context("the board's fan chip is gone")?;
        let chip = pawn.chip;
        if !found.id.starts_with(&format!("{}-{}", MODEL.slug, chip.name.to_ascii_lowercase())) {
            bail!("the board's fan chip at {base:#06x} is now a {}", chip.name);
        }
        let file = taken_file();
        // A chip camless only reads takes no output, and needs no lock.
        if chip.controls > 0 {
            lock(&file)?;
        }
        let board = crate::sensors::board_name().unwrap_or_else(|| MODEL.name.to_string());
        let name = format!("{board} ({})", chip.name);
        Ok(Box::new(direct::Board::open(&MODEL, name, pawn, file)?))
    }
}

/// hwmon's fan files, as the kernel's drivers for the motherboard's chips and for AMD
/// graphics cards give them.
#[cfg(target_os = "linux")]
pub mod os {
    use super::{duty, raw, MODEL};
    use crate::drivers::{Driver, FanReading, Found, Model, Reading};
    use anyhow::{bail, Context, Result};
    use camless_core::lighting::Lighting;
    use camless_core::status::{Device, FanChannel, Unit};
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::ffi::CString;
    use std::fs::{self, File, TryLockError};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Component, Path, PathBuf};
    use std::sync::Mutex;

    /// The `name` of the hwmon drivers for Super I/O chips, by prefix: Nuvoton and
    /// Winbond (`nct6775`, `nct6798`, `w83627ehf`), ITE (`it87`, `it8688`) and Fintek
    /// (`f71882fg`, `f71869`, `f81866a`). Not the GPU's or a USB device's hwmon, which
    /// have their own drivers in camless or none.
    pub const CHIPS: [&str; 5] = ["nct6", "w83", "it8", "f71", "f8"];

    pub fn is_super_io(name: &str) -> bool {
        CHIPS.iter().any(|c| name.starts_with(c))
    }

    pub fn read(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok().map(|s| s.trim().to_string())
    }

    /// The folder with a hwmon device's files: its own, or its device's for a driver
    /// on hwmon's old interface, as `f71882fg` was.
    fn files(dir: &Path) -> PathBuf {
        if dir.join("name").exists() {
            dir.to_path_buf()
        } else {
            dir.join("device")
        }
    }

    /// The Super I/O chips with at least one header camless can set, by chip:
    /// `motherboard-nct6798`, and `motherboard-nct6798#2` for a second of the same.
    pub fn found(root: &Path) -> Vec<Found> {
        // A chip on the platform bus: what the Super I/O drivers register.
        found_where(root, &MODEL, |name, bus| is_super_io(name) && bus == "platform", |chip| format!("{}-{chip}", MODEL.slug))
    }

    /// The hwmon devices whose driver `name` and bus `keep` takes, with at least one
    /// header, as devices of `model` with the `id` of their name. Two of the same are
    /// in the order of their devices, which does not change between boots as `hwmonN`
    /// can.
    pub fn found_where(
        root: &Path,
        model: &'static Model,
        keep: impl Fn(&str, &str) -> bool,
        id: impl Fn(&str) -> String,
    ) -> Vec<Found> {
        let bus = |dir: &Path| {
            fs::read_link(dir.join("device").join("subsystem"))
                .ok()
                .and_then(|s| s.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default()
        };
        let mut chips: Vec<(PathBuf, String, PathBuf)> = fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter_map(|dir| {
                let files = files(&dir);
                let name = read(&files.join("name"))?;
                let device = fs::canonicalize(dir.join("device")).unwrap_or_else(|_| dir.clone());
                (keep(&name, &bus(&dir)) && !headers(&files).is_empty()).then_some((device, name, files))
            })
            .collect();
        chips.sort();
        let mut out: Vec<Found> = Vec::new();
        for (_, name, files) in chips {
            let base = id(&name);
            let same = out.iter().filter(|f| f.id == base || f.id.starts_with(&format!("{base}#"))).count();
            let id = if same == 0 { base } else { format!("{base}#{}", same + 1) };
            let Ok(path) = CString::new(files.as_os_str().as_bytes()) else { continue };
            out.push(Found { model, id, path });
        }
        out
    }

    /// The headers of one chip: `pwmN` with its `pwmN_enable`, as Nexus counts them.
    fn headers(dir: &Path) -> Vec<u8> {
        let mut n: Vec<u8> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_prefix("pwm")?.parse::<u8>().ok())
            .filter(|n| dir.join(format!("pwm{n}_enable")).exists())
            .collect();
        n.sort();
        n
    }

    /// Headers whose chip kept `pwmN_enable` off manual mode when camless asked, by
    /// that file: left out when the chip is opened again, so one header the chip
    /// keeps does not close the others over and over.
    static REFUSED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

    fn refused(enable: &Path) -> bool {
        REFUSED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(enable))
    }

    /// The headers camless has taken, with the mode and duty they had, in a file.
    /// One camless at a time sets the headers: the one that holds the lock on
    /// `taken-fans.lock`, which the kernel lets go of when that process ends, however
    /// it ends. The next one gives back the headers the file lists and no open chip of
    /// its own has, as after a crash, instead of taking its own manual mode for what
    /// they had. For this boot only, as the BIOS sets the chip again when the computer
    /// starts.
    static TAKEN: Mutex<Option<HashMap<PathBuf, File>>> = Mutex::new(None);

    /// The headers of this process's open chips, by `pwmN_enable`.
    static HELD: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

    fn held(enable: &Path) -> bool {
        HELD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(enable))
    }

    fn hold(enable: &Path, on: bool) {
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        let held = held.get_or_insert_with(HashSet::new);
        if on {
            held.insert(enable.to_path_buf());
        } else {
            held.remove(enable);
        }
    }

    fn taken_file() -> PathBuf {
        camless_core::config::xdg_dir("XDG_STATE_HOME", ".local/state").join("camless").join("taken-fans")
    }

    fn boot() -> String {
        read(Path::new("/proc/sys/kernel/random/boot_id")).unwrap_or_default()
    }

    /// `pwmN_enable`, `pwmN` and the chip's `name`, before camless took the header.
    #[derive(Clone, Debug, PartialEq)]
    struct Before {
        mode: String,
        duty: String,
        chip: String,
    }

    /// The file's lines: the boot, then a header's `pwmN_enable`, its mode, its duty
    /// and its chip, by tabs.
    fn load(file: &Path) -> BTreeMap<PathBuf, Before> {
        let Ok(text) = fs::read_to_string(file) else { return BTreeMap::new() };
        let mut lines = text.lines();
        if lines.next() != Some(boot().as_str()) {
            return BTreeMap::new();
        }
        lines
            .filter_map(|l| {
                let mut p = l.split('\t').map(str::to_string);
                let enable = PathBuf::from(p.next()?);
                Some((enable, Before { mode: p.next()?, duty: p.next()?, chip: p.next()? }))
            })
            .collect()
    }

    /// Changes the file, as the camless that holds its lock; Ok(None) if another
    /// one holds it.
    fn with_taken<T>(file: &Path, change: impl FnOnce(&mut BTreeMap<PathBuf, Before>) -> T) -> Result<Option<T>> {
        let mut locks = TAKEN.lock().unwrap_or_else(|e| e.into_inner());
        let locks = locks.get_or_insert_with(HashMap::new);
        let what = || format!("writing {}", file.display());
        if !locks.contains_key(file) {
            if let Some(dir) = file.parent() {
                fs::create_dir_all(dir).with_context(what)?;
            }
            let lock = File::options().create(true).truncate(false).write(true).open(file.with_extension("lock")).with_context(what)?;
            match lock.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(e)) => return Err(e).with_context(what),
            }
            locks.insert(file.to_path_buf(), lock);
        }
        let mut all = load(file);
        let old = all.clone();
        let out = change(&mut all);
        if all == old {
            return Ok(Some(out));
        }
        if all.is_empty() {
            return match fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(what),
                _ => Ok(Some(out)),
            };
        }
        let mut text = boot() + "\n";
        for (enable, b) in &all {
            text += &format!("{}\t{}\t{}\t{}\n", enable.display(), b.mode, b.duty, b.chip);
        }
        let new = file.with_extension("new");
        fs::write(&new, text).and_then(|()| fs::rename(&new, file)).with_context(what)?;
        Ok(Some(out))
    }

    /// `pwmN` of `pwmN_enable`.
    fn pwm_of(enable: &Path) -> PathBuf {
        let name = enable.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        enable.with_file_name(name.trim_end_matches("_enable"))
    }

    /// Verifies `enable` loaded from `taken-fans` is under `sysfs_root` (`/sys` in
    /// production), contains no `..` components, and names a `pwm<N>_enable` file.
    fn is_safe_sysfs_enable(enable: &Path, sysfs_root: &Path) -> bool {
        if !enable.is_absolute() || enable.components().any(|c| matches!(c, Component::ParentDir)) {
            return false;
        }
        if enable == sysfs_root || !enable.starts_with(sysfs_root) {
            return false;
        }
        let valid_name = enable
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("pwm")?.strip_suffix("_enable"))
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
        if !valid_name {
            return false;
        }
        if let Ok(canon_root) = fs::canonicalize(sysfs_root) {
            if let Ok(canon_enable) = fs::canonicalize(enable) {
                if canon_enable == canon_root || !canon_enable.starts_with(&canon_root) {
                    return false;
                }
            } else {
                if fs::symlink_metadata(enable).is_ok_and(|m| m.file_type().is_symlink()) {
                    return false;
                }
                if let Some(parent) = enable.parent() {
                    if let Ok(canon_parent) = fs::canonicalize(parent) {
                        if canon_parent != canon_root && !canon_parent.starts_with(&canon_root) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    /// Gives back the headers nobody has: a crashed camless's, and this one's that a
    /// chip it closed did not take back. Whatever the settings say now: a header
    /// left at a duty does not speed up when it gets hot.
    pub fn hand_back_abandoned() {
        hand_back_abandoned_in(&taken_file(), Path::new("/sys"));
    }

    fn hand_back_abandoned_in(file: &Path, sysfs_root: &Path) {
        if !file.exists() {
            return;
        }
        let _ = with_taken(file, |all| {
            all.retain(|enable, b| {
                if held(enable) {
                    return true;
                }
                if !is_safe_sysfs_enable(enable, sysfs_root) {
                    return false;
                }
                // The same chip still: `hwmonN` can name another device after the
                // driver is loaded again.
                let chip = enable.parent().and_then(|d| read(&d.join("name")));
                chip.as_deref() == Some(b.chip.as_str()) && restore(enable, &pwm_of(enable), b).is_err()
            });
        });
    }

    /// Puts back the mode a header had, its duty too if that was manual. A manual
    /// duty that does not go back, a mode the chip refuses, gets automatic (2), then
    /// full speed (0), as Nexus falls back. One that takes no mode at all gets the
    /// full duty, the last safe thing left.
    fn restore(enable: &Path, pwm: &Path, b: &Before) -> Result<()> {
        let mode = if b.mode == "1" && (b.duty.is_empty() || write(pwm, &b.duty).is_err()) { "2" } else { b.mode.as_str() };
        let r = write(enable, mode).or_else(|_| write(enable, "2")).or_else(|_| write(enable, "0"));
        if r.is_err() {
            let _ = write(pwm, "255");
        }
        r
    }

    struct Header {
        n: u8,
        id: &'static str,
        name: String,
        pwm: PathBuf,
        enable: PathBuf,
        rpm: PathBuf,
        /// What the header had before camless took it; None while the BIOS has it.
        before: Option<Before>,
    }

    /// The headers of one hwmon chip.
    pub struct Board {
        model: &'static Model,
        name: String,
        headers: Vec<Header>,
        taken: PathBuf,
    }

    /// The hwmon folder of a device found here.
    pub fn dir(found: &Found) -> PathBuf {
        PathBuf::from(std::ffi::OsStr::from_bytes(found.path.as_bytes()))
    }

    /// What the motherboard is called, with its chip: "ASUSTeK ROG STRIX B550-F (nct6798)".
    pub fn board_name(found: &Found) -> Result<String> {
        let chip = read(&dir(found).join("name")).context("the chip is gone")?;
        let dmi = |f: &str| read(&Path::new("/sys/class/dmi/id").join(f)).filter(|s| !s.is_empty());
        let board = match (dmi("board_vendor"), dmi("board_name")) {
            (Some(v), Some(n)) => format!("{v} {n}"),
            (None, Some(n)) => n,
            _ => MODEL.name.to_string(),
        };
        Ok(format!("{board} ({chip})"))
    }

    fn write(path: &Path, value: &str) -> Result<()> {
        fs::write(path, value).with_context(|| format!("writing {value} to {}", path.display()))
    }

    /// Opening for writing writes nothing; it fails without the udev rule.
    fn writable(path: &Path) -> bool {
        fs::OpenOptions::new().write(true).open(path).is_ok()
    }

    /// Leaves a header out until the service starts again, and hands it back.
    fn refuse(h: &mut Header, taken: &Path) {
        REFUSED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(h.enable.clone());
        let _ = hand_back(h, taken);
    }

    /// Hands one header back to the BIOS, as `restore` does. The header stays
    /// camless's until that works.
    fn hand_back(h: &mut Header, taken: &Path) -> Result<()> {
        let Some(before) = h.before.clone() else { return Ok(()) };
        restore(&h.enable, &h.pwm, &before)?;
        h.before = None;
        // A line left behind gives the header the same mode again later: no harm.
        let _ = with_taken(taken, |all| {
            all.remove(&h.enable);
        });
        Ok(())
    }

    impl Board {
        pub fn open(found: &Found, name: String) -> Result<Board> {
            Board::open_at(found, name, taken_file(), Path::new("/sys"))
        }

        fn open_at(found: &Found, name: String, taken: PathBuf, sysfs_root: &Path) -> Result<Board> {
            let dir = dir(found);
            let mut headers: Vec<Header> = Vec::new();
            let mut locked = None;
            for n in self::headers(&dir) {
                let (pwm, enable) = (dir.join(format!("pwm{n}")), dir.join(format!("pwm{n}_enable")));
                if refused(&enable) {
                    continue;
                }
                // The udev rule gives pwm1..pwm9; a header past them stays the BIOS's.
                if !writable(&enable) || !writable(&pwm) {
                    locked.get_or_insert(enable);
                    continue;
                }
                let label = read(&dir.join(format!("fan{n}_label")));
                headers.push(Header {
                    n,
                    id: crate::drivers::static_id(&format!("fan{n}")),
                    name: label.unwrap_or_else(|| format!("Fan {n}")),
                    pwm,
                    enable,
                    rpm: dir.join(format!("fan{n}_input")),
                    before: None,
                });
            }
            if headers.is_empty() {
                match locked {
                    Some(f) => bail!(
                        "no write access to {}; install.sh's udev rules give it (/etc/udev/rules.d/72-camless-fans.rules), and apply after a restart, unless the driver does not let it be set",
                        f.display()
                    ),
                    None => bail!("the {name} has no header camless can set"),
                }
            }
            // Headers a camless that stopped without handing them back had taken go
            // back; one that does not stays this one's, to try again.
            hand_back_abandoned_in(&taken, sysfs_root);
            let adopted = with_taken(&taken, |all| {
                for h in &mut headers {
                    h.before = all.get(&h.enable).cloned();
                }
            })?;
            if adopted.is_none() {
                bail!("another camless that runs sets these fans");
            }
            for h in &headers {
                hold(&h.enable, true);
            }
            Ok(Board { model: found.model, name, headers, taken })
        }
    }

    impl Driver for Board {
        fn describe(&self) -> Device {
            Device {
                name: self.name.clone(),
                verified: false,
                experimental: self.model.is_experimental(),
                fans: self
                    .headers
                    .iter()
                    .map(|h| FanChannel { id: h.id.into(), name: h.name.clone(), ..Default::default() })
                    .collect(),
                ..Default::default()
            }
        }

        fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
            Vec::new()
        }

        fn poll(&mut self) -> Result<Reading> {
            let mut fans = Vec::new();
            for h in &self.headers {
                let raw = read(&h.pwm).with_context(|| format!("reading {}", h.pwm.display()))?;
                let rpm = read(&h.rpm).and_then(|s| s.parse::<u16>().ok());
                let d = raw.parse::<u8>().ok().map(duty);
                fans.push((h.id, FanReading { rpm, duty: d, connected: None }));
            }
            Ok(Reading { sensors: Vec::new(), fans })
        }

        fn set_duties(&mut self, duties: &[(&str, u8)]) -> Result<()> {
            for &(fan, d) in duties {
                let Some(h) = self.headers.iter_mut().find(|h| h.id == fan) else { bail!("no fan {fan:?} on the {}", self.name) };
                // Left out until the board opens again, which leaves it out for good.
                if refused(&h.enable) {
                    continue;
                }
                let take = h.before.is_none();
                if take {
                    let chip = h.enable.parent().and_then(|d| read(&d.join("name"))).unwrap_or_default();
                    let mode = read(&h.enable).context("reading the header's mode")?;
                    let before = Before { mode, duty: read(&h.pwm).unwrap_or_default(), chip };
                    // Written down first: a header camless could not give back after a
                    // crash would keep its last duty however hot it gets.
                    let entry = before.clone();
                    with_taken(&self.taken, |all| {
                        all.insert(h.enable.clone(), entry);
                    })?
                    .context("another camless that runs sets these fans")?;
                    h.before = Some(before);
                }
                // Manual mode when camless takes the header, and again if the chip went
                // back to its own, as after a resume.
                if take || read(&h.enable).as_deref() != Some("1") {
                    let wrote = write(&h.enable, "1");
                    // A chip can refuse manual mode on a header, or the driver put it back.
                    let now = read(&h.enable).unwrap_or_default();
                    if wrote.is_err() || now != "1" {
                        let why = match wrote {
                            Err(e) => format!("{e:#}"),
                            Ok(()) => format!("the chip keeps pwm{}_enable at {now}, not 1", h.n),
                        };
                        refuse(h, &self.taken);
                        bail!("{why}: it does not let camless set this header, which is left out from now on");
                    }
                }
                // A duty the driver does not take, as on a card whose fans take a curve
                // instead, leaves the header out too.
                if let Err(e) = write(&h.pwm, &raw(d).to_string()) {
                    refuse(h, &self.taken);
                    bail!("{e:#}: the header is left out from now on");
                }
            }
            Ok(())
        }

        fn set_lighting(&mut self, light: &str, _: &Lighting) -> Result<()> {
            bail!("no light {light:?} on the {}", self.name)
        }

        fn release_unused(&mut self, used: &[&str]) -> Result<()> {
            let mut first = Ok(());
            for h in self.headers.iter_mut().filter(|h| !used.contains(&h.id)) {
                let r = hand_back(h, &self.taken);
                if first.is_ok() {
                    first = r;
                }
            }
            first
        }

        fn release(&mut self) -> Result<()> {
            self.release_unused(&[])
        }
    }

    /// Closing for any reason, a lost device or a crash of the service's thread
    /// included, gives the headers back.
    impl Drop for Board {
        fn drop(&mut self) {
            let _ = self.release();
            // One that did not go back is nobody's now: the next scan tries again.
            for h in &self.headers {
                hold(&h.enable, false);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::symlink;

        /// A hwmon folder like the kernel's: name, the device's subsystem, headers.
        fn chip(root: &Path, hwmon: &str, name: &str, device: &str, subsystem: &str, pwms: &[u8]) -> PathBuf {
            let dev = root.join("devices").join(device);
            fs::create_dir_all(&dev).unwrap();
            let bus = root.join("bus").join(subsystem);
            fs::create_dir_all(&bus).unwrap();
            let _ = symlink(&bus, dev.join("subsystem"));
            let dir = root.join("class").join(hwmon);
            fs::create_dir_all(&dir).unwrap();
            symlink(&dev, dir.join("device")).unwrap();
            fs::write(dir.join("name"), format!("{name}\n")).unwrap();
            headers_in(&dir, pwms);
            dir
        }

        fn headers_in(dir: &Path, pwms: &[u8]) {
            for n in pwms {
                fs::write(dir.join(format!("pwm{n}")), "128\n").unwrap();
                fs::write(dir.join(format!("pwm{n}_enable")), "5\n").unwrap();
                fs::write(dir.join(format!("fan{n}_input")), "900\n").unwrap();
            }
        }

        fn tmp(name: &str) -> PathBuf {
            let root = std::env::temp_dir().join(format!("camless-board-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            root
        }

        fn found_at(dir: &Path) -> Found {
            Found { model: &MODEL, id: "motherboard-nct6798".into(), path: CString::new(dir.to_str().unwrap()).unwrap() }
        }

        #[test]
        fn finds_super_io_chips_on_the_platform_bus_only() {
            let root = tmp("scan");
            let a = chip(&root, "hwmon3", "nct6798", "nct6775.656", "platform", &[1, 2, 7]);
            let gpu = chip(&root, "hwmon1", "amdgpu", "0000:03:00.0", "pci", &[1]);
            chip(&root, "hwmon2", "nzxtkraken3", "0003:1E71:2007.0004", "hid", &[1, 2]);
            chip(&root, "hwmon4", "k10temp", "0000:00:18.3", "pci", &[]);
            let b = chip(&root, "hwmon0", "it8792", "it87.2592", "platform", &[1]);
            let c = chip(&root, "hwmon6", "it8792", "it87.2560", "platform", &[2]);
            chip(&root, "hwmon5", "it8689", "it87.2656", "platform", &[]);
            // On hwmon's old interface the files are the device's.
            let dev = root.join("devices").join("f71882fg.2576");
            let old = chip(&root, "hwmon7", "f71882fg", "f71882fg.2576", "platform", &[]);
            fs::remove_file(old.join("name")).unwrap();
            fs::write(dev.join("name"), "f71882fg\n").unwrap();
            headers_in(&dev, &[1, 3]);
            let found = found(&root.join("class"));
            let got: Vec<_> = found.iter().map(|f| (f.id.as_str(), PathBuf::from(f.path.to_str().unwrap()))).collect();
            // By chip, and two of the same by their devices, whatever hwmonN says.
            assert_eq!(
                got,
                [
                    ("motherboard-f71882fg", old.join("device")),
                    ("motherboard-it8792", c),
                    ("motherboard-it8792#2", b),
                    ("motherboard-nct6798", a.clone()),
                ]
            );
            assert_eq!(headers(&a), [1, 2, 7]);
            let f71 = Board::open_at(&found[0], "Motherboard".into(), root.join("taken-fans"), &root).unwrap();
            assert_eq!(f71.describe().fans.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["fan1", "fan3"]);
            drop(f71);
            // The graphics card's fans are gpu.rs's, found the same way.
            let cards = found_where(&root.join("class"), &crate::drivers::gpu::MODEL, |n, bus| n == "amdgpu" && bus == "pci", |_| "gpu".into());
            assert_eq!(cards.iter().map(|f| (f.id.as_str(), f.path.to_str().unwrap())).collect::<Vec<_>>(), [("gpu", gpu.to_str().unwrap())]);
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn takes_a_header_only_when_given_a_duty_and_gives_back_what_it_had() {
            let root = tmp("drive");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1, 2]);
            fs::write(dir.join("fan2_label"), "CPU_FAN\n").unwrap();
            let taken = root.join("taken-fans");
            let mut b = Board::open_at(&found_at(&dir), "Motherboard (nct6798)".into(), taken.clone(), &root).unwrap();
            let names: Vec<_> = b.describe().fans.iter().map(|f| (f.id.clone(), f.name.clone())).collect();
            assert_eq!(names, [("fan1".to_string(), "Fan 1".to_string()), ("fan2".to_string(), "CPU_FAN".to_string())]);
            let r = b.poll().unwrap();
            assert_eq!((r.fans[0].1.rpm, r.fans[0].1.duty), (Some(900), Some(50)));
            b.set_duties(&[("fan2", 40)]).unwrap();
            assert_eq!(read(&dir.join("pwm2_enable")).unwrap(), "1");
            assert_eq!(read(&dir.join("pwm2")).unwrap(), "102");
            // fan1 has no curve: the BIOS keeps it.
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "5");
            assert!(b.set_duties(&[("fan3", 40)]).is_err());
            b.release().unwrap();
            assert_eq!(read(&dir.join("pwm2_enable")).unwrap(), "5");
            assert!(!taken.exists());
            // A header the user had set by hand gets its duty back too.
            fs::write(dir.join("pwm1_enable"), "1\n").unwrap();
            fs::write(dir.join("pwm1"), "200\n").unwrap();
            b.set_duties(&[("fan1", 100)]).unwrap();
            assert_eq!(read(&dir.join("pwm1")).unwrap(), "255");
            drop(b);
            assert_eq!((read(&dir.join("pwm1_enable")).unwrap(), read(&dir.join("pwm1")).unwrap()), ("1".into(), "200".into()));
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn a_header_without_a_curve_goes_back_to_the_bios() {
            let root = tmp("unused");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1, 2]);
            let mut b = Board::open_at(&found_at(&dir), "Motherboard".into(), root.join("taken-fans"), &root).unwrap();
            b.set_duties(&[("fan1", 60), ("fan2", 60)]).unwrap();
            b.release_unused(&["fan2"]).unwrap();
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "5");
            assert_eq!(read(&dir.join("pwm2_enable")).unwrap(), "1");
            // A hand back that fails keeps the header camless's, to try again.
            fs::remove_file(dir.join("pwm2_enable")).unwrap();
            fs::create_dir(dir.join("pwm2_enable")).unwrap();
            assert!(b.release().is_err());
            assert!(b.headers[1].before.is_some());
            fs::remove_dir(dir.join("pwm2_enable")).unwrap();
            fs::write(dir.join("pwm2_enable"), "1\n").unwrap();
            b.release().unwrap();
            assert_eq!(read(&dir.join("pwm2_enable")).unwrap(), "5");
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn a_service_that_crashed_gives_back_what_the_headers_had_when_it_starts() {
            let root = tmp("crash");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1, 2]);
            let taken = root.join("state").join("taken-fans");
            let mut b = Board::open_at(&found_at(&dir), "Motherboard".into(), taken.clone(), &root).unwrap();
            b.set_duties(&[("fan2", 30)]).unwrap();
            // Killed: no Drop, the header stays manual, and the camless that took it
            // is gone.
            std::mem::forget(b);
            assert_eq!(read(&dir.join("pwm2_enable")).unwrap(), "1");
            assert!(fs::read_to_string(&taken).unwrap().contains("pwm2_enable\t5\t128\tnct6798\n"));
            // The process ends: its lock and its open chips go with it.
            hold(&dir.join("pwm2_enable"), false);
            TAKEN.lock().unwrap().as_mut().unwrap().remove(&taken);
            let b = Board::open_at(&found_at(&dir), "Motherboard".into(), taken.clone(), &root).unwrap();
            assert_eq!(read(&dir.join("pwm2_enable")).unwrap(), "5");
            assert!(!taken.exists());
            drop(b);
            // From another boot, the file says nothing: the BIOS set the chip again.
            fs::create_dir_all(taken.parent().unwrap()).unwrap();
            fs::write(&taken, format!("another boot\n{}\t2\t0\tnct6798\n", dir.join("pwm1_enable").display())).unwrap();
            let _b = Board::open_at(&found_at(&dir), "Motherboard".into(), taken.clone(), &root).unwrap();
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "5");
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn a_closed_chip_that_did_not_take_a_header_back_gets_it_at_the_next_scan() {
            let root = tmp("closed");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1]);
            let taken = root.join("taken-fans");
            let mut b = Board::open_at(&found_at(&dir), "Motherboard".into(), taken.clone(), &root).unwrap();
            b.set_duties(&[("fan1", 20)]).unwrap();
            fs::remove_file(dir.join("pwm1_enable")).unwrap();
            fs::create_dir(dir.join("pwm1_enable")).unwrap();
            drop(b);
            // No mode went in: the full duty, the last safe thing left.
            assert_eq!(read(&dir.join("pwm1")).unwrap(), "255");
            assert!(taken.exists());
            fs::remove_dir(dir.join("pwm1_enable")).unwrap();
            fs::write(dir.join("pwm1_enable"), "1\n").unwrap();
            hand_back_abandoned_in(&taken, &root);
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "5");
            assert!(!taken.exists());
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn a_header_the_chip_does_not_keep_in_manual_mode_is_left_out() {
            let root = tmp("keeps");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1, 2]);
            // Reads back empty, whatever camless writes.
            fs::remove_file(dir.join("pwm1_enable")).unwrap();
            symlink("/dev/null", dir.join("pwm1_enable")).unwrap();
            let mut b = Board::open_at(&found_at(&dir), "Motherboard".into(), root.join("taken-fans"), &root).unwrap();
            let e = b.set_duties(&[("fan1", 50)]).unwrap_err();
            assert!(format!("{e:#}").contains("left out"), "{e:#}");
            // Until it opens again, the board skips the header and sets the others.
            b.set_duties(&[("fan1", 50), ("fan2", 60)]).unwrap();
            assert_eq!(read(&dir.join("pwm2")), Some(raw(60).to_string()));
            drop(b);
            let b = Board::open_at(&found_at(&dir), "Motherboard".into(), root.join("taken-fans"), &root).unwrap();
            assert_eq!(b.describe().fans.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["fan2"]);
            drop(b);
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn a_chip_that_went_back_to_its_own_mode_is_set_manual_again() {
            let root = tmp("resume");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1]);
            let mut b = Board::open_at(&found_at(&dir), "Motherboard".into(), root.join("taken-fans"), &root).unwrap();
            b.set_duties(&[("fan1", 50)]).unwrap();
            fs::write(dir.join("pwm1_enable"), "5\n").unwrap();
            b.set_duties(&[("fan1", 60)]).unwrap();
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "1");
            drop(b);
            // What it had before camless first took it, not the resume's mode.
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "5");
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn one_camless_at_a_time_sets_the_headers() {
            let root = tmp("lock");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1]);
            let taken = root.join("taken-fans");
            fs::create_dir_all(&root).unwrap();
            fs::write(&taken, format!("{}\n{}\t5\t128\tnct6798\n", boot(), dir.join("pwm1_enable").display())).unwrap();
            fs::write(dir.join("pwm1_enable"), "1\n").unwrap();
            // Another camless holds the lock: its headers stay as they are.
            let other = File::options().create(true).truncate(false).write(true).open(taken.with_extension("lock")).unwrap();
            other.try_lock().unwrap();
            hand_back_abandoned_in(&taken, &root);
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "1");
            assert!(Board::open_at(&found_at(&dir), "Motherboard".into(), taken.clone(), &root).is_err());
            // It ends.
            drop(other);
            hand_back_abandoned_in(&taken, &root);
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "5");
            assert!(!taken.exists());
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn a_header_on_another_chip_now_is_not_touched() {
            let root = tmp("rebound");
            let dir = chip(&root, "hwmon2", "amdgpu", "0000:03:00.0", "pci", &[1]);
            let taken = root.join("taken-fans");
            fs::write(&taken, format!("{}\n{}\t5\t128\tnct6798\n", boot(), dir.join("pwm1_enable").display())).unwrap();
            hand_back_abandoned_in(&taken, &root);
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "5");
            assert_eq!(read(&dir.join("pwm1")).unwrap(), "128");
            fs::write(dir.join("pwm1_enable"), "2\n").unwrap();
            hand_back_abandoned_in(&taken, &root);
            assert_eq!(read(&dir.join("pwm1_enable")).unwrap(), "2", "the line is gone");
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn a_manual_duty_that_does_not_go_back_leaves_the_header_automatic() {
            let root = tmp("noduty");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1]);
            let (enable, pwm) = (dir.join("pwm1_enable"), dir.join("pwm1"));
            restore(&enable, &pwm, &Before { mode: "1".into(), duty: String::new(), chip: "nct6798".into() }).unwrap();
            assert_eq!(read(&enable).unwrap(), "2");
            restore(&enable, &pwm, &Before { mode: "1".into(), duty: "90".into(), chip: "nct6798".into() }).unwrap();
            assert_eq!((read(&enable).unwrap(), read(&pwm).unwrap()), ("1".into(), "90".into()));
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn a_header_the_chip_keeps_is_left_out() {
            let root = tmp("refused");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1, 2]);
            REFUSED.lock().unwrap().get_or_insert_with(HashSet::new).insert(dir.join("pwm1_enable"));
            let b = Board::open_at(&found_at(&dir), "Motherboard".into(), root.join("taken-fans"), &root).unwrap();
            assert_eq!(b.describe().fans.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["fan2"]);
            drop(b);
            fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn hand_back_abandoned_skips_lock_when_taken_file_is_absent() {
            let root = tmp("nolock");
            let state = root.join("state");
            let taken = state.join("taken-fans");
            hand_back_abandoned_in(&taken, Path::new("/sys"));
            assert!(!state.exists(), "must not create state dir when no taken-fans exists");
            assert!(!taken.with_extension("lock").exists(), "must not create lock file");
        }

        #[test]
        fn hand_back_abandoned_refuses_paths_outside_sysfs_or_with_parent_dir() {
            let root = tmp("unsafepath");
            let dir = chip(&root, "hwmon2", "nct6798", "nct6775.656", "platform", &[1]);
            fs::write(dir.join("pwm1_enable"), "1\n").unwrap();
            let taken = root.join("taken-fans");
            let outside = dir.join("pwm1_enable");
            let traversal = PathBuf::from("/sys/..").join(outside.strip_prefix("/").unwrap());
            fs::write(
                &taken,
                format!("{}\n{}\t5\t128\tnct6798\n{}\t5\t128\tnct6798\n", boot(), outside.display(), traversal.display()),
            )
            .unwrap();
            hand_back_abandoned_in(&taken, Path::new("/sys"));
            assert_eq!(read(&outside).unwrap(), "1", "must not write outside /sys");
            assert!(!taken.exists(), "invalid entries should be dropped");
            fs::remove_dir_all(&root).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// linux/72-camless-fans.rules hands over a header's duty and mode, on the chips
    /// camless drives, and nothing else.
    #[test]
    fn the_fan_rule_names_the_chips_and_two_files_per_header() {
        let rules = include_str!("../../linux/72-camless-fans.rules");
        let lines: Vec<&str> = rules.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        // Super I/O on platform, amdgpu on pci, and Super I/O on hwmon's old interface.
        assert_eq!(lines.len(), 3);
        let chips = "nct6*|w83*|it8*|f71*|f8*";
        let expected = [
            (lines[0], "platform", "ATTR{name}", chips, r#"\"/sys$$1\"/"#),
            (lines[1], "pci", "ATTR{name}", "amdgpu", r#"\"/sys$$1\"/"#),
            (lines[2], "platform", "ATTRS{name}", chips, r#"\"/sys$$1\"/device/"#),
        ];
        for (line, bus, attr, names_are, dir) in expected {
            assert!(line.starts_with(&format!(r#"ACTION=="add|change", SUBSYSTEM=="hwmon", SUBSYSTEMS=="{bus}", "#)), "{line}");
            let names = line.split(&format!("{attr}==\"")).nth(1).unwrap().split('"').next().unwrap();
            assert_eq!(names, names_are);
            #[cfg(target_os = "linux")]
            if names_are == chips {
                assert_eq!(names.split('|').map(|n| n.trim_end_matches('*')).collect::<Vec<_>>(), os::CHIPS);
            }
            let files: Vec<&str> = line.split_whitespace().filter(|w| w.starts_with(r#"\"/sys$$1\"/"#)).collect();
            assert_eq!(files, [format!("{dir}pwm[1-9]"), format!("{dir}pwm[1-9]_enable;")]);
            assert!(line.contains(r#"chown -- @USER@ \"$$f\""#), "{line}");
            assert!(line.ends_with(r#"_ '%p'""#), "{line}");
            assert!(!line.contains("/sys%p"), "must pass %p as a positional arg: {line}");
        }
    }

    #[test]
    fn duties_scale_to_the_chips_range_and_back() {
        assert_eq!((raw(0), raw(40), raw(50), raw(100), raw(150)), (0, 102, 128, 255, 255));
        assert_eq!((duty(0), duty(102), duty(128), duty(255)), (0, 40, 50, 100));
        for d in 0..=100 {
            assert_eq!(duty(raw(d)), d);
        }
    }
}
