//! A scan of a device's fan headers: which of them a fan follows.
//!
//! A motherboard's fan chip has outputs and speed readings, and nothing says which
//! of them a header on the board is wired to, or whether anything is plugged in.
//! FanControl's assisted setup and lm-sensors' `pwmconfig` find out the same way: set
//! one output, watch the readings. `pwmconfig` stops each fan for five seconds;
//! camless never does. It holds one header at full speed, then at half, looks at
//! which reading went down with it, and lets the header go back to the BIOS before
//! it takes the next one. A header that may be the CPU fan's or a pump's is never
//! below half speed, and for a few seconds only.
//!
//! The service runs it one step per tick. On a device whose driver says
//! `needs_scan`, a header gets a curve's duty only after a scan saw it move.

use camless_core::status::ChannelScan;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const FULL: u8 = 100;
pub const HALF: u8 = 50;
/// How long a header is held at each of the two duties before its speed is taken:
/// a fan needs a few seconds to follow, and a chip counts a speed over about one.
pub const HOLD: Duration = Duration::from_secs(6);

/// What the API asks the service for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Start(String),
    Stop,
}

static REQUEST: Mutex<Option<Request>> = Mutex::new(None);

/// False for a start while another start waits for the service: that one was told
/// it would run. A stop takes the place of whatever waits.
pub fn ask(r: Request) -> bool {
    let mut waits = REQUEST.lock().unwrap_or_else(|e| e.into_inner());
    if matches!((&r, &*waits), (Request::Start(_), Some(Request::Start(_)))) {
        return false;
    }
    *waits = Some(r);
    true
}

pub fn take() -> Option<Request> {
    REQUEST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// A channel as just read: its speed, and the duty its output has, whoever set it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub rpm: Option<u16>,
    pub duty: Option<u8>,
}

/// Every channel on the device, by channel id.
pub type Speeds = HashMap<String, Seen>;

/// A scan whose steps come further apart than this did not hold its header for as
/// long as it counts: the computer slept, and the BIOS set the chip again.
pub const STALL: Duration = Duration::from_secs(20);

/// How many times a header's hold may begin again before the scan gives up on it.
pub const AGAIN: u8 = 3;

/// One scan, from its first header to its last.
pub struct Scan {
    pub device: String,
    channels: Vec<String>,
    at: usize,
    half: bool,
    since: Instant,
    last: Instant,
    /// How many times the hold of the header the scan is at began again.
    again: u8,
    full: Speeds,
    pub results: BTreeMap<String, ChannelScan>,
}

impl Scan {
    /// `channels` are the device's headers camless can set, in its order.
    pub fn new(device: String, channels: Vec<String>, now: Instant) -> Scan {
        Scan { device, channels, at: 0, half: false, since: now, last: now, again: 0, full: Speeds::new(), results: BTreeMap::new() }
    }

    /// The header held now, and the duty it is held at.
    pub fn holds(&self) -> Option<(&str, u8)> {
        self.channels.get(self.at).map(|c| (c.as_str(), if self.half { HALF } else { FULL }))
    }

    pub fn done(&self) -> usize {
        self.at.min(self.channels.len())
    }

    pub fn of(&self) -> usize {
        self.channels.len()
    }

    /// Whether the last step is too long ago for the hold to count.
    pub fn stalled(&self, now: Instant) -> bool {
        now.duration_since(self.last) > STALL
    }

    /// One tick, with the device's speeds as just read. True once the last header is
    /// done.
    pub fn step(&mut self, speeds: &Speeds, now: Instant) -> bool {
        self.last = now;
        let Some(channel) = self.channels.get(self.at).cloned() else { return true };
        if now.duration_since(self.since) < HOLD {
            return false;
        }
        self.since = now;
        if !self.half {
            self.full = speeds.clone();
            self.half = true;
            return false;
        }
        self.results.insert(channel.clone(), judge(&channel, &self.full, speeds));
        self.next()
    }

