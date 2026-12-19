//! The daemon's loopback API. A thread polls `GET /v1/status` once a second while
//! someone holds the link, pauses when the window is minimized, and stops when the
//! last holder drops it.

use anyhow::{bail, Context, Result};
use camless_core::status::Status;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const POLL_EVERY: Duration = Duration::from_secs(1);

/// Replies larger than this are not from camless's loopback API.
const MAX_REPLY: u64 = 16 << 20;

pub struct Link {
    /// True while the window is minimized and status polling should sleep.
    pub paused: AtomicBool,
    state: Mutex<LinkState>,
    wake: Condvar,
}

#[derive(Default)]
struct LinkState {
    /// Where the daemon listens; the config may move it.
    addr: String,
    status: Option<Status>,
    error: Option<String>,
    /// True once the first poll has completed, whether it succeeded or failed.
    polled: bool,
    /// Wakes the status thread to poll at once (after unpausing or an address change).
    refresh: bool,
    /// Set when the owner shuts down so the thread exits at once even while paused.
    stopped: bool,
}

impl Link {
    /// Current loopback address the status thread polls.
    pub fn addr(&self) -> String {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).addr.clone()
    }

    /// Updates the address to poll; wakes the thread if it actually changed.
    pub fn set_addr(&self, addr: String) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.addr != addr {
            s.addr = addr;
            s.refresh = true;
            self.wake.notify_all();
        }
    }

    /// Pauses or resumes background polling; resuming wakes the thread immediately
    /// and clears `polled` so the first `/api/state` after restore waits briefly for fresh data.
    pub fn set_paused(&self, paused: bool) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let prev = self.paused.swap(paused, Ordering::AcqRel);
        if prev && !paused {
            s.polled = false;
            s.refresh = true;
            self.wake.notify_all();
        }
    }

    /// Stops the polling thread at once, waking it if it is sleeping or paused.
    pub fn stop(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.stopped = true;
        self.wake.notify_all();
    }

    /// Latest status and error. When the very first poll is still in flight, waits up
    /// to `wait_first` so opening the window shows live status without a flash.
    pub fn snapshot(&self, wait_first: Duration) -> (Option<Status>, Option<String>) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !s.polled && !s.stopped && !self.paused.load(Ordering::Acquire) && !wait_first.is_zero() {
            let deadline = Instant::now() + wait_first;
            while !s.polled && !s.stopped {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (guard, timeout) = self.wake.wait_timeout(s, rem).unwrap_or_else(|e| e.into_inner());
                s = guard;
                if timeout.timed_out() {
                    break;
                }
            }
        }
        (s.status.clone(), s.error.clone())
    }
}

/// One request over plain HTTP/1.0; the API is loopback-only and tiny.
pub fn get(addr: &str, path: &str) -> Result<String> {
    request(addr, "GET", path, None)
}

/// The service takes JSON only, which web pages cannot send it without asking first.
pub fn post_json(addr: &str, path: &str, body: &str) -> Result<String> {
    request(addr, "POST", path, Some(body))
}

fn request(addr: &str, method: &str, path: &str, json: Option<&str>) -> Result<String> {
    let sock: SocketAddr = addr.parse().with_context(|| format!("{addr:?} is not ip:port"))?;
    if !sock.ip().is_loopback() {
        bail!("{addr:?} is not a loopback address");
    }
    let mut s = TcpStream::connect_timeout(&sock, Duration::from_millis(300))?;
    // The Z3 test returns only after the service has switched back to liquid.
    let timeout = if path == "/v1/lcd/z3-test" { 12 } else { 2 };
    s.set_read_timeout(Some(Duration::from_secs(timeout)))?;
    write!(s, "{method} {path} HTTP/1.0\r\nHost: {addr}\r\nConnection: close\r\n")?;
    match json {
        Some(b) => write!(s, "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}", b.len())?,
        None => write!(s, "\r\n")?,
    }
    read_reply(s, path, MAX_REPLY)
}

fn read_reply(reader: impl Read, path: &str, max_bytes: u64) -> Result<String> {
    let mut buf = Vec::new();
    reader.take(max_bytes.saturating_add(1)).read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        bail!("{path} reply is larger than {max_bytes} bytes");
    }
    let text = String::from_utf8(buf).context("reply is not UTF-8")?;
    let (head, body) = text.split_once("\r\n\r\n").context("malformed reply")?;
    let code = head.split_whitespace().nth(1).unwrap_or_default();
    if !code.starts_with('2') {
        if matches!(path, "/v1/lcd/z3-memory" | "/v1/lcd/z3-test") || path.starts_with("/v1/lcd/z3-web/") {
            if code == "404" || body == "could not read the complete LCD slot table" {
                bail!("Update the camless service to match this beta and restart it.");
            }
            if matches!(code, "409" | "503") && (1..=256).contains(&body.len())
                && body.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
            {
                bail!("LCD check ({code}): {body}");
            }
        }
        bail!("{path} answered {code}");
    }
    Ok(body.to_string())
}

