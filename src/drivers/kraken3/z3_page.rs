//! Runtime page images on Z3 5.11.0 only. See #62 and docs/protocol.md.
//! The USB capture supplies format 03 and the occupied-slot sequence. For
//! empty slots follow liquidctl and the four Z63 initialization captures.
use super::{elite, hid, lcd_test, Kraken3, Screen, Z3};
use crate::drivers::{kraken3_memory, usb};
use anyhow::{bail, ensure, Context, Result};
use camless_core::status::{Z3Sample, Z3Slot};
use std::time::{Duration, Instant};

const PAGES: u16 = 101;
const BYTES: usize = PAGES as usize * 1024;
// A fast frame used to share 150 ms between HID and both WinUSB transfers.
// Allow USB the remaining full-frame budget without extending individual HID waits.
const FRAME_BUDGET: Duration = Duration::from_millis(450);
const HID_LIMIT: Duration = Duration::from_millis(150);

/// Only the updated preview and live prompts explain that older images can be lost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlotPolicy {
    KeepExisting,
    ReplaceMatching,
}

// Matching metadata does not prove ownership. Only count a slot as ours
// after this open driver has uploaded a frame and checked the result.
#[derive(Default)]
pub(super) struct Slots {
    expected: Option<Z3Sample>,
    interrupted: Option<Box<Interrupted>>,
    owned: u16,
    active: Option<u8>,
    next: u8,
}

// Only after a successful setup ACK. This records the intended allocation,
// never ownership or pixels, and lives only as long as this open driver.
struct Interrupted {
    slot: u8,
    intended: Z3Sample,
}

struct Plan {
    slot: u8,
    offset: u16,
    reuse: bool,
}

impl Interrupted {
    fn plan(&self, before: &Z3Sample) -> Result<Plan> {
        let slot = self.slot;
        let i = usize::from(slot);
        let target = self.intended.memory.slots[i].context("missing interrupted allocation")?;
        let current = before.memory.slots[i];
        // The plan was checked for continuity, bounds and overlap before setup.
        // Require the same device, capacity and every other slot unchanged.
        let mut restored = before.memory.clone();
        restored.slots[i] = Some(target);
        ensure!(
            self.intended.memory == restored,
            "LCD table changed outside camless after interruption at slot {slot}"
        );
        if let Some(s) = current {
            // Only a missing entry or our exact reservation may be unfinished.
            // Status alone never identifies an allocation belonging to us.
            ensure!(
                s == target
                    || (s.asset == target.asset
                        && s.start_kib == target.start_kib
                        && s.size_kib == PAGES
                        && s.status < 2
                        && s.asset_type <= 1
                        && s.graphics <= 1),
                "LCD slot {slot} changed after interruption ({})",
                slot_details(s)
            );
        }
        Ok(Plan {
            slot,
            offset: target.start_kib,
            reuse: current.is_some(),
        })
    }
}

fn slot_details(s: Z3Slot) -> String {
    format!(
        "status {}, asset {}, start {} KiB, size {} KiB, type {}, graphics {}",
        s.status, s.asset, s.start_kib, s.size_kib, s.asset_type, s.graphics
    )
}

fn web_layout(sample: &Z3Sample) -> bool {
    sample
        .memory
        .slots
        .iter()
        .enumerate()
        .all(|(i, s)| s.is_none_or(|entry| entry == layout(i as u8, entry.start_kib)))
}

impl Slots {
    // Replacing a verified slot at the same address changes no allocation.
    // A resume, a new allocation or even one foreign slot needs full scans.
    fn rotating(&self) -> bool {
        self.active.is_some() && self.owned == u16::MAX
    }

    pub(super) fn release(&mut self) {
        self.active = None;
    }

