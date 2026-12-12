//! `camless-gui --serve 127.0.0.1:<port>`: the page and its API over loopback HTTP,
//! to open in a browser while working on the UI. It runs as a sandbox (see
//! [`crate::backend::Options::sandbox`]) and edits only the config it is given.

use crate::backend::{Backend, Reply};
use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::net::SocketAddr;
use tiny_http::{Header, Request, Response, Server};

/// Requests bodies past this are refused; a config is a few kilobytes.
const MAX_BODY: u64 = 4 << 20;

pub fn run(listen: &str, backend: Backend) -> Result<()> {
    let addr: SocketAddr = listen.parse().with_context(|| format!("{listen:?} is not ip:port"))?;
    if !addr.ip().is_loopback() {
        bail!("--serve must listen on a loopback address; {listen} would let the network change the fans");
    }
    let server = Server::http(addr).map_err(|e| anyhow!("cannot listen on {listen}: {e}"))?;
    let hosts = [
        addr.to_string(),
        format!("127.0.0.1:{}", addr.port()),
        format!("localhost:{}", addr.port()),
        format!("[::1]:{}", addr.port()),
    ];
    eprintln!("camless-gui: serving http://{listen}/");
    for req in server.incoming_requests() {
        if let Err(e) = handle(req, &hosts, &backend) {
            eprintln!("serve: {e:#}");
        }
    }
    Ok(())
}

fn headers<'a>(req: &'a Request, name: &'static str) -> impl Iterator<Item = &'a str> + 'a {
    req.headers().iter().filter(move |h| h.field.equiv(name)).map(|h| h.value.as_str())
}

fn respond_empty(req: Request, status: u16) -> Result<()> {
    let res = Response::empty(status).with_header(Header::from_bytes("X-Content-Type-Options", "nosniff").unwrap());
    Ok(req.respond(res)?)
}

/// Whether a browser sent this for a page outside `--serve`: an `Origin` other than
/// this server's address, or a `Sec-Fetch-Site` other than `same-origin` or `none`.
fn from_another_site(origin: Option<&str>, fetch_site: Option<&str>, hosts: &[String]) -> bool {
    let own = |o: &str| o.strip_prefix("http://").is_some_and(|h| hosts.iter().any(|ok| ok.eq_ignore_ascii_case(h)));
    origin.is_some_and(|o| !own(o.trim())) || fetch_site.is_some_and(|s| !matches!(s.trim(), "same-origin" | "none"))
}

