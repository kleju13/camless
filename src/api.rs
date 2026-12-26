//! Local HTTP API, loopback only.
//!
//! `GET /v1/status` is everything the daemon knows, as `camless_core::status::Status`;
//! the GUI reads it. `GET /v1/monitoring` has the shape CAM passes to Web Integration
//! pages through `window.nzxt.v1.onMonitoringDataUpdate`, so a KrakenDial-style page
//! keeps working. `POST /v1/lcd/frame` takes one frame for the LCD in frames mode, raw
//! RGBA or RGB565 big-endian at the screen's size (640×640 on a Kraken Elite).
//! `POST /v1/stop` ends the service the way Ctrl+C does; the app uses it to restart it.
//! `GET /v1/history?span=<seconds>&ids=<id>,<id>` is sensor and fan history for charts;
//! `from=<unix s>&to=<unix s>` in place of `span` asks for a window of its own.
//! `GET /v1/games` is the game sessions kept, newest first.
//! `GET /v1/board`, on Windows with `LpcIO.bin` next to camless.exe, is the
//! motherboard's fan speeds, read from its Super I/O chip when asked and at most once
//! in ten seconds; the report asks for it. Without the file it is a 404.
//! `POST /v1/board/scan` with `{"device": "<id>"}` starts a scan of a motherboard's
//! fan headers, and with `{"stop": true}` ends the one that runs; `header_scan` in
//! the status says how it goes.

use crate::daemon::{Event, Snapshot, Z3Action};
use crate::drivers::kraken3::SlotPolicy;
use crate::games::Session;
use crate::history::{self, History};
use crate::q565;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
// Kept in Cargo.toml for now to avoid manifest conflicts with sibling PRs.
use tiny_http as _;

/// Maximum concurrent client connections served at once.
const MAX_CONNECTIONS: usize = 32;
/// Maximum wait for the first byte of a new connection, so idle sockets free slots fast.
const FIRST_BYTE_TIMEOUT: Duration = Duration::from_millis(500);
/// Per-socket and total header read timeout once bytes start arriving.
const READ_TIMEOUT: Duration = Duration::from_secs(2);
/// Per-socket write timeout and total request body read deadline.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum lingering drain after an error reply so clients read the status cleanly on Windows.
const LINGER_TIMEOUT: Duration = Duration::from_millis(250);
const LINGER_LIMIT: usize = 2 << 20;
/// Maximum total bytes for the request line, headers and `\r\n\r\n`.
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Maximum number of HTTP headers accepted per request.
const MAX_HEADERS: usize = 64;
/// Maximum body size `api::get` will read from a loopback service reply.
const MAX_CLIENT_REPLY: u64 = 16 << 20;

const BUSY_RESPONSE: &[u8] = b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain; charset=utf-8\r\nX-Content-Type-Options: nosniff\r\nContent-Length: 21\r\nConnection: close\r\n\r\ntoo many connections\n";

struct ApiContext {
    last_z3_read: Mutex<Option<Instant>>,
    hosts: [String; 3],
    shared: Arc<Mutex<Snapshot>>,
    history: Arc<Mutex<History>>,
    games: Arc<Mutex<Vec<Session>>>,
    frames: SyncSender<Event>,
    stop: &'static AtomicBool,
}

struct Pool {
    state: Mutex<PoolState>,
    ready: Condvar,
    ctx: Arc<ApiContext>,
}

struct PoolState {
    pending: VecDeque<TcpStream>,
    busy: usize,
    workers: usize,
}

impl Pool {
    fn new(ctx: Arc<ApiContext>) -> Arc<Pool> {
        Arc::new(Pool {
            state: Mutex::new(PoolState { pending: VecDeque::new(), busy: 0, workers: 0 }),
            ready: Condvar::new(),
            ctx,
        })
    }

    fn dispatch(self: &Arc<Pool>, stream: TcpStream) {
        let spawn_worker = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.busy + st.pending.len() >= MAX_CONNECTIONS {
                drop(st);
                reject_busy(stream);
                return;
            }
            st.pending.push_back(stream);
            let need = st.busy + st.pending.len() > st.workers && st.workers < MAX_CONNECTIONS;
            if need {
                st.workers += 1;
            }
            self.ready.notify_one();
            need
        };
        if spawn_worker {
            let pool = Arc::clone(self);
            if std::thread::Builder::new().name("api-worker".into()).spawn(move || pool.worker()).is_err() {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.workers = st.workers.saturating_sub(1);
                if st.workers == 0 {
                    if let Some(s) = st.pending.pop_back() {
                        drop(st);
                        reject_busy(s);
                    }
                }
            }
        }
    }

    fn worker(self: Arc<Pool>) {
        struct BusyGuard<'a>(&'a Pool);
        impl Drop for BusyGuard<'_> {
            fn drop(&mut self) {
                let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
                st.busy = st.busy.saturating_sub(1);
            }
        }
        loop {
            let stream = {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                while st.pending.is_empty() {
                    st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
                }
                let s = st.pending.pop_front().unwrap();
                st.busy += 1;
                s
            };
            let _guard = BusyGuard(&self);
            if let Err(e) = handle_connection(stream, &self.ctx) {
                if !e
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| matches!(io.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe))
                {
                    eprintln!("api: {e:#}");
                }
            }
        }
    }
}

fn drain_nonblocking(stream: &mut TcpStream, limit: usize) {
    let _ = stream.set_nonblocking(true);
    let mut sink = [0u8; 2048];
    let mut total = 0;
    while total < limit {
        match stream.read(&mut sink) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) => break,
        }
    }
}

fn reject_busy(mut stream: TcpStream) {
    drain_nonblocking(&mut stream, 4096);
    let _ = stream.write(BUSY_RESPONSE);
    let _ = stream.shutdown(Shutdown::Write);
    drain_nonblocking(&mut stream, 4096);
}

pub fn spawn(
    listen: &str,
    shared: Arc<Mutex<Snapshot>>,
    history: Arc<Mutex<History>>,
    games: Arc<Mutex<Vec<Session>>>,
    frames: SyncSender<Event>,
    stop: &'static AtomicBool,
) -> Result<()> {
    spawn_on(listen, shared, history, games, frames, stop)?;
    Ok(())
}

