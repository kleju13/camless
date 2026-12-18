"""Private, bounded Z3 capture for the Windows beta. Never save display pixels."""
import json
import os
from pathlib import Path
import threading
import time
import zipfile


def reply_fields(event):
    """Rebuild only the selected response fields. Never accept a raw HID report."""
    report, fields, size = event.get("report"), event.get("fields"), event.get("len")
    if not isinstance(report, str) or not isinstance(fields, str) or len(fields) > 26:
        return None
    try:
        values = bytes.fromhex(fields)
    except ValueError:
        return None
    if report == "31 01":
        minimum, count = 30, 1
    elif report == "31 03":
        minimum, count = 16, 2 if values.startswith(b"\x04") else 1
    elif report == "31 04":
        minimum, count = 23, 9
    elif report in ("33 01", "33 02", "37 01", "37 02", "39 01"):
        minimum, count = 15, 1
    elif report in ("75 01", "75 02"):
        minimum, count = 2, 0
    elif (len(report) == 5 and report.startswith("ff ") and all(c in "0123456789abcdef" for c in report[3:])
          and values and values[0] in (0x30, 0x32, 0x36, 0x38)):
        minimum, count = 16, 2
    else:
        return None
    if type(size) is not int or not minimum <= size <= 65 or len(values) != count:
        return None
    return dict(ev="read", dev="hid:3008", len=size, report=report, fields=values.hex(" "))


class Trace:
    def __init__(self):
        self.rows = []
        self.lock = threading.Lock()
        self.start = time.monotonic()
        self.epoch_ms = time.time_ns() // 1_000_000

    def receive(self, message, data):
        if data or message.get("type") != "send":
            return
        event = message.get("payload", {})
        if not isinstance(event, dict):
            return
        length = event.get("len")
        if type(length) is not int:
            return
        if event.get("ev") in ("write", "read") and event.get("dev") not in ("hid:3008", "hid:3008&mi_01"):
            return
        if event.get("ev") == "read":
            row = reply_fields(event)
            if row is None:
                return
        elif event.get("ev") == "write":
            try:
                cmd = bytes.fromhex(event["data"])
            except (TypeError, ValueError, KeyError):
                return
            if not (2 <= length <= 65 and len(cmd) == min(length, 12) and cmd[0] in (0x30, 0x32, 0x36, 0x38)):
                return
            row = dict(ev="write", dev="hid:3008", len=length, data=cmd.hex(" "))
        elif event.get("ev") == "bulk" and event.get("pipe") == 2 and (length == 20 or 1000 < length <= 4194304):
            row = dict(ev="bulk", pipe=2, len=length)
        else:
            return
        # Timestamp at the hook, before delivery to Python. Keep only relative time.
        t = event.get("t")
        ms = t - self.epoch_ms if type(t) is int else -1
        if not 0 <= ms <= 100_000:
            ms = round(1000 * (time.monotonic() - self.start))
        with self.lock:
            if len(self.rows) < 8192:
                self.rows.append(dict(ms=ms, **row))

    def export(self, path):
        with self.lock:
            rows = self.rows.copy()
        writes = [r for r in rows if r["ev"] == "write"]
        frames = [r for r in rows if r["ev"] == "bulk" and r["len"] > 1000]
        if not writes:
            return 2
        if not frames:
            return 3
        if len(rows) == 8192:
            return 5
        # Require one actual transfer sequence. Unrelated startup commands and
        # frames elsewhere in the log do not establish which path CAM used.
        started = frame = ended = None
        begin_reply = saw_transfer = False
        for r in rows:
            ms = r["ms"]
            if r["ev"] == "bulk":
                if r["len"] > 1000 and started is not None and 0 <= ms - started <= 1500:
                    frame = ms
            elif r["ev"] == "read":
                if r["report"] == "37 01" and started is not None and frame is None:
                    begin_reply = True
                if r["report"] == "37 02" and ended is not None and 0 <= ms - ended <= 1500:
                    break
            elif r["data"].startswith("36 01"):
                started, frame, ended = ms, None, None
                begin_reply = False
            elif r["data"].startswith(("36 02", "38 01")):
                if frame is not None and 0 <= ms - frame <= 1500:
                    saw_transfer = True
                    if begin_reply:
                        break
                    if r["data"].startswith("36 02"):
                        ended = ms
                started = frame = None
        else:
            return 8 if saw_transfer else 4
        with zipfile.ZipFile(path, "x", compression=zipfile.ZIP_DEFLATED) as out:
            out.writestr("cam.jsonl", "".join(json.dumps(r) + "\n" for r in rows))
        return 0


def record(cam):
    import frida

    device = frida.get_local_device()
    source = "globalThis.camlessZ3 = true;\n" + Path("cam_usb_agent.js").read_text(encoding="utf-8")
    sessions = {}
    scripts = []
    trace = Trace()
    ready = Path("ready")
    end = time.monotonic() + 90
    try:
        while time.monotonic() < end and not Path("stop").exists():
            processes = device.enumerate_processes(scope="metadata")
            if not ready.exists():
                if any(p.name.lower() == "nzxt cam.exe" for p in processes):
                    return 6
                ready.touch()
            for proc in processes:
                if proc.name.lower() != "nzxt cam.exe" or proc.pid in sessions:
                    continue
                if os.path.normcase(proc.parameters.get("path", "")) != os.path.normcase(cam):
                    continue
                try:
                    session = device.attach(proc.pid)
                    sessions[proc.pid] = session
                    script = session.create_script(source)
                    script.on("message", trace.receive)
                    script.load()
                    scripts.append(script)
                except frida.ProcessNotFoundError:
                    continue
                except frida.PermissionDeniedError:
                    return 7
            time.sleep(0.025 if time.monotonic() - trace.start < 15 else 0.1)
    finally:
        for session in sessions.values():
            try:
                if not session.is_detached:
                    session.detach()
            except frida.InvalidOperationError:
                pass  # CAM closed between the check and detach.
    return trace.export("trace.zip")


if __name__ == "__main__":
    import sys
    raise SystemExit(record(sys.argv[1]))
