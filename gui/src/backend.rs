//! What the page asks of the app: the daemon's status, `camless.toml` and the
//! profiles beside it, and a few things only a desktop program can do. The window
//! reaches it through the webview's custom protocol, `--serve` through loopback HTTP;
//! both pass every request to [`Backend::handle`].
//!
//! The page keeps the draft and sends the whole config to save; the daemon applies
//! each saved change by itself, so closing the app never stops fan control.

use crate::service::{self, Action};
use crate::{art, assets, client, report, task, tray, update};
use anyhow::{anyhow, Context, Result};
use camless_core::cam_import;
use camless_core::config::{self, Config, LcdMode, Setup};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// How long the very first `/api/state` waits for the initial loopback status poll
/// before answering, so opening the window from the tray never flashes "not running".
const FIRST_POLL_WAIT: Duration = Duration::from_millis(150);

/// How long slow OS checks (autostart, scheduled task, daemon binary, curl on PATH)
/// stay cached between `/api/state` polls.
const SYSTEM_CACHE_TTL: Duration = Duration::from_secs(5);

pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl Reply {
    fn json(status: u16, v: &Value) -> Reply {
        Reply { status, content_type: "application/json", body: v.to_string().into_bytes() }
    }

    fn error(status: u16, msg: impl Into<String>) -> Reply {
        Reply::json(status, &json!({ "error": msg.into() }))
    }

    pub fn empty(status: u16) -> Reply {
        Reply { status, content_type: "text/plain; charset=utf-8", body: Vec::new() }
    }
}

/// A request the page sent that the app cannot carry out, with the status to answer.
struct Refused(u16, String);

impl From<anyhow::Error> for Refused {
    fn from(e: anyhow::Error) -> Refused {
        Refused(400, format!("{e:#}"))
    }
}

type Answer = std::result::Result<Value, Refused>;

pub struct Options {
    /// The config to edit. Without one the app edits the file the service runs from.
    pub config: Option<PathBuf>,
    /// Serve the page from this folder instead of the copy built in, to work on it.
    pub ui_dir: Option<PathBuf>,
    /// For a browser during development: nothing outside the config files changes.
    /// The service is not started, Start with Windows is only pretended, and no
    /// Explorer window opens.
    pub sandbox: bool,
}

pub struct Backend {
    inner: Mutex<Inner>,
    /// Serializes config and profile writes across the async protocol worker pool
    /// so concurrent mutations cannot collide on `camless.toml.tmp`.
    write_lock: Mutex<()>,
    ui_dir: Option<PathBuf>,
    sandbox: bool,
    /// Called when the page has saved its last edits before the window closes.
    on_closed: Option<Box<dyn Fn() + Send + Sync>>,
}

struct DiskCache {
    path: PathBuf,
    config_stamp: Vec<Option<SystemTime>>,
    profiles_mtime: Option<SystemTime>,
    config: Config,
    profiles: Vec<Value>,
}

struct SystemCache {
    at: Instant,
    autostart: Option<bool>,
    admin_task: Option<bool>,
    has_daemon: bool,
    requirements: Vec<camless_core::status::Requirement>,
}

struct Inner {
    path: PathBuf,
    follow_service: bool,
    /// Set when the running service reports a config path outside camless's allowed folders.
    external_service_config: Option<String>,
    link: Option<Arc<client::Link>>,
    paused: bool,
    /// Start with Windows, in a sandbox.
    autostart: bool,
    /// What the sandbox shows for the task that starts the service without UAC.
    admin_task: bool,
    disk_cache: Option<DiskCache>,
    disk_gen: u64,
    system_cache: Option<SystemCache>,
}

impl Drop for Backend {
    fn drop(&mut self) {
        if let Some(link) = self.lock().link.take() {
            link.stop();
        }
    }
}

impl Backend {
    pub fn new(o: Options, on_closed: Option<Box<dyn Fn() + Send + Sync>>) -> Backend {
        let follow_service = o.config.is_none();
        let path = o.config.unwrap_or_else(config::default_path);
        // Start polling right away in the desktop app so the initial loopback fetch
        // overlaps WebView initialization instead of waiting for the first JS poll.
        let link = if o.sandbox {
            None
        } else {
            let addr = read_config(&path).ok().map_or_else(|| camless_core::DEFAULT_API.to_string(), |c| c.api.listen);
            Some(client::spawn(addr))
        };
        Backend {
            inner: Mutex::new(Inner {
                path,
                follow_service,
                external_service_config: None,
                link,
                paused: false,
                autostart: false,
                admin_task: false,
                disk_cache: None,
                disk_gen: 0,
                system_cache: None,
            }),
            write_lock: Mutex::new(()),
            ui_dir: o.ui_dir,
            sandbox: o.sandbox,
            on_closed,
        }
    }

    /// Pauses background status polling while the window is minimized and wakes it
    /// immediately when the window comes back.
    pub fn set_paused(&self, paused: bool) {
        let link = {
            let mut inner = self.lock();
            inner.paused = paused;
            inner.link.clone()
        };
        if let Some(link) = link {
            link.set_paused(paused);
        }
    }

    /// Forces the next `/api/state` to re-read OS settings (autostart, scheduled task,
    /// daemon binary, requirements), e.g. when the window regains focus.
    pub fn invalidate_system_cache(&self) {
        self.lock().system_cache = None;
    }