    fn plan(&self, before: &Z3Sample, screen: Screen, policy: SlotPolicy) -> Result<Plan> {
        let m = &before.memory;
        ensure!(m.firmware == [5, 11, 0], "unknown Z3 firmware");
        ensure!(
            screen == self.active.map_or(Screen::Liquid, Screen::Slot),
            "LCD mode changed"
        );
        if let Some(failed) = &self.interrupted {
            ensure!(
                failed.intended.device_hash == before.device_hash,
                "LCD device changed after interruption"
            );
            // A fully empty table (for example after power loss) needs no repair.
            if m.slots.iter().any(Option::is_some) {
                ensure!(
                    screen == Screen::Liquid && policy == SlotPolicy::ReplaceMatching,
                    "Preview on LCD with slot replacement enabled to recover the interrupted image."
                );
                return failed.plan(before);
            }
        }
        if let Some(old) = &self.expected {
            ensure!(
                old.device_hash == before.device_hash && old.memory == *m,
                "LCD table changed outside camless"
            );
        }
        let mut entries: Vec<_> = m
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.map(|s| (i, s)))
            .collect();
        entries.sort_by_key(|(_, s)| s.start_kib);
        let mut end = 0u16;
        for (i, entry) in entries {
            ensure!(
                entry.start_kib == end && entry.status == 2 && entry.size_kib > 0,
                "unexpected LCD layout at slot {i} (expected start {end} KiB and status 2, got {})",
                slot_details(entry)
            );
            end = end.checked_add(entry.size_kib).context("LCD table overflow")?;
        }
        ensure!(u32::from(end) <= m.usable_kib, "LCD memory range invalid");
        // After a restart a whole table of CAM-style web images can remain.
        // Never reclaim from a mixed table. Prefer free slots and replace at
        // most one inactive image, at its original offset, per incoming frame.
        let replace = policy == SlotPolicy::ReplaceMatching && web_layout(before);
        let empty = m.slots.iter().filter(|s| s.is_none()).count();
        let reusable = if replace {
            m.slots.len() - empty
        } else {
            self.owned.count_ones() as usize
        };
        let need = 2usize.saturating_sub(reusable);
        ensure!(empty >= need && u32::from(end) + need as u32 * u32::from(PAGES) <= m.usable_kib,
            "Need two usable LCD slots. Quit CAM, shut down, turn off the power supply for 30 seconds, then start with CAM closed.");
        // Append to the observed, contiguous layout. Never compute the offset
        // from the slot index: slot 0 was at page 909 in the beta.4 sample.
        if u32::from(end) + u32::from(PAGES) <= m.usable_kib {
            if let Some(i) = m.slots.iter().position(Option::is_none) {
                return Ok(Plan {
                    slot: i as u8,
                    offset: end,
                    reuse: false,
                });
            }
        }
        for i in 0..16 {
            let slot = (self.next + i) % 16;
            if (replace || self.owned & (1 << slot) != 0) && Some(slot) != self.active {
                let Some(entry) = m.slots[slot as usize] else { continue };
                ensure!(entry == layout(slot, entry.start_kib), "unexpected camless slot");
                return Ok(Plan {
                    slot,
                    offset: entry.start_kib,
                    reuse: true,
                });
            }
        }
        bail!("no inactive camless slot")
    }

    fn submit(&mut self, io: &mut impl Transport, payload: Vec<u8>, policy: SlotPolicy) -> Result<()> {
        ensure!(payload.len() == BYTES, "wrong Z3 image size");
        let rotating = self.rotating();
        let mut before = if rotating {
            self.expected.clone().context("missing verified LCD layout")?
        } else {
            io.table().context("read LCD slots")?
        };
        let plan = self.plan(&before, io.screen(None)?, policy)?;
        let n = plan.slot;
        if rotating {
            ensure!(plan.reuse, "expected a reusable LCD slot");
        }
        // A full scan can take ~80 ms. Recheck a pre-existing target just
        // before clearing it, even when it was first in that scan.
        if rotating || self.interrupted.is_some() || (plan.reuse && self.owned & (1 << n) == 0) {
            io.verify_slot(&before, n, true).context("check target slot")?;
        }
        // A partial transaction invalidates our evidence of ownership.
        let owned = self.owned;
        *self = Self::default();
        prepare(io, &plan).with_context(|| format!("Z3 slot {n}"))?;
        before.memory.slots[n as usize] = Some(layout(n, plan.offset));
        if let Err(e) = transfer(io, n, payload) {
            io.cancel();
            if policy == SlotPolicy::ReplaceMatching && web_layout(&before) {
                self.interrupted = Some(Box::new(Interrupted {
                    slot: n,
                    intended: before,
                }));
            }
            return Err(e).with_context(|| format!("Z3 slot {n}"));
        }
        io.screen(Some(Screen::Slot(n)))
            .with_context(|| format!("Z3 slot {n}"))?;
        if rotating {
            io.verify_slot(&before, n, false).context("verify uploaded slot")?;
        } else {
            let after = io.table().context("verify LCD slots")?;
            ensure!(
                before.device_hash == after.device_hash && before.memory == after.memory,
                "unexpected LCD table after upload"
            );
        }
        self.expected = Some(before);
        self.owned = owned | (1 << n);
        self.active = Some(n);
        self.next = (n + 1) % 16;
        Ok(())
    }
}