fn spawn_on(
    listen: &str,
    shared: Arc<Mutex<Snapshot>>,
    history: Arc<Mutex<History>>,
    games: Arc<Mutex<Vec<Session>>>,
    frames: SyncSender<Event>,
    stop: &'static AtomicBool,
) -> Result<SocketAddr> {
    let addr: SocketAddr = listen.parse().with_context(|| format!("api listen {listen:?} is not ip:port"))?;
    if !addr.ip().is_loopback() {
        bail!("api listen must be a loopback address; {listen} would expose the devices to the network");
    }
    let listener = TcpListener::bind(addr).with_context(|| format!("cannot listen on {listen}"))?;
    let bound = listener.local_addr().unwrap_or(addr);
    let ctx = Arc::new(ApiContext {
        last_z3_read: Mutex::new(None),
        hosts: [
            format!("127.0.0.1:{}", bound.port()),
            format!("localhost:{}", bound.port()),
            format!("[::1]:{}", bound.port()),
        ],
        shared,
        history,
        games,
        frames,
        stop,
    });
    let pool = Pool::new(ctx);
    std::thread::Builder::new().name("api".into()).spawn(move || {
        for incoming in listener.incoming() {
            match incoming {
                Ok(stream) => pool.dispatch(stream),
                Err(e) => {
                    eprintln!("api: accept: {e}");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    })?;
    Ok(bound)
}

struct RawRequest {
    method: String,
    target: String,
    version: String,
    headers: Vec<(String, String)>,
    body_prefix: Vec<u8>,
}

impl RawRequest {
    fn headers<'a>(&'a self, name: &'static str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

enum ReadHead {
    Ok(RawRequest),
    Empty,
    Timeout,
    TooLarge,
    BadRequest(&'static str),
    UnsupportedVersion,
}

fn is_timeout(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
}

fn is_token_byte(b: u8) -> bool {
    matches!(
        b,
        b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z'
    )
}

fn linger_drain(stream: &mut TcpStream) {
    let deadline = Instant::now() + LINGER_TIMEOUT;
    let mut sink = [0u8; 8192];
    let mut total = 0;
    while total < LINGER_LIMIT {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let _ = stream.set_read_timeout(Some(remaining));
        match stream.read(&mut sink) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn read_head(stream: &mut TcpStream) -> std::io::Result<ReadHead> {
    let first_deadline = Instant::now() + FIRST_BYTE_TIMEOUT;
    let mut deadline = Instant::now() + READ_TIMEOUT;
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        let target = if buf.is_empty() { first_deadline } else { deadline };
        let remaining = target.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(ReadHead::Timeout);
        }
        let _ = stream.set_read_timeout(Some(remaining));
        let cap = (MAX_HEADER_BYTES - buf.len()).min(tmp.len());
        if cap == 0 {
            return Ok(ReadHead::TooLarge);
        }
        let prev_len = buf.len();
        let n = match stream.read(&mut tmp[..cap]) {
            Ok(0) => return Ok(if buf.is_empty() { ReadHead::Empty } else { ReadHead::BadRequest("truncated request") }),
            Ok(n) => n,
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(ref e) if is_timeout(e) => return Ok(ReadHead::Timeout),
            Err(e) => return Err(e),
        };
        if prev_len == 0 {
            deadline = Instant::now() + READ_TIMEOUT;
        }
        buf.extend_from_slice(&tmp[..n]);
        let start = prev_len.saturating_sub(3);
        if let Some(rel) = buf[start..].windows(4).position(|w| w == b"\r\n\r\n") {
            break start + rel;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Ok(ReadHead::TooLarge);
        }
    };

    let head = match std::str::from_utf8(&buf[..header_end]) {
        Ok(s) => s,
        Err(_) => return Ok(ReadHead::BadRequest("request headers are not UTF-8")),
    };
    let mut lines = head.split("\r\n");
    let Some(req_line) = lines.next() else {
        return Ok(ReadHead::BadRequest("missing request line"));
    };
    if req_line.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Ok(ReadHead::BadRequest("invalid request line"));
    }
    let mut parts = req_line.split(' ');
    let (Some(method), Some(target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Ok(ReadHead::BadRequest("malformed request line"));
    };
    if method.is_empty() || !method.bytes().all(is_token_byte) || !target.starts_with('/') {
        return Ok(ReadHead::BadRequest("invalid method or target"));
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Ok(ReadHead::UnsupportedVersion);
    }

    let mut headers = Vec::new();
    for line in lines {
        if headers.len() >= MAX_HEADERS {
            return Ok(ReadHead::TooLarge);
        }
        if line.starts_with([' ', '\t']) {
            return Ok(ReadHead::BadRequest("folded headers are not supported"));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Ok(ReadHead::BadRequest("malformed header"));
        };
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Ok(ReadHead::BadRequest("invalid header name"));
        }
        if value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return Ok(ReadHead::BadRequest("invalid header value"));
        }
        headers.push((name.to_string(), value.trim_matches([' ', '\t']).to_string()));
    }

    let body_prefix = buf[header_end + 4..].to_vec();
    Ok(ReadHead::Ok(RawRequest {
        method: method.to_string(),
        target: target.to_string(),
        version: version.to_string(),
        headers,
        body_prefix,
    }))
}

fn read_exact_body(stream: &mut TcpStream, prefix: &[u8], expected: usize) -> std::io::Result<std::result::Result<Vec<u8>, &'static str>> {
    let mut body = Vec::with_capacity(expected);
    let take_prefix = prefix.len().min(expected);
    body.extend_from_slice(&prefix[..take_prefix]);
    if body.len() == expected {
        return Ok(Ok(body));
    }
    let deadline = Instant::now() + WRITE_TIMEOUT;
    let mut chunk = [0u8; 8192];
    while body.len() < expected {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(Err("timeout"));
        }
        let _ = stream.set_read_timeout(Some(remaining.min(READ_TIMEOUT)));
        let want = (expected - body.len()).min(chunk.len());
        match stream.read(&mut chunk[..want]) {
            Ok(0) => return Ok(Err("eof")),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(ref e) if is_timeout(e) => return Ok(Err("timeout")),
            Err(e) => return Err(e),
        }
    }
    Ok(Ok(body))
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        421 => "Misdirected Request",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "Error",
    }
}

fn write_response(stream: &mut TcpStream, status: u16, content_type: Option<&str>, body: &[u8], no_store: bool) -> Result<()> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason_phrase(status));
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if no_store {
        head.push_str("Cache-Control: no-store\r\n");
    }
    head.push_str("X-Content-Type-Options: nosniff\r\n");
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
    stream.write_all(head.as_bytes())?;
    if !body.is_empty() {
        stream.write_all(body)?;
    }
    stream.flush()?;
    let _ = stream.shutdown(Shutdown::Write);
    if status >= 400 {
        // Linger briefly so clients still uploading a body (e.g. a 1.6 MB LCD frame
        // rejected with 409/415) finish or close cleanly instead of hitting a Windows
        // TCP RST before reading the error status.
        linger_drain(stream);
    }
    Ok(())
}