    /// Static built-in files and Steam covers are cacheable by the webview; dynamic API
    /// answers and `--ui-dir` files under development are never cached.
    pub fn cache_control(&self, target: &str, status: u16) -> &'static str {
        if status != 200 {
            return "no-store";
        }
        let path = target.split('#').next().unwrap_or_default().split('?').next().unwrap_or_default();
        if path == "/api/game-art" || (!path.starts_with("/api/") && self.ui_dir.is_none()) {
            "private, max-age=3600"
        } else {
            "no-store"
        }
    }

    fn invalidate_disk_cache(&self) {
        let mut inner = self.lock();
        inner.disk_cache = None;
        inner.disk_gen = inner.disk_gen.wrapping_add(1);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path(&self) -> PathBuf {
        self.lock().path.clone()
    }

    /// `path` is the request target, with or without a query.
    pub fn handle(&self, method: &str, path: &str, content_type: Option<&str>, body: &[u8]) -> Reply {
        let target = path.split('#').next().unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let Some(route) = path.strip_prefix("/api/") else {
            if method != "GET" {
                return Reply::empty(405);
            }
            return match assets::get(path, self.ui_dir.as_deref()) {
                Some((content_type, body)) => Reply { status: 200, content_type, body },
                None => Reply::empty(404),
            };
        };
        // Pages elsewhere can send plain text across sites without asking first, but
        // not JSON, so a page on the web cannot change the config through `--serve`.
        if method != "GET" && content_type.and_then(|c| c.split(';').next()).map(str::trim) != Some("application/json") {
            return Reply::error(415, "Content-Type must be application/json");
        }
        let answer = match (method, route) {
            ("GET", "state") => Ok(self.state()),
            ("GET", "history") => self.history(query),
            ("GET", "games") => self.from_service("/v1/games", "game sessions"),
            ("GET", "game-art") => return game_art(query),
            ("PUT", "config") => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.put_config(body)
            }
            ("POST", "profiles/switch") => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.switch_profile(body)
            }
            ("POST", "profiles/save-current") => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.save_current(body)
            }
            ("POST", "profiles/create") => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.create_profile(body)
            }
            ("POST", "profiles/rename") => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.rename_profile(body)
            }
            ("POST", "profiles/delete") => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.delete_profile(body)
            }
            ("POST", "import/cam") => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.import_cam()
            }
            ("POST", "import/file") => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.import_file(body)
            }
            ("POST", "capture/start" | "capture/stop" | "capture/memory" | "capture/test"
                | "lcd/z3-web/preview" | "lcd/z3-web/live" | "lcd/z3-web/stop") if self.sandbox || self.ui_dir.is_some() => {
                return Reply::error(409, "capture requires the installed desktop UI");
            }
            #[cfg(windows)]
            ("POST", path @ ("lcd/z3-web/preview" | "lcd/z3-web/live" | "lcd/z3-web/stop")) if service::capture::enabled() => {
                let confirmation = if path == "lcd/z3-web/stop" { r#"{"confirm":true}"# } else { camless_core::Z3_REPLACE_SLOTS };
                if body != confirmation.as_bytes() || self.lock().external_service_config.is_some() {
                    return Reply::error(409, "Confirm the action in the installed app with your local configuration.");
                }
                service::capture::z3_page(&self.path(), path, confirmation).map_err(Into::into)
            }
            #[cfg(windows)]
            ("POST", "capture/test") if service::capture::enabled() => {
                if body != br#"{"confirm":true}"# || self.lock().external_service_config.is_some() {
                    return Reply::error(409, "Confirm the test in the app with your local configuration.");
                }
                service::capture::test_lcd(&self.path()).map_err(Into::into)
            }
            #[cfg(windows)]
            ("POST", "capture/memory") if service::capture::enabled() => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                self.memory_check(body)
            }
            #[cfg(windows)]
            ("POST", "capture/start") if service::capture::enabled() => self.service(Action::Capture),
            #[cfg(windows)]
            ("POST", "capture/stop") if service::capture::enabled() => {
                service::capture::cancel();
                Ok(json!({}))
            }
            ("POST", "service/start") => self.service(Action::Start),
            ("POST", "service/stop") => self.service(Action::Stop),
            ("POST", "service/restart") => self.service(Action::Restart),
            ("PUT", "autostart") => self.set_autostart(body),
            ("POST", "admin-task") => self.set_admin_task(body),
            ("POST", "update/check") => self.check_update(),
            ("POST", "update/install") => self.install_update(),
            ("POST", "update/notes") => self.release_notes(),
            ("POST", "open-folder") => self.open_folder(body),
            ("POST", "report") => self.start_report(),
            ("GET", "report") => Ok(json!(report::state())),
            ("POST", "report/issue") => self.report_issue(body),
            ("POST", "open-link") => self.open_link(body),
            ("POST", "board/scan") => self.board_scan(body),
            ("POST", "window/closed") => {
                if let Some(f) = &self.on_closed {
                    f();
                }
                Ok(json!({}))
            }
            _ => return Reply::empty(404),
        };
        match answer {
            Ok(v) => Reply::json(200, &v),
            Err(Refused(code, msg)) => Reply::error(code, msg),
        }
    }

    fn state(&self) -> Value {
        let link = self.lock().link.clone();
        let wait = if self.sandbox { Duration::ZERO } else { FIRST_POLL_WAIT };
        let (status, link_error) = match &link {
            Some(link) => link.snapshot(wait),
            None => (None, None),
        };
        let (path, cached_disk, disk_gen) = {
            let mut inner = self.lock();
            // Edit the file the service actually runs from, only when it is a safe local path.
            if let Some(s) = status.as_ref().filter(|_| inner.follow_service) {
                if let Some(p) = safe_service_config_path(&s.config_path) {
                    inner.path = p;
                    inner.external_service_config = None;
                } else {
                    inner.external_service_config = Some(s.config_path.clone());
                }
            } else {
                inner.external_service_config = None;
            }
            let path = inner.path.clone();
            let hit = inner.disk_cache.as_ref().filter(|c| {
                c.path == path
                    && config::stamp(&path, c.config.profile.as_deref()) == c.config_stamp
                    && profiles_mtime(&path) == c.profiles_mtime
            });
            let cached = hit.map(|c| (c.config.clone(), c.profiles.clone()));
            (path, cached, inner.disk_gen)
        };
        let (config, load_error, profiles) = match cached_disk {
            Some((cfg, profiles)) => (Some(cfg), None, profiles),
            None => {
                let pre_pm = profiles_mtime(&path);
                let pre_main = config::stamp(&path, None);
                let (config, load_error) = match read_config(&path) {
                    Ok(c) => (Some(c), None),
                    Err(e) => (None, Some(format!("{e:#}"))),
                };
                let profiles = read_profiles(&path);
                if let Some(cfg) = &config {
                    let cs = config::stamp(&path, cfg.profile.as_deref());
                    let post_pm = profiles_mtime(&path);
                    let post_main = config::stamp(&path, None);
                    // Cache only if the files did not change while we were reading them.
                    if post_pm == pre_pm && post_main == pre_main {
                        let mut inner = self.lock();
                        if inner.disk_gen == disk_gen && inner.path == path {
                            inner.disk_cache = Some(DiskCache {
                                path: path.clone(),
                                config_stamp: cs,
                                profiles_mtime: post_pm,
                                config: cfg.clone(),
                                profiles: profiles.clone(),
                            });
                        }
                    }
                }
                (config, load_error, profiles)
            }
        };
        let addr = config.as_ref().map_or_else(|| camless_core::DEFAULT_API.to_string(), |c| c.api.listen.clone());
        let existing_link = {
            let mut inner = self.lock();
            match &inner.link {
                Some(l) => Some(l.clone()),
                None => {
                    let spawned = client::spawn(addr.clone());
                    if inner.paused {
                        spawned.set_paused(true);
                    }
                    inner.link = Some(spawned);
                    None
                }
            }
        };
        if let Some(l) = existing_link {
            l.set_addr(addr);
        }

        let sv = if self.sandbox { service::State::default() } else { service::state() };
        let task = if self.sandbox { task::State::default() } else { task::state() };
        let (autostart, admin_task, can_start, requirements) = self.system_state(task.busy);

        #[cfg(windows)]
        let capture = (!self.sandbox && self.ui_dir.is_none() && service::capture::enabled()).then(service::capture::state);
        #[cfg(not(windows))]
        let capture = Value::Null;
        #[cfg(windows)]
        let memory_pending = capture.is_some() && service::memory::pending(&path);
        #[cfg(not(windows))]
        let memory_pending = false;
        json!({
            "capture": capture,
            "memory_pending": memory_pending,
            "app_version": env!("CARGO_PKG_VERSION"),
            // The page words what differs: administrator rights, the tray, Start with Windows.
            "platform": if cfg!(windows) { "windows" } else { "linux" },
            "config_path": path.display().to_string(),
            "config": config,
            "load_error": load_error,
            "profiles": profiles,
            "status": status,
            "link_error": link_error,
            "can_start": can_start,
            "starting": matches!(sv.busy, Some("starting" | "restarting")),
            "service_busy": sv.busy,
            "service_note": sv.note,
            "autostart": autostart,
            "admin_task": admin_task,
            "admin_task_busy": task.busy,
            "admin_task_error": task.error,
            "update": update::state(),
            "sandbox": self.sandbox,
            // The service lists what it needs; these are the app's own.
            "requirements": requirements,
        })
    }

    /// Cached OS/system probes (refreshed every few seconds, or right after a write or focus).
    fn system_state(&self, task_busy: bool) -> (bool, bool, bool, Vec<camless_core::status::Requirement>) {
        if self.sandbox {
            let (autostart, admin_task, cached_req) = {
                let inner = self.lock();
                let req = inner
                    .system_cache
                    .as_ref()
                    .filter(|c| c.at.elapsed() < SYSTEM_CACHE_TTL)
                    .map(|c| c.requirements.clone());
                (inner.autostart, inner.admin_task, req)
            };
            let requirements = match cached_req {
                Some(r) => r,
                None => {
                    let r = app_requirements();
                    let mut inner = self.lock();
                    inner.system_cache = Some(SystemCache {
                        at: Instant::now(),
                        autostart: None,
                        admin_task: None,
                        has_daemon: false,
                        requirements: r.clone(),
                    });
                    r
                }
            };
            return (autostart, admin_task, false, requirements);
        }

        let cached = {
            let mut inner = self.lock();
            if task_busy {
                if let Some(c) = &mut inner.system_cache {
                    c.admin_task = None;
                }
            }
            inner
                .system_cache
                .as_ref()
                .filter(|c| c.at.elapsed() < SYSTEM_CACHE_TTL)
                .map(|c| (c.autostart, c.admin_task, c.has_daemon, c.requirements.clone()))
        };
        if let Some((Some(auto), Some(admin), has_daemon, reqs)) = cached {
            return (auto, admin, has_daemon, reqs);
        }
        let (auto, admin, has_daemon, reqs) = match cached {
            Some((auto, admin, has_daemon, reqs)) => {
                let auto = auto.unwrap_or_else(tray::autostart::enabled);
                let admin = admin.unwrap_or_else(task::ready);
                (auto, admin, has_daemon, reqs)
            }
            None => (tray::autostart::enabled(), task::ready(), client::daemon_exe().is_some(), app_requirements()),
        };
        let mut inner = self.lock();
        let at = inner
            .system_cache
            .as_ref()
            .filter(|c| c.at.elapsed() < SYSTEM_CACHE_TTL)
            .map_or_else(Instant::now, |c| c.at);
        inner.system_cache = Some(SystemCache {
            at,
            autostart: Some(auto),
            admin_task: if task_busy { None } else { Some(admin) },
            has_daemon,
            requirements: reqs.clone(),
        });
        (auto, admin, has_daemon, reqs)
    }

    /// Sensor and fan history from the service, for the charts.
    fn history(&self, query: &str) -> Answer {
        let path = history_path(query).map_err(|e| Refused(400, e))?;
        self.from_service(&path, "history")
    }

    /// The service's answer to a GET of `path`, as it is.
    fn from_service(&self, path: &str, what: &str) -> Answer {
        let addr = self.lock().link.as_ref().map(|l| l.addr());
        let addr = addr.unwrap_or_else(|| camless_core::DEFAULT_API.to_string());
        let body = client::get(&addr, path).map_err(|e| Refused(502, format!("{e:#}")))?;
        serde_json::from_str(&body).map_err(|e| Refused(502, format!("the service's {what}: {e}")))
    }

    /// The config on disk, to change. A file with a mistake stays as it is: the page
    /// must not replace what someone wrote by hand.
    fn current(&self) -> std::result::Result<(PathBuf, Config), Refused> {
        let path = self.path();
        match read_config(&path) {
            Ok(c) => Ok((path, c)),
            Err(e) => Err(Refused(409, format!("{e:#}\nFix the file first; camless does not overwrite it."))),
        }
    }

    fn put_config(&self, body: &[u8]) -> Answer {
        let (path, _) = self.current()?;
        let cfg: Config = serde_json::from_slice(body).map_err(|e| Refused(400, format!("{e}")))?;
        cfg.save(&path)?;
        self.invalidate_disk_cache();
        Ok(json!({ "config": Config::load(&path)? }))
    }

    fn switch_profile(&self, body: &[u8]) -> Answer {
        let Name { name } = parse(body)?;
        let (path, mut cfg) = self.current()?;
        if cfg.profile.is_none() && !cfg.setup().is_empty() {
            return Err(Refused(409, "the current setup is in no profile; save it as one first".into()));
        }
        cfg.set_setup(config::load_profile(&path, &name)?);
        cfg.profile = Some(name);
        cfg.save(&path)?;
        self.invalidate_disk_cache();
        Ok(json!({}))
    }

    /// Puts the setup that is in no profile into a new one, and runs that.
    fn save_current(&self, body: &[u8]) -> Answer {
        let Name { name } = parse(body)?;
        let (path, mut cfg) = self.current()?;
        if let Some(p) = &cfg.profile {
            return Err(Refused(409, format!("the setup is already profile {p:?}")));
        }
        config::create_profile(&path, &name, &cfg.setup())?;
        cfg.profile = Some(name);
        let res = cfg.save(&path);
        self.invalidate_disk_cache();
        res?;
        Ok(json!({}))
    }

    fn create_profile(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct Create {
            name: String,
            /// Start from the running setup instead of an empty one.
            copy: bool,
        }
        let Create { name, copy } = parse(body)?;
        let (path, cfg) = self.current()?;
        let setup = if copy { cfg.setup() } else { Setup::default() };
        config::create_profile(&path, &name, &setup)?;
        self.invalidate_disk_cache();
        Ok(json!({ "name": name }))
    }

    fn rename_profile(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct Rename {
            from: String,
            to: String,
        }
        let Rename { from, to } = parse(body)?;
        config::check_profile_name(&to)?;
        if from == to {
            return Ok(json!({}));
        }
        let (path, mut cfg) = self.current()?;
        let (old, new) = (config::profile_path(&path, &from)?, config::profile_path(&path, &to)?);
        let case_only = config::same_profile_name(&from, &to);
        if new.exists() && !case_only {
            bail_refused(format!("there is already a profile called {to:?}"))?;
        }
        let running = cfg.profile.as_deref().is_some_and(|p| config::same_profile_name(p, &from));
        let res = (|| -> Result<()> {
            if running && !case_only {
                // The new file comes first, so the service never runs a profile that is missing.
                config::save_profile(&path, &to, &cfg.setup())?;
                cfg.profile = Some(to);
                cfg.save(&path)?;
                config::delete_profile(&path, &from)?;
            } else {
                // A rename that only changes case keeps the file, which Windows still finds
                // under the old name until the config names the new one.
                std::fs::rename(&old, &new).with_context(|| format!("renaming {}", old.display()))?;
                if running {
                    cfg.profile = Some(to);
                    cfg.save(&path)?;
                }
            }
            Ok(())
        })();
        self.invalidate_disk_cache();
        res?;
        Ok(json!({}))
    }

    fn delete_profile(&self, body: &[u8]) -> Answer {
        let Name { name } = parse(body)?;
        let (path, cfg) = self.current()?;
        if cfg.profile.as_deref().is_some_and(|p| config::same_profile_name(p, &name)) {
            bail_refused(format!("{name:?} is running; switch to another profile before deleting it"))?;
        }
        config::delete_profile(&path, &name)?;
        self.invalidate_disk_cache();
        Ok(json!({}))
    }

    /// A new profile from what NZXT CAM is set to, and what did not carry over.
    fn import_cam(&self) -> Answer {
        if self.sandbox {
            bail_refused("the sandbox does not read NZXT CAM's files")?;
        }
        let (path, _) = self.current()?;
        let imported = cam_import::import(&cam_import::default_dir())?;
        let name = config::unused_profile_name(&path, "NZXT CAM");
        config::create_profile(&path, &name, &imported.config.setup())?;
        self.invalidate_disk_cache();
        Ok(json!({ "name": name, "notes": imported.notes }))
    }

    /// A new profile from a camless.toml someone picked: its curves, fans, lights and
    /// LCDs. Nothing running changes until they switch to it.
    fn import_file(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct File {
            name: String,
            text: String,
        }
        let File { name, text } = parse(body)?;
        let (path, _) = self.current()?;
        let file = Config::parse(&text)?;
        if file.setup().is_empty() {
            bail_refused(match &file.profile {
                Some(p) => format!("this file runs profile {p:?}; import profiles/{p}.toml instead"),
                None => "this file has no curves, fans, lights or LCDs".into(),
            })?;
        }
        let name = config::unused_profile_name(&path, &profile_name_from(&name));
        config::create_profile(&path, &name, &file.setup())?;
        self.invalidate_disk_cache();
        Ok(json!({ "name": name }))
    }

    #[cfg(windows)]
    fn memory_check(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct Request { step: service::memory::Step }
        let request: Request = parse(body)?;
        if self.lock().external_service_config.is_some() {
            bail_refused("Use the local camless configuration for this check.")?;
        }
        Ok(service::memory::check(&self.path(), request.step)?)
    }

    fn service(&self, action: Action) -> Answer {
        if self.sandbox {
            bail_refused("the sandbox does not start or stop the service")?;
        }
        if !matches!(action, Action::Stop | Action::Start) {
            if let Some(ext) = self.lock().external_service_config.clone() {
                bail_refused(format!(
                    "the running service uses {ext}, outside camless's config folders; start camless-gui with --config to manage or restart it"
                ))?;
            }
        }
        // The file the service runs from, so a restart does not switch it to another.
        service::spawn(action, self.path())?;
        Ok(json!({}))
    }

    fn set_autostart(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct On {
            on: bool,
        }
        let On { on } = parse(body)?;
        if self.sandbox {
            self.lock().autostart = on;
            return Ok(json!({ "autostart": on }));
        }
        tray::autostart::set(on)?;
        let enabled = tray::autostart::enabled();
        if let Some(c) = &mut self.lock().system_cache {
            c.autostart = Some(enabled);
        }
        Ok(json!({ "autostart": enabled }))
    }

    /// Sets up or removes the task in the background, since Windows asks the user first.
    fn set_admin_task(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct On {
            on: bool,
        }
        let On { on } = parse(body)?;
        if self.sandbox {
            self.lock().admin_task = on;
        } else {
            if let Some(c) = &mut self.lock().system_cache {
                c.admin_task = None;
            }
            task::spawn(on)?;
        }
        Ok(json!({}))
    }

    fn check_update(&self) -> Answer {
        if self.sandbox {
            bail_refused("the sandbox does not check for updates")?;
        }
        update::check(update::channel(&self.path()))?;
        Ok(json!({}))
    }

    fn install_update(&self) -> Answer {
        if self.sandbox {
            bail_refused("the sandbox does not install updates")?;
        }
        if service::state().busy == Some("capturing") {
            bail_refused("finish the CAM capture before updating")?;
        }
        update::install()?;
        Ok(json!({}))
    }

    fn release_notes(&self) -> Answer {
        if self.sandbox {
            bail_refused("the sandbox does not open a browser")?;
        }
        let page = update::page().ok_or_else(|| anyhow!("no release found yet; check for updates first"))?;
        report::open_url(&page)?;
        Ok(json!({}))
    }

    fn start_report(&self) -> Answer {
        if self.sandbox {
            bail_refused("the sandbox does not run camless report")?;
        }
        report::start(&self.path())?;
        Ok(json!(report::state()))
    }

    /// Opens a new GitHub issue with the last report in the browser: a problem, or
    /// with `{"kind": "works"}`, hardware that works.
    fn report_issue(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct Issue {
            #[serde(default)]
            kind: report::Kind,
        }
        let Issue { kind } = parse(body)?;
        if self.sandbox {
            bail_refused("the sandbox does not open a browser")?;
        }
        Ok(json!({ "filled": report::open_issue(kind)? }))
    }

    /// Opens a page the window links to. The window names it, so it cannot send the
    /// browser anywhere else.
    fn open_link(&self, body: &[u8]) -> Answer {
        let Name { name } = parse(body)?;
        let url = link(&name).ok_or_else(|| Refused(400, format!("there is no link {name:?}")))?;
        if self.sandbox {
            bail_refused("the sandbox does not open a browser")?;
        }
        report::open_url(url)?;
        Ok(json!({}))
    }

    /// Starts a scan of a motherboard's fan headers with `{"device": "<id>"}`, or ends
    /// the one that runs with `{"stop": true}`. The service does it and says how it
    /// goes in its status.
    fn board_scan(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct Ask {
            #[serde(default)]
            device: Option<String>,
            #[serde(default)]
            stop: bool,
        }
        let Ask { device, stop } = parse(body)?;
        if self.sandbox {
            bail_refused("the sandbox scans no fan headers")?;
        }
        let ask = match device {
            _ if stop => json!({ "stop": true }),
            Some(device) => json!({ "device": device }),
            None => return Err(Refused(400, "no device to scan".into())),
        };
        let addr = self.lock().link.as_ref().map(|l| l.addr());
        let addr = addr.unwrap_or_else(|| camless_core::DEFAULT_API.to_string());
        client::post_json(&addr, "/v1/board/scan", &ask.to_string()).map_err(|e| {
            let e = format!("{e:#}");
            // The service says why in words the client does not keep.
            let why = if e.ends_with("answered 404") {
                "that motherboard is not connected now".to_string()
            } else if e.ends_with("answered 409") {
                "a scan is running already".to_string()
            } else {
                format!("the service did not take it: {e}")
            };
            Refused(409, why)
        })?;
        Ok(json!({}))
    }

    /// The config's folder, or with `{"app": true}` camless's own, where PawnIO's
    /// module goes.
    fn open_folder(&self, body: &[u8]) -> Answer {
        #[derive(Deserialize)]
        struct Which {
            #[serde(default)]
            app: bool,
        }
        let Which { app } = parse(body)?;
        if self.sandbox {
            bail_refused("the sandbox does not open Explorer")?;
        }
        let dir = if app {
            let exe = std::env::current_exe().context("finding camless's folder")?;
            exe.parent().map(Path::to_path_buf).ok_or_else(|| anyhow!("{} has no folder", exe.display()))?
        } else {
            let path = self.path();
            path.parent().filter(|d| d.exists()).map(Path::to_path_buf).ok_or_else(|| anyhow!("{} has no folder yet", path.display()))?
        };
        #[cfg(windows)]
        std::process::Command::new(explorer_exe()?).arg(&dir).spawn().context("starting Explorer")?;
        #[cfg(not(windows))]
        report::open_url(&dir.to_string_lossy())?;
        Ok(json!({}))
    }
}