fn layout(n: u8, start_kib: u16) -> Z3Slot {
    Z3Slot {
        asset: n + 1,
        status: 2,
        start_kib,
        size_kib: PAGES,
        asset_type: 1,
        graphics: 1,
    }
}

trait Transport {
    fn table(&self) -> Result<Z3Sample>;
    fn verify_slot(&self, expected: &Z3Sample, index: u8, before: bool) -> Result<()>;
    fn screen(&self, select: Option<Screen>) -> Result<Screen>;
    fn command(&self, cmd: &[u8]) -> Result<Vec<u8>>;
    fn bulk(&self, data: Vec<u8>) -> Result<usize>;
    fn cancel(&self);
}

fn ack(io: &impl Transport, cmd: &[u8]) -> Result<()> {
    let reply = io
        .command(cmd)
        .with_context(|| format!("LCD {:02x} {:02x}", cmd[0], cmd[1]))?;
    ensure!(
        reply.starts_with(&[cmd[0] + 1, cmd[1]]) && reply.len() >= 15,
        "invalid LCD reply"
    );
    ensure!(
        reply[14] == 1,
        "LCD {:02x} {:02x} status {:02x}",
        cmd[0],
        cmd[1],
        reply[14]
    );
    Ok(())
}

fn prepare(io: &impl Transport, plan: &Plan) -> Result<()> {
    let n = plan.slot;
    let [lo, hi] = plan.offset.to_le_bytes();
    if plan.reuse {
        ack(io, &[0x32, 2, n])?;
    }
    ack(io, &[0x32, 2, n])?;
    ack(io, &[0x32, 1, n, n + 1, lo, hi, PAGES as u8, 0, 1])
}

fn transfer(io: &impl Transport, n: u8, payload: Vec<u8>) -> Result<()> {
    ack(io, &[0x36, 1, n, 0])?;
    let header = elite::lcd_bulk_header(3, BYTES as u32);
    ensure!(io.bulk(header).context("USB header")? == 20, "short Z3 header");
    ensure!(io.bulk(payload).context("USB image")? == BYTES, "short Z3 image");
    ack(io, &[0x36, 2])
}

struct DeviceIo<'a> {
    hid: &'a hidapi::HidDevice,
    usb: &'a nusb::Interface,
    end: Instant,
}

impl Transport for DeviceIo<'_> {
    fn table(&self) -> Result<Z3Sample> {
        kraken3_memory::snapshot(|cmd| self.command(cmd))
    }
    fn verify_slot(&self, expected: &Z3Sample, index: u8, before: bool) -> Result<()> {
        kraken3_memory::verify_slot(expected, index, before, |cmd| self.command(cmd))
    }
    fn screen(&self, select: Option<Screen>) -> Result<Screen> {
        lcd_test::screen_until(self.hid, select, self.end.min(Instant::now() + HID_LIMIT))
    }
    fn command(&self, cmd: &[u8]) -> Result<Vec<u8>> {
        lcd_test::exchange(self.hid, cmd, self.end.min(Instant::now() + HID_LIMIT))
    }
    fn bulk(&self, data: Vec<u8>) -> Result<usize> {
        ensure!(Instant::now() < self.end, "Z3 transfer deadline passed");
        let transfer = self.usb.bulk_out(elite::LCD_BULK_ENDPOINT, data);
        let left = self.end.saturating_duration_since(Instant::now());
        let result = usb::wait(transfer, left)
            .with_context(|| format!("Z3 transfer timed out ({} ms left when queued)", left.as_millis()))?;
        Ok(result.into_result().context("Z3 transfer failed")?.actual_length())
    }
    fn cancel(&self) {
        // CAM's cancel, once, only if a transfer could be open.
        let _ = hid::write(self.hid, &[0x36, 3]);
    }
}