fn write_empty(stream: &mut TcpStream, status: u16) -> Result<()> {
    write_response(stream, status, None, &[], false)
}

fn write_text(stream: &mut TcpStream, status: u16, msg: &str) -> Result<()> {
    write_response(stream, status, Some("text/plain; charset=utf-8"), msg.as_bytes(), false)
}

fn respond_json<T: Serialize>(stream: &mut TcpStream, v: &T) -> Result<()> {
    let body = serde_json::to_vec(v)?;
    write_response(stream, 200, Some("application/json"), &body, true)
}

fn handle_connection(mut stream: TcpStream, ctx: &ApiContext) -> Result<()> {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let _ = stream.set_nodelay(true);

    let req = match read_head(&mut stream) {
        Ok(ReadHead::Ok(req)) => req,
        Ok(ReadHead::Empty) => return Ok(()),
        Ok(ReadHead::Timeout) => {
            let _ = write_empty(&mut stream, 408);
            return Ok(());
        }
        Ok(ReadHead::TooLarge) => return write_empty(&mut stream, 431),
        Ok(ReadHead::BadRequest(msg)) => return write_text(&mut stream, 400, msg),
        Ok(ReadHead::UnsupportedVersion) => return write_empty(&mut stream, 505),
        Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe) => return Ok(()),
        Err(e) => return Err(e.into()),
    };

    handle_request(&mut stream, &req, ctx)
}