/// Explorer from the Windows folder, by its full path, so nothing in the current
/// folder or on PATH stands in for it.
#[cfg(windows)]
fn explorer_exe() -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
    let mut buf = vec![0u16; 260];
    loop {
        let n = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 {
            return Err(anyhow!("finding the Windows folder: {}", std::io::Error::last_os_error()));
        }
        if n < buf.len() {
            return Ok(PathBuf::from(OsString::from_wide(&buf[..n])).join("explorer.exe"));
        }
        buf.resize(n + 1, 0);
    }
}

/// Accepts `config_path` from `/v1/status` only when it is a safe local path inside
/// camless's own config or application folder, so a spoofed loopback listener cannot
/// redirect the app to an arbitrary or UNC path.
fn safe_service_config_path(raw: &str) -> Option<PathBuf> {
    let default = config::default_path();
    let mut dirs = Vec::new();
    let app_dir = config::app_config_dir();
    if app_dir.is_absolute() {
        dirs.push(app_dir.join("camless"));
    }
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        if exe_dir.is_absolute() {
            dirs.push(exe_dir);
        }
    }
    safe_service_config_path_in(raw, &default, &dirs)
}

fn safe_service_config_path_in(raw: &str, allowed_default: &Path, allowed_dirs: &[PathBuf]) -> Option<PathBuf> {
    if raw.is_empty() || raw.starts_with(r"\\") || raw.starts_with("//") {
        return None;
    }
    if raw.chars().any(|c| c.is_control() || c == '"' || c == '\'') {
        return None;
    }
    if raw.split(['/', '\\']).any(|seg| seg == "..") {
        return None;
    }
    let p = PathBuf::from(raw);
    if !p.is_absolute() {
        return None;
    }
    let norm = |path: &Path| {
        let s = path.to_string_lossy();
        if cfg!(windows) {
            s.to_lowercase().replace('/', "\\")
        } else {
            s.into_owned()
        }
    };
    if allowed_default.is_absolute() && norm(&p) == norm(allowed_default) {
        return Some(p);
    }
    let is_under = |path: &Path, dir: &Path| {
        if cfg!(windows) {
            config::is_inside(path, dir)
        } else {
            path.starts_with(dir) && path != dir
        }
    };
    if allowed_dirs.iter().any(|dir| dir.is_absolute() && is_under(&p, dir)) {
        return Some(p);
    }
    None
}