impl Kraken3 {
    pub(super) fn upload_z3_page(&mut self, payload: Vec<u8>, policy: SlotPolicy) -> Result<()> {
        let end = Instant::now() + FRAME_BUDGET;
        if self.usb.is_none() {
            let mut candidates = nusb::list_devices()
                .context("cannot list USB devices")?
                .filter(|d| d.vendor_id() == Z3.vid && d.product_id() == Z3.pid);
            let found = candidates.next().context("Z3 not found")?;
            ensure!(candidates.next().is_none(), "connect only one Z3");
            let dev = found.open().context("cannot open the Z3 USB device")?;
            self.usb = Some(dev.claim_interface(0).context("cannot claim Z3 interface 0")?);
        }
        self.testing_lcd = true;
        let mut io = DeviceIo {
            hid: &self.hid,
            usb: self.usb.as_ref().unwrap(),
            end,
        };
        self.z3_slots.submit(&mut io, payload, policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camless_core::status::Z3Memory;
    use std::cell::{Cell, RefCell};
    use SlotPolicy::{KeepExisting, ReplaceMatching};

    struct Sim {
        table: RefCell<Z3Sample>,
        screen: Cell<Screen>,
        calls: RefCell<Vec<Vec<u8>>>,
        scans: Cell<usize>,
        checks: RefCell<Vec<(u8, bool)>>,
        changed_target: bool,
        bad: Option<(u8, u8)>,
        short: usize,
        timeout: usize,
        drop_setup: bool,
    }
    impl Sim {
        fn new() -> Self {
            Self {
                table: RefCell::new(Z3Sample {
                    device_hash: [2; 32],
                    memory: Z3Memory {
                        firmware: [5, 11, 0],
                        usable_kib: 24320,
                        max_flash_size: 255,
                        slots: [None; 16],
                    },
                }),
                screen: Cell::new(Screen::Liquid),
                calls: RefCell::default(),
                scans: Cell::new(0),
                checks: RefCell::default(),
                changed_target: false,
                bad: None,
                short: 0,
                timeout: 0,
                drop_setup: false,
            }
        }
        fn after_restart() -> Self {
            let io = Self::new();
            // #62, beta.4. The table after CAM has no slot index to address mapping.
            let offsets = [
                909, 1010, 1111, 1212, 1313, 1414, 0, 101, 202, 1515, 303, 404, 505, 606, 707, 808,
            ];
            for (i, start) in offsets.into_iter().enumerate() {
                io.table.borrow_mut().memory.slots[i] = Some(layout(i as u8, start));
            }
            io
        }
        fn record(&self, c: &[u8]) {
            self.calls.borrow_mut().push(c.to_vec());
        }
    }
    impl Transport for Sim {
        fn table(&self) -> Result<Z3Sample> {
            self.scans.set(self.scans.get() + 1);
            Ok(self.table.borrow().clone())
        }
        fn verify_slot(&self, expected: &Z3Sample, n: u8, before: bool) -> Result<()> {
            self.checks.borrow_mut().push((n, before));
            if self.changed_target {
                self.table.borrow_mut().memory.slots[n as usize] = None;
            }
            let table = self.table.borrow();
            let i = usize::from(n);
            ensure!(
                table.device_hash == expected.device_hash && table.memory.slots[i] == expected.memory.slots[i],
                "slot mismatch"
            );
            Ok(())
        }
        fn screen(&self, select: Option<Screen>) -> Result<Screen> {
            if let Some(Screen::Slot(n)) = select {
                self.record(&[0x38, 1, 4, n]);
                self.screen.set(Screen::Slot(n));
            }
            Ok(self.screen.get())
        }
        fn command(&self, cmd: &[u8]) -> Result<Vec<u8>> {
            self.record(cmd);
            // No other commands (in particular 32 04 and 32 05) in this path.
            match *cmd {
                [0x32, 2, n] => {
                    assert_ne!(self.screen.get(), Screen::Slot(n));
                    self.table.borrow_mut().memory.slots[n as usize] = None;
                }
                [0x32, 1, n, asset, lo, hi, 0x65, 0, 1] => {
                    assert_eq!(asset, n + 1);
                    if !self.drop_setup {
                        self.table.borrow_mut().memory.slots[n as usize] =
                            Some(layout(n, u16::from_le_bytes([lo, hi])));
                    }
                }
                [0x36, 1, _, 0] | [0x36, 2] => (),
                _ => panic!("unexpected LCD command {cmd:?}"),
            }
            let mut r = vec![0; 64];
            r[..2].copy_from_slice(&[cmd[0] + 1, cmd[1]]);
            r[14] = if self.bad == Some((cmd[0], cmd[1])) { 9 } else { 1 };
            Ok(r)
        }
        fn bulk(&self, data: Vec<u8>) -> Result<usize> {
            if data.len() == 20 {
                assert_eq!(&data[12..], &[3, 0, 0, 0, 0, 0x94, 1, 0]);
            } else {
                assert_eq!(data.len(), 103424);
            }
            self.record(&data.len().to_le_bytes());
            ensure!(data.len() != self.timeout, "Z3 transfer timed out");
            Ok(data.len() - usize::from(data.len() == self.short))
        }
        fn cancel(&self) {
            self.record(&[0x36, 3]);
        }
    }

    // Reproduce #62 on the fast path. Slot 4 is at 1313 KiB, not 4 * 101.
    // The owner saw a timeout but we have no readback of that slot.
    fn interrupted_frame(timeout: usize, missing: bool) -> (Sim, Slots) {
        let mut io = Sim::after_restart();
        let mut slots = Slots::default();
        for _ in 0..20 {
            slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).unwrap();
        }
        assert!(slots.rotating());
        io.timeout = timeout;
        io.calls.borrow_mut().clear();
        let err = slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("slot 4") && msg.contains("timed out"), "{msg}");
        assert!(msg.contains(if timeout == 20 { "USB header" } else { "USB image" }));
        assert_eq!(io.screen.get(), Screen::Slot(3));
        assert_eq!(io.calls.borrow().last().unwrap(), &[0x36, 3]);
        assert_eq!(io.calls.borrow().len(), if timeout == 20 { 6 } else { 7 });
        assert_eq!(slots.owned, 0);
        io.table.borrow_mut().memory.slots[4] = if missing {
            None
        } else {
            Some(Z3Slot {
                status: 1,
                graphics: 0,
                ..layout(4, 1313)
            })
        };
        io.screen.set(Screen::Liquid);
        slots.release();
        io.timeout = 0;
        io.calls.borrow_mut().clear();
        io.checks.borrow_mut().clear();
        io.scans.set(0);
        (io, slots)
    }