    /// One tick in which the header did not have the scan's duty: the write failed,
    /// or the BIOS took the output back. Its speed then is no reading of the hold,
    /// and the hold begins again. A header that does so over and over is one no fan
    /// follows, for all the scan can tell. True once the last header is done.
    pub fn hold_again(&mut self, now: Instant) -> bool {
        self.last = now;
        let Some(channel) = self.channels.get(self.at).cloned() else { return true };
        self.since = now;
        self.again += 1;
        if self.again <= AGAIN {
            return false;
        }
        self.results.insert(channel, ChannelScan { moved: false, full_rpm: None, half_rpm: None, reading: None });
        self.next()
    }

    fn next(&mut self) -> bool {
        self.half = false;
        self.again = 0;
        self.at += 1;
        self.at >= self.channels.len()
    }
}

/// How much slower a reading is at half duty than at full, if that is enough to be
/// the header's doing: `least` rpm and one part in `part` of the full speed.
fn drop_of(full: Option<u16>, half: Option<u16>, least: u16, part: u16) -> Option<u16> {
    let (full, half) = (full?, half?);
    let drop = full.checked_sub(half)?;
    (drop >= least.max(full / part)).then_some(drop)
}

/// What a header did, from every reading at full and at half duty. Its own reading
/// counts first. Another header's counts only when it fell by more, a fifth and 150
/// rpm, and its own output is known to have kept its duty meanwhile: a fan on a
/// curve of its own changes speed by itself too, and its output's duty with it. A
/// reading whose output's duty camless does not read is never another header's.
pub fn judge(channel: &str, full: &Speeds, half: &Speeds) -> ChannelScan {
    let rpm = |s: &Speeds, c: &str| s.get(c).and_then(|x| x.rpm);
    let duty = |s: &Speeds, c: &str| s.get(c).and_then(|x| x.duty);
    if drop_of(rpm(full, channel), rpm(half, channel), 100, 10).is_some() {
        return ChannelScan { moved: true, full_rpm: rpm(full, channel), half_rpm: rpm(half, channel), reading: None };
    }
    let steady = |c: &str| matches!((duty(full, c), duty(half, c)), (Some(a), Some(b)) if a.abs_diff(b) <= 1);
    let other = full
        .keys()
        .filter(|c| c.as_str() != channel && steady(c))
        .filter_map(|c| Some((drop_of(rpm(full, c), rpm(half, c), 150, 5)?, c)))
        .max();
    match other {
        Some((_, c)) => ChannelScan { moved: true, full_rpm: rpm(full, c), half_rpm: rpm(half, c), reading: Some(c.clone()) },
        None => ChannelScan { moved: false, full_rpm: rpm(full, channel), half_rpm: rpm(half, channel), reading: None },
    }
}

/// What the scans found, by device id: the device's name then, and each header.
/// Kept in the service's folder, so a header a scan saw move keeps its curve after a
/// restart. A device with another name now, as after a new motherboard, has no result.
pub type Stored = HashMap<String, (String, BTreeMap<String, ChannelScan>)>;

/// A file larger than this is not the service's own.
const LARGEST: u64 = 1 << 20;