fn profiles_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(config::profiles_dir(path)).and_then(|m| m.modified()).ok()
}

fn read_profiles(path: &Path) -> Vec<Value> {
    config::list_profiles(path)
        .into_iter()
        .map(|name| match config::load_profile(path, &name) {
            Ok(s) => json!({ "name": name, "summary": summary(&s) }),
            Err(e) => json!({ "name": name, "error": format!("{e:#}") }),
        })
        .collect()
}

/// What the app itself needs from elsewhere: curl for updates, on Linux.
fn app_requirements() -> Vec<camless_core::status::Requirement> {
    #[cfg(target_os = "linux")]
    return vec![crate::http::requirement()];
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

/// The pages the window opens in the browser, by the name it asks for.
fn link(name: &str) -> Option<&'static str> {
    Some(match name {
        "krakendial" => "https://github.com/kleju13/krakendial",
        // What the service lists as missing names these.
        "pawnio" => "https://pawnio.eu",
        "pawnio-modules" => "https://github.com/namazso/PawnIO.Modules/releases/latest",
        _ => return None,
    })
}

fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> std::result::Result<T, Refused> {
    serde_json::from_slice(body).map_err(|e| Refused(400, format!("{e}")))
}

fn bail_refused(msg: impl Into<String>) -> std::result::Result<(), Refused> {
    Err(Refused(409, msg.into()))
}

