// Run with node tools/capture/test_z3_agent.js. No Frida, CAM or hardware.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const hooks = {};
const sent = [];
const dll = { getExportByName: name => name };
vm.runInNewContext(fs.readFileSync(__dirname + '/cam_usb_agent.js', 'utf8'), {
  camlessZ3: true, ptr: n => n,
  Process: { getModuleByName: () => dll, findModuleByName: () => dll, pointerSize: 8 },
  Interceptor: { attach: (name, hook) => { hooks[name] = hook; } },
  send: (msg, data) => {
    assert.equal(data, undefined);
    if (msg.ev === 'read') sent.push(msg);
  },
});

// Return the leave callback so tests can interleave and nest Windows calls.
function enter(name, args) {
  const ctx = { threadId: 7 };
  hooks[name].onEnter.call(ctx, args);
  return (value, error = 0) => {
    ctx.lastError = error;
    hooks[name].onLeave.call(ctx, { toInt32: () => value });
  };
}

const h = '0x42';
hooks.CreateFileW.onLeave.call({ path: '\\\\?\\HID#VID_1E71&PID_3008&MI_01#private' },
  { equals: () => false, toString: () => h });
const nil = { isNull: () => true };
const size = { toUInt32: () => 64 };
const count = n => ({ readU32: () => n, isNull: () => false });
const ov = { isNull: () => false, add: off => { assert.equal(off, 8); return count(64); } };
const data = Buffer.alloc(64, 0xee);
data.set([0x37, 1]);
data[14] = 1;
function buffer(at = 0) {
  return {
    add: n => buffer(at + n),
    readU8: () => data[at],
    readByteArray(n) {
      // Fail immediately if the hook even reads the unit identifier.
      assert.ok(at >= 14 || at + n <= 2);
      return data.slice(at, at + n);
    },
  };
}

const direct = () => enter('NtReadFile', [h, nil, nil, nil, ov, buffer(), size]);
const pending = () => enter('ReadFile', [h, buffer(), size, nil, ov])(0, 997);
const complete = (n = 64) => enter('GetOverlappedResult', [h, ov, count(n)]);

const sync = enter('ReadFile', [h, buffer(), size, count(64), nil]);
direct()(0);
sync(1);
assert.equal(sent.length, 1);
pending();
complete()(0, 996);
enter('GetOverlappedResult', ['wrong handle', ov, count(64)])(1);
assert.equal(sent.length, 1);
data[1] = 2;
const outer = complete();
enter('GetOverlappedResultEx', [h, ov, count(64)])(1);
outer(1);
assert.equal(sent.length, 2);
direct()(0x103);
complete(14)(1); // truncated
pending();
complete()(0, 995); // cancelled
complete()(1);
assert.equal(sent.length, 2);
data.set([0x75, 1]);
direct()(0);
data.set([0x31, 3]);
data.set([4, 6], 14);
enter('ReadFile', [h, buffer(), size, nil, ov])(1);
pending();
hooks.CloseHandle.onEnter([h]);
complete()(1);
assert.deepEqual(sent.map(r => [r.report, r.fields]), [
  ['37 01', '01'], ['37 02', '01'], ['75 01', ''], ['31 03', '04 06'],
]);
assert.ok(!JSON.stringify(sent).includes('ee ee'));