pub fn spawn(addr: String) -> Arc<Link> {
    let link = Arc::new(Link {
        paused: AtomicBool::new(false),
        state: Mutex::new(LinkState { addr, ..Default::default() }),
        wake: Condvar::new(),
    });
    let shared = link.clone();
    std::thread::Builder::new()
        .name("status".into())
        .spawn(move || loop {
            let addr = {
                let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    // Whoever held the link is gone or asked us to stop.
                    if s.stopped || Arc::strong_count(&shared) == 1 {
                        return;
                    }
                    if !shared.paused.load(Ordering::Acquire) {
                        break;
                    }
                    s = shared.wake.wait(s).unwrap_or_else(|e| e.into_inner());
                }
                s.refresh = false;
                s.addr.clone()
            };
            let result = get(&addr, "/v1/status").and_then(|b| Ok(serde_json::from_str::<Status>(&b)?));
            {
                let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(st) => {
                        s.status = Some(st);
                        s.error = None;
                    }
                    Err(e) => {
                        s.status = None;
                        s.error = Some(format!("{e:#}"));
                    }
                }
                if !s.polled {
                    s.polled = true;
                    shared.wake.notify_all();
                }
                let deadline = Instant::now() + POLL_EVERY;
                loop {
                    if s.stopped || Arc::strong_count(&shared) == 1 {
                        return;
                    }
                    if shared.paused.load(Ordering::Acquire) {
                        s = shared.wake.wait(s).unwrap_or_else(|e| e.into_inner());
                        continue;
                    }
                    if s.refresh {
                        s.refresh = false;
                        break;
                    }
                    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    let (guard, timeout) = shared.wake.wait_timeout(s, rem).unwrap_or_else(|e| e.into_inner());
                    s = guard;
                    if timeout.timed_out() {
                        break;
                    }
                }
            }
        })
        .expect("spawning the status thread");
    link
}

/// The service's program, next to this one.
#[cfg(windows)]
pub const DAEMON: &str = "camless.exe";
#[cfg(not(windows))]
pub const DAEMON: &str = "camless";

/// What the app says when the service's program is missing.
#[cfg(windows)]
pub const NO_DAEMON: &str = "camless.exe is not next to camless-gui.exe";
#[cfg(not(windows))]
pub const NO_DAEMON: &str = "camless is not next to camless-gui";

/// `camless.exe` next to this program, `camless` on Linux.
pub fn daemon_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.parent()?.join(DAEMON);
    exe.exists().then_some(exe)
}

/// Starts `camless run <config>` without a console window. It keeps running when
/// the app exits, so the fans stay on their curves.
#[cfg(windows)]
pub fn start_daemon(config: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let exe = daemon_exe().context(NO_DAEMON)?;
    std::process::Command::new(exe)
        .arg("run")
        .arg(config)
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("starting camless.exe")?;
    Ok(())
}

/// Starts `camless run <config>` in a session of its own, so it outlives the app and
/// the terminal the app was started from, and keeps the fans on their curves.
#[cfg(not(windows))]
pub fn start_daemon(config: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = daemon_exe().context(NO_DAEMON)?;
    let mut command = std::process::Command::new(exe);
    command.arg("run").arg(config).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // SAFETY: setsid is async-signal-safe, as code between fork and exec must be.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().context("starting camless")?;
    // Reaped when it exits, so no zombie stays while the app runs.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn request_rejects_non_loopback_addresses() {
        for addr in ["0.0.0.0:30641", "192.168.1.10:30641", "8.8.8.8:80", "[::]:30641", "[2001:db8::1]:30641"] {
            let err = get(addr, "/v1/status").unwrap_err();
            assert!(err.to_string().contains("loopback"), "{addr}: {err:#}");
        }
        let err = post_json("10.0.0.1:30641", "/v1/stop", "{}").unwrap_err();
        assert!(err.to_string().contains("loopback"), "{err:#}");
    }

    #[test]
    fn only_lcd_diagnostics_pass_through_short_single_line_errors() {
        let error = |path, body| {
            let msg = format!("HTTP/1.0 409 Conflict\r\n\r\n{body}");
            read_reply(msg.as_bytes(), path, 1024).unwrap_err().to_string()
        };
        let path = "/v1/lcd/z3-memory";
        assert_eq!(error(path, "LCD slot 6: HID read failed"), "LCD check (409): LCD slot 6: HID read failed");
        assert!(error(path, "could not read the complete LCD slot table").contains("Update"));
        assert_eq!(error("/v1/stop", "private"), "/v1/stop answered 409");
        for s in ["a\nb", &"x".repeat(257)] {
            assert_eq!(error(path, s), "/v1/lcd/z3-memory answered 409");
        }
    }

    #[test]
    fn read_reply_caps_oversized_responses() {
        let ok = b"HTTP/1.0 200 OK\r\n\r\n{\"ok\":true}";
        assert_eq!(read_reply(Cursor::new(&ok[..]), "/v1/status", 64).unwrap(), "{\"ok\":true}");
        let big = format!("HTTP/1.0 200 OK\r\n\r\n{}", "x".repeat(100));
        let err = read_reply(Cursor::new(big.as_bytes()), "/v1/status", 64).unwrap_err();
        assert!(err.to_string().contains("larger than"), "{err:#}");
    }

    #[test]
    fn link_waits_for_first_poll_and_wakes_on_unpause() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut s = stream;
                let mut buf = [0u8; 256];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.0 500 Err\r\n\r\n");
                if hits_bg.fetch_add(1, Ordering::SeqCst) >= 1 {
                    break;
                }
            }
        });

        let link = spawn(addr);
        // The first snapshot waits briefly until the initial poll finishes.
        let (status, err) = link.snapshot(Duration::from_millis(500));
        assert!(status.is_none());
        assert!(err.is_some());
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Pausing then unpausing wakes the polling thread right away instead of
        // waiting for the full 1-second POLL_EVERY interval.
        let started = Instant::now();
        link.set_paused(true);
        assert!(link.paused.load(Ordering::Acquire));
        link.set_paused(false);
        assert!(!link.paused.load(Ordering::Acquire));
        while hits.load(Ordering::SeqCst) < 2 && started.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(started.elapsed() < Duration::from_millis(500));
        link.stop();
    }
}