/// The service's history request for the page's: only `span`, `from` and `to`,
/// numbers, and `ids`, series ids, go through, so nothing else reaches the request
/// line.
fn history_path(query: &str) -> std::result::Result<String, String> {
    let mut path = String::from("/v1/history?");
    let (mut span, mut from, mut to) = ("600", None, None);
    let mut ids = None;
    let secs = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) && v.len() < 12;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        match pair.split_once('=').unwrap_or((pair, "")) {
            ("span", v) if secs(v) && v.len() < 10 => span = v,
            ("from", v) if secs(v) => from = Some(v),
            ("to", v) if secs(v) => to = Some(v),
            (k @ ("span" | "from" | "to"), v) => return Err(format!("{k} {v:?} is not a number of seconds")),
            ("ids", v) => ids = Some(v),
            _ => {}
        }
    }
    match from {
        Some(from) => {
            path.push_str("from=");
            path.push_str(from);
            if let Some(to) = to {
                path.push_str("&to=");
                path.push_str(to);
            }
        }
        None => {
            path.push_str("span=");
            path.push_str(span);
        }
    }
    if let Some(ids) = ids {
        path.push_str("&ids=");
        for b in ids.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b',' | b'/' => path.push(b as char),
                // Already escaped by the page, e.g. %23 for the # of a second device.
                b'%' => path.push('%'),
                _ => path.push_str(&format!("%{b:02X}")),
            }
        }
    }
    Ok(path)
}