    #[test]
    fn preview_recovers_a_single_gap_after_a_z3_timeout() {
        check_recovery(BYTES, true);
    }

    #[test]
    fn preview_recovers_an_unfinished_slot_after_a_z3_timeout() {
        check_recovery(20, false);
    }

    fn check_recovery(timeout: usize, missing: bool) {
        let (mut io, mut slots) = interrupted_frame(timeout, missing);
        slots.submit(&mut io, vec![1; BYTES], ReplaceMatching).unwrap();
        assert_eq!(io.scans.get(), 2);
        assert_eq!(*io.checks.borrow(), [(4, true)]);
        let deletes = if missing { 1 } else { 2 };
        assert_eq!(io.calls.borrow()[..deletes], vec![vec![0x32, 2, 4]; deletes]);
        assert_eq!(io.calls.borrow()[deletes], [0x32, 1, 4, 5, 0x21, 5, 101, 0, 1]);
        assert_eq!(io.table.borrow().memory, Sim::after_restart().table.borrow().memory);
        assert_eq!(io.screen.get(), Screen::Slot(4));
        assert_eq!(slots.owned, 1 << 4);
        slots.submit(&mut io, vec![2; BYTES], ReplaceMatching).unwrap();
        assert_eq!(io.screen.get(), Screen::Slot(5));
    }

