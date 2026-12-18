// Logs what NZXT CAM sends to and receives from NZXT devices: HID reports
// (NtWriteFile / NtReadFile, which Rust's std uses) and WinUSB pipe writes.
// Observation only; the calls themselves are not changed.
'use strict';

// The optional desktop diagnostic only sends selected Z3 fields and frame sizes.
const z3 = globalThis.camlessZ3 === true;
const devices = new Map(); // handle string -> short device name
const reads = new Map(); // IO_STATUS_BLOCK address -> outstanding Z3 read
const wrapped = new Set(); // threads inside ReadFile for this device

function hex(ptr, len, max) {
  const n = Math.min(len, max);
  if (n <= 0) return '';
  const bytes = new Uint8Array(ptr.readByteArray(n));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join(' ');
}

function shortName(path) {
  const m = /pid_([0-9a-f]{4})(&mi_0\d)?/i.exec(path);
  const kind = /^\\\\\?\\hid/i.test(path) ? 'hid' : 'usb';
  return m ? `${kind}:${m[1].toLowerCase()}${m[2] ? m[2].toLowerCase() : ''}` : path;
}

const k32 = Process.getModuleByName('kernelbase.dll');
const ntdll = Process.getModuleByName('ntdll.dll');

Interceptor.attach(k32.getExportByName('CreateFileW'), {
  onEnter(args) {
    this.path = args[0].isNull() ? '' : args[0].readUtf16String();
  },
  onLeave(ret) {
    if (this.path && /vid_1e71/i.test(this.path) && !ret.equals(ptr(-1))) {
      const name = shortName(this.path);
      if (z3 && !/^\\\\\?\\hid#vid_1e71&pid_3008(?:&mi_01)?(?:&col[0-9a-f]{2})?#/i.test(this.path)) return;
      devices.set(ret.toString(), name);
      if (!z3) send({ t: Date.now(), ev: 'open', handle: ret.toString(), dev: name });
    }
  },
});

Interceptor.attach(k32.getExportByName('CloseHandle'), {
  onEnter(args) {
    const handle = args[0].toString();
    if (devices.delete(handle) && z3) {
      for (const [key, read] of reads) if (read.handle === handle) reads.delete(key);
    }
  },
});

Interceptor.attach(ntdll.getExportByName('NtWriteFile'), {
  onEnter(args) {
    const dev = devices.get(args[0].toString());
    if (!dev) return;
    if (z3) reads.delete(args[4].toString()); // OVERLAPPED reused for a write
    const len = args[6].toUInt32();
    if (z3 && (len < 2 || len > 65 || ![0x30, 0x32, 0x36, 0x38].includes(args[5].readU8()))) return;
    send({ t: Date.now(), ev: 'write', dev, len, data: hex(args[5], len, z3 ? 12 : 80) });
  },
});

// Never copy the device identifier (bytes 2..13), sensor values or HID padding.
function z3Reply(read, len) {
  if (len < 2 || len > read.len || len > 65) return;
  const report = hex(read.buf, len, 2);
  let fields;
  switch (report) {
    case '31 01': // LCD busy flag
      if (len < 30) return;
      fields = hex(read.buf.add(29), 1, 1);
      break;
    case '31 03': // display mode and active slot, if applicable
      if (len < 16) return;
      fields = hex(read.buf.add(14), 2, read.buf.add(14).readU8() === 4 ? 2 : 1);
      break;
    case '31 04': // slot number through graphic count
      if (len < 23) return;
      fields = hex(read.buf.add(14), 9, 9);
      break;
    case '33 01': case '33 02': case '37 01': case '37 02': case '39 01':
      if (len < 15) return;
      fields = hex(read.buf.add(14), 1, 1);
      break;
    case '75 01': case '75 02': // only the fact that telemetry intervened
      fields = '';
      break;
    default:
      if (!report.startsWith('ff ') || len < 16 || ![0x30, 0x32, 0x36, 0x38].includes(read.buf.add(14).readU8())) return;
      fields = hex(read.buf.add(14), 2, 2); // echoed display command
  }
  send({ t: Date.now(), ev: 'read', dev: read.dev, len, report, fields });
}

function trackRead(call, handle, buf, len, iosb) {
  call.read = { dev: devices.get(handle), handle, buf, len };
  if (!iosb.isNull()) {
    call.key = iosb.toString();
    call.iosb = iosb;
    if (reads.size >= 64) reads.clear();
    reads.set(call.key, call.read);
  }
}

function finishRead(call, ok) {
  if (call.key && reads.get(call.key) !== call.read) return;
  reads.delete(call.key);
  if (!ok) return;
  const count = call.iosb ? call.iosb.add(Process.pointerSize) : call.count;
  if (count && !count.isNull()) z3Reply(call.read, count.readU32());
}

// ReadFile can wait internally after NtReadFile returns STATUS_PENDING.
// In that case use the outer result only. Also keep direct native reads below.
if (z3) Interceptor.attach(k32.getExportByName('ReadFile'), {
  onEnter(args) {
    const handle = args[0].toString();
    if (!devices.has(handle)) return;
    wrapped.add(this.threadId);
    this.count = args[3];
    trackRead(this, handle, args[1], args[2].toUInt32(), args[4]);
  },
  onLeave(result) {
    if (!this.read) return;
    wrapped.delete(this.threadId);
    if (result.toInt32() === 0 && this.key && this.lastError === 997) return; // ERROR_IO_PENDING
    finishRead(this, result.toInt32() !== 0);
  },
});

Interceptor.attach(ntdll.getExportByName('NtReadFile'), {
  onEnter(args) {
    if (z3 && wrapped.has(this.threadId)) return;
    this.dev = devices.get(args[0].toString());
    if (!this.dev) return;
    this.buf = args[5];
    this.len = args[6].toUInt32();
    if (z3) trackRead(this, args[0].toString(), this.buf, this.len, args[4]);
  },
  onLeave(status) {
    if (!this.dev) return;
    if (z3) {
      if (status.toInt32() !== 0x103) finishRead(this, status.toInt32() === 0); // STATUS_PENDING
      return;
    }
    if (status.toInt32() !== 0) return;
    const head = hex(this.buf, this.len, 2);
    // Periodic status reports are noise here.
    if (head === '75 02' || head === '67 02' || head === '67 04') return;
    send({ t: Date.now(), ev: 'read', dev: this.dev, data: hex(this.buf, this.len, 48) });
  },
});

// For overlapped ReadFile, the IO_STATUS_BLOCK starts at OVERLAPPED.
// Only inspect the live buffer when CAM itself obtains the completed length.
if (z3) for (const name of ['GetOverlappedResult', 'GetOverlappedResultEx']) {
  Interceptor.attach(k32.getExportByName(name), {
    onEnter(args) {
      this.key = args[1].toString();
      const read = reads.get(this.key);
      if (read && read.handle === args[0].toString()) {
        this.read = read;
        this.count = args[2];
      }
    },
    onLeave(result) {
      if (!this.read || reads.get(this.key) !== this.read) return;
      const ok = result.toInt32() !== 0;
      if (!ok && [996, 258, 192].includes(this.lastError)) return; // incomplete, timeout, APC
      finishRead(this, ok);
    },
  });
}

let framesDumped = 0;
let winusbHooked = false;

function hookWinUsb(m) {
  if (winusbHooked) return;
  winusbHooked = true;
  Interceptor.attach(m.getExportByName('WinUsb_WritePipe'), {
    onEnter(args) {
      const len = args[3].toUInt32();
      if (z3) {
        if ((args[1].toUInt32() & 0xff) === 2 && (len === 20 || len > 1000)) {
          send({ t: Date.now(), ev: 'bulk', pipe: 2, len });
        }
        return;
      }
      const msg = { t: Date.now(), ev: 'bulk', pipe: args[1].toUInt32() & 0xff, len, data: hex(args[2], len, 32) };
      // Keep a few whole frames to check an encoder against.
      if (len > 1000 && framesDumped < 4) {
        framesDumped += 1;
        send(msg, args[2].readByteArray(len));
      } else {
        send(msg);
      }
    },
  });
  send({ t: Date.now(), ev: 'winusb-hooked' });
}

const winusb = Process.findModuleByName('winusb.dll');
if (winusb) {
  hookWinUsb(winusb);
} else {
  Interceptor.attach(k32.getExportByName('LoadLibraryExW'), {
    onLeave() {
      if (winusbHooked) return;
      const m = Process.findModuleByName('winusb.dll');
      if (m) hookWinUsb(m);
    },
  });
}
send({ t: Date.now(), ev: 'ready', winusb: !!winusb });