fn handle(mut req: Request, hosts: &[String], backend: &Backend) -> Result<()> {
    // A Host check stops DNS rebinding: a web page cannot reach this server under its
    // own domain name. Reject duplicate Host headers outright.
    let (dup_host, valid_host) = {
        let mut host_headers = headers(&req, "Host");
        let host = host_headers.next();
        (host_headers.next().is_some(), host.is_some_and(|h| hosts.iter().any(|ok| ok.eq_ignore_ascii_case(h))))
    };
    if dup_host {
        return respond_empty(req, 400);
    }
    if !valid_host {
        return respond_empty(req, 421);
    }
    // Reject cross-site and other-port browser requests; check every header, not only the first.
    let bad_origin = headers(&req, "Origin").any(|o| from_another_site(Some(o), None, hosts));
    let bad_fetch = headers(&req, "Sec-Fetch-Site").any(|s| from_another_site(None, Some(s), hosts));
    if bad_origin || bad_fetch {
        let msg = "camless-gui --serve does not answer requests from other web pages. To see this address, open it directly.";
        let res = Response::from_string(msg)
            .with_status_code(403)
            .with_header(Header::from_bytes("Content-Type", "text/plain; charset=utf-8").unwrap())
            .with_header(Header::from_bytes("X-Content-Type-Options", "nosniff").unwrap());
        return Ok(req.respond(res)?);
    }
    let mut body = Vec::new();
    req.as_reader().take(MAX_BODY + 1).read_to_end(&mut body)?;
    if body.len() as u64 > MAX_BODY {
        return respond_empty(req, 413);
    }
    let method = req.method().as_str().to_string();
    let url = req.url().to_string();
    let content_type = headers(&req, "Content-Type").next().map(str::to_string);
    let Reply { status, content_type, body } = backend.handle(&method, &url, content_type.as_deref(), &body);
    let res = Response::from_data(body)
        .with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", content_type).unwrap())
        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap())
        .with_header(Header::from_bytes("X-Content-Type-Options", "nosniff").unwrap());
    Ok(req.respond(res)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Options;
    use std::io::Write;
    use std::net::TcpStream;
    use std::time::Duration;

    fn start_test_serve() -> SocketAddr {
        let server = Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let hosts = vec![
            addr.to_string(),
            format!("127.0.0.1:{}", addr.port()),
            format!("localhost:{}", addr.port()),
            format!("[::1]:{}", addr.port()),
        ];
        let dir = std::env::temp_dir().join(format!("camless-serve-test-{}-{}", std::process::id(), addr.port()));
        let _ = std::fs::create_dir_all(&dir);
        let backend = Backend::new(Options { config: Some(dir.join("camless.toml")), ui_dir: None, sandbox: true }, None);
        std::thread::spawn(move || {
            for req in server.incoming_requests() {
                let _ = handle(req, &hosts, &backend);
            }
        });
        addr
    }

    fn exchange(addr: SocketAddr, req: &str) -> (u16, String) {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut buf = Vec::new();
        let _ = s.read_to_end(&mut buf);
        let text = String::from_utf8_lossy(&buf);
        let (head, _) = text.split_once("\r\n\r\n").expect("HTTP response");
        let code: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (code, head.to_string())
    }

    #[test]
    fn from_another_site_blocks_cross_site_and_other_ports() {
        let hosts = ["127.0.0.1:30652".to_string(), "localhost:30652".to_string(), "[::1]:30652".to_string()];
        let other = |origin, site| from_another_site(origin, site, &hosts);
        assert!(!other(None, None));
        assert!(!other(Some("http://127.0.0.1:30652"), Some("same-origin")));
        assert!(!other(Some("http://LOCALHOST:30652"), None));
        assert!(!other(None, Some("none")));
        assert!(other(Some("https://evil.example"), Some("cross-site")));
        assert!(other(None, Some("cross-site")));
        assert!(other(None, Some("same-site")));
        assert!(other(Some("http://localhost:8080"), None));
        assert!(other(Some("null"), None));
    }

    #[test]
    fn serve_enforces_host_origin_and_nosniff() {
        let addr = start_test_serve();
        let host = addr.to_string();

        // Direct navigation / same-origin request succeeds with nosniff.
        let (code, head) = exchange(addr, &format!("GET / HTTP/1.1\r\nHost: {host}\r\nSec-Fetch-Site: none\r\nConnection: close\r\n\r\n"));
        assert_eq!(code, 200);
        assert!(head.to_ascii_lowercase().contains("x-content-type-options: nosniff"), "{head}");

        let (code, head) = exchange(
            addr,
            &format!("GET / HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nSec-Fetch-Site: same-origin\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(code, 200);
        assert!(head.to_ascii_lowercase().contains("x-content-type-options: nosniff"), "{head}");

        // Foreign Host -> 421 + nosniff.
        let (code, head) = exchange(addr, "GET / HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n");
        assert_eq!(code, 421);
        assert!(head.to_ascii_lowercase().contains("x-content-type-options: nosniff"), "{head}");

        // Duplicate Host -> 400.
        let (code, _) = exchange(addr, &format!("GET / HTTP/1.1\r\nHost: {host}\r\nHost: evil.example\r\nConnection: close\r\n\r\n"));
        assert_eq!(code, 400);

        // Cross-site Origin or Sec-Fetch-Site (including in a second header) -> 403 + nosniff.
        let (code, head) = exchange(
            addr,
            &format!("GET / HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nOrigin: https://evil.example\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(code, 403);
        assert!(head.to_ascii_lowercase().contains("x-content-type-options: nosniff"), "{head}");

        let (code, head) = exchange(
            addr,
            &format!("GET / HTTP/1.1\r\nHost: {host}\r\nSec-Fetch-Site: same-origin\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n"),
        );
        assert_eq!(code, 403);
        assert!(head.to_ascii_lowercase().contains("x-content-type-options: nosniff"), "{head}");
    }
}