/// `game-art?steam=<app id>`: the game's cover from Steam's cache on this PC.
fn game_art(query: &str) -> Reply {
    let id = query.split('&').find_map(|p| p.strip_prefix("steam=")).and_then(|v| v.parse::<u32>().ok());
    let Some(id) = id else { return Reply::error(400, "game-art needs steam=<app id>") };
    match art::steam(id) {
        Some((content_type, body)) => Reply { status: 200, content_type, body },
        None => Reply::empty(404),
    }
}

/// The config and its profile; a file that is not there yet is an empty config.
fn read_config(path: &Path) -> Result<Config> {
    match Config::load(path) {
        Ok(c) => Ok(c),
        Err(_) if !path.exists() => Ok(Config::default()),
        Err(e) => Err(e),
    }
}

/// A profile name from a file name, or "Imported" if nothing usable is left.
fn profile_name_from(file: &str) -> String {
    let stem = match file.len().checked_sub(5) {
        Some(i) if file.is_char_boundary(i) && file[i..].eq_ignore_ascii_case(".toml") => &file[..i],
        _ => file,
    };
    let kept: String = stem.chars().filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c)).take(60).collect();
    let name = kept.trim().trim_end_matches('.').trim_end().to_string();
    if config::check_profile_name(&name).is_ok() {
        name
    } else {
        "Imported".into()
    }
}