pub fn load(file: &Path) -> Stored {
    let small = std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.len() <= LARGEST);
    let text = if small { std::fs::read_to_string(file).ok() } else { None };
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(file: &Path, stored: &Stored) -> anyhow::Result<()> {
    use anyhow::Context;
    let what = || format!("writing {}", file.display());
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(what)?;
    }
    let new = file.with_extension("new");
    std::fs::write(&new, serde_json::to_string_pretty(stored)?).and_then(|()| std::fs::rename(&new, file)).with_context(what)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Readings whose outputs all keep a duty of 40 %.
    fn speeds(of: &[(&str, Option<u16>)]) -> Speeds {
        of.iter().map(|(c, r)| (c.to_string(), Seen { rpm: *r, duty: Some(40) })).collect()
    }

    #[test]
    fn a_neighbour_whose_outputs_duty_is_not_read_is_not_the_headers() {
        // A read-only header: its fan slows down on the BIOS's curve, and camless
        // does not see the duty that would tell.
        let seen = |rpm| Seen { rpm: Some(rpm), duty: None };
        let full: Speeds = [("fan1".to_string(), Seen { rpm: Some(0), duty: Some(100) }), ("fan2".to_string(), seen(1500))].into();
        let half: Speeds = [("fan1".to_string(), Seen { rpm: Some(0), duty: Some(50) }), ("fan2".to_string(), seen(820))].into();
        assert!(!judge("fan1", &full, &half).moved);
    }

    #[test]
    fn a_hold_without_the_scans_duty_begins_again_and_a_header_that_keeps_none_is_given_up() {
        let t = Instant::now();
        let mut s = Scan::new("board".into(), vec!["fan1".into(), "fan2".into()], t);
        // The first write failed: ten seconds on, the header had the BIOS's speed.
        assert!(!s.hold_again(t + Duration::from_secs(10)));
        assert_eq!(s.holds(), Some(("fan1", FULL)));
        // Not at once the full speed's reading: the hold counts from here.
        assert!(!s.step(&speeds(&[("fan1", Some(900))]), t + Duration::from_secs(12)));
        assert_eq!(s.holds(), Some(("fan1", FULL)));
        assert!(!s.step(&speeds(&[("fan1", Some(2000))]), t + Duration::from_secs(17)));
        assert_eq!(s.holds(), Some(("fan1", HALF)));
        for n in 0..AGAIN - 1 {
            assert!(!s.hold_again(t + Duration::from_secs(20 + u64::from(n))));
            assert_eq!(s.holds(), Some(("fan1", HALF)));
        }
        assert!(!s.hold_again(t + Duration::from_secs(30)));
        assert_eq!((s.holds(), s.results["fan1"].moved), (Some(("fan2", FULL)), false));
    }

    #[test]
    fn a_second_start_does_not_take_the_place_of_one_that_waits() {
        let _ = take();
        assert!(ask(Request::Start("a".into())));
        assert!(!ask(Request::Start("b".into())));
        assert_eq!(take(), Some(Request::Start("a".into())));
        assert!(ask(Request::Start("b".into())) && ask(Request::Stop));
        assert_eq!(take(), Some(Request::Stop));
    }

    #[test]
    fn a_neighbour_whose_own_output_changed_its_duty_is_not_the_headers() {
        let seen = |rpm, duty| Seen { rpm: Some(rpm), duty: Some(duty) };
        // The CPU fan slows down after load, on the BIOS's curve, while fan1 is held.
        let full: Speeds = [("fan1".to_string(), seen(0, 100)), ("fan2".to_string(), seen(1500, 70))].into();
        let mut half: Speeds = [("fan1".to_string(), seen(0, 50)), ("fan2".to_string(), seen(820, 38))].into();
        assert!(!judge("fan1", &full, &half).moved);
        // The same fall with its output's duty as it was is fan1's doing.
        half.insert("fan2".into(), seen(820, 70));
        assert_eq!(judge("fan1", &full, &half).reading.as_deref(), Some("fan2"));
    }

    #[test]
    fn steps_too_far_apart_are_a_stall() {
        let t = Instant::now();
        let mut s = Scan::new("board".into(), vec!["fan1".into()], t);
        assert!(!s.stalled(t + STALL));
        s.step(&Speeds::new(), t + Duration::from_secs(5));
        assert!(!s.stalled(t + Duration::from_secs(24)) && s.stalled(t + Duration::from_secs(26)));
    }

    #[test]
    fn a_header_whose_own_reading_falls_moved() {
        let full = speeds(&[("fan1", Some(1900)), ("fan2", Some(900))]);
        let half = speeds(&[("fan1", Some(1050)), ("fan2", Some(905))]);
        assert_eq!(judge("fan1", &full, &half), ChannelScan { moved: true, full_rpm: Some(1900), half_rpm: Some(1050), reading: None });
    }

    #[test]
    fn a_header_nothing_follows_did_not_move() {
        // A pump that takes its speed over USB, nothing plugged in, a reading that
        // only wobbles, and one that gave none.
        for (full, half) in [(Some(2300), Some(2290)), (Some(0), Some(0)), (Some(1000), Some(940)), (None, None), (Some(900), None)] {
            let r = judge("fan1", &speeds(&[("fan1", full), ("fan2", Some(700))]), &speeds(&[("fan1", half), ("fan2", Some(690))]));
            assert!(!r.moved, "{full:?} then {half:?}");
            assert_eq!((r.full_rpm, r.half_rpm, r.reading), (full, half, None));
        }
    }

    #[test]
    fn a_fan_read_at_another_header_is_named() {
        let full = speeds(&[("fan1", Some(0)), ("fan2", Some(1500)), ("fan3", Some(800))]);
        let half = speeds(&[("fan1", Some(0)), ("fan2", Some(820)), ("fan3", Some(700))]);
        let r = judge("fan1", &full, &half);
        assert_eq!(r, ChannelScan { moved: true, full_rpm: Some(1500), half_rpm: Some(820), reading: Some("fan2".into()) });
        // Another header's reading has to fall by a fifth: 800 to 700 is its own curve.
        assert!(!judge("fan1", &speeds(&[("fan1", None), ("fan3", Some(800))]), &speeds(&[("fan1", None), ("fan3", Some(700))])).moved);
    }

    #[test]
    fn a_reading_that_rises_at_half_duty_is_not_the_headers() {
        assert!(!judge("fan1", &speeds(&[("fan1", Some(800))]), &speeds(&[("fan1", Some(1500))])).moved);
    }

    #[test]
    fn each_header_is_held_at_full_then_at_half_and_never_lower() {
        let t = Instant::now();
        let mut s = Scan::new("board".into(), vec!["fan1".into(), "fan2".into()], t);
        let at = |n: u64| t + HOLD * n as u32 + Duration::from_millis(10 * n);
        assert_eq!(s.holds(), Some(("fan1", FULL)));
        // Not before the hold is over.
        assert!(!s.step(&speeds(&[("fan1", Some(1))]), t + HOLD - Duration::from_millis(1)));
        assert_eq!(s.holds(), Some(("fan1", FULL)));
        assert!(!s.step(&speeds(&[("fan1", Some(2000)), ("fan2", Some(600))]), at(1)));
        assert_eq!(s.holds(), Some(("fan1", HALF)));
        assert!(!s.step(&speeds(&[("fan1", Some(1100)), ("fan2", Some(600))]), at(2)));
        assert_eq!((s.holds(), s.done(), s.of()), (Some(("fan2", FULL)), 1, 2));
        assert!(!s.step(&speeds(&[("fan1", Some(1400)), ("fan2", Some(600))]), at(3)));
        assert_eq!(s.holds(), Some(("fan2", HALF)));
        assert!(s.step(&speeds(&[("fan1", Some(1400)), ("fan2", Some(600))]), at(4)));
        assert_eq!(s.holds(), None);
        assert!(s.results["fan1"].moved && !s.results["fan2"].moved);
        assert!(HALF >= 50 && FULL == 100);
    }

    #[test]
    fn results_come_back_from_the_file_and_a_broken_file_is_no_result() {
        let dir = std::env::temp_dir().join(format!("camless-scan-{}", std::process::id()));
        let file = dir.join("header-scans.json");
        let mut stored = Stored::new();
        let channel = ChannelScan { moved: true, full_rpm: Some(1800), half_rpm: Some(990), reading: None };
        stored.insert("motherboard-nct6798d".into(), ("NZXT N7 Z790 (NCT6798D)".into(), [("fan2".to_string(), channel)].into()));
        save(&file, &stored).unwrap();
        assert_eq!(load(&file), stored);
        std::fs::write(&file, "{ not json").unwrap();
        assert!(load(&file).is_empty());
        assert!(load(&dir.join("none")).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