fn handle_request(stream: &mut TcpStream, req: &RawRequest, ctx: &ApiContext) -> Result<()> {
    let hosts = &ctx.hosts;
    // A Host check stops DNS rebinding: a web page cannot reach this server under its
    // own domain name. Reject duplicate Host headers outright.
    let mut host_headers = req.headers("Host");
    let host = host_headers.next();
    if host_headers.next().is_some() {
        return write_text(stream, 400, "duplicate Host header");
    }
    if !host.is_some_and(|h| hosts.iter().any(|ok| ok.eq_ignore_ascii_case(h))) {
        return write_empty(stream, 421);
    }
    // Nor does a page on the web get to ask at all: a browser says where a request
    // comes from, and programs on this PC say nothing. Check every header, not only the first.
    let bad_origin = req.headers("Origin").any(|o| from_another_site(Some(o), None, hosts));
    let bad_fetch = req.headers("Sec-Fetch-Site").any(|s| from_another_site(None, Some(s), hosts));
    if bad_origin || bad_fetch {
        // Someone who followed a link here reads this in their browser.
        let msg = "camless's local API does not answer web pages. To see this address, type it into the address bar.";
        return write_text(stream, 403, msg);
    }

    let (path, query) = req.target.split_once('?').unwrap_or((&req.target, ""));
    match (req.method.as_str(), path) {
        ("GET", "/v1/monitoring") => {
            let snap = ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).clone();
            respond_json(stream, &monitoring(&snap))
        }
        ("GET", "/v1/status") => {
            let status = ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).status.clone();
            respond_json(stream, &status)
        }
        ("GET", "/v1/history") => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            let (from, to, ids) = match history_query(query, now) {
                Ok(q) => q,
                Err(msg) => return write_text(stream, 400, &msg),
            };
            let range = history::query(&ctx.history, now, from, to, ids.as_deref());
            respond_json(stream, &range)
        }
        #[cfg(windows)]
        ("GET", "/v1/board") if crate::sensors::lpc_module_present() => {
            respond_json(stream, &crate::drivers::superio::snapshot())
        }
        ("GET", "/v1/games") => {
            let sessions: Vec<Session> = ctx.games.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().cloned().collect();
            respond_json(stream, &json!({ "sessions": sessions }))
        }
        ("POST", "/v1/stop") => {
            // A web page cannot send JSON here without a preflight, which this server
            // never approves, so only programs on this PC can stop the service.
            let mut cts = req.headers("Content-Type");
            let ct = cts.next();
            if cts.next().is_some()
                || !ct.and_then(|c| c.split(';').next()).map(str::trim).is_some_and(|m| m.eq_ignore_ascii_case("application/json"))
            {
                return write_text(stream, 415, "Content-Type must be application/json");
            }
            if let Some(len) = req.headers("Content-Length").next().and_then(|v| v.parse::<usize>().ok()).filter(|&n| n <= 4096) {
                if let Ok(Err("timeout")) = read_exact_body(stream, &req.body_prefix, len) {
                    let _ = write_empty(stream, 408);
                    return Ok(());
                }
            }
            ctx.stop.store(true, Ordering::SeqCst);
            write_empty(stream, 202)
        }
        ("POST", "/v1/lcd/z3-memory" | "/v1/lcd/z3-test" | "/v1/lcd/z3-web/preview"
            | "/v1/lcd/z3-web/live" | "/v1/lcd/z3-web/stop")
            // The page works in every Windows build, the diagnostics only in betas.
            if cfg!(test) || (cfg!(windows)
                && (path.starts_with("/v1/lcd/z3-web/") || env!("CARGO_PKG_VERSION_PRE").starts_with("beta."))) => {
            if !req.headers("Content-Type").eq(["application/json"]) {
                return write_empty(stream, 415);
            }
            let display = path == "/v1/lcd/z3-test";
            // Only preview and live can opt into replacing existing web images.
            // Match the entire body below, including for older beta clients.
            let replace = camless_core::Z3_REPLACE_SLOTS.as_bytes();
            let expected: &[u8] = match path {
                "/v1/lcd/z3-memory" => b"{}",
                "/v1/lcd/z3-web/preview" | "/v1/lcd/z3-web/live"
                    if req.headers("Content-Length").eq([replace.len().to_string()]) => replace,
                _ => br#"{"confirm":true}"#,
            };
            if !query.is_empty() || !req.headers("Content-Length").eq([expected.len().to_string()]) || req.headers("Transfer-Encoding").next().is_some()
                || !matches!(read_exact_body(stream, &req.body_prefix, expected.len())?, Ok(body) if body == expected)
            {
                return write_empty(stream, 400);
            }
            if let Some(op) = path.strip_prefix("/v1/lcd/z3-web/") {
                let policy = if expected == replace { SlotPolicy::ReplaceMatching } else { SlotPolicy::KeepExisting };
                let action = match op {
                    "preview" => Z3Action::Preview(policy),
                    "live" => Z3Action::Live(policy),
                    "stop" => Z3Action::Stop,
                    _ => return write_empty(stream, 404),
                };
                let (reply, result) = std::sync::mpsc::sync_channel(1);
                let deadline = Instant::now() + Duration::from_secs(1);
                if ctx.stop.load(Ordering::Relaxed) || ctx.frames.try_send(Event::Z3Web { action, deadline, reply }).is_err() {
                    return write_text(stream, 503, "service busy");
                }
                return match result.recv_timeout(Duration::from_millis(1500)) {
                    Ok(Ok(())) => respond_json(stream, &json!({ "ok": true })),
                    Ok(Err(e)) => write_text(stream, 409, &e.to_string()),
                    Err(_) => write_text(stream, 503, "check the Z3 web page status"),
                };
            }
            {
                let Ok(mut last) = ctx.last_z3_read.try_lock() else {
                    return write_text(stream, 409, "LCD check already running");
                };
                if last.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
                    return write_text(stream, 409, "wait five seconds before checking again");
                }
                *last = Some(Instant::now());
                if display {
                    return test_z3_display(stream, ctx);
                }
            }
            let (reply, result) = std::sync::mpsc::sync_channel(1);
            let deadline = Instant::now() + Duration::from_secs(1);
            if ctx.frames.try_send(Event::Z3Memory { deadline, reply }).is_err() {
                return write_text(stream, 503, "service could not queue the LCD check");
            }
            match result.recv_timeout(Duration::from_millis(1500)) {
                Ok(Ok(sample)) => respond_json(stream, &sample),
                // Z3 errors contain the failed step and metadata, never raw HID data.
                Ok(Err(e)) => write_text(stream, 409, &format!("{e:#}")),
                Err(_) => write_text(stream, 503, "service did not finish the LCD check in time"),
            }
        }
        ("POST", "/v1/board/scan") => {
            // JSON only, as for `/v1/stop`: no web page can start a scan.
            let mut cts = req.headers("Content-Type");
            let ct = cts.next();
            if cts.next().is_some()
                || !ct.and_then(|c| c.split(';').next()).map(str::trim).is_some_and(|m| m.eq_ignore_ascii_case("application/json"))
            {
                return write_text(stream, 415, "Content-Type must be application/json");
            }
            let Some(len) = req.headers("Content-Length").next().and_then(|v| v.parse::<usize>().ok()).filter(|&n| n <= 4096) else {
                return write_text(stream, 400, "a JSON body of at most 4096 bytes: {\"device\": \"<id>\"} or {\"stop\": true}");
            };
            let body = match read_exact_body(stream, &req.body_prefix, len)? {
                Ok(b) => b,
                Err("timeout") => {
                    let _ = write_empty(stream, 408);
                    return Ok(());
                }
                Err(_) => return write_text(stream, 400, "truncated body"),
            };
            let Ok(ask) = serde_json::from_slice::<Value>(&body) else {
                return write_text(stream, 400, "the body is not JSON");
            };
            if ask.get("stop").and_then(Value::as_bool) == Some(true) {
                crate::scan::ask(crate::scan::Request::Stop);
                return write_empty(stream, 202);
            }
            let Some(device) = ask.get("device").and_then(Value::as_str) else {
                return write_text(stream, 400, "no \"device\" to scan");
            };
            let (known, running) = {
                let snap = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                (
                    snap.status.devices.iter().any(|d| d.id == device && d.connected),
                    snap.status.header_scan.as_ref().is_some_and(|h| h.running),
                )
            };
            if !known {
                return write_text(stream, 404, "no such device is connected");
            }
            if running {
                return write_text(stream, 409, "a scan runs already");
            }
            // Also while a start waits for the service's next tick.
            if !crate::scan::ask(crate::scan::Request::Start(device.to_string())) {
                return write_text(stream, 409, "a scan runs already");
            }
            write_empty(stream, 202)
        }
        ("POST", "/v1/lcd/frame") => {
            // Browsers cannot send this content type cross-site without a preflight,
            // which this server never approves.
            let mut cts = req.headers("Content-Type");
            let ct = cts.next();
            if cts.next().is_some() || ct != Some("application/octet-stream") {
                return write_text(stream, 415, "Content-Type must be application/octet-stream");
            }
            let Some((device, width, height, angle_tenths)) = ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).frame_target.clone() else {
                return write_text(stream, 409, "no connected LCD is in frames mode");
            };
            if req.headers("Transfer-Encoding").next().is_some() {
                return write_text(stream, 400, "Transfer-Encoding is not supported");
            }
            let mut cl_headers = req.headers("Content-Length");
            let Some(cl_raw) = cl_headers.next() else {
                return write_text(stream, 411, "Content-Length is required");
            };
            if cl_headers.next().is_some() {
                return write_text(stream, 400, "duplicate Content-Length header");
            }
            let Ok(content_len) = cl_raw.parse::<usize>().ok().filter(|_| cl_raw.bytes().all(|b| b.is_ascii_digit())).ok_or(()) else {
                return write_text(stream, 400, "invalid Content-Length");
            };
            let pixels = usize::from(width).saturating_mul(usize::from(height));
            let max_bytes = pixels.saturating_mul(4);
            if content_len > max_bytes {
                let msg = format!("{content_len} bytes; a {width}×{height} frame is at most {max_bytes} bytes");
                return write_text(stream, 413, &msg);
            }
            if content_len != pixels * 4 && content_len != pixels * 2 {
                let msg = format!("{content_len} bytes; a {width}×{height} frame is {} (RGBA) or {} (RGB565 BE)", pixels * 4, pixels * 2);
                return write_text(stream, 400, &msg);
            }
            if req.version == "HTTP/1.1"
                && req.body_prefix.is_empty()
                && req.headers("Expect").any(|v| v.eq_ignore_ascii_case("100-continue"))
            {
                let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
                let _ = stream.flush();
            }
            let body = match read_exact_body(stream, &req.body_prefix, content_len)? {
                Ok(b) => b,
                Err("timeout") => {
                    let _ = write_empty(stream, 408);
                    return Ok(());
                }
                Err(_) => {
                    let msg = format!("truncated frame; a {width}×{height} frame is {} (RGBA) or {} (RGB565 BE)", pixels * 4, pixels * 2);
                    return write_text(stream, 400, &msg);
                }
            };
            let pixels = match body.len() {
                n if n == pixels * 4 => q565::rgb565_from_rgba(&body),
                n if n == pixels * 2 => body.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect(),
                n => {
                    let msg = format!("{n} bytes; a {width}×{height} frame is {} (RGBA) or {} (RGB565 BE)", pixels * 4, pixels * 2);
                    return write_text(stream, 400, &msg);
                }
            };
            // Keep the driver's quarter-turn path. For a precise angle, sample on
            // this worker and bypass the driver's rotation to avoid turning twice.
            let frame = if angle_tenths % 900 == 0 {
                Event::Frame { device, q565: q565::encode(width, height, &pixels) }
            } else {
                let mut out = Vec::new();
                q565::encode_rotated_into(width, height, &pixels, angle_tenths, &mut Vec::new(), &mut out);
                Event::ReadyFrame { device, q565: out.into(), rotated: true }
            };
            let code = match ctx.frames.try_send(frame) {
                Ok(()) => 202,
                // The device is still busy with earlier frames; the client should slow down.
                Err(TrySendError::Full(_)) => 429,
                Err(TrySendError::Disconnected(_)) => 503,
            };
            write_empty(stream, code)
        }
        _ => write_empty(stream, 404),
    }
}

