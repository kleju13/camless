//! Two user-initiated Z3 slot reads across a full power cut. Only the local
//! baseline contains the device hash. The archive never contains raw reports.
use super::{api_addr, capture, client, task, STATE};
use anyhow::{ensure, Context, Result};
use camless_core::{
    config,
    status::{Z3Memory, Z3Sample},
};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const BASELINE: &str = "kraken-z3-before.json";

pub fn pending(config: &Path) -> bool {
    config.is_absolute()
        && !config::is_unc_or_device_path(config)
        && config.with_file_name(BASELINE).is_file()
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Before,
    After,
    Discard,
}

pub fn check(config: &Path, step: Step) -> Result<Value> {
    ensure!(
        task::elevation() == Some(false),
        "Run the camless window without administrator rights."
    );
    let state = STATE
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Service busy."))?;
    ensure!(
        state.busy.is_none(),
        "Finish the current service action first."
    );
    ensure!(config.is_absolute(), "No local config folder.");
    let folder = config.parent().context("No config folder.")?;
    config::check_no_link_ancestors(&folder.join(BASELINE))?;
    fs::create_dir_all(folder)?;
    if matches!(step, Step::Discard) {
        fs::remove_file(folder.join(BASELINE))?;
        return Ok(json!({}));
    }
    let addr = api_addr(config).context("Enable the local API first.")?;
    capture::check_device(&addr, config)?;
    let result = client::post_json(&addr, "/v1/lcd/z3-memory", "{}")
        .context("Could not read all 16 slots. Check the service version, close CAM and wait five seconds before retrying.")?;
    ensure!(
        !capture::processes()?.0,
        "CAM started during the read. Discard this test and start over."
    );
    save(folder, step, serde_json::from_str(&result)?)
}

fn count(m: &Z3Memory) -> usize {
    m.slots.iter().flatten().count()
}

fn save(folder: &Path, step: Step, current: Z3Sample) -> Result<Value> {
    ensure!(
        current.memory.firmware == [5, 11, 0],
        "Requires Kraken Z3 firmware 5.11.0."
    );
    let path = folder.join(BASELINE);
    let before = match step {
        Step::Before => {
            ensure!(!path.try_exists()?, "A first reading already exists.");
            if count(&current.memory) > 0 {
                let bytes = serde_json::to_vec(&current)?;
                write_new(&path, &bytes)?;
                return Ok(json!({"occupied": count(&current.memory)}));
            }
            // No evidence to compare after a power cycle. Export this observation alone.
            None
        }
        Step::After => {
            let file = config::open_plain_local_file(&path)?;
            ensure!(file.metadata()?.len() < 8192, "Invalid first reading.");
            let first: Z3Sample = serde_json::from_reader(file.take(8192))?;
            ensure!(
                first.device_hash == current.device_hash,
                "Different Kraken. Reconnect the original device."
            );
            ensure!(
                first.memory.firmware == current.memory.firmware
                    && first.memory.usable_kib == current.memory.usable_kib
                    && first.memory.max_flash_size == current.memory.max_flash_size
                    && count(&first.memory) > 0,
                "LCD details changed. Discard the first reading and start over."
            );
            Some(first.memory)
        }
        Step::Discard => anyhow::bail!("unexpected step"),
    };
    let (first, second) = match &before {
        Some(m) => (m, Some(&current.memory)),
        None => (&current.memory, None),
    };
    let matching = second.map(|m| {
        first
            .slots
            .iter()
            .zip(&m.slots)
            .filter(|(a, b)| a.is_some() && a == b)
            .count()
    });
    let summary = json!({
        "occupied_before": count(first),
        "occupied_after": second.map(count),
        "unchanged_occupied_slots": matching,
    });
    let report = json!({
        "version": env!("CARGO_PKG_VERSION"), "device": "1e71:3008",
        "before": first, "after": second, "comparison": summary,
        "scope": "Slot metadata only. Power loss cannot be verified by the app. This does not establish whether flash was written."
    });
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(
        "lcd-memory.json",
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )?;
    serde_json::to_writer_pretty(&mut zip, &report)?;
    let bytes = zip.finish()?.into_inner();
    let name = format!(
        "kraken-z3-memory-{}.zip",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
    );
    write_new(&folder.join(&name), &bytes)?;
    if before.is_some() {
        fs::remove_file(path)
            .with_context(|| format!("Saved {name}. Discard the old first reading."))?;
    }
    Ok(json!({"file": name, "comparison": summary}))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = File::create_new(path)?;
    if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(path);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use camless_core::status::Z3Slot;

    #[test]
    fn two_reads_across_sessions_and_no_device_hash_in_archive() {
        let dir = std::env::temp_dir().join(format!("camless-memory-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut sample = Z3Sample {
            device_hash: [42; 32],
            memory: Z3Memory {
                firmware: [5, 11, 0],
                usable_kib: 24320,
                max_flash_size: 255,
                slots: [None; 16],
            },
        };
        let empty = save(&dir, Step::Before, sample.clone()).unwrap();
        assert_eq!(empty["comparison"]["occupied_before"], 0);
        assert!(empty["comparison"]["occupied_after"].is_null());
        fs::remove_file(dir.join(empty["file"].as_str().unwrap())).unwrap();
        assert!(!dir.join(BASELINE).exists());
        let slot = Some(Z3Slot {
            asset: 1,
            status: 2,
            start_kib: 0,
            size_kib: 101,
            asset_type: 1,
            graphics: 1,
        });
        sample.memory.slots[0] = slot;
        sample.memory.slots[1] = slot;
        assert!(save(&dir, Step::After, sample.clone()).is_err());
        assert_eq!(
            save(&dir, Step::Before, sample.clone()).unwrap()["occupied"],
            2
        );
        assert!(save(&dir, Step::Before, sample.clone()).is_err());
        sample.device_hash[0] = 2;
        assert!(save(&dir, Step::After, sample.clone()).is_err());
        assert!(dir.join(BASELINE).exists());
        sample.device_hash[0] = 42;
        sample.memory.slots[1] = None;
        let result = save(&dir, Step::After, sample).unwrap();
        assert!(!dir.join(BASELINE).exists());
        let mut zip =
            zip::ZipArchive::new(File::open(dir.join(result["file"].as_str().unwrap())).unwrap())
                .unwrap();
        assert_eq!(zip.len(), 1);
        let data: Value = serde_json::from_reader(zip.by_name("lcd-memory.json").unwrap()).unwrap();
        assert_eq!(
            data["comparison"],
            json!({"occupied_before":2,"occupied_after":1,"unchanged_occupied_slots":1})
        );
        assert!(!data.to_string().contains("device_hash"));
        assert!(!data.to_string().contains("42,42"));
        drop(zip);
        fs::remove_dir_all(dir).unwrap();
    }
}