/// What a profile sets up, for the list of profiles.
fn summary(s: &Setup) -> String {
    let managed = s.fans.iter().filter(|f| f.curve.is_some()).count();
    let lights = s.lights.iter().filter(|l| l.managed() && l.mode != "off").count();
    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = vec![plural(managed, "fan", "fans"), plural(lights, "light", "lights")];
    for l in &s.lcds {
        parts.push(match l.mode {
            LcdMode::Liquid => "LCD: liquid".into(),
            LcdMode::Frames => "LCD: API frames".into(),
            LcdMode::Web => "LCD: web page".into(),
        });
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The demo config in a folder of its own, so the backend can save it.
    fn fixture(dir: &str) -> (Backend, PathBuf) {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        let dir = std::env::temp_dir().join(dir);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("camless.toml");
        std::fs::copy(data.join("demo.toml"), &cfg).unwrap();
        let b = Backend::new(Options { config: Some(cfg.clone()), ui_dir: None, sandbox: true }, None);
        (b, cfg)
    }

    fn call(b: &Backend, method: &str, path: &str, body: Value) -> (u16, Value) {
        let r = b.handle(method, path, Some("application/json"), body.to_string().as_bytes());
        (r.status, serde_json::from_slice(&r.body).unwrap_or(Value::Null))
    }

    #[test]
    fn history_requests_pass_only_what_the_service_takes() {
        assert_eq!(history_path("").unwrap(), "/v1/history?span=600");
        assert_eq!(
            history_path("span=3600&ids=cpu.temp,kraken-elite-v2%232.liquid&x=1").unwrap(),
            "/v1/history?span=3600&ids=cpu.temp,kraken-elite-v2%232.liquid"
        );
        assert_eq!(history_path("ids=a b<x>").unwrap(), "/v1/history?span=600&ids=a%20b%3Cx%3E");
        assert!(history_path("span=-1").is_err());
        assert_eq!(history_path("from=1700000000&to=1700003600&ids=fps").unwrap(), "/v1/history?from=1700000000&to=1700003600&ids=fps");
        assert_eq!(history_path("from=1700000000&span=60").unwrap(), "/v1/history?from=1700000000");
        assert!(history_path("from=1700000000&to=now").is_err());
        assert!(history_path("from=1e9").is_err());
        let (b, _) = fixture("camless-gui-history");
        assert_eq!(call(&b, "GET", "/api/history?span=day", Value::Null).0, 400);
        assert_eq!(call(&b, "GET", "/api/game-art?steam=..%2Fx", Value::Null).0, 400);
        assert_eq!(b.handle("GET", "/api/game-art?steam=4294967295", None, &[]).status, 404);
    }

    #[test]
    fn the_page_and_its_files_are_served() {
        let (b, _) = fixture("camless-gui-assets");
        let r = b.handle("GET", "/", None, &[]);
        assert_eq!((r.status, r.content_type), (200, "text/html; charset=utf-8"));
        assert_eq!(b.handle("GET", "/app.js?v=1", None, &[]).status, 200);
        assert_eq!(b.handle("GET", "/../Cargo.toml", None, &[]).status, 404);
    }

    #[test]
    fn a_saved_config_is_what_the_daemon_reads() {
        let (b, cfg) = fixture("camless-gui-save");
        let (code, state) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(code, 200);
        let mut config = state["config"].clone();
        config["curve"][0]["points"] = json!([[30, 25], [50, 30], [65, 45], [75, 70], [85, 100]]);
        let (code, _) = call(&b, "PUT", "/api/config", config);
        assert_eq!(code, 200);
        let saved = Config::load(&cfg).unwrap();
        let Some(config::CurveSpec::Graph(g)) = saved.curve("GPU") else { panic!("GPU curve missing") };
        assert_eq!(g.points, vec![(30.0, 25), (50.0, 30), (65.0, 45), (75.0, 70), (85.0, 100)]);
    }

    #[test]
    fn a_light_keeps_its_name_without_a_mode() {
        let (b, cfg) = fixture("camless-gui-light-name");
        let (_, state) = call(&b, "GET", "/api/state", Value::Null);
        let mut config = state["config"].clone();
        config["light"] = json!([{ "channel": "demo-hub/led2", "name": "Front" }]);
        assert_eq!(call(&b, "PUT", "/api/config", config).0, 200);
        let saved = Config::load(&cfg).unwrap();
        assert_eq!((saved.lights[0].name.as_str(), saved.lights[0].managed()), ("Front", false));
        assert!(summary(&saved.setup()).contains("0 lights"), "a name alone sets no light");
    }

    #[test]
    fn the_window_opens_only_its_own_links() {
        let (b, _) = fixture("camless-gui-links");
        assert_eq!(call(&b, "POST", "/api/open-link", json!({ "name": "https://example.com" })).0, 400);
        assert_eq!(call(&b, "POST", "/api/open-link", json!({ "name": "krakendial" })).0, 409, "the sandbox opens no browser");
        // src/requirements.rs links to these.
        for name in ["pawnio", "pawnio-modules"] {
            assert!(link(name).is_some_and(|u| u.starts_with("https://")), "{name}");
        }
        assert_eq!(call(&b, "POST", "/api/open-folder", json!({ "app": true })).0, 409, "the sandbox opens no folder");
    }

    #[test]
    fn a_config_that_does_not_validate_is_not_saved() {
        let (b, cfg) = fixture("camless-gui-invalid");
        let before = std::fs::read_to_string(&cfg).unwrap();
        let (_, state) = call(&b, "GET", "/api/state", Value::Null);
        let mut config = state["config"].clone();
        config["fan"][0]["curve"] = json!("No such curve");
        let (code, reply) = call(&b, "PUT", "/api/config", config);
        assert_eq!(code, 400);
        assert!(reply["error"].as_str().unwrap().contains("does not exist"), "{reply}");
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), before);
    }

    #[test]
    fn a_file_with_a_mistake_is_left_alone() {
        let (b, cfg) = fixture("camless-gui-broken");
        std::fs::write(&cfg, "interval_ms = \n").unwrap();
        let (_, state) = call(&b, "GET", "/api/state", Value::Null);
        assert!(state["config"].is_null() && state["load_error"].is_string());
        let (code, _) = call(&b, "PUT", "/api/config", json!({}));
        assert_eq!(code, 409);
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "interval_ms = \n");
    }

    #[test]
    fn plain_text_cannot_change_anything() {
        let (b, cfg) = fixture("camless-gui-csrf");
        let before = std::fs::read_to_string(&cfg).unwrap();
        let r = b.handle("PUT", "/api/config", Some("text/plain"), b"{}");
        assert_eq!(r.status, 415);
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), before);
    }

    #[test]
    fn switching_profiles_keeps_both_setups() {
        let (b, cfg) = fixture("camless-gui-profiles");
        let original = Config::load(&cfg).unwrap();
        assert_eq!(call(&b, "POST", "/api/profiles/switch", json!({ "name": "Mine" })).0, 409, "the setup must be saved first");
        assert_eq!(call(&b, "POST", "/api/profiles/save-current", json!({ "name": "Mine" })).0, 200);
        assert_eq!(call(&b, "POST", "/api/profiles/create", json!({ "name": "Empty", "copy": false })).0, 200);
        assert_eq!(call(&b, "POST", "/api/profiles/switch", json!({ "name": "Empty" })).0, 200);
        let running = Config::load(&cfg).unwrap();
        assert_eq!(running.profile.as_deref(), Some("Empty"));
        assert!(running.setup().is_empty());

        assert_eq!(call(&b, "POST", "/api/profiles/switch", json!({ "name": "Mine" })).0, 200);
        assert_eq!(call(&b, "POST", "/api/profiles/rename", json!({ "from": "Mine", "to": "Mine v2" })).0, 200);
        let back = Config::load(&cfg).unwrap();
        assert_eq!(back.profile.as_deref(), Some("Mine v2"));
        assert_eq!(back.setup(), original.setup());
        assert_eq!(config::list_profiles(&cfg), vec!["Empty", "Mine v2"]);
        assert_eq!(call(&b, "POST", "/api/profiles/delete", json!({ "name": "Mine v2" })).0, 409, "the running profile must stay");
        assert_eq!(call(&b, "POST", "/api/profiles/delete", json!({ "name": "MINE V2" })).0, 409, "under any case");
        assert_eq!(call(&b, "POST", "/api/profiles/delete", json!({ "name": "Empty" })).0, 200);
        let (_, state) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(state["profiles"][0]["name"], "Mine v2");
    }

    #[test]
    fn an_imported_file_becomes_a_profile() {
        let (b, cfg) = fixture("camless-gui-import");
        let before = std::fs::read_to_string(&cfg).unwrap();
        let text = std::fs::read_to_string(&cfg).unwrap();
        let (code, reply) = call(&b, "POST", "/api/import/file", json!({ "name": "camless.toml", "text": text }));
        assert_eq!(code, 200, "{reply}");
        assert_eq!(reply["name"], "camless");
        assert_eq!(config::load_profile(&cfg, "camless").unwrap(), Config::load(&cfg).unwrap().setup());
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), before, "nothing running changes");
        let (code, _) = call(&b, "POST", "/api/import/file", json!({ "name": "x", "text": "interval_ms = 1000\n" }));
        assert_eq!(code, 409);
    }

    #[test]
    fn the_sandbox_touches_nothing_outside_the_config() {
        let (b, _) = fixture("camless-gui-sandbox");
        for path in ["/api/capture/start", "/api/capture/stop", "/api/capture/memory", "/api/capture/test",
            "/api/lcd/z3-web/preview", "/api/lcd/z3-web/live", "/api/lcd/z3-web/stop"] {
            assert_eq!(call(&b, "POST", path, json!({})).0, 409);
        }
        for action in ["start", "stop", "restart"] {
            assert_eq!(call(&b, "POST", &format!("/api/service/{action}"), json!({})).0, 409);
        }
        assert_eq!(call(&b, "GET", "/api/state", Value::Null).1["service_busy"], Value::Null);
        assert_eq!(call(&b, "POST", "/api/open-folder", json!({})).0, 409);
        assert_eq!(call(&b, "POST", "/api/report/issue", json!({})).0, 409);
        assert_eq!(call(&b, "POST", "/api/import/cam", json!({})).0, 409);
        assert_eq!(call(&b, "POST", "/api/update/check", json!({})).0, 409);
        assert_eq!(call(&b, "POST", "/api/update/install", json!({})).0, 409);
        assert_eq!(call(&b, "POST", "/api/update/notes", json!({})).0, 409);
        assert_eq!(call(&b, "POST", "/api/report", json!({})).0, 409);
        assert_eq!(call(&b, "POST", "/api/board/scan", json!({ "device": "motherboard-nct6798d" })).0, 409);
        assert_eq!(call(&b, "PUT", "/api/autostart", json!({ "on": true })).1["autostart"], true);
        assert_eq!(call(&b, "GET", "/api/state", Value::Null).1["autostart"], true);
        assert_eq!(call(&b, "POST", "/api/admin-task", json!({ "on": true })).0, 200);
        let (_, state) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!((&state["admin_task"], &state["admin_task_busy"]), (&json!(true), &json!(false)));
    }

    #[test]
    fn follow_service_rejects_unc_and_external_paths() {
        let base = std::env::temp_dir().join("camless-follow-test");
        let app_dir = base.join("config").join("camless");
        let exe_dir = base.join("bin");
        let default = app_dir.join("camless.toml");
        let allowed = vec![app_dir.clone(), exe_dir.clone()];

        let ok_default = default.to_string_lossy().into_owned();
        let ok_custom = app_dir.join("alt.toml").to_string_lossy().into_owned();
        let ok_portable = exe_dir.join("camless.toml").to_string_lossy().into_owned();
        assert_eq!(safe_service_config_path_in(&ok_default, &default, &allowed), Some(default.clone()));
        assert_eq!(safe_service_config_path_in(&ok_custom, &default, &allowed), Some(app_dir.join("alt.toml")));
        assert_eq!(safe_service_config_path_in(&ok_portable, &default, &allowed), Some(exe_dir.join("camless.toml")));

        let sibling = base.join("config").join("camless-evil").join("camless.toml").to_string_lossy().into_owned();
        let external = base.join("outside").join("camless.toml").to_string_lossy().into_owned();
        let traversal = format!("{}/../../outside/camless.toml", app_dir.display());
        let trailing_dotdot = format!("{}/..", app_dir.display());
        let quoted = app_dir.join("\"evil\".toml").to_string_lossy().into_owned();
        let newline = app_dir.join("evil\n.toml").to_string_lossy().into_owned();
        for bad in [
            "",
            "camless.toml",
            r"\\attacker\share\camless.toml",
            "//attacker/share/camless.toml",
            r"\\?\C:\camless\camless.toml",
            &sibling,
            &external,
            &traversal,
            &trailing_dotdot,
            &quoted,
            &newline,
        ] {
            assert_eq!(safe_service_config_path_in(bad, &default, &allowed), None, "should reject {bad:?}");
        }
        #[cfg(not(windows))]
        {
            let backslash_sibling = format!(r"{}\evil.toml", app_dir.display());
            assert_eq!(safe_service_config_path_in(&backslash_sibling, &default, &allowed), None);
        }
    }

    #[test]
    fn state_cache_invalidates_after_config_and_profile_edits() {
        let (b, cfg) = fixture("camless-gui-cache");
        // First state call populates the disk cache.
        let (code, state0) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(code, 200);
        assert_eq!(state0["config"]["interval_ms"], 1000);
        assert!(b.lock().disk_cache.is_some());

        // PUT /api/config invalidates the cache immediately even within the same mtime tick.
        let mut updated = state0["config"].clone();
        updated["interval_ms"] = json!(500);
        assert_eq!(call(&b, "PUT", "/api/config", updated).0, 200);
        assert!(b.lock().disk_cache.is_none());
        let (_, state1) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(state1["config"]["interval_ms"], 500);

        // Profile mutations invalidate the cache immediately too.
        assert_eq!(call(&b, "POST", "/api/profiles/save-current", json!({ "name": "Base" })).0, 200);
        let (_, state2) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(state2["config"]["profile"], "Base");
        assert_eq!(state2["profiles"].as_array().unwrap().len(), 1);

        assert_eq!(call(&b, "POST", "/api/profiles/create", json!({ "name": "Quiet", "copy": false })).0, 200);
        let (_, state3) = call(&b, "GET", "/api/state", Value::Null);
        let names = |s: &Value| s["profiles"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(&state3), vec!["Base", "Quiet"]);

        assert_eq!(call(&b, "POST", "/api/profiles/switch", json!({ "name": "Quiet" })).0, 200);
        let (_, state4) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(state4["config"]["profile"], "Quiet");

        assert_eq!(call(&b, "POST", "/api/profiles/rename", json!({ "from": "Base", "to": "Default" })).0, 200);
        let (_, state5) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(names(&state5), vec!["Default", "Quiet"]);

        assert_eq!(call(&b, "POST", "/api/profiles/delete", json!({ "name": "Default" })).0, 200);
        let (_, state6) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(names(&state6), vec!["Quiet"]);

        let demo_text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/demo.toml")).unwrap();
        assert_eq!(call(&b, "POST", "/api/import/file", json!({ "name": "Extra.toml", "text": demo_text })).0, 200);
        let (_, state7) = call(&b, "GET", "/api/state", Value::Null);
        assert_eq!(names(&state7), vec!["Extra", "Quiet"]);
        let _ = std::fs::remove_dir_all(cfg.parent().unwrap());
    }

    #[test]
    fn cache_control_caches_embedded_assets_and_game_art_only() {
        let (embedded, _) = fixture("camless-gui-cc-embedded");
        assert_eq!(embedded.cache_control("/", 200), "private, max-age=3600");
        assert_eq!(embedded.cache_control("/app.js?v=1", 200), "private, max-age=3600");
        assert_eq!(embedded.cache_control("/api/game-art?steam=730", 200), "private, max-age=3600");
        assert_eq!(embedded.cache_control("/api/game-art?steam=730", 404), "no-store");
        assert_eq!(embedded.cache_control("/api/state", 200), "no-store");
        assert_eq!(embedded.cache_control("/api/history?span=600", 200), "no-store");

        let dir = std::env::temp_dir().join("camless-gui-cc-dev");
        let dev = Backend::new(Options { config: Some(dir.join("camless.toml")), ui_dir: Some(dir), sandbox: true }, None);
        assert_eq!(dev.cache_control("/app.js", 200), "no-store");
        assert_eq!(dev.cache_control("/api/game-art?steam=730", 200), "private, max-age=3600");
    }
}
