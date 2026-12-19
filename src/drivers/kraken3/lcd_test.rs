//! Z3 display selection and readback on the existing HID handle. The standalone
//! test only changes modes. Page uploads share the reply reader and mode checks.
use super::{hid, Kraken3, STREAM_REPLY_TIMEOUT};
use anyhow::{bail, ensure, Context, Result};
use hidapi::HidDevice;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen {
    Liquid,
    Slot(u8),
}

const LIQUID: [u8; 4] = [0x38, 1, 2, 0];

impl Drop for Kraken3 {
    fn drop(&mut self) {
        // The daemon normally restores and checks liquid itself. A fan I/O
        // failure can drop the driver before the next timer check.
        if self.testing_lcd {
            let _ = hid::write(&self.hid, &LIQUID);
        }
    }
}

pub(super) fn screen(hid: &HidDevice, select: Option<Screen>) -> Result<Screen> {
    screen_until(hid, select, Instant::now() + STREAM_REPLY_TIMEOUT)
}

pub(super) fn screen_until(hid: &HidDevice, select: Option<Screen>, end: Instant) -> Result<Screen> {
    run(select, |cmd| exchange(hid, cmd, end))
}

pub(super) fn exchange(hid: &HidDevice, cmd: &[u8], end: Instant) -> Result<Vec<u8>> {
    let mut buf = [0; hid::REPORT_LEN];
    // Do not mistake a queued response from a previous switch for a new ACK.
    while hid
        .read_timeout(&mut buf, 0)
        .map_err(|_| anyhow::anyhow!("HID queue read failed"))?
        > 0
    {
        ensure!(Instant::now() < end, "LCD queue did not clear");
    }

    ensure!(Instant::now() < end, "LCD deadline passed");
    hid::write(hid, cmd).map_err(|_| anyhow::anyhow!("LCD command failed"))?;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "LCD response timed out");
        let n = hid
            .read_timeout(&mut buf, left.as_millis().max(1) as i32)
            .map_err(|_| anyhow::anyhow!("LCD read failed"))?;
        ensure!(n > 0, "no LCD reply");
        match super::answer(cmd, &buf[..n]) {
            Some(super::Reply::Done) => return Ok(buf[..n].to_vec()),
            Some(super::Reply::Refused) => bail!("unexpected LCD error report"),
            _ => continue, // Includes 75 01 between 38 01 and 39 01 on the Z53.
        }
    }
}

fn run(select: Option<Screen>, mut exchange: impl FnMut(&[u8]) -> Result<Vec<u8>>) -> Result<Screen> {
    if let Some(target) = select {
        let cmd = match target {
            Screen::Liquid => LIQUID,
            Screen::Slot(n) if n < 16 => [0x38, 1, 4, n],
            _ => bail!("invalid LCD slot"),
        };
        let ack = exchange(&cmd).context("switch LCD")?;
        ensure!(ack.starts_with(&[0x39, 1]) && ack.len() >= 15, "invalid switch reply");
        ensure!(ack[14] == 1, "switch status {:02x}", ack[14]);
    }
    let mode = exchange(&[0x30, 3]).context("read LCD mode")?;
    ensure!(mode.starts_with(&[0x31, 3]) && mode.len() >= 16, "invalid mode reply");
    let actual = match mode[14] {
        2 => Screen::Liquid,
        4 if mode[15] < 16 => Screen::Slot(mode[15]),
        other => bail!("unexpected LCD mode {other:02x}"),
    };
    if let Some(target) = select {
        ensure!(target == actual, "expected {target:?}, read {actual:?}");
    }
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(header: [u8; 2], value: u8, slot: u8) -> Vec<u8> {
        let mut r = vec![0; 64];
        r[..2].copy_from_slice(&header);
        r[14..16].copy_from_slice(&[value, slot]);
        r
    }

    #[test]
    fn only_switches_and_queries_mode() {
        let mut calls = vec![];
        let mut mode = (2, 0);
        let mut exchange = |cmd: &[u8]| {
            calls.push(cmd.to_vec());
            Ok(match cmd {
                [0x38, 1, kind, slot] => {
                    mode = (*kind, *slot);
                    report([0x39, 1], 1, 0)
                }
                [0x30, 3] => report([0x31, 3], mode.0, mode.1),
                _ => panic!("unexpected command"),
            })
        };
        assert_eq!(run(None, &mut exchange).unwrap(), Screen::Liquid);
        for screen in [Screen::Slot(11), Screen::Liquid] {
            assert_eq!(run(Some(screen), &mut exchange).unwrap(), screen);
        }
        assert_eq!(
            calls,
            [
                vec![0x30, 3],
                vec![0x38, 1, 4, 11],
                vec![0x30, 3],
                LIQUID.to_vec(),
                vec![0x30, 3]
            ]
        );
    }

    #[test]
    fn bad_ack_or_mode_is_not_success() {
        for ack in [
            vec![],
            vec![0x39, 1],
            report([0x75, 1], 1, 0),
            report([0x39, 1], 0x11, 0),
        ] {
            assert!(run(Some(Screen::Slot(1)), |cmd| {
                assert_eq!(cmd, [0x38, 1, 4, 1]);
                Ok(ack.clone())
            })
            .is_err());
        }
        for r in [
            vec![],
            report([0x31, 3], 2, 0),
            report([0x31, 3], 4, 3),
            report([0x31, 3], 4, 16),
        ] {
            assert!(run(Some(Screen::Slot(1)), |cmd| {
                Ok(if cmd[0] == 0x38 {
                    report([0x39, 1], 1, 0)
                } else {
                    r.clone()
                })
            })
            .is_err());
        }
        assert!(run(Some(Screen::Slot(16)), |_| unreachable!()).is_err());
    }
}