    #[test]
    fn recovery_needs_the_same_driver_permission_and_liquid_screen() {
        for missing in [false, true] {
            let (mut io, mut slots) = interrupted_frame(BYTES, missing);
            assert!(Slots::default()
                .submit(&mut io, vec![1; BYTES], ReplaceMatching)
                .is_err());
            assert!(slots.submit(&mut io, vec![1; BYTES], KeepExisting).is_err());
            for n in [3, 4] {
                io.screen.set(Screen::Slot(n));
                assert!(slots.submit(&mut io, vec![1; BYTES], ReplaceMatching).is_err());
            }
            assert!(io.calls.borrow().is_empty());
        }
    }

    #[test]
    fn recovery_never_clears_an_unrecognized_or_changed_slot() {
        let (mut io, mut slots) = interrupted_frame(BYTES, false);
        let original = io.table().unwrap();
        for change in 0..10 {
            let mut t = original.clone();
            let s = t.memory.slots[4].as_mut().unwrap();
            match change {
                0 => s.asset += 1,
                1 => s.status = 9,
                2 => s.start_kib -= 1,
                3 => s.size_kib -= 1,
                4 => s.asset_type = 2,
                5 => s.graphics = 2,
                6 => t.device_hash[0] += 1,
                7 => t.memory.usable_kib += 1,
                8 => t.memory.slots[3] = None,
                _ => t.memory.slots[1] = Some(layout(1, 1313)),
            }
            *io.table.borrow_mut() = t;
            let err = slots.submit(&mut io, vec![1; BYTES], ReplaceMatching).unwrap_err();
            assert!(!format!("{err:#}").contains("device_hash"));
            assert!(io.calls.borrow().is_empty(), "change {change}");
        }
        *io.table.borrow_mut() = original;
        io.changed_target = true;
        assert!(slots.submit(&mut io, vec![1; BYTES], ReplaceMatching).is_err());
        assert!(io.calls.borrow().is_empty());
    }

    #[test]
    fn recovery_does_not_keep_retrying_or_claim_an_unverified_frame() {
        let (mut io, mut slots) = interrupted_frame(BYTES, false);
        io.bad = Some((0x32, 2));
        assert!(slots.submit(&mut io, vec![1; BYTES], ReplaceMatching).is_err());
        assert_eq!(*io.calls.borrow(), [vec![0x32, 2, 4]]);
        assert_eq!(slots.owned, 0);

        let (mut io, mut slots) = interrupted_frame(BYTES, true);
        io.drop_setup = true;
        assert!(slots.submit(&mut io, vec![1; BYTES], ReplaceMatching).is_err());
        assert_eq!(slots.owned, 0);
        assert_eq!(io.scans.get(), 2);
    }

    #[test]
    fn no_recovery_permission_from_failed_setup_mixed_images_or_keep_existing() {
        for case in 0..3 {
            let mut io = Sim::new();
            let mut slots = Slots::default();
            io.timeout = BYTES;
            let policy = match case {
                0 => {
                    io.bad = Some((0x32, 1));
                    ReplaceMatching
                }
                1 => {
                    io.table.borrow_mut().memory.slots[0] = Some(Z3Slot {
                        size_kib: 400,
                        ..layout(0, 0)
                    });
                    ReplaceMatching
                }
                _ => KeepExisting,
            };
            assert!(slots.submit(&mut io, vec![0; BYTES], policy).is_err());
            assert!(slots.interrupted.is_none());
            assert_eq!(slots.owned, 0);
        }
    }

    #[test]
    fn empty_table_after_timeout_restarts_with_a_fresh_allocation() {
        let (mut io, mut slots) = interrupted_frame(BYTES, false);
        io.table.borrow_mut().memory.slots.fill(None);
        slots.submit(&mut io, vec![1; BYTES], ReplaceMatching).unwrap();
        assert_eq!(io.calls.borrow()[1], [0x32, 1, 0, 1, 0, 0, 101, 0, 1]);
        assert_eq!(slots.owned, 1);
        assert!(slots.interrupted.is_none());
    }

