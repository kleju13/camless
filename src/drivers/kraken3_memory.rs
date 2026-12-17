//! Read only the Z3 LCD info and slot table. See docs/protocol.md, #62.
//! Keep all requests here fixed. Neither API accepts arbitrary HID bytes.
use anyhow::{ensure, Result};
use camless_core::status::{Z3Memory, Z3Sample, Z3Slot};

pub(super) fn snapshot(mut query: impl FnMut(&[u8]) -> Result<Vec<u8>>) -> Result<Z3Sample> {
    let info = query(&[0x30, 1])?;
    ensure!(
        info.len() == 64
            && info[0..2] == [0x31, 1]
            && super::kraken_elite_v2::parse_lcd_size(&info) == Some((320, 320))
            && info[19] == 16,
        "unexpected Z3 LCD geometry"
    );
    ensure!(info[29] == 0, "LCD busy");
    ensure!(
        info[2..14].iter().any(|b| *b != 0),
        "missing device identifier"
    );
    let mut memory = Z3Memory {
        firmware: [5, 11, 0],
        usable_kib: u32::from_le_bytes(info[15..19].try_into().unwrap()),
        max_flash_size: u16::from_le_bytes([info[27], info[28]]),
        slots: [None; 16],
    };
    ensure!(memory.usable_kib > 0, "missing LCD memory size");
    for (i, slot) in memory.slots.iter_mut().enumerate() {
        let r = query(&[0x30, 4, i as u8])?;
        ensure!(
            r.len() == 64 && r[..2] == [0x31, 4] && r[2..14] == info[2..14] && r[14] == i as u8,
            "unexpected reply to LCD slot {i}"
        );
        if r[15..23].iter().all(|&b| b == 0) {
            continue;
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
            entry.size_kib > 0
                && u32::from(entry.start_kib) + u32::from(entry.size_kib) <= memory.usable_kib,
            "invalid LCD slot {i}"
        );
        *slot = Some(entry);
    }
    use sha2::Digest;
    Ok(Z3Sample {
        device_hash: sha2::Sha256::digest(&info[2..14]).into(),
        memory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Z63 captures in liquidctl/collected-device-data. Omit the device ID.
    fn reply(command: &[u8]) -> Vec<u8> {
        let mut r = vec![0; 64];
        r[0] = 0x31;
        r[1] = command[1];
        r[2..14].fill(42);
        match command {
            [0x30, 1] => {
                r[14..29].copy_from_slice(&[4, 0, 95, 0, 0, 16, 64, 1, 64, 1, 50, 1, 0, 255, 0])
            }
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
        for len in 0..64 {
            assert!(snapshot(|cmd| Ok(reply(cmd)[..len].to_vec())).is_err());
            assert!(snapshot(|cmd| Ok(if cmd.len() == 3 {
                reply(cmd)[..len].to_vec()
            } else {
                reply(cmd)
            }))
            .is_err());
        }
    }
}
