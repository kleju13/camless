"""Inspect a Windows Z3 diagnostic ZIP offline. Never replay commands or infer the storage medium."""
import argparse
from collections import Counter
import json
from pathlib import Path
import zipfile

from z3 import reply_fields


def read_trace(path):
    # The beta recorder writes at most 8192 small JSON lines. Never extract files.
    if Path(path).stat().st_size > 2_000_000:
        raise ValueError("ZIP exceeds the Windows diagnostic size limit")
    with zipfile.ZipFile(path) as archive:
        if archive.namelist() != ["cam.jsonl"]:
            raise ValueError("expected a Z3 diagnostic ZIP containing only cam.jsonl")
        with archive.open("cam.jsonl") as stream:
            for i in range(8193):
                line = stream.readline(513)
                if not line:
                    if not i:
                        raise ValueError("empty diagnostic")
                    return
                if i == 8192 or len(line) > 512:
                    raise ValueError("trace exceeds recorder limits")
                row = json.loads(line)
                if not isinstance(row, dict):
                    raise ValueError("invalid event")
                size = row.get("len")
                if type(size) is not int:
                    raise ValueError("invalid event length")
                if row.get("ev") == "bulk" and row.get("pipe") == 2 and (size == 20 or 1000 < size <= 4194304):
                    yield size
                elif row.get("ev") == "read" and row.get("dev") == "hid:3008":
                    reply = reply_fields(row)
                    if reply is None:
                        raise ValueError("invalid reply fields")
                    yield reply
                elif row.get("ev") == "write" and row.get("dev") == "hid:3008" and 2 <= size <= 65:
                    data = bytes.fromhex(row["data"])
                    if len(data) != min(size, 12):
                        raise ValueError("truncated command prefix")
                    yield data
                else:
                    raise ValueError("unexpected event in Z3 diagnostic")


def z53_slot(events):
    # One preparation delete on an empty slot, two deletes on reuse in #62.
    if len(events) < 7:
        return None
    delete, setup, start, header, pixels, end, show = events[-7:]
    if not all(isinstance(c, bytes) and len(c) == 12 for c in (delete, setup, start, end, show)):
        return None
    slot = setup[2]
    if slot >= 16 or (header, pixels) != (20, 103424):
        return None
    if delete != bytes([0x32, 2, slot]) + bytes(9):
        return None
    if len(events) == 8 and isinstance(events[0], bytes) and events[0].startswith(b"\x32\x02") and events[0] != delete:
        return None
    if setup[:4] != bytes([0x32, 1, slot, slot + 1]) or setup[6:] != b"\x65\x00\x01" + bytes(3):
        return None
    if start != bytes([0x36, 1, slot]) + bytes(9) or end != b"\x36\x02" + bytes(10):
        return None
    return slot if show == bytes([0x38, 1, 4, slot]) + bytes(8) else None


def summarize(events):
    events = list(events)
    replies = [e for e in events if isinstance(e, dict)]
    events = [e for e in events if not isinstance(e, dict)]
    counts = Counter(int.from_bytes(e[:2], "big") for e in events if isinstance(e, bytes))
    frames = [i for i, e in enumerate(events) if isinstance(e, int) and e > 1000]
    slots = [z53_slot(events[max(0, i - 5):i + 3]) if i >= 4 and i + 2 < len(events) else None for i in frames]
    matched = len(frames) - slots.count(None)
    result = [
        f"Bulk payloads: {len(frames)}. Matching Z53 slot sequences: {matched}. Unmatched: {len(frames) - matched}.",
        "Slots in payload order (? = unmatched): " + " ".join("?" if n is None else str(n) for n in slots),
        f"Slot setup (32 01): {counts[0x3201]}. Slot delete (32 02): {counts[0x3202]}.",
        f"Flash splash save (32 04): {counts[0x3204]}. Flash delete (32 05): {counts[0x3205]}.",
        "Counts cover observed commands only. They cannot establish whether slots use flash.",
    ]
    if replies:
        reports = Counter(r["report"] for r in replies)
        statuses = Counter((r["report"], r["fields"]) for r in replies if r["report"][:2] in ("33", "37", "39"))
        result.append("Reports seen: " + ", ".join(f"{key} x{n}" for key, n in sorted(reports.items())))
        result.extend(f"Reply {key}, byte 14 = {status}: {n}" for (key, status), n in sorted(statuses.items()))
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("zip", help="kraken-z3-*.zip from the Windows beta")
    args = parser.parse_args()
    try:
        print(*summarize(read_trace(args.zip)), sep="\n")
    except (OSError, ValueError, TypeError, RuntimeError, KeyError, zipfile.BadZipFile) as exc:
        parser.error(str(exc))