// Probe WinUSB on the HTTP worker, never on the fan-control thread. The Z3
// has a separate HID interface for display selection. Do not send bulk data.
#[cfg(not(test))]
fn z3_usb_probe(ctx: &ApiContext) -> Result<&'static str> {
    let running = crate::drivers::vendor::running_processes();
    anyhow::ensure!(!running.is_empty() && !running.contains("nzxt cam.exe"), "check that NZXT CAM is closed");
    {
        let snap = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        anyhow::ensure!(!snap.status.header_scan.as_ref().is_some_and(|s| s.running), "fan scan running");
        let mut devices = snap.status.devices.iter().filter(|d| d.id.split('#').next() == Some("kraken-z3"));
        anyhow::ensure!(devices.next().is_some_and(|d| d.connected && d.firmware.as_deref() == Some("5.11.0"))
            && devices.next().is_none(), "connect exactly one Z3 on firmware 5.11.0");
    }
    let model = &crate::drivers::kraken3::Z3;
    let mut devices = nusb::list_devices().map_err(|_| anyhow::anyhow!("could not list USB devices"))?
        .filter(|d| d.vendor_id() == model.vid && d.product_id() == model.pid);
    let device = devices.next().context("Z3 USB device not found")?;
    anyhow::ensure!(devices.next().is_none(), "multiple Kraken Z3 devices detected");
    let Ok(dev) = device.open() else { return Ok("could not open device") };
    let Ok(_interface) = dev.claim_interface(0) else { return Ok("could not claim interface 0") };
    Ok("interface 0 opened")
}

fn test_z3_display(stream: &mut TcpStream, ctx: &ApiContext) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    #[cfg(not(test))]
    let usb = match z3_usb_probe(ctx) {
        Ok(note) => note,
        Err(e) => return write_text(stream, 409, &e.to_string()),
    };
    #[cfg(test)]
    let usb = "simulated";
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    if Instant::now() >= deadline || ctx.stop.load(Ordering::Relaxed) || ctx.frames.try_send(Event::Z3Test { deadline, reply }).is_err() {
        return write_text(stream, 503, "could not start LCD test");
    }
    let (ok, message) = match result.recv_timeout(Duration::from_secs(9)) {
        Ok(Ok(message)) => (true, message),
        Ok(Err(e)) => (false, format!("{e:#}")),
        Err(_) => (false, "LCD test interrupted. Check the display and service.".into()),
    };
    respond_json(stream, &json!({ "usb": usb, "ok": ok, "message": message }))
}

/// Whether a browser sent this for a page that is not the API's own: one with an
/// `Origin` other than the API's address, or one the browser marks as coming from
/// another site or another port (`Sec-Fetch-Site`). Such a page could not read the
/// answer, and the two POSTs already turn it away by content type; this keeps it from
/// every path, the ones added later too. A request with neither header is a program's.
fn from_another_site(origin: Option<&str>, fetch_site: Option<&str>, hosts: &[String]) -> bool {
    let own = |o: &str| o.strip_prefix("http://").is_some_and(|h| hosts.iter().any(|ok| ok.eq_ignore_ascii_case(h)));
    origin.is_some_and(|o| !own(o.trim())) || fetch_site.is_some_and(|s| !matches!(s.trim(), "same-origin" | "none"))
}

/// The body of `GET path` from the service at `addr`, for commands that ask the
/// running service, the way the app asks it.
pub fn get(addr: &str, path: &str) -> Result<String> {
    let sock: SocketAddr = addr.parse().with_context(|| format!("{addr:?} is not ip:port"))?;
    if !sock.ip().is_loopback() {
        bail!("api address {addr} is not a loopback address");
    }
    if path.contains(['\r', '\n']) {
        bail!("invalid api path");
    }
    let mut s = TcpStream::connect_timeout(&sock, Duration::from_millis(500)).context("nothing answers")?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    write!(s, "GET {path} HTTP/1.0\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?;
    let mut buf = Vec::new();
    s.take(MAX_CLIENT_REPLY + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_CLIENT_REPLY {
        bail!("reply is larger than {} MB", MAX_CLIENT_REPLY >> 20);
    }
    let text = String::from_utf8(buf).context("reply is not UTF-8")?;
    let (head, body) = text.split_once("\r\n\r\n").context("malformed reply")?;
    let code = head.split_whitespace().nth(1).unwrap_or_default();
    if code != "200" {
        bail!("answered {code}");
    }
    Ok(body.to_string())
}

/// The largest time or span a history query may name, in seconds.
const MAX_SECS: i64 = 99_999_999_999;

/// The window a history query asks for, as (from, to, ids): the last `span` seconds,
/// 600 by default, or `from` to `to` (Unix seconds, `to` now by default). `ids` is a
/// comma-separated list of series.
fn history_query(query: &str, now: i64) -> std::result::Result<(i64, i64, Option<Vec<String>>), String> {
    let (mut span, mut from, mut to, mut ids) = (600, None, now, None);
    // Times since 1970 and spans, so never negative, and no further than the year
    // 5138: the arithmetic on them then stays far from the ends of an i64.
    let secs = |k: &str, v: &str| {
        v.parse::<i64>().ok().filter(|n| (0..=MAX_SECS).contains(n)).ok_or_else(|| format!("{k} {v:?} is not a number of seconds"))
    };
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "span" => span = secs(k, v)?,
            "from" => from = Some(secs(k, v)?),
            "to" => to = secs(k, v)?,
            "ids" => ids = Some(percent_decode(v).split(',').filter(|s| !s.is_empty()).map(String::from).collect()),
            _ => {}
        }
    }
    let (from, to) = match from {
        Some(from) if from >= to => return Err(format!("from {from} is not before to {to}")),
        Some(from) => (from, to),
        None => (now - span.clamp(60, history::KEEP_DAYS * 86_400), now),
    };
    Ok((from, to, ids))
}