    #[test]
    fn follows_cam_for_reuse_and_matches_the_empty_slot_capture() {
        let mut io = Sim::new();
        let mut slots = Slots::default();
        for i in 0..2349 {
            io.calls.borrow_mut().clear();
            slots.submit(&mut io, vec![0; BYTES], KeepExisting).unwrap();
            let n = (i % 16) as u8;
            let [lo, hi] = (u16::from(n) * 101).to_le_bytes();
            let mut expected = vec![vec![0x32, 2, n]];
            if i >= 16 {
                expected.push(vec![0x32, 2, n]);
            }
            expected.extend([
                vec![0x32, 1, n, n + 1, lo, hi, 101, 0, 1],
                vec![0x36, 1, n, 0],
                20usize.to_le_bytes().to_vec(),
                103424usize.to_le_bytes().to_vec(),
                vec![0x36, 2],
                vec![0x38, 1, 4, n],
            ]);
            assert_eq!(*io.calls.borrow(), expected);
        }
        assert_eq!(io.scans.get(), 32);
        let checks = io.checks.borrow();
        assert_eq!(checks.len(), 2 * (2349 - 16));
        assert!(checks.chunks_exact(2).all(|c| c[0].1 && !c[1].1 && c[0].0 == c[1].0));
    }

    #[test]
    fn rotation_guards_the_target_and_rescans_after_liquid() {
        let mut io = Sim::new();
        let mut slots = Slots::default();
        for _ in 0..16 {
            slots.submit(&mut io, vec![0; BYTES], KeepExisting).unwrap();
        }
        io.screen.set(Screen::Liquid);
        slots.release();
        slots.submit(&mut io, vec![0; BYTES], KeepExisting).unwrap();
        assert_eq!(io.scans.get(), 34);
        io.calls.borrow_mut().clear();
        io.table.borrow_mut().memory.slots[1] = None;
        assert!(slots.submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        assert!(io.calls.borrow().is_empty());
        io.table.borrow_mut().memory.slots[1] = Some(layout(1, 101));
        io.checks.borrow_mut().clear();
        io.drop_setup = true;
        assert!(slots.submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        assert_eq!(slots.owned, 0);
    }

    #[test]
    fn preserves_nonsequential_foreign_slots_and_checks_identity() {
        let mut io = Sim::new();
        let mut slots = Slots::default();
        for i in 0..14 {
            io.table.borrow_mut().memory.slots[i] = Some(layout(i as u8, ((i + 9) % 14) as u16 * 101));
        }
        let before = io.table().unwrap();
        for i in 0..8 {
            slots.submit(&mut io, vec![0; BYTES], KeepExisting).unwrap();
            assert_eq!(io.screen.get(), Screen::Slot(14 + i % 2));
            assert_eq!(&before.memory.slots[..14], &io.table().unwrap().memory.slots[..14]);
        }
        assert!(io.checks.borrow().is_empty(), "foreign slots require full table scans");
        io.calls.borrow_mut().clear();
        // Another process opening the same device cannot claim existing images.
        io.screen.set(Screen::Liquid);
        assert!(Slots::default().submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        slots.release();
        io.table.borrow_mut().device_hash[0] = 4;
        assert!(slots.submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        assert!(io.calls.borrow().is_empty());
    }

    #[test]
    fn full_z53_table_reuses_one_slot_per_frame_across_preview_live_and_restart() {
        let mut io = Sim::after_restart();
        let original = io.table.borrow().memory.clone();
        let mut slots = Slots::default();
        for n in 0..16u8 {
            if n == 2 {
                io.screen.set(Screen::Liquid);
                slots.release();
            }
            io.calls.borrow_mut().clear();
            slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).unwrap();
            let [lo, hi] = original.slots[n as usize].unwrap().start_kib.to_le_bytes();
            let calls = io.calls.borrow();
            assert_eq!(calls.len(), 8);
            assert_eq!(calls[0], [0x32, 2, n]);
            assert_eq!(calls[1], [0x32, 2, n]);
            assert_eq!(calls[2], [0x32, 1, n, n + 1, lo, hi, 101, 0, 1]);
            assert_eq!(io.screen.get(), Screen::Slot(n));
            assert_eq!(io.table.borrow().memory, original);
            assert_eq!(slots.owned.count_ones(), u32::from(n) + 1);
            assert_eq!(slots.rotating(), n == 15);
        }
        assert_eq!(io.scans.get(), 32);
        assert_eq!(*io.checks.borrow(), (0..16).map(|i| (i, true)).collect::<Vec<_>>());
        slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).unwrap();
        assert_eq!(io.scans.get(), 32, "fast path after verifying every upload");
        assert_eq!(io.screen.get(), Screen::Slot(0));

        io.screen.set(Screen::Liquid);
        io.calls.borrow_mut().clear();
        let mut restarted = Slots::default();
        assert!(restarted.submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        assert!(io.calls.borrow().is_empty());
        restarted.submit(&mut io, vec![0; BYTES], ReplaceMatching).unwrap();
        assert_eq!(restarted.owned, 1);
    }

    #[test]
    fn one_free_slot_is_used_first_and_mixed_tables_are_protected() {
        let mut io = Sim::after_restart();
        io.table.borrow_mut().memory.slots[9] = None; // Last 101 KiB in the capture.
        let mut slots = Slots::default();
        slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).unwrap();
        assert_eq!(io.screen.get(), Screen::Slot(9));
        assert_eq!(io.calls.borrow()[1], [0x32, 1, 9, 10, 0xeb, 5, 101, 0, 1]);
        slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).unwrap();
        assert_eq!(io.screen.get(), Screen::Slot(10));

        for field in 0..6 {
            let mut io = Sim::after_restart();
            let mut table = io.table.borrow_mut();
            let s = table.memory.slots[9].as_mut().unwrap();
            match field {
                0 => s.asset = 7,
                1 => s.status = 1,
                2 => s.start_kib -= 1,
                3 => s.size_kib = 100,
                4 => s.asset_type = 2,
                _ => s.graphics = 2,
            }
            drop(table);
            assert!(Slots::default()
                .submit(&mut io, vec![0; BYTES], ReplaceMatching)
                .is_err());
            assert!(io.calls.borrow().is_empty());
        }
    }

    #[test]
    fn no_replacement_on_active_display_changed_target_or_failed_delete() {
        let mut io = Sim::after_restart();
        let mut slots = Slots::default();
        io.screen.set(Screen::Slot(0));
        assert!(slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).is_err());
        io.screen.set(Screen::Liquid);
        io.changed_target = true;
        assert!(slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).is_err());
        assert!(io.calls.borrow().is_empty());

