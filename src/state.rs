//! Where the service keeps what it writes: the history, the game sessions and the
//! marker for the GPU fans it has taken.
//!
//! That is the config's folder, except for the installed service on Windows while it
//! runs as administrator: there it is `data` in camless's own folder in Program
//! Files, which only administrators write. In a folder of the user's, any program
//! they run could put a link in place of `history`, and the service would write,
//! with administrator rights, wherever the link leads.

use crate::{games, history};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// A file larger than this is not the service's own.
const LARGEST: u64 = 64 << 20;
/// Total bytes brought over from the user's folder in one migration.
const MAX_TOTAL: u64 = 64 << 20;

/// Settles the folder for the service that runs the config at `config`. Without a
/// call, [`dir`] goes by the default config.
pub fn init(config: &Path) -> &'static Path {
    DIR.get_or_init(|| resolve(config))
}

pub fn dir() -> &'static Path {
    init(&camless_core::config::default_path())
}

fn resolve(config: &Path) -> PathBuf {
    let beside = config.parent().map(Path::to_path_buf).unwrap_or_default();
    own().map_or(beside, Path::to_path_buf)
}

/// The installed service's folder for its files, while it runs as administrator.
pub fn own() -> Option<&'static Path> {
    static OWN: OnceLock<Option<PathBuf>> = OnceLock::new();
    OWN.get_or_init(|| own_folder().map(|folder| folder.join("data"))).as_deref()
}

/// The folder camless.exe is in, when that is in Program Files and the service has
/// administrator rights. Windows names Program Files in a part of the registry that
/// takes those rights to change; `%ProgramFiles%` is whatever the user's programs set.
#[cfg(windows)]
fn own_folder() -> Option<PathBuf> {
    if !crate::web::is_elevated() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let program_files = crate::sensors::reg_string(r"SOFTWARE\Microsoft\Windows\CurrentVersion", "ProgramFilesDir")?;
    camless_core::config::is_inside(&exe, Path::new(&program_files)).then(|| exe.parent().map(Path::to_path_buf))?
}

#[cfg(not(windows))]
fn own_folder() -> Option<PathBuf> {
    None
}

/// Brings the history kept beside the config at `config` to [`dir`], once: what the
/// service wrote before it had a folder of its own, or while it ran without
/// administrator rights. The old files stay where they are.
pub fn bring_history_over(config: &Path) {
    let Some(beside) = config.parent() else { return };
    if beside != dir() {
        bring_over(&beside.join("history"), &dir().join("history"));
    }
}

fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_day_file(name: &str) -> Option<i64> {
    let stem = name.strip_suffix(".csv")?;
    let mut parts = stem.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let (y, m, d): (i64, u32, u32) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let max_d = match m {
        2 => if leap { 29 } else { 28 },
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (1..=max_d).contains(&d).then(|| days_from_civil(y, m, d))
}

fn day_in_window(name: &str, today: i64) -> bool {
    parse_day_file(name).is_some_and(|day| (today - history::KEEP_DAYS..=today).contains(&day))
}

fn open_plain_file(path: &Path) -> anyhow::Result<std::fs::File> {
    #[cfg(windows)]
    {
        camless_core::config::open_plain_local_file(path)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        Ok(std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?)
    }
    #[cfg(not(any(windows, unix)))]
    {
        Ok(std::fs::File::open(path)?)
    }
}

/// Only the service's own files, and of each only the lines that are its own. `from`
/// is a folder of the user's, and this may run as administrator: a link there could
/// name a file the user may not read, and a copy of it would land where they may.
fn bring_over(from: &Path, to: &Path) {
    let today = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| (d.as_secs() / 86_400) as i64);
    bring_over_with_limit(from, to, today, MAX_TOTAL);
}