/// `%2F` and the like, for ids a client encoded; anything malformed stays as it is.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// f32 readings, rounded so they serialize as 59.1 rather than 59.099998474.
fn round(v: Option<f32>, places: i32) -> Option<f64> {
    let k = 10f64.powi(places);
    v.map(|v| (v as f64 * k).round() / k)
}

/// CAM's monitoring object: loads are 0..1, memory in MB, the CPU's speed in MHz. `kraken` is the first
/// device with a liquid sensor, its pump and its first fan.
pub fn monitoring(s: &Snapshot) -> Value {
    let r = &s.readings;
    let mb = |gb: Option<f32>| gb.map(|g| (g * 1024.0).round());
    let gpus = match &s.gpu_name {
        Some(name) => json!([{
            "name": name,
            "temperature": round(r.gpu_temp_c, 1),
            "load": round(r.gpu_load_pct.map(|l| l / 100.0), 3),
            "power": round(r.gpu_power_w, 1),
        }]),
        None => json!([]),
    };
    let kraken = s.status.devices.iter().filter(|d| d.connected).find_map(|d| {
        let liquid = s.status.sensors.iter().find(|x| x.id == format!("{}.liquid", d.id))?;
        let channel = |pump: bool| {
            d.fans.iter().find(|f| f.pump == pump).map(|f| json!({ "speed": f.rpm, "duty": f.duty }))
        };
        Some(json!({
            "liquidTemperature": round(liquid.value, 1),
            "pump": channel(true),
            "fan": channel(false),
        }))
    });
    json!({
        "cpus": [{
            "name": s.cpu_name,
            "temperature": round(r.cpu_temp_c, 1),
            "load": round(r.cpu_load_pct.map(|l| l / 100.0), 3),
            "power": round(r.cpu_power_w, 1),
            "frequency": round(r.cpu_mhz, 0),
        }],
        "gpus": gpus,
        "kraken": kraken,
        "ram": { "inUse": mb(r.ram_used_gb), "totalSize": mb(r.ram_total_gb) },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pages made for CAM read the CPU's speed as `frequency`, a number in MHz.
    #[test]
    fn pages_get_the_cpu_speed_the_way_cam_gives_it() {
        let mut snap = Snapshot::default();
        assert!(monitoring(&snap)["cpus"][0]["frequency"].is_null());
        snap.readings.cpu_mhz = Some(4849.6);
        assert_eq!(monitoring(&snap)["cpus"][0]["frequency"], json!(4850.0));
    }

    #[test]
    fn history_queries_parse() {
        let now = 1_800_000_000;
        assert_eq!(history_query("", now), Ok((now - 600, now, None)));
        let (from, to, ids) = history_query("span=86400&ids=cpu.temp,control-hub%2Ffan1.rpm", now).unwrap();
        assert_eq!((from, to), (now - 86400, now));
        assert_eq!(ids.unwrap(), ["cpu.temp", "control-hub/fan1.rpm"]);
        assert!(history_query("span=day", now).is_err());
        assert_eq!(history_query("span=1", now), Ok((now - 60, now, None)));
        // A window of its own: a game session's.
        assert_eq!(history_query("from=1700000000&to=1700003600", now), Ok((1_700_000_000, 1_700_003_600, None)));
        assert_eq!(history_query("from=1799999000", now), Ok((1_799_999_000, now, None)));
        assert!(history_query("from=1700003600&to=1700000000", now).is_err());
        assert_eq!(percent_decode("a%2"), "a%2");
        // Nothing that would overflow further on.
        for query in ["from=-9223372036854775808&to=-9223372036854775807", "to=-1", "span=-5", "from=100000000000", "span=9223372036854775807"] {
            assert!(history_query(query, now).is_err(), "{query}");
        }
    }

    #[test]
    fn pages_on_the_web_are_turned_away() {
        let hosts = ["127.0.0.1:30641".to_string(), "localhost:30641".to_string(), "[::1]:30641".to_string()];
        let other = |origin, site| from_another_site(origin, site, &hosts);
        // Programs: the app, curl, a script that posts frames.
        assert!(!other(None, None));
        // A page the API itself would serve, and an address typed into the browser.
        assert!(!other(Some("http://127.0.0.1:30641"), Some("same-origin")));
        assert!(!other(Some("http://LOCALHOST:30641"), None));
        assert!(!other(None, Some("none")));
        // Pages elsewhere, with or without CORS, and ones on another port of this PC.
        assert!(other(Some("https://example.com"), Some("cross-site")));
        assert!(other(None, Some("cross-site")));
        assert!(other(None, Some("same-site")));
        assert!(other(Some("http://localhost:8080"), None));
        assert!(other(Some("https://127.0.0.1:30641"), None));
        assert!(other(Some("null"), None));
    }

    fn start_test_api(
        frame_target: Option<(&str, u16, u16, u16)>,
    ) -> (SocketAddr, std::sync::mpsc::Receiver<Event>, &'static AtomicBool) {
        let mut snap = Snapshot::default();
        snap.status.version = "test".into();
        snap.frame_target = frame_target.map(|(d, w, h, angle)| (d.to_string(), w, h, angle));
        let shared = Arc::new(Mutex::new(snap));
        let history = Arc::new(Mutex::new(History::new(None)));
        let games = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let stop: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let addr = spawn_on("127.0.0.1:0", shared, history, games, tx, stop).unwrap();
        (addr, rx, stop)
    }

    fn raw_exchange(addr: SocketAddr, req: &[u8]) -> (u16, String, String) {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        if !req.is_empty() {
            if let Err(e) = s.write_all(req) {
                if !matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe) {
                    panic!("write failed: {e:?}");
                }
            }
        }
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match s.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted) && !buf.is_empty() => break,
                Err(e) => panic!("read failed: {e:?}"),
            }
        }
        let text = String::from_utf8(buf).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").expect("HTTP response with headers");
        let code: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (code, head.to_string(), body.to_string())
    }

    #[test]
    fn host_origin_and_security_headers_are_enforced() {
        let (addr, _rx, _stop) = start_test_api(None);
        let host = addr.to_string();

        // Valid GET /v1/status includes nosniff, no-store, and Connection: close.
        let (code, head, body) = raw_exchange(addr, format!("GET /v1/status HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
        assert_eq!(code, 200);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        assert!(head.contains("Cache-Control: no-store"), "{head}");
        assert!(head.contains("Connection: close"), "{head}");
        assert!(body.contains("\"version\":\"test\""), "{body}");

        // Valid GET /v1/history returns JSON with security headers.
        let (code, head, body) = raw_exchange(addr, format!("GET /v1/history?span=600 HTTP/1.1\r\nHost: LOCALHOST:{}\r\n\r\n", addr.port()).as_bytes());
        assert_eq!(code, 200);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        assert!(head.contains("Cache-Control: no-store"), "{head}");
        assert!(body.contains("\"series\""), "{body}");

        // Foreign or missing Host gets 421.
        let (code, head, _) = raw_exchange(addr, b"GET /v1/status HTTP/1.1\r\nHost: evil.example\r\n\r\n");
        assert_eq!(code, 421);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        let (code, _, _) = raw_exchange(addr, b"GET /v1/status HTTP/1.1\r\n\r\n");
        assert_eq!(code, 421);

        // Duplicate Host headers are rejected even when the first matches.
        let (code, head, _) = raw_exchange(addr, format!("GET /v1/status HTTP/1.1\r\nHost: {host}\r\nHost: evil.example\r\n\r\n").as_bytes());
        assert_eq!(code, 400);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");

        // Second Origin or Sec-Fetch-Site header from another site is still rejected with 403.
        let (code, head, _) = raw_exchange(
            addr,
            format!("GET /v1/status HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nOrigin: https://evil.example\r\n\r\n").as_bytes(),
        );
        assert_eq!(code, 403);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");

        let (code, _, _) = raw_exchange(
            addr,
            format!("GET /v1/status HTTP/1.1\r\nHost: {host}\r\nSec-Fetch-Site: same-origin\r\nSec-Fetch-Site: cross-site\r\n\r\n").as_bytes(),
        );
        assert_eq!(code, 403);
    }

    #[test]
    fn stalled_clients_do_not_block_status_or_stop() {
        let (addr, _rx, stop) = start_test_api(Some(("kraken", 4, 4, 0)));
        let host = addr.to_string();

        // Open two slowloris connections: one partial header, one POST withholding its frame body.
        let mut partial = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        partial.write_all(b"GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1").unwrap();

        let mut withheld = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        withheld
            .write_all(
                format!(
                    "POST /v1/lcd/frame HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/octet-stream\r\nContent-Length: 64\r\n\r\n"
                )
                .as_bytes(),
            )
            .unwrap();

        // A concurrent GET /v1/status and POST /v1/stop still answer right away.
        let started = Instant::now();
        let body = get(&host, "/v1/status").unwrap();
        assert!(body.contains("\"version\":\"test\""));
        assert!(started.elapsed() < Duration::from_secs(1), "status was stalled: {:?}", started.elapsed());

        let (code, head, _) = raw_exchange(
            addr,
            format!("POST /v1/stop HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}").as_bytes(),
        );
        assert_eq!(code, 202);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        assert!(stop.load(Ordering::SeqCst));

        drop(partial);
        drop(withheld);
    }

    #[test]
    fn z3_web_commands_are_explicit_and_never_accept_a_url_or_frame() {
        let (addr, rx, stop) = start_test_api(None);
        let post = |action: &str, body: &str, headers: &str| {
            let req = format!("POST /v1/lcd/z3-web/{action} HTTP/1.0\r\nHost: {addr}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len());
            raw_exchange(addr, req.as_bytes()).0
        };
        let json = "Content-Type: application/json\r\n";
        let confirm = r#"{"confirm":true}"#;
        let replace = r#"{"confirm":true,"replace_slots":true}"#;
        assert_eq!(post("preview", confirm, "Origin: https://example.com\r\n"), 403);
        assert_eq!(post("preview", replace, "Origin: https://example.com\r\n"), 403);
        assert_eq!(post("stop", replace, json), 400);
        assert_eq!(post("preview", r#"{"confirm":true,"replace_slots":null}"#, json), 400);
        assert_eq!(post("preview", r#"{"confirm":null,"replace_slots":true}"#, json), 400);
        assert_eq!(post("live", r#"{"confirm":true,"replace_slots":true,"slot":1}"#, json), 400);
        assert_eq!(post("preview", confirm, "Content-Type: text/plain\r\n"), 415);
        assert_eq!(post("live", "{}", json), 400);
        assert_eq!(post("live", r#"{"confirm":null}"#, json), 400);
        assert_eq!(post("preview", r#"{"confirm":true,"url":"http://example.com/"}"#, json), 400);
        assert_eq!(post("preview?slot=1", confirm, json), 400);
        assert_eq!(post("frame", confirm, json), 404);
        assert!(rx.try_recv().is_err());
        for (path, body, expected) in [
            ("preview", confirm, Z3Action::Preview(SlotPolicy::KeepExisting)),
            ("live", confirm, Z3Action::Live(SlotPolicy::KeepExisting)),
            ("preview", replace, Z3Action::Preview(SlotPolicy::ReplaceMatching)),
            ("live", replace, Z3Action::Live(SlotPolicy::ReplaceMatching)),
            ("stop", confirm, Z3Action::Stop),
        ] {
            std::thread::scope(|s| {
                let worker = s.spawn(|| post(path, body, json));
                let Event::Z3Web { action, reply, .. } = rx.recv_timeout(Duration::from_secs(2)).unwrap() else { panic!() };
                assert_eq!(action, expected);
                reply.send(Ok(())).unwrap();
                assert_eq!(worker.join().unwrap(), 200);
            });
        }
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn z3_screen_test_requires_confirmation_and_rejects_concurrent_requests() {
        let (addr, rx, stop) = start_test_api(None);
        let post = |query: &str, ct: &str, body: &str| {
            let req = format!("POST /v1/lcd/z3-test{query} HTTP/1.0\r\nHost: {addr}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            raw_exchange(addr, req.as_bytes())
        };
        let json = "application/json";
        let confirm = r#"{"confirm":true}"#;
        assert_eq!(post("", "text/plain", confirm).0, 415);
        assert_eq!(post("", json, "{}").0, 400);
        assert_eq!(post("", json, r#"{"confirm":null}"#).0, 400);
        assert_eq!(post("", json, r#"{"confirm":true,"slot":4}"#).0, 400);
        assert_eq!(post("?slot=4", json, confirm).0, 400);
        assert!(rx.try_recv().is_err());
        std::thread::scope(|s| {
            let worker = s.spawn(|| post("", json, confirm));
            let Event::Z3Test { reply, .. } = rx.recv_timeout(Duration::from_secs(2)).unwrap() else { panic!() };
            assert_eq!(post("", json, confirm).0, 409);
            assert!(rx.try_recv().is_err());
            reply.send(Ok("switches confirmed".into())).unwrap();
            let (code, _, body) = worker.join().unwrap();
            assert_eq!(code, 200);
            let data: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(data, json!({"usb":"simulated", "ok":true, "message":"switches confirmed"}));
        });
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn memory_check_only_accepts_a_fixed_query_and_limits_repeats() {
        let (addr, rx, stop) = start_test_api(None);
        let post = |ct: &str, body: &str| {
            let req = format!("POST /v1/lcd/z3-memory HTTP/1.0\r\nHost: {addr}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            raw_exchange(addr, req.as_bytes())
        };
        assert_eq!(post("text/plain", "{}").0, 415);
        assert_eq!(post("application/json", "[1]").0, 400);
        assert!(rx.try_recv().is_err());
        std::thread::scope(|s| {
            let worker = s.spawn(|| post("application/json", "{}"));
            let Event::Z3Memory { reply, .. } = rx.recv_timeout(Duration::from_secs(2)).unwrap() else { panic!() };
            reply.send(Err(anyhow::anyhow!("HID read failed").context("LCD slot 6"))).unwrap();
            let (code, _, body) = worker.join().unwrap();
            assert_eq!(code, 409);
            assert_eq!(body, "LCD slot 6: HID read failed");
        });
        let (code, _, body) = post("application/json", "{}");
        assert_eq!(code, 409);
        assert!(body.contains("five seconds"));
        assert!(rx.try_recv().is_err());
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn precise_lcd_frames_arrive_rotated_once_in_both_input_formats() {
        let (addr, rx, stop) = start_test_api(Some(("kraken", 3, 3, 1276)));
        for bytes in [vec![255, 0, 0, 255], vec![0xf8, 0]] {
            let mut body = vec![0; bytes.len() * 9];
            body[bytes.len()..2 * bytes.len()].copy_from_slice(&bytes);
            let mut req = format!("POST /v1/lcd/frame HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
            req.extend_from_slice(&body);
            assert_eq!(raw_exchange(addr, &req).0, 202);
            let Event::ReadyFrame { device, q565, rotated: true } = rx.recv_timeout(Duration::from_secs(1)).unwrap() else {
                panic!("expected a pre-rotated frame");
            };
            assert_eq!(device, "kraken");
            let (w, h, pixels) = q565::decode(&q565).unwrap();
            assert_eq!((w, h), (3, 3));
            // Top centre moved clockwise to the lower right.
            assert!(pixels[8] > pixels[5] && pixels[5] > 0);
            assert_eq!(pixels[1], 0);
        }
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn lcd_frame_validates_length_encoding_and_accepts_frames() {
        let (addr, rx, _stop) = start_test_api(Some(("kraken", 2, 2, 0)));
        let host = addr.to_string();

        // Missing Content-Length -> 411.
        let (code, _, _) = raw_exchange(
            addr,
            format!("POST /v1/lcd/frame HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
        );
        assert_eq!(code, 411);

        // Chunked Transfer-Encoding -> 400.
        let (code, _, _) = raw_exchange(
            addr,
            format!("POST /v1/lcd/frame HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n")
                .as_bytes(),
        );
        assert_eq!(code, 400);

        // Oversized Content-Length -> 413.
        let (code, _, _) = raw_exchange(
            addr,
            format!("POST /v1/lcd/frame HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/octet-stream\r\nContent-Length: 100\r\n\r\n").as_bytes(),
        );
        assert_eq!(code, 413);

        // Wrong content type -> 415.
        let (code, _, _) = raw_exchange(
            addr,
            format!("POST /v1/lcd/frame HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: 16\r\n\r\n").as_bytes(),
        );
        assert_eq!(code, 415);

        // Valid RGBA frame (2x2x4 = 16 bytes) -> 202 and queues Event::Frame.
        let mut req = format!("POST /v1/lcd/frame HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/octet-stream\r\nContent-Length: 16\r\n\r\n").into_bytes();
        req.extend_from_slice(&[0xff; 16]);
        let (code, head, _) = raw_exchange(addr, &req);
        assert_eq!(code, 202);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        let Event::Frame { device, q565 } = rx.recv_timeout(Duration::from_secs(1)).unwrap() else {
            panic!("expected Event::Frame");
        };
        assert_eq!(device, "kraken");
        assert!(!q565.is_empty());

        // Valid RGB565 BE frame (2x2x2 = 8 bytes) -> 202.
        let mut req565 = format!("POST /v1/lcd/frame HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/octet-stream\r\nContent-Length: 8\r\n\r\n").into_bytes();
        req565.extend_from_slice(&[0x12; 8]);
        let (code, _, _) = raw_exchange(addr, &req565);
        assert_eq!(code, 202);
        let (code, _, _) = raw_exchange(addr, &req565);
        assert_eq!(code, 202);
        // Third queued frame before receiver drains -> 429 Too Many Requests.
        let (code, _, _) = raw_exchange(addr, &req565);
        assert_eq!(code, 429);
        let _ = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let _ = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    }

    #[test]
    fn oversized_headers_and_pool_saturation_are_rejected() {
        let (addr, _rx, _stop) = start_test_api(None);
        let host = addr.to_string();

        // Headers past MAX_HEADER_BYTES get 431.
        let big = format!("GET /v1/status HTTP/1.1\r\nHost: {host}\r\nX-Pad: {}\r\n\r\n", "a".repeat(MAX_HEADER_BYTES + 64));
        let (code, head, _) = raw_exchange(addr, big.as_bytes());
        assert_eq!(code, 431);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");

        // Saturate all MAX_CONNECTIONS slots with stalled clients; the next gets 503 immediately.
        let mut held = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
            s.write_all(b"GET /v1/status HTTP/1.1\r\n").unwrap();
            held.push(s);
        }
        std::thread::sleep(Duration::from_millis(50));
        // reject_busy answers immediately on accept; do not race a client write
        // against the server's close, which turns into a TCP RST on Windows.
        let (code, head, _) = raw_exchange(addr, &[]);
        assert_eq!(code, 503);
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        drop(held);
    }

    #[test]
    fn client_get_refuses_non_loopback() {
        let err = get("8.8.8.8:80", "/v1/status").unwrap_err().to_string();
        assert!(err.contains("loopback"), "{err}");
    }
}