        let mut io = Sim::after_restart();
        io.bad = Some((0x32, 2));
        assert!(slots.submit(&mut io, vec![0; BYTES], ReplaceMatching).is_err());
        assert_eq!(*io.calls.borrow(), [vec![0x32, 2, 0]]);
        assert_eq!(slots.owned, 0);
    }

    #[test]
    fn no_write_on_ambiguous_layout_active_slot_or_wrong_size() {
        let mut io = Sim::new();
        let mut slots = Slots::default();
        io.table.borrow_mut().memory.slots[2] = Some(layout(2, 0));
        io.table.borrow_mut().memory.slots[9] = Some(layout(9, 99));
        assert!(slots.submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        io.table.borrow_mut().memory.slots[9] = None;
        io.screen.set(Screen::Slot(2));
        assert!(slots.submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        io.screen.set(Screen::Liquid);
        assert!(slots.submit(&mut io, vec![0; BYTES - 1], KeepExisting).is_err());
        io.table.borrow_mut().memory.usable_kib = 302;
        assert!(slots.submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        assert!(io.calls.borrow().is_empty());
    }

    #[test]
    fn bad_status_or_short_bulk_never_advances_to_the_next_step() {
        for (command, count) in [((0x32, 2), 1), ((0x32, 1), 2), ((0x36, 1), 4), ((0x36, 2), 7)] {
            let mut io = Sim::new();
            io.bad = Some(command);
            assert!(Slots::default().submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
            assert_eq!(io.calls.borrow().len(), count);
            assert_eq!(io.screen.get(), Screen::Liquid);
        }
        for short in [20, BYTES] {
            let mut io = Sim::new();
            io.short = short;
            assert!(Slots::default().submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
            assert_eq!(io.calls.borrow().last().unwrap(), &[0x36, 3]);
            assert_eq!(io.screen.get(), Screen::Liquid);
        }
        let mut io = Sim::new();
        io.drop_setup = true;
        let mut book = Slots::default();
        assert!(book.submit(&mut io, vec![0; BYTES], KeepExisting).is_err());
        assert_eq!(book.owned, 0);
    }
}
