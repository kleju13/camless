//! Optional Z3 diagnostic in the Windows beta. Runs in the unelevated desktop
//! process. The service worker owns the entire handover, even with the UI hidden.
use super::{client, running, start, stop, wait};
use crate::{http, task, update};
use anyhow::{bail, ensure, Context, Result};
use camless_core::{config, status::Status};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PYTHON: (&str, &str) = (
    "https://www.python.org/ftp/python/3.14.11/python-3.14.11-embed-amd64.zip",
    "52b9775fe08eb7344068fb2ea161482cd78fdccbbe921603271cd60aaaec5964",
);
const FRIDA: (&str, &str) = (
    "https://files.pythonhosted.org/packages/ab/f2/effa1fb0b1a8c2428e64aa2d5a760058287f0f58bc01a77732f98bca5a8d/frida-17.32.1-cp37-abi3-win_amd64.whl",
    "93ad6ddb85f93373fdd3fc93981c3e8f373e97e4d617968fa1682ab267e9f912",
);
const NO_WINDOW: u32 = 0x08000000;
static CANCEL: AtomicBool = AtomicBool::new(false);
#[derive(Clone, serde::Serialize)]
pub struct Progress {
    message: String,
    can_finish: bool,
}
static INFO: Mutex<Progress> = Mutex::new(Progress { message: String::new(), can_finish: false });

/// The recorder, the memory check and the LCD test. The page itself needs no beta.
pub fn enabled() -> bool {
    env!("CARGO_PKG_VERSION_PRE").starts_with("beta.")
}

// Only the saved page can be shown. No URL, slot or frame comes from this request.
pub fn z3_page(config: &Path, path: &str, confirmation: &str) -> Result<serde_json::Value> {
    let addr = super::api_addr(config).context("Enable the local API first.")?;
    if path != "lcd/z3-web/stop" {
        ensure!(task::elevation() == Some(false), "Run the camless window without administrator rights.");
        ensure!(super::STATE.lock().unwrap_or_else(|e| e.into_inner()).busy.is_none(), "Finish the current service action first.");
        check_device(&addr, config)?;
    }
    let response = client::post_json(&addr, &format!("/v1/{path}"), confirmation)?;
    Ok(serde_json::from_str(&response)?)
}

