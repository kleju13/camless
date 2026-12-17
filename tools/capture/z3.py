"""Private, bounded Z3 capture for the Windows beta. Never save display pixels."""
import json
import os
from pathlib import Path
import threading
import time
import zipfile


class Trace:
    def __init__(self):
        self.rows = []
        self.lock = threading.Lock()
        self.start = time.monotonic()

    def receive(self, message, data):
        if data or message.get("type") != "send":
            return
        event = message.get("payload", {})
        length = event.get("len")
        if type(length) is not int:
            return
        if event.get("ev") == "write" and event.get("dev") in ("hid:3008", "hid:3008&mi_01"):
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
        with self.lock:
            if len(self.rows) < 8192:
                self.rows.append(dict(ms=round(1000 * (time.monotonic() - self.start)), **row))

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
        started = frame = None
        for r in rows:
            if r["ev"] == "bulk":
                if r["len"] > 1000 and started is not None and r["ms"] - started <= 1500:
                    frame = r["ms"]
            elif r["data"].startswith("36 01"):
                started, frame = r["ms"], None
            elif r["data"].startswith(("36 02", "38 01")):
                if frame is not None and r["ms"] - frame <= 1500:
                    break
                started = frame = None
        else:
            return 4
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
            time.sleep(0.1)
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
