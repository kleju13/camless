//! Read only the Z3 LCD info and slot table. See docs/protocol.md, #62.
//! Keep all requests here fixed. Neither API accepts arbitrary HID bytes.
use anyhow::{ensure, Context, Result};
use camless_core::status::{Z3Memory, Z3Sample, Z3Slot};

pub(super) fn snapshot(mut query: impl FnMut(&[u8]) -> Result<Vec<u8>>) -> Result<Z3Sample> {
    let mut sample = info(&mut query)?;
    for i in 0..sample.memory.slots.len() {
        sample.memory.slots[i] = slot(&sample, i, &mut query)?;
    }
    Ok(sample)
}

fn device_hash(report: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(&report[2..14]).into()
}

fn info(mut query: impl FnMut(&[u8]) -> Result<Vec<u8>>) -> Result<Z3Sample> {
    let info = query(&[0x30, 1]).context("LCD info")?;
    ensure!(
        (30..=64).contains(&info.len()),
        "LCD info has {} bytes, expected 30 to 64",
        info.len()
    );
    ensure!(info[..2] == [0x31, 1], "unexpected LCD info header");
    ensure!(info[29] == 0, "LCD busy (flag {})", info[29]);
    ensure!(
        super::kraken_elite_v2::parse_lcd_size(&info) == Some((320, 320)) && info[19] == 16,
        "unexpected LCD geometry ({}x{}, {} slots)",
        u16::from_le_bytes([info[20], info[21]]),
        u16::from_le_bytes([info[22], info[23]]),
        info[19]
    );
    ensure!(info[2..14].iter().any(|b| *b != 0), "missing device identifier");
    let memory = Z3Memory {
        firmware: [5, 11, 0],
        usable_kib: u32::from_le_bytes(info[15..19].try_into().unwrap()),
        max_flash_size: u16::from_le_bytes([info[27], info[28]]),
        slots: [None; 16],
    };
    ensure!(memory.usable_kib > 0, "missing LCD memory size");
    Ok(Z3Sample {
        device_hash: device_hash(&info),
        memory,
    })
}

fn slot(sample: &Z3Sample, i: usize, mut query: impl FnMut(&[u8]) -> Result<Vec<u8>>) -> Result<Option<Z3Slot>> {
    let r = query(&[0x30, 4, i as u8]).with_context(|| format!("LCD slot {i} of 0..15"))?;
    ensure!(
        (23..=64).contains(&r.len()),
        "LCD slot {i} has {} bytes, expected 23 to 64",
        r.len()
    );
    ensure!(r[..2] == [0x31, 4], "unexpected header for LCD slot {i}");
    ensure!(
        device_hash(&r) == sample.device_hash,
        "device identifier mismatch at LCD slot {i}"
    );
    ensure!(r[14] == i as u8, "expected LCD slot {i}, received {}", r[14]);
    if r[15..23].iter().all(|&b| b == 0) {
        return Ok(None);
    }
    let entry = Z3Slot {
        asset: r[15],
        status: r[16],
        start_kib: u16::from_le_bytes([r[17], r[18]]),
        size_kib: u16::from_le_bytes([r[19], r[20]]),
        asset_type: r[21],
        graphics: r[22],
    };
    ensure!(
        entry.size_kib > 0 && u32::from(entry.start_kib) + u32::from(entry.size_kib) <= sample.memory.usable_kib,
        "invalid LCD slot {i} (start {}, size {}, usable {} KiB, asset {}, status {}, type {}, graphics {})",
        entry.start_kib,
        entry.size_kib,
        sample.memory.usable_kib,
        entry.asset,
        entry.status,
        entry.asset_type,
        entry.graphics
    );
    Ok(Some(entry))
}