// Unlike the recorder, this check leaves the service in control throughout.
pub fn test_lcd(config: &Path) -> Result<serde_json::Value> {
    ensure!(task::elevation() == Some(false), "Run the camless window without administrator rights.");
    let addr = super::api_addr(config).context("Enable the local API first.")?;
    {
        let mut state = super::STATE.try_lock().map_err(|_| anyhow::anyhow!("Service busy."))?;
        ensure!(state.busy.is_none(), "Finish the current service action first.");
        state.busy = Some("testing LCD");
    }
    let result = (|| {
        check_device(&addr, config)?;
        let response = client::post_json(&addr, "/v1/lcd/z3-test", r#"{"confirm":true}"#)?;
        Ok(serde_json::from_str(&response)?)
    })();
    super::STATE.lock().unwrap_or_else(|e| e.into_inner()).busy = None;
    result
}

pub fn state() -> Progress {
    INFO.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn progress(text: &str, can_finish: bool) {
    *INFO.lock().unwrap_or_else(|e| e.into_inner()) = Progress { message: text.to_owned(), can_finish };
}

fn info(text: &str) {
    progress(text, false);
}

pub fn begin() {
    CANCEL.store(false, Ordering::Relaxed);
    info("Checking the Kraken and NZXT CAM…");
}

pub fn cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

fn cancelled() -> Result<()> {
    ensure!(!CANCEL.load(Ordering::Relaxed), "Capture cancelled.");
    Ok(())
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn prepare(dir: &Path) -> Result<()> {
    for (url, digest) in [PYTHON, FRIDA] {
        cancelled()?;
        let bytes = http::get(url)?;
        ensure!(update::hex(&update::sha256(&bytes)?) == digest, "Diagnostic download failed its SHA-256 check.");
        cancelled()?;
        let archive = dir.join("runtime.zip");
        fs::write(&archive, bytes)?;
        let result = Command::new(task::system32().join("tar.exe"))
            .creation_flags(NO_WINDOW)
            .current_dir(dir)
            .args(["-xf", "runtime.zip"])
            .status()?;
        ensure!(result.success(), "Windows could not unpack the capture tools.");
        fs::remove_file(archive)?;
    }
    fs::write(dir.join("z3.py"), include_bytes!("../../../tools/capture/z3.py"))?;
    fs::write(dir.join("cam_usb_agent.js"), include_bytes!("../../../tools/capture/cam_usb_agent.js"))?;
    Ok(())
}

// The API going away is not evidence that the daemon has released its USB handles.
pub(super) fn processes() -> Result<(bool, bool)> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        ensure!(snap != INVALID_HANDLE_VALUE, "Windows could not list running apps.");
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut more = Process32FirstW(snap, &mut entry);
        let (mut cam, mut daemon) = (false, false);
        while more != 0 {
            let end = entry.szExeFile.iter().position(|&n| n == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            cam |= name.eq_ignore_ascii_case("NZXT CAM.exe");
            daemon |= name.eq_ignore_ascii_case("camless.exe");
            more = Process32NextW(snap, &mut entry);
        }
        let done = GetLastError() == ERROR_NO_MORE_FILES;
        CloseHandle(snap);
        ensure!(done, "Windows did not finish listing running apps.");
        Ok((cam, daemon))
    }
}

fn check(addr: &str, config: &Path) -> Result<()> {
    check_device(addr, config)?;
    cancelled()
}

pub(super) fn check_device(addr: &str, config: &Path) -> Result<()> {
    ensure!(!processes()?.0, "Quit NZXT CAM from its tray icon first.");
    let status: Status = serde_json::from_str(&client::get(addr, "/v1/status")?)?;
    ensure!(Path::new(&status.config_path) == config && status.config_error.is_none(), "Check your active configuration first.");
    ensure!(!status.header_scan.is_some_and(|s| s.running), "Wait for the fan scan to finish.");
    let mut devices = status.devices.iter().filter(|d| d.id.split('#').next() == Some("kraken-z3"));
    ensure!(devices.next().is_some_and(|d| d.connected) && devices.next().is_none(), "Connect exactly one Kraken Z3 first.");
    ensure!(!matches!(update::state().busy, Some("downloading" | "installing")), "Finish the update first.");
    Ok(())
}

struct Recorder(Child);

impl Drop for Recorder {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn launch_recorder(dir: &Path, cam: &Path) -> Result<Recorder> {
    Ok(Recorder(
        Command::new(dir.join("python.exe")).current_dir(dir).creation_flags(NO_WINDOW).args(["-I", "-B", "z3.py"]).arg(cam).spawn()?,
    ))
}

fn record(dir: &Path, cam: &Path, addr: &str, config: &Path, stopped: &mut bool) -> Result<String> {
    let mut recorder = launch_recorder(dir, cam)?;
    let began = Instant::now();
    while !dir.join("ready").exists() {
        cancelled()?;
        ensure!(
            recorder.0.try_wait()?.is_none() && began.elapsed().as_secs() < 15,
            "Recorder did not start. Check that CAM is fully closed."
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    check(addr, config)?;
    info("Releasing the Kraken…");
    *stopped = true;
    stop(addr)?;
    wait(Duration::from_secs(10), || matches!(processes(), Ok((_, false))))
        .map_err(|_| anyhow::anyhow!("camless.exe is still running."))?;
    cancelled()?;
    ensure!(processes()? == (false, false) && !running(addr), "Another controller started. CAM was not launched.");
    ensure!(recorder.0.try_wait()?.is_none(), "Recorder exited before CAM started.");
    Command::new(cam).current_dir(cam.parent().unwrap()).env_remove("ELECTRON_RUN_AS_NODE").spawn().context("starting NZXT CAM")?;
    let mut seen = false;
    let mut stopping = None;
    loop {
        if let Some(result) = recorder.0.try_wait()? {
            match result.code() {
                Some(0) => break,
                Some(2) => bail!("No Z3 display commands were recorded. No ZIP saved."),
                Some(3) => bail!("No LCD frames were recorded. Enable Web Integration in CAM."),
                Some(4) => bail!("The frames had no nearby transfer commands. No ZIP saved."),
                Some(5) => bail!("Capture limit reached. Try a shorter recording."),
                Some(7) => bail!("Access denied. Start both apps as a normal user."),
                Some(8) => bail!("Saw CAM frames but missed the Kraken's transfer replies. No ZIP saved. Share this message instead."),
                _ => bail!("The recorder failed. No ZIP saved."),
            }
        }
        let elapsed = began.elapsed().as_secs();
        let (active, daemon) = processes()?;
        ensure!(!daemon, "Another camless service started. Recording stopped.");
        seen |= active;
        if CANCEL.load(Ordering::Relaxed) || (!active && seen) || elapsed >= 90 {
            if stopping.is_none() {
                info("Finishing the recording…");
                fs::write(dir.join("stop"), [])?;
                stopping = Some(Instant::now());
            }
            ensure!(stopping.unwrap().elapsed().as_secs() < 10, "The recorder timed out.");
        } else {
            ensure!(seen || elapsed < 30, "NZXT CAM did not start.");
            progress(
                &format!(
                    "Enable Web Integration in CAM for 30 seconds, then quit CAM from the tray. Recording for up to {} more seconds.",
                    90 - elapsed
                ),
                true,
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let folder = config.parent().context("No config folder")?;
    ensure!(folder.is_absolute(), "No local config folder.");
    config::check_no_link_ancestors(&folder.join("capture.zip"))?;
    fs::create_dir_all(folder)?;
    let name = format!("kraken-z3-{}.zip", SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis());
    let mut trace = config::open_plain_local_file(&dir.join("trace.zip"))?;
    ensure!((1..=2_000_000).contains(&trace.metadata()?.len()), "Invalid diagnostic ZIP size.");
    let mut file = fs::File::create_new(folder.join(&name))?;
    std::io::copy(&mut trace, &mut file)?;
    Ok(format!("Saved {name} in the camless config folder. Review cam.jsonl before sharing it."))
}

fn session(addr: &str, config: &Path) -> Result<Option<String>> {
    ensure!(task::elevation() == Some(false), "Run the camless window without administrator rights.");
    let cam = task::program_files().context("Program Files is unavailable")?.join(r"NZXT CAM\NZXT CAM.exe");
    config::check_no_link_ancestors(&cam)?;
    ensure!(cam.is_file(), "NZXT CAM was not found in Program Files.");
    check(addr, config)?;
    let root = std::env::temp_dir();
    ensure!(root.is_absolute(), "No local temp folder.");
    let dir = root.join(format!("camless-z3-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()));
    config::check_no_link_ancestors(&dir)?;
    fs::create_dir(&dir)?;
    let scratch = Scratch(dir);
    progress("Downloading and verifying the recorder. Fan control is still running.", true);
    prepare(&scratch.0)?;
    cancelled()?;
    let mut stopped = false;
    let result = record(&scratch.0, &cam, addr, config, &mut stopped);
    drop(scratch);
    let message = result.unwrap_or_else(|e| format!("{e:#}"));
    let mut note = None;
    if stopped {
        while processes()?.0 {
            info(&format!("{message} Quit NZXT CAM from the tray to resume camless."));
            std::thread::sleep(Duration::from_millis(500));
        }
        info("Restarting camless…");
        let (_, daemon) = processes()?;
        ensure!(!daemon || running(addr), "{message} Another camless process is still running. Check Settings → Service.");
        note = start(addr, config).with_context(|| format!("{message} Restart camless from Settings → Service"))?;
    }
    info(&message);
    Ok(note)
}

pub fn run(addr: &str, config: &Path) -> Result<Option<String>> {
    let result = session(addr, config);
    if let Err(e) = &result {
        info(&format!("{e:#}"));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn can_check_for_cam_without_opening_it() {
        processes().unwrap();
    }

    #[test]
    #[ignore = "downloads the two pinned runtimes on Windows"]
    fn prepare_and_stop_without_a_device() -> Result<()> {
        let path = std::env::temp_dir().join(format!("camless-prepare-test-{}", std::process::id()));
        fs::create_dir(&path)?;
        let dir = Scratch(path);
        prepare(&dir.0)?;
        // A non-existent executable, never launch CAM or stop a service in this test.
        let mut recorder = launch_recorder(&dir.0, &dir.0.join("absent.exe"))?;
        wait(Duration::from_secs(12), || dir.0.join("ready").exists()).expect("recorder ready");
        fs::write(dir.0.join("stop"), [])?;
        assert_eq!(recorder.0.wait()?.code(), Some(2));
        assert!(!dir.0.join("trace.zip").exists());
        Ok(())
    }
}
