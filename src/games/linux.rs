//! Processes on Linux, for game sessions. There is no window in front to ask about
//! on Wayland, so a game counts as in front while it runs.
//!
//! A program is where its executable is, or for a Windows game under Proton or Wine,
//! the Windows path it was started with: Proton starts a Steam game as
//! `Z:\home\…\steamapps\common\<game>\game.exe`, and Wine's `Z:` drive is `/`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How often idle game discovery walks `/proc` when no game is currently open.
const IDLE_SCAN_EVERY: Duration = Duration::from_secs(3);
/// Bounds the cache of already-checked non-game processes.
const MAX_SEEN: usize = 1024;

/// A process, told apart from a later one with the same id by when it started.
pub struct Process {
    pid: u32,
    started: Option<u64>,
}

impl Process {
    pub fn open(pid: u32) -> Option<Process> {
        let started = started(pid);
        (pid != 0 && started.is_some()).then_some(Process { pid, started })
    }

    pub fn exited(&self) -> bool {
        started(self.pid) != self.started
    }

    pub fn path(&self) -> Option<String> {
        program_path(self.pid)
    }
}

/// Field 22 of `/proc/<pid>/stat`, the start time in clock ticks after boot. The name
/// before it is in parentheses and can hold spaces and parentheses itself.
fn started(pid: u32) -> Option<u64> {
    stat_identity(pid).map(|(start, _)| start)
}

/// `(start_time, comm_hash)` from `/proc/<pid>/stat`. Including `comm` catches
/// `execve()` into a game binary while keeping the same PID and start time.
fn stat_identity(pid: u32) -> Option<(u64, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (head, tail) = stat.rsplit_once(')')?;
    let start = tail.split_whitespace().nth(19)?.parse::<u64>().ok()?;
    let comm = head.split_once('(').map_or("", |(_, c)| c);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in comm.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    Some((start, hash))
}

/// The program process `pid` runs: its Windows path for a Wine program, else its
/// executable. Other users' executables cannot be read, and are no one's game here.
fn program_path(pid: u32) -> Option<String> {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let argv0 = cmdline.split(|&b| b == 0).next().map(String::from_utf8_lossy).unwrap_or_default();
    if let Some(path) = wine_path(&argv0) {
        return Some(path);
    }
    std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().into_owned())
}

/// A Windows path on Wine's `Z:` drive as the Linux path it is; any other Windows
/// path as it is, so `[games] add` can still name its file.
pub fn wine_path(argv0: &str) -> Option<String> {
    let b = argv0.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return None;
    }
    if b[0].eq_ignore_ascii_case(&b'z') {
        return Some(argv0[2..].replace('\\', "/"));
    }
    Some(argv0.to_string())
}

/// Yields numeric PIDs directly from `/proc` without collecting them first.
fn iter_pids() -> impl Iterator<Item = u32> {
    let me = std::process::id();
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(move |&p| p != me)
}

/// Throttled `/proc` scanner that caches unchanged non-game processes by
/// `(pid, start_time, comm)` so idle checks avoid reading `cmdline` and `exe`
/// for every process on each scan.
#[derive(Default)]
pub struct Scanner {
    next_scan: Option<Instant>,
    seen: HashMap<u32, (u64, u64)>,
}

impl Scanner {
    pub fn clear(&mut self) {
        self.seen.clear();
        self.next_scan = None;
    }

    /// Finds a running game process, stopping on the first match. Returns 0 when
    /// throttled or when no game is running.
    pub fn find_game(&mut self, mut is_game: impl FnMut(&str) -> bool) -> u32 {
        let now = Instant::now();
        if self.next_scan.is_some_and(|t| now < t) {
            return 0;
        }
        self.next_scan = Some(now + IDLE_SCAN_EVERY);

        for pid in iter_pids() {
            let Some(id) = stat_identity(pid) else { continue };
            if self.seen.get(&pid) == Some(&id) {
                continue;
            }
            if let Some(path) = program_path(pid) {
                if is_game(&path) {
                    return pid;
                }
            }
            if self.seen.len() >= MAX_SEEN {
                let mut drop = self.seen.len() / 2;
                self.seen.retain(|_, _| {
                    if drop == 0 {
                        true
                    } else {
                        drop -= 1;
                        false
                    }
                });
            }
            self.seen.insert(pid, id);
        }
        0
    }
}

/// Every process with the program it runs, in process id order.
#[cfg_attr(not(test), allow(dead_code))]
pub fn processes() -> Vec<(u32, String)> {
    let mut pids: Vec<u32> = iter_pids().collect();
    pids.sort_unstable();
    pids.into_iter().filter_map(|p| Some((p, program_path(p)?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proton_games_are_found_by_their_windows_path() {
        assert_eq!(
            wine_path(r"Z:\home\a\.local\share\Steam\steamapps\common\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe").as_deref(),
            Some("/home/a/.local/share/Steam/steamapps/common/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe")
        );
        assert_eq!(wine_path(r"C:\windows\system32\services.exe").as_deref(), Some(r"C:\windows\system32\services.exe"));
        assert_eq!(wine_path("/usr/bin/bash"), None);
        assert_eq!(wine_path("Z:"), None);
    }

    #[test]
    fn this_process_has_a_start_time_and_an_executable() {
        let me = Process::open(std::process::id()).unwrap();
        assert!(!me.exited());
        let exe = std::env::current_exe().unwrap();
        assert_eq!(me.path().as_deref(), Some(exe.to_string_lossy().as_ref()));
        assert!(Process::open(0).is_none());
        assert!(!processes().is_empty());
    }

    #[test]
    fn scanner_throttles_idle_scans_and_caches_non_games() {
        let mut scanner = Scanner::default();
        let mut first_calls = 0usize;
        assert_eq!(scanner.find_game(|_| {
            first_calls += 1;
            false
        }), 0);
        // Immediate second call is throttled and does not inspect any process.
        let mut second_calls = 0usize;
        assert_eq!(scanner.find_game(|_| {
            second_calls += 1;
            false
        }), 0);
        assert_eq!(second_calls, 0);
        // Clearing resets throttle and cache; returning true stops on the first match.
        scanner.clear();
        let mut third_calls = 0usize;
        let found = scanner.find_game(|_| {
            third_calls += 1;
            true
        });
        if first_calls > 0 {
            assert_ne!(found, 0);
            assert_eq!(third_calls, 1);
        }
    }
}