fn bring_over_with_limit(from: &Path, to: &Path, today: i64, max_total: u64) {
    use std::io::Read;
    if to.exists() {
        return;
    }
    if camless_core::config::check_no_link_ancestors(from).is_err() {
        return;
    }
    let Ok(from_meta) = std::fs::symlink_metadata(from) else { return };
    if is_reparse_or_symlink(&from_meta) || !from_meta.file_type().is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(from) else { return };
    // Filled beside `to` and renamed at the end: a camless that stops halfway leaves
    // no `to`, and the next one starts again.
    let part = to.with_extension("part");
    let _ = std::fs::remove_dir_all(&part);
    if let Err(e) = std::fs::create_dir_all(&part) {
        eprintln!("history: {} not made, so the old history stays in {}: {e}", part.display(), from.display());
        return;
    }
    let mut candidates: Vec<(String, PathBuf, fn(&str) -> String)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let clean: fn(&str) -> String = match name.as_str() {
                games::FILE => games::clean,
                _ if history::is_day_file(&name) && day_in_window(&name, today) => history::clean,
                _ => return None,
            };
            Some((name, e.path(), clean))
        })
        .collect();
    // Deterministic order: sessions and newest days first if the cap is reached.
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    let mut brought = 0;
    let mut total: u64 = 0;
    for (name, path, clean) in candidates {
        let remaining = max_total.saturating_sub(total);
        if remaining == 0 {
            break;
        }
        let Ok(file) = open_plain_file(&path) else { continue };
        let Ok(meta) = file.metadata() else { continue };
        let cap = LARGEST.min(remaining);
        if is_reparse_or_symlink(&meta) || !meta.file_type().is_file() || meta.len() > cap {
            continue;
        }
        let mut bytes = Vec::new();
        if file.take(cap + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > cap {
            continue;
        }
        let raw_len = bytes.len() as u64;
        let Ok(text) = String::from_utf8(bytes) else { continue };
        let cleaned = clean(&text);
        if cleaned.len() as u64 > remaining {
            continue;
        }
        if std::fs::write(part.join(&name), &cleaned).is_ok() {
            total = total.saturating_add(raw_len.max(cleaned.len() as u64));
            brought += 1;
        }
    }
    if let Err(e) = std::fs::rename(&part, to) {
        eprintln!("history: {} not made, so the old history stays in {}: {e}", to.display(), from.display());
    } else if brought > 0 {
        eprintln!("history: {brought} files brought over from {} to {}", from.display(), to.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_services_own_lines_come_over() {
        let root = std::env::temp_dir().join(format!("camless-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (from, to) = (root.join("old").join("history"), root.join("new").join("history"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("2026-10-20.csv"), "#t,cpu.temp\n1760918400,40,41.5\nroot:x:0:0:secret\n1760918460,,\n1760918520,4").unwrap();
        let session = r#"{"game":"Half-Life","exe":"hl.exe","start":1,"end":2,"played":1,"frames":0}"#;
        std::fs::write(from.join(games::FILE), format!("{session}\nnot json\n")).unwrap();
        std::fs::write(from.join("notes.txt"), "mine").unwrap();
        std::fs::create_dir_all(from.join("2026-10-21.csv")).unwrap();
        // What a camless that stopped halfway left.
        let part = root.join("new").join("history.part");
        std::fs::create_dir_all(&part).unwrap();
        std::fs::write(part.join("2026-10-19.csv"), "#t\n").unwrap();

        let today = days_from_civil(2026, 10, 20);
        bring_over_with_limit(&from, &to, today, MAX_TOTAL);
        assert!(!part.exists() && !to.join("2026-10-19.csv").exists());
        assert_eq!(std::fs::read_to_string(to.join("2026-10-20.csv")).unwrap(), "#t,cpu.temp\n1760918400,40,41.5\n1760918460,,\n1760918520,4\n");
        let sessions = std::fs::read_to_string(to.join(games::FILE)).unwrap();
        assert_eq!(sessions.lines().count(), 1);
        assert!(sessions.contains("Half-Life") && !sessions.contains("not json"), "{sessions}");
        assert!(!to.join("notes.txt").exists() && !to.join("2026-10-21.csv").exists());
        // The old files stay, and a second run leaves what the service has written since.
        assert!(from.join("2026-10-20.csv").exists());
        std::fs::write(to.join("2026-10-20.csv"), "#t\n").unwrap();
        bring_over_with_limit(&from, &to, today, MAX_TOTAL);
        assert_eq!(std::fs::read_to_string(to.join("2026-10-20.csv")).unwrap(), "#t\n");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn bring_over_enforces_day_window_total_cap_and_rejects_links() {
        let root = std::env::temp_dir().join(format!("camless-state-window-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (from, to) = (root.join("old").join("history"), root.join("new").join("history"));
        std::fs::create_dir_all(&from).unwrap();

        let today = days_from_civil(2026, 10, 20);
        // Inside 30-day window: today and today - 30.
        std::fs::write(from.join("2026-10-20.csv"), "#t,cpu.temp\n1,40,40\n").unwrap();
        std::fs::write(from.join("2026-09-20.csv"), "#t,cpu.temp\n1,41,41\n").unwrap();
        // Outside window: too old, extreme years, and future.
        std::fs::write(from.join("2026-09-19.csv"), "#t,cpu.temp\n1,42,42\n").unwrap();
        std::fs::write(from.join("0000-01-01.csv"), "#t,cpu.temp\n1,43,43\n").unwrap();
        std::fs::write(from.join("9999-12-31.csv"), "#t,cpu.temp\n1,44,44\n").unwrap();
        std::fs::write(from.join("2026-10-21.csv"), "#t,cpu.temp\n1,45,45\n").unwrap();

        #[cfg(unix)]
        {
            let secret = root.join("secret.csv");
            std::fs::write(&secret, "#t,cpu.temp\n1,99,99\n").unwrap();
            std::os::unix::fs::symlink(&secret, from.join("2026-10-19.csv")).unwrap();
        }

        bring_over_with_limit(&from, &to, today, MAX_TOTAL);
        assert!(to.join("2026-10-20.csv").exists());
        assert!(to.join("2026-09-20.csv").exists());
        assert!(!to.join("2026-09-19.csv").exists());
        assert!(!to.join("0000-01-01.csv").exists());
        assert!(!to.join("9999-12-31.csv").exists());
        assert!(!to.join("2026-10-21.csv").exists());
        #[cfg(unix)]
        assert!(!to.join("2026-10-19.csv").exists());

        // Total byte cap stops bringing over additional files once exhausted.
        let to_capped = root.join("capped").join("history");
        bring_over_with_limit(&from, &to_capped, today, 25);
        assert!(to_capped.join("2026-10-20.csv").exists());
        assert!(!to_capped.join("2026-09-20.csv").exists());

        // A symlinked source folder is ignored altogether.
        #[cfg(unix)]
        {
            let link_from = root.join("link-history");
            let to_link = root.join("from-link").join("history");
            std::os::unix::fs::symlink(&from, &link_from).unwrap();
            bring_over_with_limit(&link_from, &to_link, today, MAX_TOTAL);
            assert!(!to_link.exists());
        }

        // A junction in an ancestor above the immediate parent is also rejected on Windows.
        #[cfg(windows)]
        {
            let real_grandparent = root.join("real_gp");
            let nested_from = real_grandparent.join("camless").join("history");
            std::fs::create_dir_all(&nested_from).unwrap();
            std::fs::write(nested_from.join("2026-10-20.csv"), "#t,cpu.temp\n1,40,40\n").unwrap();
            let junc = root.join("redirect");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junc)
                .arg(&real_grandparent)
                .status()
                .unwrap();
            assert!(status.success(), "mklink /J failed");
            let to_junc = root.join("from-junc").join("history");
            bring_over_with_limit(&junc.join("camless").join("history"), &to_junc, today, MAX_TOTAL);
            assert!(!to_junc.exists());
            let _ = std::fs::remove_dir(&junc);
        }

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_folder_is_the_configs_without_an_install() {
        // The tests' own exe is not in Program Files, whatever rights it runs with.
        assert_eq!(resolve(Path::new("/etc/camless/camless.toml")), Path::new("/etc/camless"));
    }
}
