//! The tray icon and, while it is open, the window with the page in it, on Linux.
//! Both live on GTK's main loop, which wry's WebKitGTK and tray-icon's menu need.
//! The window and its page are dropped on close, as on Windows, so the tray alone
//! holds next to no memory.
//!
//! Events from other threads and from the handlers reach [`App`] through
//! [`send`], which queues them on the main loop, so no handler runs inside another.

use crate::backend::{Backend, Options};
use crate::tray::{self, Action, Launches, Tray};
use anyhow::{Context, Result};
use gtk::prelude::*;
use gtk::{gdk, gdk_pixbuf, glib};
use std::borrow::Cow;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tray_icon::menu::MenuEvent;
use wry::http::{Request, Response};
use wry::{RequestAsyncResponder, WebContext, WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

/// Worker threads serving custom protocol requests off the GTK main loop.
const PROTOCOL_WORKERS: usize = 4;

/// The page's address; WebKitGTK serves the custom protocol as it is.
const ORIGIN: &str = "camless://localhost/";

/// How long a closing window waits for the page to save its last edits.
const SAVE_WAIT: Duration = Duration::from_secs(2);

/// The window's background until the page draws, the page's own.
const BACKGROUND: (u8, u8, u8, u8) = (0, 0, 0, 0xff);

enum UserEvent {
    Menu(MenuEvent),
    /// Another launch asked for the window.
    Launch,
    /// The window's close button.
    CloseRequested,
    /// The page saved its edits; a closing window can go.
    Saved,
    /// The page did not answer in time.
    SaveTimeout(u64),
    /// An update is ready: close as Exit does, and the update starts after.
    Quit,
    /// The window came to the front.
    Focused,
}

struct Open {
    // Dropped in this order: the page before its window.
    webview: WebView,
    window: gtk::Window,
    backend: Arc<Backend>,
    /// Closing, waiting for the page to save; the number tells timeouts apart.
    closing: Option<u64>,
}

struct App {
    tray: Option<Tray>,
    open: Option<Open>,
    ui_dir: Option<PathBuf>,
    exiting: bool,
    closes: u64,
    /// Only while there is a window: it keeps WebKit's network process running and
    /// the page's backend, which polls the service, alive. Each window needs its own
    /// anyway: wry registers the page's scheme on the context, and a second window on
    /// the same one fails with "Duplicate custom protocol".
    context: Option<WebContext>,
}

thread_local! {
    /// The app, on the GTK thread, where every event is handled.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Queues `event` for the main loop, from any thread.
fn send(event: UserEvent) {
    glib::idle_add_once(move || {
        APP.with(|app| {
            if let Some(app) = app.borrow_mut().as_mut() {
                app.handle(event);
            }
        })
    });
}

pub fn run(launches: Launches, show: bool, ui_dir: Option<PathBuf>) -> Result<()> {
    // Before any thread starts, as the environment is the process's.
    draw_on_the_cpu();
    // The window's app id: desktops match it to camless.desktop for its icon and name.
    glib::set_prgname(Some("camless"));
    gtk::init().context("starting GTK; is there a display?")?;
    MenuEvent::set_event_handler(Some(|e| send(UserEvent::Menu(e))));
    tray::watch(launches, || send(UserEvent::Launch));
    // Launching camless starts the service too, so there is one thing to run.
    crate::service::start_if_stopped();
    crate::update::on_quit(|| send(UserEvent::Quit));
    let _ = crate::update::check(crate::update::channel(&camless_core::config::default_path()));
    let tray = Tray::new().unwrap_or_else(|e| {
        eprintln!("tray: {e:#}");
        None
    });
    // Without an icon there would be no way back to a closed window.
    let show = show || tray.is_none();
    let app = App { tray, open: None, ui_dir, exiting: false, closes: 0, context: None };
    APP.with(|a| *a.borrow_mut() = Some(app));
    if show {
        send(UserEvent::Launch);
    }
    give_back_freed_memory();
    gtk::main();
    // The page has saved; the icon goes with the app.
    APP.with(|a| a.borrow_mut().take());
    crate::update::run_ready();
    Ok(())
}

/// Hands what glibc keeps from freed allocations back to the system, after startup
/// and after a window is gone: the tray app otherwise stays at its largest size.
fn give_back_freed_memory() {
    #[cfg(target_env = "gnu")]
    // SAFETY: takes no pointers and only touches the allocator's own state.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The page is a few panels and small canvases, which WebKit draws on the CPU for
/// about the same cost. Without GPU compositing its web process takes half the
/// memory (200 MB instead of 430 MB, measured on Xvfb), as Edge does on Windows
/// with the GPU off. It is set before GTK starts: turned off in a page that runs,
/// WebKit drew nothing more. A setting the user made stays.
///
/// Only on X11. On KDE Plasma's Wayland session with NVIDIA's driver (an RTX 4070
/// SUPER, camless #89), the window went black between updates, most of the time,
/// and came back with compositing on (`WEBKIT_DISABLE_COMPOSITING_MODE=0`).
fn draw_on_the_cpu() {
    const VAR: &str = "WEBKIT_DISABLE_COMPOSITING_MODE";
    let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    if std::env::var_os(VAR).is_none() && !on_wayland(var("GDK_BACKEND").as_deref(), |b| available(b, &var)) {
        std::env::set_var(VAR, "1");
    }
}

/// Whether GTK will open the window on Wayland. GTK 3 tries the backends
/// `GDK_BACKEND` lists in order, `*` or none for its own order, Wayland before X11,
/// and opens the first one that is there.
fn on_wayland(gdk_backend: Option<&str>, available: impl Fn(&str) -> bool) -> bool {
    let mut tried = Vec::new();
    for b in gdk_backend.unwrap_or("*").split(',').map(str::trim) {
        let order: &[&str] = if b == "*" { &["wayland", "x11"] } else { &[b] };
        for &b in order {
            if !tried.contains(&b) && available(b) {
                return b == "wayland";
            }
            tried.push(b);
        }
    }
    false
}

/// Whether a backend's display is there: Wayland's socket, or an X display named.
fn available(backend: &str, var: &dyn Fn(&'static str) -> Option<String>) -> bool {
    match backend {
        "wayland" => {
            let name = var("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
            let path = match var("XDG_RUNTIME_DIR") {
                _ if name.starts_with('/') => PathBuf::from(&name),
                Some(dir) => PathBuf::from(dir).join(&name),
                None => return false,
            };
            path.exists()
        }
        "x11" => var("DISPLAY").is_some(),
        _ => false,
    }
}

impl App {
    fn handle(&mut self, event: UserEvent) {
        match event {
            UserEvent::Menu(e) => match self.tray.as_ref().and_then(|t| t.menu(&e)) {
                Some(Action::Open) => self.show(),
                Some(Action::Exit) => self.close(true),
                None => {}
            },
            UserEvent::Launch => self.show(),
            UserEvent::CloseRequested => {
                // Without an icon, closing the window is the only way out.
                let exit = self.tray.is_none();
                self.close(exit);
            }
            UserEvent::Quit => self.close(true),
            UserEvent::Saved => {
                if self.open.as_ref().is_some_and(|o| o.closing.is_some()) {
                    self.closed();
                }
            }
            UserEvent::SaveTimeout(n) => {
                if self.open.as_ref().is_some_and(|o| o.closing == Some(n)) {
                    self.closed();
                }
            }
            UserEvent::Focused => {
                // Start at login may have changed in the page or elsewhere.
                if let Some(t) = &self.tray {
                    t.sync();
                }
                if let Some(o) = &self.open {
                    o.backend.invalidate_system_cache();
                }
            }
        }
    }

    fn show(&mut self) {
        if self.exiting {
            return;
        }
        if let Some(o) = &mut self.open {
            // Coming back while it was closing keeps the same page.
            o.closing = None;
            o.backend.set_paused(false);
            o.window.show();
            o.window.deiconify();
            o.window.present();
            return;
        }
        match self.create() {
            Ok(o) => self.open = Some(o),
            Err(e) => {
                eprintln!("window: {e:#}");
                if self.tray.is_none() {
                    gtk::main_quit();
                }
            }
        }
    }

    fn create(&mut self) -> Result<Open> {
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_title("camless");
        window.set_default_size(1180, 760);
        window.set_size_request(900, 560);
        if let Ok((rgba, size)) = tray::icon_rgba() {
            let size = size as i32;
            let bytes = glib::Bytes::from_owned(rgba);
            window.set_icon(Some(&gdk_pixbuf::Pixbuf::from_bytes(&bytes, gdk_pixbuf::Colorspace::Rgb, true, 8, size, size, size * 4)));
        }
        window.connect_delete_event(|_, _| {
            send(UserEvent::CloseRequested);
            glib::Propagation::Stop
        });
        window.connect_focus_in_event(|_, _| {
            send(UserEvent::Focused);
            glib::Propagation::Proceed
        });
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.add(&page);
        let saved: Box<dyn Fn() + Send + Sync> = Box::new(|| send(UserEvent::Saved));
        let options = Options { config: None, ui_dir: self.ui_dir.clone(), sandbox: false };
        let backend = Arc::new(Backend::new(options, Some(saved)));
        let workers = spawn_workers(backend.clone(), PROTOCOL_WORKERS);
        let fallback_backend = backend.clone();
        // WebKitGTK keeps its cache and storage here.
        let context = self.context.get_or_insert_with(|| {
            WebContext::new(Some(camless_core::config::xdg_dir("XDG_DATA_HOME", ".local/share").join("camless").join("webkit")))
        });
        let webview = WebViewBuilder::new_with_web_context(context)
            .with_asynchronous_custom_protocol("camless".into(), move |_, req, responder| {
                if let Err(mpsc::SendError(job)) = workers.lock().unwrap_or_else(|e| e.into_inner()).send(Job { req, responder }) {
                    job.responder.respond(respond(&fallback_backend, job.req));
                }
            })
            .with_url(ORIGIN)
            .with_background_color(BACKGROUND)
            // The page never leaves the app, and opens no windows of its own.
            .with_navigation_handler(|url| url.starts_with(ORIGIN))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .build_gtk(&page)?;
        // Minimized: the page stops drawing and polling until it is back.
        let view = webview.webview();
        let weak = Arc::downgrade(&backend);
        window.connect_window_state_event(move |_, e| {
            let iconified = e.new_window_state().contains(gdk::WindowState::ICONIFIED);
            view.set_visible(!iconified);
            if let Some(b) = weak.upgrade() {
                b.set_paused(iconified);
            }
            glib::Propagation::Proceed
        });
        window.show_all();
        window.present();
        Ok(Open { webview, window, backend, closing: None })
    }

    /// Hides the window, lets the page save, then drops it; `exit` then ends the app.
    fn close(&mut self, exit: bool) {
        self.exiting |= exit;
        let Some(o) = &mut self.open else {
            if self.exiting {
                gtk::main_quit();
            }
            return;
        };
        if o.closing.is_some() {
            return;
        }
        self.closes += 1;
        let n = self.closes;
        o.closing = Some(n);
        o.window.hide();
        let script = "(window.camlessClose ? camlessClose() : Promise.resolve()).finally(() => fetch('/api/window/closed', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' }))";
        if o.webview.evaluate_script(script).is_err() {
            self.closed();
            return;
        }
        glib::timeout_add_once(SAVE_WAIT, move || send(UserEvent::SaveTimeout(n)));
    }

    fn closed(&mut self) {
        if let Some(Open { webview, window, backend, .. }) = self.open.take() {
            backend.set_paused(true);
            drop(webview);
            // SAFETY: nothing else holds the window; it was ours alone.
            unsafe { window.destroy() };
            self.context = None;
            give_back_freed_memory();
        }
        if self.exiting {
            // The icon goes at once, not when the process has wound down.
            self.tray = None;
            gtk::main_quit();
        }
    }
}

struct Job {
    req: Request<Vec<u8>>,
    responder: RequestAsyncResponder,
}

/// Runs protocol requests on a small fixed pool so slow disk or loopback calls never
/// block the GTK main loop. Workers exit once the web context drops its sender.
fn spawn_workers(backend: Arc<Backend>, count: usize) -> Mutex<mpsc::Sender<Job>> {
    let (tx, rx) = mpsc::channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for i in 0..count {
        let rx = rx.clone();
        let backend = backend.clone();
        let _ = std::thread::Builder::new().name(format!("ui-worker-{i}")).spawn(move || loop {
            let job = {
                let Ok(guard) = rx.lock() else { return };
                guard.recv()
            };
            let Ok(job) = job else { return };
            job.responder.respond(respond(&backend, job.req));
        });
    }
    Mutex::new(tx)
}

fn respond(backend: &Backend, req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let content_type = req.headers().get("Content-Type").and_then(|v| v.to_str().ok());
    let target = req.uri().path_and_query().map_or("/", |p| p.as_str());
    let r = backend.handle(req.method().as_str(), target, content_type, req.body());
    let cache = backend.cache_control(target, r.status);
    let body: Cow<'static, [u8]> = Cow::Owned(r.body);
    Response::builder()
        .status(r.status)
        .header("Content-Type", r.content_type)
        .header("Cache-Control", cache)
        .body(body)
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[][..])))
}

#[cfg(test)]
mod tests {
    use super::{available, on_wayland};

    #[test]
    fn wayland_is_the_first_backend_gtk_can_open() {
        let both = |_: &str| true;
        let x11 = |b: &str| b == "x11";
        let wayland = |b: &str| b == "wayland";
        assert!(on_wayland(None, both));
        assert!(!on_wayland(None, x11));
        assert!(on_wayland(Some("*"), both));
        assert!(!on_wayland(Some("x11"), both));
        assert!(!on_wayland(Some("x11,wayland"), both));
        // GTK falls back along the list when a backend's display is not there.
        assert!(!on_wayland(Some("wayland,x11"), x11));
        assert!(on_wayland(Some("x11,wayland"), wayland));
        assert!(!on_wayland(Some("x11"), wayland));
        assert!(!on_wayland(None, |_| false));
    }

    #[test]
    fn the_wayland_socket_is_looked_for_where_clients_look() {
        let dir = std::env::temp_dir().join(format!("camless-wl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("wayland-0"), b"").unwrap();
        let runtime = dir.to_string_lossy().into_owned();
        let env = |display: Option<&str>| {
            let (runtime, display) = (runtime.clone(), display.map(String::from));
            move |k: &'static str| match k {
                "XDG_RUNTIME_DIR" => Some(runtime.clone()),
                "WAYLAND_DISPLAY" => display.clone(),
                _ => None,
            }
        };
        assert!(available("wayland", &env(None)));
        assert!(available("wayland", &env(Some("wayland-0"))));
        assert!(!available("wayland", &env(Some("wayland-1"))));
        assert!(available("wayland", &env(Some(dir.join("wayland-0").to_str().unwrap()))));
        assert!(!available("x11", &env(None)));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