// Recheck identity, capacity and busy state before replacement. A cancelled
// transfer can leave a hole: confirm it is still empty before filling it.
pub(super) fn verify_slot(
    expected: &Z3Sample,
    index: u8,
    before: bool,
    mut query: impl FnMut(&[u8]) -> Result<Vec<u8>>,
) -> Result<()> {
    let i = usize::from(index);
    ensure!(
        i < expected.memory.slots.len() && (before || expected.memory.slots[i].is_some()),
        "unallocated Z3 image slot"
    );
    if before {
        let current = info(&mut query)?;
        ensure!(
            current.device_hash == expected.device_hash
                && current.memory.usable_kib == expected.memory.usable_kib
                && current.memory.max_flash_size == expected.memory.max_flash_size,
            "LCD identity or capacity changed"
        );
    }
    ensure!(
        slot(expected, i, query)? == expected.memory.slots[i],
        "LCD slot {i} changed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_checks_that_a_gap_is_still_empty_and_requires_an_upload_afterward() {
        let sample = snapshot(|cmd| Ok(reply(cmd))).unwrap();
        verify_slot(&sample, 4, true, |cmd| Ok(reply(cmd))).unwrap();
        assert!(verify_slot(&sample, 4, false, |cmd| Ok(reply(cmd))).is_err());
        assert!(verify_slot(&sample, 16, true, |_| unreachable!()).is_err());
        assert!(verify_slot(&sample, 4, true, |cmd| {
            let mut r = reply(cmd);
            if cmd == [0x30, 4, 4] {
                r[15..23].copy_from_slice(&[5, 2, 0x94, 1, 101, 0, 1, 1]);
            }
            Ok(r)
        })
        .is_err());
    }

    #[test]
    fn targeted_checks_reject_busy_foreign_and_changed_slots() {
        let sample = snapshot(|cmd| Ok(reply(cmd))).unwrap();
        let mut commands = Vec::new();
        for before in [true, false] {
            verify_slot(&sample, 6, before, |cmd| {
                commands.push(cmd.to_vec());
                Ok(reply(cmd))
            })
            .unwrap();
        }
        assert_eq!(commands, [vec![0x30, 1], vec![0x30, 4, 6], vec![0x30, 4, 6]]);
        for (sub, offset) in [(1, 29), (1, 3), (1, 15), (4, 2), (4, 14), (4, 17), (4, 16)] {
            assert!(verify_slot(&sample, 6, sub == 1, |cmd| {
                let mut r = reply(cmd);
                if cmd[1] == sub {
                    r[offset] ^= 1;
                }
                Ok(r)
            })
            .is_err());
        }
    }

    // Z63 captures in liquidctl/collected-device-data. Omit the device ID.
    fn reply(command: &[u8]) -> Vec<u8> {
        let mut r = vec![0; 64];
        r[0] = 0x31;
        r[1] = command[1];
        r[2..14].fill(42);
        match command {
            [0x30, 1] => r[14..29].copy_from_slice(&[4, 0, 95, 0, 0, 16, 64, 1, 64, 1, 50, 1, 0, 255, 0]),
            [0x30, 4, i] if *i < 16 => {
                r[14] = *i;
                if *i == 6 {
                    r[15..23].copy_from_slice(&[7, 2, 0x90, 1, 0x90, 1, 1, 1]);
                }
            }
            _ => panic!("unexpected LCD command"),
        }
        r
    }

    #[test]
    fn only_queries_all_slots_once() {
        let mut commands = Vec::new();
        let m = snapshot(|cmd| {
            commands.push(cmd.to_vec());
            Ok(reply(cmd))
        })
        .unwrap();
        let m = m.memory;
        assert_eq!(commands.len(), 17);
        assert_eq!(commands[0], [0x30, 1]);
        for i in 0..16 {
            assert_eq!(commands[i + 1], [0x30, 4, i as u8]);
            assert_eq!(m.slots[i].is_some(), i == 6);
        }
        assert_eq!((m.usable_kib, m.max_flash_size), (24320, 255));
        assert_eq!(m.slots[6].unwrap().start_kib, 400);
        assert_eq!(m.slots[6].unwrap().size_kib, 400);
    }

    #[test]
    fn busy_or_unknown_lcd_stops_before_slot_queries() {
        for index in [19, 20, 22, 29] {
            let mut r = reply(&[0x30, 1]);
            r[index] = 1;
            assert!(snapshot(|cmd| {
                assert_eq!(cmd, [0x30, 1]);
                Ok(r.clone())
            })
            .is_err());
        }
    }

    #[test]
    fn never_count_missing_or_mismatched_replies_as_empty() {
        for index in [0, 1, 2, 14, 20] {
            let mut n = 0;
            assert!(snapshot(|cmd| {
                n += 1;
                let mut r = reply(cmd);
                if n == 4 {
                    r[index] = 255;
                }
                Ok(r)
            })
            .is_err());
            assert_eq!(n, 4);
        }
        for len in (0..30).chain([65]) {
            assert!(snapshot(|cmd| {
                let mut r = reply(cmd);
                r.resize(len, 0);
                Ok(r)
            })
            .is_err());
        }
        for len in (0..23).chain([65]) {
            assert!(snapshot(|cmd| {
                let mut r = reply(cmd);
                if cmd.len() == 3 {
                    r.resize(len, 0);
                }
                Ok(r)
            })
            .is_err());
        }
    }

    #[test]
    fn accepts_complete_fields_without_hid_padding() {
        let sample = snapshot(|cmd| Ok(reply(cmd)[..if cmd.len() == 3 { 23 } else { 30 }].to_vec())).unwrap();
        assert_eq!(sample.memory.slots.iter().flatten().count(), 1);
        assert_eq!(sample.memory.slots[6].unwrap().size_kib, 400);
    }

    #[test]
    fn mismatches_identify_the_step_without_exposing_the_id() {
        let err = snapshot(|cmd| {
            let mut r = reply(cmd);
            if cmd == [0x30, 4, 7] {
                r[2..14].fill(123);
            }
            Ok(r)
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "device identifier mismatch at LCD slot 7");
    }
}
