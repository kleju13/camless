"""Run without CAM, Frida or hardware: python -B tools/capture/test_z3.py."""
import json
from pathlib import Path
import tempfile
import unittest
import zipfile

from inspect_z3 import read_trace, summarize
from z3 import Trace


class CaptureTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "trace.zip"
        self.trace = Trace()

    def send(self, **payload):
        self.trace.receive(dict(type="send", payload=payload), None)

    def write(self, data, dev="hid:3008&mi_01"):
        self.send(ev="write", dev=dev, data=data, len=len(bytes.fromhex(data)))

    def frame(self):
        for size in (20, 103424):
            self.send(ev="bulk", len=size, pipe=2, data="private", saved="private.png")

    def report(self, prefix):
        data = bytes.fromhex(prefix).ljust(12, b"\0")
        self.send(ev="write", dev="hid:3008", data=data.hex(" "), len=64)

    def reply(self, report, fields="01", size=64, dev="hid:3008", **extra):
        self.send(ev="read", dev=dev, report=report, fields=fields, len=size, **extra)

    def slot_frame(self, show="38 01 04 00"):
        # First slot from #62, including its nonzero start page.
        for cmd in ("32 02 00", "32 02 00", "32 01 00 01 8d 03 65 00 01", "36 01 00"):
            self.report(cmd)
        self.reply("37 01")
        self.frame()
        self.report("36 02")
        self.reply("37 02")
        self.report(show)

    def test_slot_frames_and_explicit_flash_commands_are_distinct(self):
        self.slot_frame()
        self.report("32 04")
        self.report("32 05")
        self.slot_frame("38 01 04 01")
        self.assertEqual(self.trace.export(self.path), 0)
        result = "\n".join(summarize(read_trace(self.path)))
        self.assertIn("Matching Z53 slot sequences: 1. Unmatched: 1.", result)
        self.assertIn("Slot setup (32 01): 2. Slot delete (32 02): 4.", result)
        self.assertIn("Flash splash save (32 04): 1. Flash delete (32 05): 1.", result)
        self.assertIn("Reply 37 02, byte 14 = 01: 2", result)

    def test_incomplete_or_interrupted_frames_stay_unmatched(self):
        self.frame()
        self.slot_frame()
        self.assertEqual(self.trace.export(self.path), 0)
        events = list(read_trace(self.path))
        events.insert(-3, bytes.fromhex("36 03"))
        self.assertIn("Matching Z53 slot sequences: 0. Unmatched: 2.", summarize(events)[0])

    def test_inspector_rejects_unexpected_zip_contents(self):
        with zipfile.ZipFile(self.path, "w") as archive:
            archive.writestr("cam.jsonl", "")
            archive.writestr("frame.bin", "pixels")
        with self.assertRaises(ValueError):
            list(read_trace(self.path))

    def test_inspector_rejects_empty_oversized_and_truncated_data(self):
        short = dict(ev="write", dev="hid:3008", len=64, data="32 04")
        for content in ("", " " * 513, json.dumps(short)):
            with self.subTest(length=len(content)):
                with zipfile.ZipFile(self.path, "w") as archive:
                    archive.writestr("cam.jsonl", content)
                with self.assertRaises(ValueError):
                    list(read_trace(self.path))

    def test_frames_without_hid_are_incomplete(self):
        for _ in range(49):
            self.frame()
        self.assertEqual(self.trace.export(self.path), 2)
        self.assertFalse(self.path.exists())

    def test_only_commands_near_frames_count(self):
        self.write("36 01 04")
        self.write("36 02")
        self.assertEqual(self.trace.export(self.path), 3)
        self.trace.start -= 30
        self.frame()
        self.write("30 02 01")
        self.assertEqual(self.trace.export(self.path), 4)
        self.assertFalse(self.path.exists())

    def test_allowlist_and_redaction(self):
        self.write("36 01 04", "hid:2012")
        self.write("72 01 00")
        self.write("36 01 01")
        self.frame()
        self.write("36 02")
        self.reply("37 02", data="private")
        self.send(ev="read", dev="hid:3008", data="private", len=7)
        self.send(ev="bulk", pipe=3, len=1024)
        self.assertEqual(self.trace.export(self.path), 0)
        with zipfile.ZipFile(self.path) as z:
            self.assertEqual(z.namelist(), ["cam.jsonl"])
            content = z.read("cam.jsonl")
        self.assertNotIn(b"private", content)
        rows = [json.loads(line) for line in content.splitlines()]
        self.assertEqual([r["ev"] for r in rows], ["write", "bulk", "bulk", "write", "read"])
        self.assertEqual([r.get("data") for r in rows], ["36 01 01", None, None, "36 02", None])

    def test_only_selected_reply_fields_survive(self):
        self.reply("31 01", "00")
        self.reply("31 03", "04 0b")
        self.reply("31 03", "02")
        self.reply("31 04", "00 01 02 8d 03 65 00 01 01")
        self.reply("33 02", "09", dev="hid:3008&mi_01")
        self.reply("75 01", "", data="private", t=self.trace.epoch_ms + 53)
        self.reply("33 01", "05")
        self.reply("39 01", "11")
        self.reply("ff 00", "32 02")
        self.assertEqual(self.trace.rows[5], dict(ms=53, ev="read", dev="hid:3008", len=64, report="75 01", fields=""))
        self.assertEqual(len(self.trace.rows), 9)
        for report, fields, size in [
                ("31 01", "01", 29), ("31 03", "04", 64), ("31 03", "02 ff", 64),
                ("31 04", "00 01 02 8d 03 65 00 01 01", 22), ("33 01", "ff", 14),
                ("37 02", "01", 66), ("39 01", "zz", 64), ("75 02", "ff", 64),
                ("ff 00", "72 01", 64), ("ff 00", "32 01", 15), ("ff zz", "32 01", 64),
                ("33 04", "01", 64), ("37 02", "01" * 64, 64), ("37 02", None, 64)]:
            self.reply(report, fields, size)
        self.reply("37 01", dev="hid:3012")
        self.assertEqual(len(self.trace.rows), 9)

    def test_transfer_needs_a_reply_in_context(self):
        self.reply("37 01")
        self.report("36 01 00")
        self.reply("75 02", "")
        self.frame()
        self.report("36 02")
        self.reply("39 01")
        self.assertEqual(self.trace.export(self.path), 8)
        self.assertFalse(self.path.exists())
        self.reply("37 02", "10")  # Keep a refusal as evidence too.
        self.assertEqual(self.trace.export(self.path), 0)
        self.assertIn("Reply 37 02, byte 14 = 10: 1", summarize(read_trace(self.path)))

    def test_single_delete_and_legacy_write_only_zip(self):
        self.slot_frame()
        rows = [r for r in self.trace.rows[1:] if r["ev"] != "read"]
        with zipfile.ZipFile(self.path, "w") as archive:
            archive.writestr("cam.jsonl", "".join(json.dumps(r) + "\n" for r in rows))
        self.assertIn("Matching Z53 slot sequences: 1. Unmatched: 0.", summarize(read_trace(self.path))[0])

    def test_commands_in_gaps_between_frames_are_not_pairs(self):
        self.frame()
        self.trace.start -= 10
        self.write("36 01 00")
        self.write("36 02")
        self.trace.start -= 10
        self.frame()
        self.assertEqual(self.trace.export(self.path), 4)
        self.assertFalse(self.path.exists())


if __name__ == "__main__":
    unittest.main()
