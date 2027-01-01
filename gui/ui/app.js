/* camless's window: Monitoring, Games, Cooling, Lighting and Settings in NZXT CAM's
   layout, built on the data in store.js and the controls in kit.js. */
(function () {
  'use strict';
  const S = window.S, K = window.K, D = window.KrakenDraw;
  const { h, esc, I, track, row, select, choice, slider, toggle, button, modal, toast } = K;
  const { clamp, clone } = S.util;
  const TAU = Math.PI * 2;
  const FONT = K.FONT;

  /* --------------------------------------------------------------- helpers */

  const n1 = (v) => String(Math.round(v * 10) / 10);
  const listText = (xs) => (xs.length < 2 ? xs[0] || '' : `${xs.slice(0, -1).join(', ')} and ${xs[xs.length - 1]}`);
  const usbId = (u) => `${u.vid.toString(16).padStart(4, '0')}:${u.pid.toString(16).padStart(4, '0')}`;
  const failsafe = () => (S.config ? S.config.failsafe_duty : 70);
  const devName = (id) => { const d = S.hostOf(id) || S.device(id); return d ? d.name : id; };
  const hasSetup = (c) => !!c && ['curve', 'fan', 'light', 'lcd'].some((k) => (c[k] || []).length);
  const cap = (s) => (s ? s[0].toUpperCase() + s.slice(1) : s);
  // On Linux the service runs as the user, with the devices through udev rules, so
  // administrator rights, the admin task and Start with Windows do not apply.
  const linux = () => !!S.server && S.server.platform === 'linux';
  const needsAdmin = (info) => !linux() && !!info && !info.elevated;
  const daemonExe = () => (linux() ? 'camless' : 'camless.exe');
  // A message from the service as a sentence, for text that goes on after it.
  const sentence = (t) => (/[.!?]$/.test(t) ? t : `${t}.`);

  // A sensor value with its unit, temperatures in the unit picked in Settings.
  function reading(id, v, dp = 0) {
    if (v == null) return 'N/A';
    const u = S.unitOf(id);
    if (u === 'celsius') return K.temp(v, dp);
    if (u === 'percent') return `${Math.round(v)}%`;
    return `${Math.round(v)} W`;
  }
  function axisText(id, t) {
    const u = S.unitOf(id);
    if (u === 'celsius') return `${Math.round(K.toUnit(t))}°`;
    if (u === 'percent') return `${Math.round(t)}%`;
    return `${Math.round(t)} W`;
  }
  // A fan's name, with its device's when there is more than one device.
  function fanLabel(id) {
    const many = new Set(S.fans().map((f) => f.dev)).size > 1;
    return many ? `${S.fanName(id)} (${devName(S.devOf(id))})` : S.fanName(id);
  }

  // Runs an app action; a refusal shows as a toast.
  async function act(path, body) {
    try { return await S.action(path, body); } catch (e) { toast(e.message); return null; }
  }

  function input(o) {
    const el = h(`<input class="cam-input" type="${o.type || 'text'}" spellcheck="false" autocomplete="off">`);
    if (o.value != null) el.value = o.value;
    if (o.placeholder) el.placeholder = o.placeholder;
    if (o.label) el.setAttribute('aria-label', o.label);
    for (const k of ['min', 'max', 'step']) if (o[k] != null) el.setAttribute(k, o[k]);
    if (o.width) el.style.width = o.width;
    if (o.onChange) el.addEventListener('change', () => o.onChange(el.value, el));
    el.addEventListener('keydown', (e) => {
      if (e.key !== 'Enter') return;
      e.preventDefault();
      if (o.onEnter) o.onEnter(el.value); else el.blur();
    });
    return el;
  }

  // A number with its unit; o.get() and o.set(v). Values outside min..max are clamped.
  function numField(o) {
    const wrap = h('<span class="cam-num"></span>');
    const inp = input({
      type: 'number', value: n1(o.get()), label: o.label, min: o.min, max: o.max, step: o.step || 'any',
      onChange: (v, el) => {
        const x = parseFloat(v);
        if (!Number.isFinite(x)) { el.value = n1(o.get()); return; }
        const y = Math.round(clamp(x, o.min ?? -Infinity, o.max ?? Infinity) * 10) / 10;
        el.value = n1(y);
        o.set(y);
      },
    });
    wrap.appendChild(inp);
    if (o.unit) { const u = h('<span class="cam-small"></span>'); u.textContent = o.unit; wrap.appendChild(u); }
    wrap.input = inp;
    wrap.set = (v) => { if (document.activeElement !== inp) inp.value = n1(v); };
    return wrap;
  }

  // Asks for a name. Resolves to it, trimmed, or null.
  function ask(o) {
    return new Promise((resolve) => {
      let done = false, inp = null, err = null;
      const submit = (api) => {
        const v = inp.value.trim();
        const e = o.validate ? o.validate(v) : v ? '' : 'Enter a name.';
        if (e) { err.textContent = e; inp.focus(); return false; }
        done = true;
        resolve(v);
        if (api) api.close();
        return true;
      };
      modal({
        title: o.title,
        render(body, api) {
          if (o.text) body.appendChild(h(`<p class="cam-hint cam-lead">${o.text}</p>`));
          const lab = h('<label class="cam-field"><span></span></label>');
          lab.firstElementChild.textContent = o.label;
          inp = input({ value: o.value || '', onEnter: () => submit(api) });
          inp.addEventListener('input', () => { err.textContent = ''; });
          lab.appendChild(inp);
          err = h('<p class="cam-field-err" role="alert"></p>');
          body.append(lab, err);
          if (o.extra) o.extra(body);
        },
        actions: [{ label: 'Cancel' }, { label: o.ok || 'Save', primary: true, onClick: () => submit(null) }],
        onClose: () => { if (!done) resolve(null); },
        ready: () => inp.select(),
      });
    });
  }

  function confirmBox(o) {
    return new Promise((resolve) => {
      let done = false;
      modal({
        title: o.title,
        render(body) { body.appendChild(h(`<p class="cam-hint cam-lead">${o.text}</p>`)); },
        actions: [{ label: 'Cancel' }, { label: o.ok, primary: true, onClick: () => { done = true; resolve(true); } }],
        onClose: () => { if (!done) resolve(false); },
      });
    });
  }

  // `camless.exe report`, run by the app; it stops waiting once `alive()` is false.
  async function gatherReport(alive) {
    const failed = (e) => ({ error: e.message });
    let r = await S.api('POST', 'report', {}).catch(failed);
    while (alive() && r.busy) {
      await new Promise((ok) => setTimeout(ok, 400));
      r = await S.api('GET', 'report').catch(failed);
    }
    return r;
  }

  /* The devices camless drives that hardware/verified.toml does not list. The sidebar
     asks how they work until the person says they submitted a report about this setup. */
  // A fan chip shown as part of its board goes by the board.
  const unverified = () => S.devices().filter((d) => !d.verified && !S.hostOf(d.id));
  // Experimental: unverified, and no other app drives it the way camless does, or the
  // one it follows calls its own support experimental.
  const verifyTitle = (list) => (list.some((d) => d.experimental) ? 'Experimental hardware' : 'Unverified hardware');
  const EXPERIMENTAL = 'Experimental: the driver follows liquidctl alone, or another app’s support that is experimental itself.';
  const setupKey = (list) => list.map((d) => `${d.id}@${d.firmware || ''}`).sort().join(',');
  const UNVERIFIED = 'We’ve detected that your hardware configuration hasn’t been verified yet.';

  // Either report goes straight to a new GitHub issue with the report filled in; the
  // person checks it there before submitting, as the form asks.
  function verifyDialog() {
    const list = unverified();
    let closed = false;
    const note = h('<p class="cam-hint" aria-live="polite"></p>');
    const m = modal({
      title: verifyTitle(list),
      render(body) {
        body.appendChild(h(`<p class="cam-lead"><b>${UNVERIFIED}</b></p>`));
        const rows = h('<div class="cam-rows cam-box"></div>');
        for (const d of list) rows.appendChild(row(d.name, `Firmware ${esc(d.firmware || 'unknown')}${d.experimental ? '. Experimental' : ''}`, null));
        body.appendChild(rows);
        const exp = list.some((d) => d.experimental) ? ' An experimental driver goes further: it follows liquidctl alone, or another app’s support that is experimental itself.' : '';
        body.appendChild(h(`<p class="cam-hint">camless drives ${list.length > 1 ? 'these devices' : 'this device'} from other projects’ notes and captures of CAM, not from a test on the same hardware, so something may be off.${exp} Tell us how it goes. Either button gathers a hardware report and opens a GitHub issue with it filled in. You check it there before you submit; nothing is sent from here.</p>`));
        body.appendChild(note);
      },
      actions: [
        { label: 'Cancel' },
        { label: 'Something is wrong', onClick: () => { send('problem'); return false; } },
        { label: 'It works', primary: true, onClick: () => { send('works'); return false; } },
        { label: 'I submitted it', primary: true, onClick: submitted },
      ],
      onClose: () => { closed = true; },
    });
    const btns = m.buttons.slice(1, 3), done = m.buttons[3];
    done.hidden = true;
    const fail = (html) => { note.innerHTML = html; btns.forEach((b) => { b.disabled = false; }); };
    async function send(kind) {
      btns.forEach((b) => { b.disabled = true; });
      note.textContent = 'Gathering the report…';
      const r = await gatherReport(() => !closed);
      if (closed) return;
      if (r.error || !r.text) return fail(`<span class="cam-err">The report could not be made: ${esc(r.error || `${daemonExe()} printed nothing`)}</span>`);
      if (!r.fits) {
        try { await navigator.clipboard.writeText(r.text); } catch (e) { return fail(`<span class="cam-err">The report could not be copied: ${esc(e.message)}</span>`); }
      }
      const o = await act('report/issue', { kind });
      if (!o) return fail('');
      // Opening the browser sends nothing: the issue exists only once it is submitted.
      btns.forEach((b) => { b.hidden = true; });
      done.hidden = false;
      done.focus();
      note.textContent = `${o.filled ? 'GitHub opened with the report filled in. Check it there, then submit it.' : 'GitHub opened. Paste the report from your clipboard into the Report field, then submit it.'} Once it is submitted, press I submitted it and the sidebar stops asking about this setup.`;
    }
    function submitted() {
      K.setPref('verifyReported', [...new Set([...(K.prefs.verifyReported || []), setupKey(list)])]);
      toast('Thanks. The sidebar stops asking about this setup.');
    }
  }

  // A hardware report for a GitHub issue. The app gathers it and shows all of it; Open on
  // GitHub fills in a new issue, which reaches GitHub only once the person submits it there.
  function reportDialog() {
    let report = null, closed = false;
    const pre = h('<pre class="cam-report" tabindex="0">Gathering the report…</pre>');
    const note = h('<p class="cam-hint"></p>');
    const m = modal({
      title: 'Hardware report',
      wide: true,
      render(body) {
        body.appendChild(h('<p class="cam-hint cam-lead">For a device camless does not drive yet, or drives wrong. The report is read only: standard USB descriptor reads, no commands sent to the devices. It leaves out serial numbers, device paths, and your user and PC names. It goes into a public GitHub issue, and only once you submit it there.</p>'));
        body.append(pre, note);
      },
      actions: [
        { label: 'Cancel' },
        { label: 'Copy', onClick: () => { copy(); return false; } },
        { label: 'Open on GitHub', primary: true, onClick: () => { openIssue(); return false; } },
      ],
      onClose: () => { closed = true; },
    });
    const [, copyBtn, openBtn] = m.buttons;
    copyBtn.disabled = openBtn.disabled = true;

    (async () => {
      const r = await gatherReport(() => !closed);
      if (closed) return;
      if (r.error || !r.text) {
        pre.textContent = 'The report could not be made.';
        note.innerHTML = `<span class="cam-err">${esc(r.error || `${daemonExe()} printed nothing`)}</span>`;
        return;
      }
      report = r;
      pre.textContent = r.text;
      copyBtn.disabled = openBtn.disabled = false;
      note.textContent = r.fits
        ? 'Open on GitHub fills in a new issue with this report. Check it there, then submit.'
        : 'This report is too long for a link. Open on GitHub copies it to your clipboard, and you paste it into the issue.';
    })();

    async function copy() {
      try { await navigator.clipboard.writeText(report.text); toast('Report copied.'); } catch (e) { toast(`The report could not be copied: ${e.message}`); }
    }

    async function openIssue() {
      if (!report.fits) {
        try { await navigator.clipboard.writeText(report.text); } catch (e) { toast(`The report could not be copied: ${e.message}`); return; }
      }
      const r = await act('report/issue', {});
      if (!r) return;
      const ids = ((S.status && S.status.unsupported) || []).map(usbId);
      K.setPref('reported', [...new Set([...(K.prefs.reported || []), ...ids])]);
      m.close();
      toast(r.filled ? 'GitHub opened with the report filled in. Check it, then submit.' : 'GitHub opened. Paste the report from your clipboard into the Report field.');
    }
  }

  /* ------------------------------------------------- motherboard headers */

  /* On Windows camless writes the board's fan chip itself, and nothing says which
     header a fan is on or whether the chip lets a header go. So a header gets a curve
     only after a scan ran it at full speed, then at half, and saw a speed reading
     follow. */
  const headerText = (hw) => (!hw ? ''
    : hw.read_only ? 'Speed only: camless cannot set this header'
    : !hw.needs_scan ? ''
    : !hw.scan ? 'Not scanned yet: the BIOS runs this header'
    : hw.scan.moved ? ''
    : 'No fan followed in the scan: the BIOS runs this header');
  /* Channels whose card is taken off the Cooling page, by the person at this computer:
     a port with nothing on it, a pump's speed wire. Nothing changes for the fan. */
  const hiddenFans = () => K.prefs.hiddenFans || [];
  const hideFan = (id, hide) => K.setPref('hiddenFans', hiddenFans().filter((x) => x !== id).concat(hide ? [id] : []));

  // A header the last scan ran and no speed reading followed: the service leaves it to the BIOS.
  const unfollowed = (hw) => !!(hw && hw.needs_scan && hw.scan && !hw.scan.moved);
  // Keep the card while a curve is assigned so it can be removed even if the fan goes away.
  const cardless = (f) => (f.hw?.read_only || unfollowed(f.hw)) && !S.fanCfg(f.id)?.curve;
  const boards = () => S.devices().filter((d) => d.connected && d.fans.some((f) => f.needs_scan || f.read_only) && /^motherboard/.test(d.id));
  const scanOf = (id) => { const x = S.status && S.status.header_scan; return x && x.device === id ? x : null; };
  // Two phases of six seconds a header, as the service holds them.
  const scanSeconds = (d) => d.fans.filter((f) => f.needs_scan).length * 12;

  function boardHint(d) {
    const can = d.fans.filter((f) => f.needs_scan);
    if (!can.length) return 'camless reads these fan speeds and cannot set them: it sets headers on Nuvoton NCT67xx chips only so far.';
    const run = scanOf(d.id);
    if (run && run.running) return `Scanning: header ${Math.min(run.done + 1, run.of)} of ${run.of}.`;
    const seen = can.filter((f) => f.scan);
    if (!seen.length) return 'Not scanned yet. camless sets a header only after a scan saw a fan follow it; until then the BIOS runs them all.';
    const ok = seen.filter((f) => f.scan.moved).length;
    return `A fan followed ${ok} of ${can.length} headers in the last scan. ${ok < can.length ? 'The BIOS runs the others. ' : ''}Scan again after you move a fan to another header.`;
  }

  // One row for each board the service drives, made again as boards come and go.
  function boardRows() {
    const host = h('<div class="cam-rows" style="display:contents"></div>');
    let key = null;
    const upd = () => {
      const list = boards();
      const k = JSON.stringify(list.map((d) => [d.id, d.name, boardHint(d)]));
      if (k === key) return;
      key = k;
      host.replaceChildren(...list.map((d) => {
        const r = row(`Fan headers: ${d.name}`, esc(boardHint(d)), d.fans.some((f) => f.needs_scan) ? button('Scan…', { small: true, onClick: () => scanDialog(d.id) }) : null);
        // Not the panel's first row, whatever `:first-child` says inside this box.
        r.style.borderTop = '1px solid var(--panel-line)';
        return r;
      }));
    };
    track(S.on('state', upd));
    upd();
    return host;
  }

  function scanDialog(id) {
    const d0 = S.device(id);
    if (!d0) return;
    const lead = h('<p class="cam-hint cam-lead"></p>');
    const table = h('<table class="cam-table cam-scan"><thead><tr><th>Header</th><th class="num">Speed now</th><th class="num">Set to</th><th>Scan</th></tr></thead><tbody></tbody></table>');
    const note = h('<p class="cam-hint" role="status"></p>');
    let asked = false;
    const m = modal({
      title: `Scan the fan headers: ${d0.name}`,
      wide: true,
      render(body) {
        body.append(lead, table, note);
        track(S.on('state', upd));
      },
      actions: [
        { label: 'Close' },
        { label: 'Start scan', primary: true, onClick: () => { toggleScan(); return false; } },
      ],
    });
    const goBtn = m.buttons[1];

    async function toggleScan() {
      const run = scanOf(id);
      goBtn.disabled = true;
      if (run && run.running) await act('board/scan', { stop: true });
      else if (await act('board/scan', { device: id })) asked = true;
      goBtn.disabled = false;
      upd();
    }

    function result(f, run) {
      if (f.read_only) return 'Speed only';
      if (run && run.running && run.channel === f.id) return `Running at ${run.duty}%…`;
      if (!f.scan) return run && run.running ? 'Waiting' : 'Not scanned yet';
      const x = f.scan;
      const speeds = x.full_rpm != null && x.half_rpm != null ? `${K.rpm(x.full_rpm)} RPM at 100%, ${K.rpm(x.half_rpm)} at 50%` : 'no speed read';
      if (!x.moved) return `No fan followed (${speeds})`;
      return `Follows: ${speeds}${x.reading ? `, read at ${x.reading}` : ''}`;
    }

    function upd() {
      const d = S.device(id), run = scanOf(id);
      const running = !!(run && run.running);
      const fans = (d && d.connected ? d : d0).fans;
      const secs = scanSeconds(d || d0);
      lead.textContent = `camless runs each header at 100% for 6 seconds, then at 50% for 6 seconds, and watches which speed reading follows. No fan is stopped, and every header gets back what it had. A header a fan follows can then take a curve; the others stay with the BIOS. About ${secs < 90 ? `${secs} seconds` : `${Math.round(secs / 60)} minutes`}. Close other fan programs first, and leave the PC idle: the fans get loud and then quiet in turn.`;
      const body = table.tBodies[0];
      body.replaceChildren(...fans.map((f) => {
        const tr = h('<tr><td></td><td class="num"></td><td class="num"></td><td class="name"></td></tr>');
        const now = run && running && run.channel === f.id;
        tr.classList.toggle('on', !!now);
        tr.children[0].textContent = S.fanName(`${id}/${f.id}`);
        tr.children[1].textContent = f.rpm == null ? '--' : `${K.rpm(f.rpm)} RPM`;
        tr.children[2].textContent = f.duty == null ? '--' : `${f.duty}%`;
        tr.children[3].textContent = result(f, run);
        return tr;
      }));
      goBtn.textContent = running ? 'Stop' : fans.some((f) => f.scan) ? 'Scan again' : 'Start scan';
      goBtn.hidden = !fans.some((f) => f.needs_scan);
      if (!d || !d.connected) note.innerHTML = '<span class="cam-err">The motherboard is not available now. Motherboard fans may be off, or another fan program has the headers.</span>';
      else if (run && run.error) note.innerHTML = `<span class="cam-err">The scan ended early and kept nothing: ${esc(run.error)}.</span>`;
      else if (running) note.textContent = `Header ${Math.min(run.done + 1, run.of)} of ${run.of}. Stop gives the header back at once.`;
      else if (asked && run) note.textContent = 'Done. Headers a fan followed can take a curve on the Cooling page, where you can also name them.';
      else note.textContent = '';
    }
    upd();
  }

  /* ----------------------------------------------------------------- shell */

  // Games is experimental: in the bar only once it is turned on in Settings.
  const gamesOn = () => !!(S.config && S.config.games && S.config.games.enabled);
  const NAV = [
    { id: 'monitoring', label: 'Monitoring', icon: 'monitoring' },
    { id: 'cooling', label: 'Cooling', icon: 'cooling' },
    { id: 'lighting', label: 'Lighting', icon: 'lighting' },
    { id: 'games', label: 'Games', icon: 'games', shown: gamesOn },
    { spacer: true },
    { id: 'settings', label: 'Settings', icon: 'settings' },
  ];
  const navShown = (id) => { const n = NAV.find((x) => x.id === id); return !!n && (!n.shown || n.shown()); };
  const PAGES = { monitoring, games, cooling, lighting, settings };
  let root = null, main = null, content = null, dispose = null, page = null, built = null;
  // The session open on the Games page, by its start, or 'now' for the game being
  // played. It stays open while the page is built again, until another page opens.
  let gameOpen = null;
  // The session it is compared with, by its start; none for none.
  let gameCmp = null;

  /* What the pages are built from. When it changes, say after a profile switch or
     once the service answers, the page is built again. */
  function layoutKey() {
    if (!S.server) return 'loading';
    return JSON.stringify([
      !!S.config,
      S.devices().map((d) => [d.id, d.connected, !!d.lcd, !!(d.lcd && d.lcd.frames), !!d.z3_web]),
      // A scan's verdict changes what a header's card says, and whether it has one.
      S.fans().map((f) => [f.id, f.hw?.connected === false && !S.fanCfg(f.id)?.curve, !!f.hw?.scan, !!f.hw?.read_only, cardless(f)]),
      hiddenFans(),
      S.lights().map((l) => l.id),
      S.screens().map((s) => s.id),
      gamesOn(),
    ]);
  }
  // Not while something is dragged or a dialog or menu is open.
  const busy = () => !!document.querySelector('.ce-dragging, .cam-hgrip.active, .cam-hedge.active, .cam-backdrop, .cam-menu');

  function boot() {
    const light = K.prefs.theme === 'light';
    document.body.classList.toggle('light', light);
    root = h(`<div class="cam" data-theme="${light ? 'light' : 'dark'}"><div class="cam-body"><nav class="cam-nav" aria-label="Main"></nav><main class="cam-main"><div class="cam-content"></div></main></div></div>`);
    document.body.prepend(root);
    K.setRoot(root);
    const nav = root.querySelector('.cam-nav');
    main = root.querySelector('.cam-main');
    content = root.querySelector('.cam-content');
    nav.innerHTML = `<div class="cam-logo">${K.LOGO}<span><i>cam</i>less</span></div>` + NAV.map((n) => (n.spacer ? '<div class="spacer"></div>'
      : `<a href="#${n.id}" data-id="${n.id}" title="${esc(n.label)}">${I[n.icon]}<span class="lbl">${esc(n.label)}</span></a>`)).join('');
    // The narrow menu on a wide window, for more room. Below 1000 px the menu is narrow anyway.
    const body = root.querySelector('.cam-body');
    const railBtn = h(`<button type="button" class="cam-railbtn">${I.panel}<span class="lbl"></span></button>`);
    const showRail = () => {
      const narrow = !!K.prefs.rail, text = narrow ? 'Expand menu' : 'Collapse menu';
      body.classList.toggle('rail', narrow);
      railBtn.title = text;
      railBtn.lastElementChild.textContent = text;
      railBtn.setAttribute('aria-expanded', String(!narrow));
    };
    railBtn.addEventListener('click', () => { K.setPref('rail', !K.prefs.rail); showRail(); });
    nav.querySelector('.spacer').after(railBtn);
    showRail();
    nav.appendChild(serviceBadge());
    nav.appendChild(updateBadge());
    nav.appendChild(verifyBadge());
    S.on('state', askRequirements);
    const navItems = () => nav.querySelectorAll('a[data-id]').forEach((a) => { a.hidden = !navShown(a.dataset.id); });
    S.on('config', navItems);
    navItems();
    // On Windows the app colors its window's title bar to match the page. A browser and
    // the Linux window keep the title bar they have.
    const titleBar = () => {
      if (location.hostname !== 'camless.localhost') return;
      const css = getComputedStyle(root), ink = (v) => css.getPropertyValue(v).trim();
      fetch('/api/window/theme', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ light: K.prefs.theme === 'light', bg: ink('--title-bg'), fg: ink('--title-fg') }) }).catch(() => {});
    };
    titleBar();
    K.on('prefs', (k) => {
      if (k !== 'theme') return;
      root.dataset.theme = K.prefs.theme;
      document.body.classList.toggle('light', K.prefs.theme === 'light');
      titleBar();
    });
    const maybe = () => { if (layoutKey() !== built && !busy()) go(); };
    S.on('state', maybe);
    S.on('config', maybe);
    addEventListener('hashchange', go);
    go();
  }

  // The service at the bottom of the bar, always in view: whether it runs, with
  // administrator rights or not, and a button to start or restart it.
  function serviceBadge() {
    const el = h(`<div class="cam-svc"><button type="button" class="st"><i class="dot"></i><span class="lbl"><b>Service</b><small></small></span></button><button type="button" class="act cam-iconbtn"></button></div>`);
    const st = el.firstElementChild, act_ = el.lastElementChild, small = st.querySelector('small');
    st.addEventListener('click', () => { location.hash = 'settings'; });
    act_.addEventListener('click', () => act(act_.dataset.path, {}));
    const upd = () => {
      const sv = S.server;
      if (!sv) return;
      const s = S.status, info = s && s.service, busy = sv.service_busy;
      const apiOff = !s && S.config && S.config.api && S.config.api.enabled === false;
      const [text, tone, tip] = busy ? [`${cap(busy)}…`, 'busy', `The camless service is ${busy}.`]
        : apiOff ? ['Not visible', 'off', 'Local API is off, so this window cannot see the service.']
        : !s ? ['Not running', 'bad', 'The camless service is not running. Curves that camless sets are not applied.']
        : needsAdmin(info) ? ['Not as admin', 'warn', 'Running without administrator rights, so CPU temperature and power are off. Restart it and answer Yes when Windows asks.']
        : info && info.cpu_sensor_error ? ['CPU temp off', 'warn', `Running, but CPU temperature is off: ${info.cpu_sensor_error}`]
        : ['Running', 'ok', info && !linux() ? 'Running as administrator, with CPU temperature and power.' : 'Running.'];
      small.textContent = tone === 'ok' ? 'running' : text;
      el.dataset.tone = tone;
      st.title = tip + ' Open Settings for more.';
      const path = busy || apiOff || !sv.can_start ? null : s ? 'service/restart' : 'service/start';
      act_.hidden = !path;
      if (path && act_.dataset.path !== path) {
        act_.dataset.path = path;
        act_.innerHTML = s ? I.rotate : I.play;
        act_.title = s ? (needsAdmin(info) ? 'Restart as administrator' : 'Restart the service') : 'Start the service';
        act_.setAttribute('aria-label', act_.title);
      }
    };
    S.on('state', upd);
    S.on('config', upd);
    upd();
    return el;
  }

  // " beta" after a beta's version, unless its tag says so already, as 0.5.0-beta.1 does.
  const betaTag = (u) => (u.beta && !/beta/i.test(u.latest || '') ? ' beta' : '');

  // Under the service, only while there is a newer camless: the check at launch found it.
  function updateBadge() {
    const el = h(`<button type="button" class="cam-upd" hidden>${I.download}<span class="lbl"><b></b><small></small></span></button>`);
    const b = el.querySelector('b'), small = el.querySelector('small');
    el.addEventListener('click', () => { if (!S.server.update.busy) updateNow(); });
    const upd = () => {
      const u = S.server && S.server.update;
      el.hidden = !u || !(u.available || u.busy === 'downloading' || u.busy === 'installing');
      if (el.hidden) return;
      const [text, tip] = u.busy ? [`${cap(u.busy)}…`, `${cap(u.busy)} camless ${u.latest}.`]
        : u.error ? ['Update failed', `${u.error} Click to try again.`]
        : ['Update available', `camless ${u.latest}${betaTag(u)} is out; this is ${S.server.app_version}. Click to update.`];
      b.textContent = text;
      small.textContent = `camless ${u.latest}${betaTag(u)}`;
      el.dataset.tone = u.busy ? 'busy' : u.error ? 'bad' : '';
      el.title = tip;
      el.setAttribute('aria-label', `${text}: camless ${u.latest}`);
    };
    S.on('state', upd);
    upd();
    return el;
  }

  function verifyBadge() {
    const el = h(`<button type="button" class="cam-upd verify" hidden>${I.info}<span class="lbl"><b>Unverified hardware</b><small>Tell us if it works</small></span></button>`);
    el.title = `${UNVERIFIED} Click to tell us how it works.`;
    el.setAttribute('aria-label', 'Unverified hardware: tell us if it works');
    el.addEventListener('click', verifyDialog);
    const upd = () => {
      const list = S.status ? unverified() : [];
      el.hidden = !list.length || (K.prefs.verifyReported || []).includes(setupKey(list));
      const t = verifyTitle(list);
      el.querySelector('.lbl b').textContent = t;
      el.setAttribute('aria-label', `${t}: tell us if it works`);
    };
    S.on('state', upd);
    K.on('prefs', upd);
    upd();
    return el;
  }

  /* Software from elsewhere that camless needs: PawnIO and the module for this CPU for
     CPU temperature on Windows, a browser for web pages on the LCD, curl for updates on
     Linux. The service lists its own and checks again every few seconds; the app adds
     what it needs itself. */
  const requirements = () => [].concat((S.status && S.status.service && S.status.service.requirements) || [], (S.server && S.server.requirements) || []);
  const missing = (r) => !!r.needed_because && !r.installed;
  const askKey = (r) => `${r.id}:${r.name}`;
  const lowerFirst = (t) => (/^[A-Z][a-z]/.test(t) ? t[0].toLowerCase() + t.slice(1) : t);
  let askedRequirements = false;

  function requirementStatus(r) {
    const [text, tone] = r.installed ? ['Installed', ''] : r.needed_because ? ['Missing', ' warn'] : ['Not installed', ' off'];
    return h(`<span class="cam-status${tone}">${text}</span>`);
  }

  // Get it opens the page the service names, through the app's own list of links.
  function requirementButtons(r) {
    const out = [];
    if (r.installed) return out;
    if (r.link) out.push(button('Get it', { small: true, onClick: () => act('open-link', { name: r.link }) }));
    if (r.in_app_folder && !S.server.sandbox) out.push(button('Open folder', { small: true, onClick: () => act('open-folder', { app: true }) }));
    return out;
  }

  function requirementHint(r) {
    const why = r.needed_because ? `${esc(sentence(r.needed_because))}` : 'Nothing on this PC needs it now.';
    return `For ${esc(lowerFirst(r.used_for))}. ${why}${r.installed ? '' : ` ${esc(r.how)}`}`;
  }

  const cpuNote = (list) => (list.some((r) => r.id.startsWith('pawnio'))
    ? `Until then, curves on CPU temperature hold the failsafe speed, ${failsafe()}%. The Kraken’s liquid temperature needs none of this. camless looks again every few seconds and starts reading the CPU once everything is in place, without a restart.`
    : 'camless looks again every few seconds, so there is nothing to restart.');

  // Once each time the app starts, while something this PC needs is missing, unless the
  // person said not to ask about it again.
  function requirementsDialog(list) {
    modal({
      title: list.length > 1 ? 'camless needs software from elsewhere' : `camless needs ${list[0].name}`,
      render(body) {
        body.appendChild(h(`<p class="cam-lead"><b>camless found something on this PC that needs ${list.length > 1 ? 'these, and they are' : 'this, and it is'} not installed.</b></p>`));
        const rows = h('<div class="cam-rows cam-box"></div>');
        for (const r of list) rows.appendChild(row(r.name, requirementHint(r), requirementButtons(r)));
        body.appendChild(rows);
        body.appendChild(Object.assign(h('<p class="cam-hint"></p>'), { textContent: `${cpuNote(list)} Settings lists all of it under Software from elsewhere.` }));
      },
      actions: [
        { label: 'Don’t ask again', onClick: () => { K.setPref('requirementsAsked', [...new Set([...(K.prefs.requirementsAsked || []), ...list.map(askKey)])]); toast('camless will not ask about it again. Settings still lists it.'); } },
        { label: 'Later', primary: true },
      ],
    });
  }

  // Only once the service answers, so the dialog has the whole list.
  function askRequirements() {
    if (askedRequirements || !S.status || busy()) return;
    const done = K.prefs.requirementsAsked || [];
    const list = requirements().filter((r) => missing(r) && !done.includes(askKey(r)));
    if (!list.length) return;
    askedRequirements = true;
    requirementsDialog(list);
  }

  // The Settings panel: every program and file camless uses from elsewhere, read again
  // with each state.
  function requirementsPanel(host) {
    const s = K.section(host, 'Software from elsewhere');
    const p = h('<div class="cam-panel cam-rows"></div>');
    s.appendChild(p);
    s.appendChild(Object.assign(h('<p class="cam-hint cam-under"></p>'), { textContent: 'What camless uses that Windows or a Linux desktop may not come with. camless looks again every few seconds.' }));
    let key = null;
    const upd = () => {
      const list = requirements();
      const k = JSON.stringify([list, !!S.status]);
      if (k === key) return;
      key = k;
      p.replaceChildren();
      for (const r of list) p.appendChild(row(r.name, requirementHint(r), [...requirementButtons(r), requirementStatus(r)]));
      if (!S.status) p.appendChild(row('The service is not running', 'Start it to see what it needs, such as PawnIO for CPU temperature on Windows.', null));
    };
    track(S.on('state', upd));
    upd();
    return s;
  }

  function go() {
    built = layoutKey();
    let id = decodeURIComponent(location.hash.slice(1)) || K.prefs.page || 'cooling';
    // A page that is not in the bar, such as Games while it is off, opens Cooling. Until
    // the config loads, Games stays where it is.
    if (!PAGES[id] || (S.config && !navShown(id))) id = 'cooling';
    if (K.prefs.page !== id) K.setPref('page', id);
    if (id !== page) gameOpen = gameCmp = null;
    const top = main.scrollTop;
    if (dispose) dispose();
    K.closeOverlays();
    content.textContent = '';
    dispose = K.withScope(() => {
      alerts(content);
      if (S.server) PAGES[id](content);
      else K.pageHead(content, NAV.find((n) => n.id === id).label);
    });
    root.querySelectorAll('.cam-nav a').forEach((a) => { if (a.dataset.id === id) a.setAttribute('aria-current', 'page'); else a.removeAttribute('aria-current'); });
    main.scrollTop = id === page ? top : 0;
    page = id;
  }

  /* -------------------------------------------------------------- alerts */

  // What needs attention, above every page.
  function currentAlerts() {
    const sv = S.server, out = [];
    if (!sv) return out;
    if (sv.load_error) {
      out.push({ kind: 'error', html: `<b>The config file has a mistake, so camless does not change it.</b> Fix it and this window picks it up.<span class="cam-err">${esc(sv.load_error)}</span>` });
    }
    if (S.st.saveError) out.push({ kind: 'error', html: `<b>The last change was not saved.</b><span class="cam-err">${esc(S.st.saveError)}</span>` });
    const status = S.status;
    if (sv.service_busy === 'testing LCD') {
      out.push({ kind: 'info', html: '<b>Testing the Kraken Z3 display.</b> Watch for a still image, then the liquid temperature.' });
      return out;
    }
    if (sv.service_busy === 'capturing') {
      out.push({ kind: 'info', html: `<b>Kraken Z3 capture</b> ${esc(sv.capture.message)}`,
        button: sv.capture.can_finish ? { label: 'Finish capture', onClick: () => act('capture/stop', {}) } : null });
      return out;
    }
    if (!status) {
      const apiOff = S.config && S.config.api && S.config.api.enabled === false;
      if (sv.service_busy) out.push({ kind: 'info', html: `<b>${cap(sv.service_busy)} the camless service…</b>${linux() ? '' : ' If Windows asks for administrator rights, answer Yes for CPU temperature.'}` });
      else if (apiOff) out.push({ kind: 'warn', html: '<b>Local API is off, so this window cannot see the camless service.</b> Changes are still saved, and the service applies them. Turn Local API on in Settings; it takes effect when the service restarts.' });
      else {
        out.push({
          kind: 'warn',
          html: '<b>The camless service is not running.</b> Curves that camless sets are not applied until it starts; curves stored on a cooler keep running. Changes here are saved.' + (sv.service_note ? `<span class="cam-err">${esc(sv.service_note)}</span>` : ''),
          button: sv.can_start ? { label: 'Start camless', onClick: () => act('service/start', {}) } : null,
        });
      }
      return out;
    }
    if (sv.service_busy) out.push({ kind: 'info', html: `<b>${cap(sv.service_busy)} the camless service…</b>` });
    else if (needsAdmin(status.service)) {
      out.push({
        kind: 'warn',
        id: 'admin',
        html: '<b>The service runs without administrator rights, so CPU temperature and power are off.</b> Curves on CPU temperature hold the failsafe speed. Restart it and answer Yes when Windows asks.',
        button: sv.can_start ? { label: 'Restart as administrator', onClick: () => act('service/restart', {}) } : null,
      });
    }
    if (status.config_error) out.push({ kind: 'error', html: `<b>The service could not apply the saved settings, so it keeps running the previous ones.</b><span class="cam-err">${esc(status.config_error)}</span>` });
    const hot = status.sensors.filter((s) => S.isLiquid(s.id) && s.value != null && s.value >= 55);
    if (hot.length) {
      const max = Math.max(...hot.map((s) => s.value));
      out.push({ kind: 'error', html: `<b>Liquid is at ${K.temp(max)}.</b> Every fan camless controls runs at 100% until it cools below ${K.temp(55, 0)}.` });
    }
    for (const d of status.devices) if (d.error) out.push({ kind: 'warn', html: `<b>${esc(d.name)} is not available.</b> ${esc(cap(d.error))}` });
    for (const d of status.devices) {
      if (!d.connected) continue;
      for (const fan of d.fans) {
        const gpu = fan.gpu_control;
        if (!gpu?.paused && !gpu?.reset_failed) continue;
        const message = gpu.reset_failed
          ? 'camless could not restore automatic fan control. Check the GPU temperature and restore the default fan settings in the driver.'
          : 'The card did not hold the requested speed. camless returned control to the card. Check for other fan apps, then remove and reassign the curve to try again.';
        out.push({ kind: gpu.reset_failed ? 'error' : 'warn', html: `<b>${esc(d.name)} · ${esc(fan.name)}</b> ${message}` });
      }
    }
    // Until a report about them went to GitHub.
    const fresh = (status.unsupported || []).filter((u) => !(K.prefs.reported || []).includes(usbId(u)));
    if (fresh.length) {
      out.push({
        kind: 'info',
        html: `<b>camless found ${fresh.length > 1 ? 'NZXT devices' : 'an NZXT device'} it does not drive yet: ${esc(listText(fresh.map((u) => `${u.product || 'NZXT device'} (${usbId(u)})`)))}.</b> A hardware report on GitHub helps add ${fresh.length > 1 ? 'them' : 'it'}.`,
        button: { label: 'Create report', onClick: reportDialog },
      });
    }
    const fs = status.fans.filter((f) => f.failsafe);
    if (fs.length) {
      const labels = fs.map((f) => fanLabel(f.channel)), brief = labels.map((l) => l.replace(/\s*\(.*\)$/, ''));
      const names = listText(new Set(brief).size === brief.length ? brief : labels);
      // Without administrator rights a curve on the CPU has no reading: one cause, one line.
      const admin = out.find((a) => a.id === 'admin');
      const onCpu = fs.every((f) => { const c = S.fanCfg(f.channel), cv = c && S.curve(c.curve); return cv && cv.sensor && cv.sensor.startsWith('cpu.'); });
      if (admin && onCpu) {
        admin.first = true;
        admin.html = `<b>The service has no administrator rights, so CPU temperature is off.</b> ${esc(names)} ${fs.length > 1 ? 'hold' : 'holds'} the failsafe ${failsafe()}% until CPU temperature is back.`;
      } else out.push({ kind: 'warn', first: true, html: `<b>${esc(names)} ${fs.length > 1 ? 'run' : 'runs'} at the failsafe ${failsafe()}%.</b> ${fs.length > 1 ? 'Their curves have' : 'Its curve has'} no sensor reading.` });
    }
    return out;
  }

  // Whether the warnings are listed one by one.
  let alertsOpen = false;

  function alerts(host) {
    const box = h('<div class="cam-alerts"></div>');
    host.appendChild(box);
    let last = '';
    const upd = () => {
      const list = currentAlerts();
      const key = JSON.stringify([alertsOpen, list.map((a) => [a.kind, a.html, !!a.button])]);
      if (key === last) return;
      last = key;
      box.textContent = '';
      const show = (a) => {
        const el = h(`<div class="cam-alert${a.kind === 'warn' ? ' warn' : a.kind === 'info' ? ' info' : ''}" role="${a.kind === 'error' ? 'alert' : 'status'}">${a.kind === 'info' ? I.info : I.warn}<div class="txt">${a.html}</div></div>`);
        if (a.button) el.appendChild(button(a.button.label, { small: true, onClick: a.button.onClick }));
        box.appendChild(el);
        return el;
      };
      // Errors always show in full; two or more warnings share one line until opened.
      // A fan held at failsafe comes first: it is what changes now.
      const rest = list.filter((a) => a.kind !== 'error').sort((a, b) => !!b.first - !!a.first);
      list.filter((a) => a.kind === 'error').forEach(show);
      if (rest.length < 2 || alertsOpen) {
        rest.forEach(show);
        if (rest.length > 1) { const l = h('<button type="button" class="cam-link">Show fewer</button>'); l.addEventListener('click', () => { alertsOpen = false; upd(); }); box.appendChild(l); }
        return;
      }
      const el = show(rest[0]);
      el.querySelector('.txt').classList.add('one');
      const more = h(`<button type="button" class="cam-link">+${rest.length - 1} more</button>`);
      more.addEventListener('click', () => { alertsOpen = true; upd(); });
      el.appendChild(more);
    };
    track(S.on('state', upd));
    track(S.on('saved', upd));
    track(S.on('config', upd));
    track(K.on('prefs', upd));
    upd();
  }

  function emptyState(host, html) {
    host.appendChild(h(`<div class="cam-panel cam-empty">${html}</div>`));
  }

  /* -------------------------------------------------------------- profiles */

  function unusedName(base) {
    const taken = (S.server.profiles || []).map((p) => p.name.toLowerCase());
    if (!taken.includes(base.toLowerCase())) return base;
    for (let i = 2; ; i++) if (!taken.includes(`${base} ${i}`.toLowerCase())) return `${base} ${i}`;
  }

  // The rules camless's config has for a profile name, which is also a file name.
  function profileNameError(v, except) {
    if (!v) return 'Enter a name.';
    if (/[<>:"/\\|?*\u0000-\u001f]/.test(v)) return 'A profile name cannot contain < > : " / \\ | ? *';
    if (v.endsWith('.')) return 'A profile name cannot end with a dot.';
    if (v.length > 60) return 'Use at most 60 characters.';
    if (/^(con|prn|aux|nul|com\d|lpt\d)$/i.test(v.split('.')[0].trim())) return 'Windows keeps this name for itself.';
    if ((S.server.profiles || []).some((p) => p.name.toLowerCase() === v.toLowerCase() && p.name !== except)) return 'There is already a profile with this name.';
    return '';
  }

  async function switchTo(name) {
    // The setup running now would be lost, so it becomes a profile first.
    if (S.config && !S.config.profile && hasSetup(S.config)) return saveCurrent(name);
    if (!(await act('profiles/switch', { name }))) return false;
    toast(`Switched to ${name}.`);
    return true;
  }

  async function saveCurrent(next) {
    const name = await ask({
      title: next ? 'Keep the current setup' : 'Save as profile',
      text: next ? `The setup running now is in no profile. Save it as one before switching to <b>${esc(next)}</b>, so it is kept.` : 'The setup running now becomes a profile and keeps running.',
      label: 'Profile name', value: unusedName('My setup'), ok: next ? 'Save and switch' : 'Save', validate: (v) => profileNameError(v),
    });
    const from = (S.config && S.config.profile) || '';
    if (!name || !(await act('profiles/save-current', { name }))) return false;
    S.carryMemo(from, name, false);
    if (next) return switchTo(next);
    toast(`Saved as profile ${name}.`);
    return true;
  }

  async function newProfile() {
    let copy = true;
    const name = await ask({
      title: 'New profile', label: 'Name', value: unusedName('Profile'), ok: 'Create', validate: (v) => profileNameError(v),
      extra: (body) => {
        const box = h('<div class="cam-rows cam-box"></div>');
        box.appendChild(row('Start from', null, choice({ options: [{ value: true, label: 'Current setup' }, { value: false, label: 'Nothing' }], value: true, label: 'Start from', onChange: (v) => { copy = v; } })));
        body.appendChild(box);
      },
    });
    if (name && (await act('profiles/create', { name, copy }))) toast(`Created profile ${name}. Switch to it to use it.`);
  }

  async function renameProfile(from) {
    const to = await ask({ title: 'Rename profile', label: 'Name', value: from, ok: 'Rename', validate: (v) => profileNameError(v, from) });
    if (to && to !== from && (await act('profiles/rename', { from, to }))) { S.carryMemo(from, to, true); toast(`Renamed to ${to}.`); }
  }

  async function deleteProfile(name) {
    const ok = await confirmBox({ title: 'Delete profile', text: `Delete <b>${esc(name)}</b>? Its curves, fans, lighting and LCD settings are removed from this PC.`, ok: 'Delete' });
    if (ok && (await act('profiles/delete', { name }))) toast(`Deleted ${name}.`);
  }

  async function importCam() {
    const ok = await confirmBox({
      title: 'Import from NZXT CAM',
      text: "camless reads CAM's active profile from its own files and makes a camless profile of it: cooling curves, fan names, lighting and the LCD mode. CAM is not changed, and what runs now stays until you switch.",
      ok: 'Import',
    });
    if (!ok) return;
    const r = await act('import/cam', {});
    if (r) imported(r.name, r.notes);
  }

  function importFile() {
    document.querySelectorAll('input[type=file].cam-pick').forEach((x) => x.remove());
    const inp = h('<input type="file" class="cam-pick" accept=".toml" hidden>');
    inp.addEventListener('change', async () => {
      const f = inp.files[0];
      inp.remove();
      if (!f) return;
      if (f.size > 1 << 20) { toast(`${f.name} is too large for a camless.toml.`); return; }
      const r = await act('import/file', { name: f.name, text: await f.text() });
      if (r) imported(r.name, []);
    });
    document.body.appendChild(inp);
    inp.click();
  }

  function imported(name, notes) {
    modal({
      title: 'Imported',
      render(body) {
        body.appendChild(h(`<p class="cam-hint cam-lead">It is the new profile <b>${esc(name)}</b>. Switch to it to apply it.</p>`));
        if (notes && notes.length) {
          const ul = h('<ul class="cam-notes"></ul>');
          for (const n of notes) { const li = h('<li></li>'); li.textContent = n; ul.appendChild(li); }
          body.append(h('<p class="cam-hint">Notes from the import:</p>'), ul);
        }
      },
      actions: [{ label: 'Not now' }, { label: 'Switch to it', primary: true, onClick: () => { switchTo(name); } }],
    });
  }

  function profilesDialog() {
    modal({
      title: 'Profiles',
      render(body) {
        body.appendChild(h('<p class="cam-hint cam-lead">A profile is a whole setup: curves, fans, lighting and the LCD. Switching applies it at once.</p>'));
        const list = h('<div class="cam-rows cam-box"></div>');
        body.appendChild(list);
        const draw = K.region(list);
        let key = null;
        const upd = () => {
          const sv = S.server;
          const k = JSON.stringify([sv.profiles, S.config && S.config.profile, hasSetup(S.config)]);
          if (k === key) return;
          key = k;
          draw((host) => {
            const cur = S.config && S.config.profile;
            if (S.config && !cur) {
              host.appendChild(hasSetup(S.config)
                ? row('Current setup', 'In no profile yet. Save it as one to keep it when you switch.', button('Save as profile', { small: true, onClick: () => saveCurrent() }))
                : row('Current setup', 'Empty, and in no profile.', null));
            }
            for (const p of sv.profiles || []) {
              const running = p.name === cur;
              const r = row(p.name, p.error ? `<span class="cam-bad">${esc(p.error)}</span>` : esc(p.summary), null);
              const ctl = r.lastElementChild;
              if (running) ctl.appendChild(h('<span class="cam-status">Running</span>'));
              else {
                const sw = button('Switch', { small: true, primary: true, onClick: () => switchTo(p.name) });
                sw.disabled = !!p.error;
                ctl.appendChild(sw);
              }
              ctl.appendChild(button('Rename', { small: true, onClick: () => renameProfile(p.name) }));
              const del = button('Delete', { small: true, onClick: () => deleteProfile(p.name) });
              del.disabled = running;
              if (running) del.title = 'Switch to another profile before deleting this one.';
              ctl.appendChild(del);
              host.appendChild(r);
            }
          });
        };
        track(S.on('state', upd));
        upd();
      },
      actions: [
        { label: 'New profile', onClick: () => { newProfile(); return false; } },
        // CAM runs on Windows only, so on Linux there are no CAM files to read.
        linux() ? null : { label: 'Import from NZXT CAM', onClick: () => { importCam(); return false; } },
        { label: 'Import file', onClick: () => { importFile(); return false; } },
        { label: 'Done', primary: true },
      ].filter(Boolean),
    });
  }

  // The profile picker in the Cooling and Lighting page heads.
  function profileControls() {
    const NONE = '\u0000', MANAGE = '\u0001';
    const wrap = h('<div class="cam-profile"><span class="cam-small">Profile</span></div>');
    const opts = () => {
      const o = (S.server.profiles || []).map((p) => ({ value: p.name, label: p.name, desc: p.error ? 'has a mistake' : '' }));
      if (S.config && !S.config.profile) o.unshift({ value: NONE, label: 'No profile' });
      o.push({ value: MANAGE, label: 'Manage profiles…', sep: true });
      return o;
    };
    const value = () => (S.config && S.config.profile) || NONE;
    const sel = select({ options: opts(), value: value(), label: 'Profile', onChange: async (v) => {
      if (v === MANAGE) { sel.set(value()); profilesDialog(); return; }
      if (v === NONE || !(await switchTo(v))) sel.set(value());
    } });
    wrap.append(sel);
    let key = '';
    track(S.on('state', () => { const k = JSON.stringify([opts(), value()]); if (k !== key) { key = k; sel.setOptions(opts(), value()); } }));
    return wrap;
  }

  /* -------------------------------------------------------------- fan looks */

  /* Which NZXT fans are on each lighting channel, for the pictures and effects. CAM
     asks for this; camless guesses from what the device reports and keeps any
     correction with this PC's window settings. */
  const FAN_MODELS = [
    { value: 'core', label: 'RGB Core', hint: 'LEDs in the hub', leds: 8 },
    { value: 'duo', label: 'RGB Duo', hint: 'LED rings on both sides', leds: 20 },
    { value: 'rgb', label: 'RGB', hint: 'LED ring on the front', leds: 12 },
    { value: 'plain', label: 'without RGB', hint: 'No LEDs', leds: 0 },
    // Not a fan: a channel can have a strip instead, such as the one in an NZXT case.
    // 10 LEDs, as the HUE 2 strip of 300 mm and the strip CAM shows in an H510 Elite.
    { value: 'strip', label: 'LED strip', hint: 'LEDs in a row', leds: 10 },
  ];
  const FAN_FINISH = {
    black: { frame: '#1c1d21', pad: '#2a2c32', well: '#0a0b0d', blade: '#4b4e58', hub: '#26282d' },
    white: { frame: '#dfe0e4', pad: '#f2f3f5', well: '#1d1f24', blade: '#e9ebef', hub: '#cfd1d6' },
  };

  // The most a Hue 2 controller names on one channel.
  const MOST_ON_CHANNEL = 6;
  // F360 RGB Core is three F120 RGB Core, F280 RGB two F140 RGB, and so on. A channel
  // with fans counts as fans; one with only strips, underglow or a cable comb as strips.
  function guessFan(lightId) {
    const l = S.lights().find((x) => x.id === lightId);
    let model = null, size = 120, count = 0, strips = 0, series = null, other = false;
    for (const a of (l && l.hw && l.hw.accessories) || []) {
      if (/LED Strip|Underglow|Cable Comb/i.test(a)) { strips++; continue; }
      // AER RGB 2 fans have their LEDs round the frame, as the F RGB do, so they are
      // drawn as those, under their own name.
      const aer = /^(AER RGB(?: 2)?)(?:\s+(\d{3}) mm)?$/i.exec(a.trim());
      if (aer) {
        size = +aer[2] === 140 ? 140 : 120;
        count++;
        model = model || 'rgb';
        series = series || aer[1];
        continue;
      }
      const m = /^F(\d{3})\s+RGB(?:\s+(Core|Duo))?$/i.exec(a.trim());
      if (!m) continue;
      const mm = +m[1];
      size = mm % 140 === 0 ? 140 : 120;
      count += Math.max(1, Math.round(mm / size));
      model = m[2] ? m[2].toLowerCase() : 'rgb';
      other = true;
    }
    if (model) return Object.assign({ model, size, count: clamp(count, 1, MOST_ON_CHANNEL) }, series && !other ? { series } : {});
    return strips ? { model: 'strip', count: clamp(strips, 1, MOST_ON_CHANNEL) } : null;
  }
  // What was picked by hand for a channel. Up to 0.6.3-beta.11 the window counted to
  // three, so a three saved then gives way where the device reports more of the same.
  // A pick saved since says how far it could count, in `of`.
  function ownPick(lightId, guess = guessFan(lightId)) {
    const mine = (K.prefs.fans || {})[lightId];
    if (!mine || mine.of || mine.count !== 3 || !guess || guess.count <= 3) return mine;
    if (['model', 'size'].some((k) => k in guess && mine[k] !== guess[k])) return mine;
    return { ...mine, count: guess.count };
  }
  function fanSpec(lightId) {
    const guess = guessFan(lightId);
    const { series, of, ...f } = Object.assign({ model: 'rgb', size: 120, color: 'black', count: 1 }, guess, ownPick(lightId, guess));
    // The reported fans' own name, while what is set matches them.
    return guess && guess.series && f.model === guess.model && f.size === guess.size ? Object.assign(f, { series: guess.series }) : f;
  }
  const fanModel = (f) => FAN_MODELS.find((m) => m.value === f.model) || FAN_MODELS[2];
  // One fan's name, as on the box: F140 RGB, AER RGB 2.
  const fanShortName = (f) => (f.model === 'strip' ? 'LED strip' : f.model === 'plain' ? `${f.size} mm fan without RGB` : f.series || `F${f.size} ${fanModel(f).label}`);
  const fanModelName = (f) => (f.series ? `${f.series} ${f.size} mm` : fanShortName(f));
  // The device named what is on its other channels and nothing here, and nobody said otherwise.
  const nothingOn = (lightId) => !(K.prefs.fans || {})[lightId] && !likelyStrip(lightId) && !!S.lights().find((x) => x.id === lightId)?.hw?.empty;
  const fanText = (lightId, withColor = true) => { if (nothingOn(lightId)) return 'Nothing detected'; const f = fanSpec(lightId); return `${f.count > 1 ? f.count + ' × ' : ''}${fanModelName(f)}${withColor && f.model !== 'strip' ? ', ' + f.color : ''}`; };
  const isStrip = (lightId) => fanSpec(lightId).model === 'strip';
  const reported = (lightId) => { const l = S.lights().find((x) => x.id === lightId); return ((l && l.hw && l.hw.accessories) || []).filter((a) => a !== 'simulated'); };
  // A Smart Device V2 that did not say what is on LED 1. In NZXT's cases that is
  // usually the case's strip (an H510 Elite in camless #88, an H210i in liquidctl #364),
  // but not always (an H510 Elite with fans there, liquidctl #338), so camless asks.
  const likelyStrip = (lightId) => /^smart-device-v2(#\d+)?\/led1$/.test(lightId) && !reported(lightId).length;
  // Where the Plugged in row's answer comes from.
  const fanSource = (lightId) => ((K.prefs.fans || {})[lightId] ? ' · set by you' : guessFan(lightId) || nothingOn(lightId) ? '' : ' · not read from the device');

  // The light channel a fan's LEDs are on: led2 for fan2, the RGB header for a cooler's
  // fans. Not a channel with a strip: on a Smart Device V2 the case's strip is on led1.
  function lightForFan(fanId) {
    const f = S.fan(fanId);
    if (!f || !f.device || f.pump) return null;
    // The Z390 has three independent LED headers and six USB fan channels.
    if (f.dev.split('#')[0] === 'nzxt-n7-z390') return null;
    const lights = f.device.lights.map((l) => `${f.dev}/${l.id}`).filter((l) => !onHead(l));
    const num = (s) => (/(\d+)$/.exec(s) || [])[1];
    const n = num(fanId.split('/')[1]);
    const id = (n && lights.find((x) => num(x) === n)) || (lights.length === 1 ? lights[0] : null);
    // An empty fan port next to a channel that names its fans: those get their speed
    // elsewhere, such as a cooler's fans on the pump (#126).
    if (id && f.hw && f.hw.connected === false && reported(id).length) return null;
    return id && !isStrip(id) ? id : null;
  }
  // RGB fans the device names on a channel, whichever port turns them.
  const namesFans = (lightId) => reported(lightId).length > 0 && !isStrip(lightId);
  // The speed of the fans on a channel; a usual one where no port is known to be theirs.
  const lightRpm = (lightId, fanId) => (fanId ? rpmOf(fanId) : namesFans(lightId) ? 600 : 0);

  const dim = (leds, k) => leds.map((c) => [c[0] * k, c[1] * k, c[2] * k]);
  function mean(leds) {
    const s = [0, 0, 0];
    for (const c of leds) { s[0] += c[0]; s[1] += c[1]; s[2] += c[2]; }
    return s.map((v) => v / Math.max(1, leds.length));
  }

  // One fan from the front, in its model and color; leds are its share of the channel.
  function drawFan(ctx, cx, cy, r, angle, leds, f, blur = 0) {
    const P = FAN_FINISH[f.color] || FAN_FINISH.black;
    const s = r * 1.08;
    ctx.save();
    ctx.fillStyle = P.frame;
    D.roundRect(ctx, cx - s, cy - s, s * 2, s * 2, r * 0.16);
    ctx.fill();
    ctx.fillStyle = P.pad;
    for (const dx of [-1, 1]) for (const dy of [-1, 1]) { ctx.beginPath(); ctx.arc(cx + dx * s * 0.8, cy + dy * s * 0.8, r * 0.075, 0, TAU); ctx.fill(); }
    ctx.fillStyle = P.well;
    ctx.beginPath(); ctx.arc(cx, cy, r * 0.97, 0, TAU); ctx.fill();
    const lit = leds.length > 0;
    if (f.model === 'duo' && lit) {
      // The front ring, with the back one showing through behind the blades.
      const half = Math.ceil(leds.length / 2);
      D.ledRing(ctx, cx, cy, r * 0.83, dim(leds.slice(half), 0.5), r * 0.04, 0);
      D.ledRing(ctx, cx, cy, r * 0.925, leds.slice(0, half), r * 0.08, 0);
    } else if (f.model === 'rgb' && lit) {
      D.ledRing(ctx, cx, cy, r * 0.925, leds, r * 0.05, 0);
    }
    ctx.translate(cx, cy);
    ctx.save();
    ctx.rotate(angle);
    const b = clamp(blur, 0, 1);
    ctx.fillStyle = P.blade;
    for (let k = 0; k < 7; k++) {
      ctx.save();
      ctx.rotate((k * TAU) / 7);
      ctx.globalAlpha = 1 - b * 0.55;
      ctx.beginPath();
      ctx.moveTo(r * 0.24, -r * 0.05);
      ctx.bezierCurveTo(r * 0.45, -r * 0.32, r * 0.78, -r * 0.3, r * 0.82, -r * 0.08);
      ctx.bezierCurveTo(r * 0.7, r * 0.06, r * 0.45, r * 0.12, r * 0.24, r * 0.1);
      ctx.closePath();
      ctx.fill();
      ctx.restore();
    }
    if (b > 0.05) {
      ctx.globalAlpha = b * 0.3;
      ctx.beginPath(); ctx.arc(0, 0, r * 0.8, 0, TAU); ctx.arc(0, 0, r * 0.24, 0, TAU, true); ctx.fill();
      ctx.globalAlpha = 1;
    }
    ctx.restore();
    if (f.model === 'core' && lit) {
      // The LEDs sit in the hub and light the blades from the middle.
      const c = mean(leds);
      ctx.globalCompositeOperation = 'lighter';
      ctx.fillStyle = D.glowAt0(c, 0.5, r * 0.2, r * 0.82);
      ctx.beginPath(); ctx.arc(0, 0, r * 0.82, 0, TAU); ctx.fill();
      ctx.globalCompositeOperation = 'source-over';
      ctx.fillStyle = P.hub;
      ctx.beginPath(); ctx.arc(0, 0, r * 0.28, 0, TAU); ctx.fill();
      D.ledRing(ctx, 0, 0, r * 0.19, leds, r * 0.09, 0);
      ctx.fillStyle = P.hub;
      ctx.beginPath(); ctx.arc(0, 0, r * 0.11, 0, TAU); ctx.fill();
    } else {
      ctx.fillStyle = P.hub;
      ctx.beginPath(); ctx.arc(0, 0, r * 0.25, 0, TAU); ctx.fill();
    }
    ctx.restore();
  }

  // Strips seen from the front, one under another: a dark bar with its LEDs in a row.
  function drawStrips(ctx, w, hh, strips) {
    const n = Math.max(1, strips.length);
    const bw = Math.min(w * 0.86, hh * 1.6), bh = Math.min(bw * 0.09, hh / (n * 2.2));
    ctx.save();
    strips.forEach((leds, i) => {
      const x = (w - bw) / 2, y = hh / 2 + (i - (n - 1) / 2) * bh * 2.2 - bh / 2;
      ctx.fillStyle = '#1c1d21';
      D.roundRect(ctx, x, y, bw, bh, bh / 2); ctx.fill();
      const step = bw / Math.max(1, leds.length), r = Math.min(step * 0.3, bh * 0.32);
      leds.forEach((c, k) => {
        const cx = x + step * (k + 0.5), cy = y + bh / 2;
        if ((c[0] + c[1] + c[2]) / 765 >= 0.02) {
          ctx.globalCompositeOperation = 'lighter';
          ctx.translate(cx, cy);
          ctx.fillStyle = D.glowAt0(c, 0.42, 0, r * 3.4);
          ctx.beginPath(); ctx.arc(0, 0, r * 3.4, 0, TAU); ctx.fill();
          ctx.translate(-cx, -cy);
          ctx.globalCompositeOperation = 'source-over';
        }
        ctx.fillStyle = S.color.css(c);
        ctx.beginPath(); ctx.arc(cx, cy, r, 0, TAU); ctx.fill();
      });
    });
    ctx.restore();
  }

  // The LEDs of every fan on a channel as one chain, so effects run across them.
  function fanLeds(lightId, f, time) {
    const L = fanModel(f).leds;
    if (!L || !lightId) return () => [];
    const all = S.renderLight(S.lightOf(lightId), time, L * f.count);
    return (i) => all.slice(i * L, (i + 1) * L);
  }

  const rpmOf = (fanId) => { const f = S.fan(fanId); return (f && f.hw && f.hw.rpm) || 0; };
  // A cooler without a screen that lights NZXT's logo, most with a ring of LEDs around
  // it: the Kraken X2, M22 and X3, and the Asetek ones before them.
  function logoCooler(dev) {
    const d = S.device(dev), has = (id) => d.lights.some((l) => l.id === id);
    return !!d && !d.lcd && has('logo') && (has('ring') || d.fans.some((f) => f.pump));
  }
  // A light in the cooler's head itself, not on something plugged in.
  const onHead = (id) => { const [dev, ch] = id.split('/'); return ch === 'ring' || (ch === 'logo' && logoCooler(dev)); };
  function logoHeadOpts(dev, time, o = {}) {
    const ring = S.lights().find((l) => l.id === `${dev}/ring`);
    return Object.assign({
      leds: ring ? S.renderLight(S.lightOf(ring.id), time, ring.leds) : null,
      logo: S.renderLight(S.lightOf(`${dev}/logo`), time, 1)[0], font: FONT,
    }, o);
  }
  const ringOf = (dev, time) => (S.lights().some((l) => l.id === `${dev}/ring`) ? S.renderLight(S.lightOf(`${dev}/ring`), time, 24) : null);
  function headOpts(dev, time, o = {}) {
    const liquid = S.value(`${dev}.liquid`), d = S.device(dev);
    // A saved Z3 URL alone never starts a display session.
    const showing = d?.z3_web && ['preview', 'live'].includes(d.z3_web.stage) && d.z3_web.images;
    const own = !d || !d.lcd ? { mode: 'liquid', brightness: 100 } : d.lcd.frames === false && !showing ? { ...S.lcdOf(dev), mode: 'liquid' } : S.lcdOf(dev);
    // The service dims a screen it sets with every light, by the global brightness. One
    // without an entry in the config it leaves alone.
    const managed = ((S.config && S.config.lcd) || []).some((l) => l.device === dev);
    const lcd = managed ? { ...own, brightness: Math.round(((own.brightness ?? 100) * S.allBrightness()) / 100) } : own;
    return Object.assign({
      leds: ringOf(dev, time), liquid, lcd,
      sensors: { cpu: S.value('cpu.temp'), gpu: S.value('gpu.temp'), liquid },
      font: FONT, rotation: 0,
    }, o);
  }

  /* -------------------------------------------------------------- cooling */

  const PRESET_OPTS = [{ value: 'fixed', label: 'Fixed' }, { value: 'silent', label: 'Silent' }, { value: 'performance', label: 'Performance' }, { value: 'custom', label: 'Custom' }];
  const KIND = { graph: 'Graph', fixed: 'Fixed', mix: 'Mix', trigger: 'Trigger' };
  const MIX = { max: 'Highest', min: 'Lowest', average: 'Average', sum: 'Sum' };
  // The curve a point is being dragged on, so cards that share it follow.
  let dragging = null;

  function editCurve(name, patch, final) {
    dragging = final ? null : name;
    S.edit((c) => {
      const x = (c.curve || []).find((k) => k.name === name);
      if (!x) return;
      if (patch.points) x.points = patch.points;
      if (patch.duty != null) x.duty = patch.duty;
    }, { live: !final, what: final ? 'curve' : 'drag' });
  }

  function describeCurve(c) {
    if (c.kind === 'graph') return `${S.sourceLabel(c.sensor)}, ${c.points.length} point${c.points.length === 1 ? '' : 's'}`;
    if (c.kind === 'fixed') return `Fixed at ${c.duty}%`;
    if (c.kind === 'mix') return `${MIX[c.function] || c.function} of ${listText(c.curves)}`;
    return `${S.sourceLabel(c.sensor)}: ${c.load_duty}% from ${reading(c.sensor, c.load_at)}, back to ${c.idle_duty}% at ${reading(c.sensor, c.idle_at)}`;
  }

  // Liquid first, then CPU and GPU, then everything else the daemon reads.
  function sourceOptions(current) {
    const rank = (s) => (S.isLiquid(s.id) ? 0 : s.id === 'cpu.temp' ? 1 : s.id === 'gpu.temp' ? 2 : s.unit === 'celsius' ? 3 : s.unit === 'percent' ? 4 : 5);
    const opts = S.sensors().slice().sort((a, b) => rank(a) - rank(b)).map((s) => ({ value: s.id, label: S.sourceLabel(s.id), desc: s.value == null ? 'no reading' : reading(s.id, s.value) }));
    if (current && !opts.some((o) => o.value === current)) opts.push({ value: current, label: current, desc: 'not found' });
    return opts;
  }

  function curveOpts(nameOf, fanId) {
    const cur = () => S.curve(nameOf());
    return {
      model: () => {
        const c = cur(), f = fanId ? S.fan(fanId) : null;
        const minDuty = f && !f.hw?.gpu_control ? f.minDuty : 0;
        if (c && c.kind === 'fixed') return { kind: 'fixed', duty: c.duty, range: [20, 100], minDuty };
        if (!c || c.kind !== 'graph') return { kind: 'fixed', duty: 0, range: [20, 100], disabled: true };
        // The cooler's own floor applies to what it stores, by its liquid temperature.
        const floor = !!f && f.onDeviceCurves && c.sensor === `${f.dev}.liquid`;
        return { kind: 'graph', points: c.points, range: S.range(c.sensor, c.points), minDuty, floor };
      },
      set: (patch, final) => editCurve(nameOf(), patch, final),
      // A curve without a reading has no place on its own line.
      live: () => {
        const fv = fanId && S.fanValue(fanId);
        if (fv && fv.failsafe) return { x: null, y: failsafe(), hold: true };
        const c = S.curve(nameOf()), v = S.curveValue(nameOf());
        return c && c.kind !== 'fixed' && v && v.duty != null && !(c.kind === 'graph' && v.input == null) ? { x: v.input, y: v.duty } : null;
      },
      // A fixed curve has no sensor, so its axis has no values.
      xLabel: (t) => { const c = cur(); return c && c.sensor ? axisText(c.sensor, t) : ''; },
      // Where the source counts as warm: the same mark as on its dial.
      warmFrom: () => { const c = cur(), w = c && c.kind === 'graph' ? tempLimits(c.sensor)[0] : Infinity; return Number.isFinite(w) ? w : null; },
      heat: (t) => { const c = cur(); return c && c.kind === 'graph' ? heatColor(c.sensor, t) : null; },
      liveLabel: (x, y) => (fanId && (S.fanValue(fanId) || {}).failsafe ? (cur() && cur().kind === 'graph' ? `No ${S.sourceLabel(cur().sensor)}, failsafe ${Math.round(y)}%` : `Failsafe ${Math.round(y)}%`) : x == null || !cur() ? `${Math.round(y)}%` : `Now ${reading(cur().sensor, x)} → ${Math.round(y)}%`),
      onFrame: (fn) => S.on('frame', fn),
    };
  }

  // A channel the way CAM draws it: name, live speed, presets, source, curve.
  function coolingCard(id) {
    const f0 = S.fan(id);
    const lightId = lightForFan(id);
    const el = h(`<section class="cam-panel cam-ch">
      <div class="cam-ch-head">
        <div class="names"><h3 class="cam-ch-name"></h3></div>
        <div class="cam-ch-live"><span class="rpm"><b class="num">--</b> RPM</span><span class="duty num"><b>--</b><small>%</small></span></div>
        <button type="button" class="cam-iconbtn" data-a="more">${I.more}</button></div>
      <p class="cam-ch-sub" hidden></p>
      <div class="presets"></div>
      <p class="cam-ch-note" hidden>${I.warn}<span></span></p>
      <p class="cam-ch-share" hidden></p>
      <div class="cam-ch-fixed" hidden><span>Speed</span></div>
      <div class="cam-ch-spark" hidden ><span class="cap">RPM, last 10 min</span><div class="y"><span></span><span></span><span>0</span></div><svg viewBox="0 0 100 40" preserveAspectRatio="none" aria-hidden="true"><path class="grid" vector-effect="non-scaling-stroke" d="M0,0H100M0,20H100M0,40H100"/><polyline fill="none" vector-effect="non-scaling-stroke"/></svg><div class="x"><span>10 min</span><span>now</span></div></div>
      <div class="cam-ch-plot"><div class="cam-ch-curve"></div><button type="button" class="cam-link cam-ch-edit" data-a="edit" hidden>Edit</button><p class="cam-ch-floor" hidden><i aria-hidden="true"></i><span></span></p></div>
      <p class="cam-ch-off" hidden></p>
    </section>`);
    const $ = (s) => el.querySelector(s);
    const name = $('.cam-ch-name'), sub = $('.cam-ch-sub'), more = $('[data-a=more]');
    const nameOf = () => { const c = S.fanCfg(id); return c && c.curve; };
    const cur = () => S.curve(nameOf());
    const pc = choice({ options: PRESET_OPTS, value: S.preset(id), label: 'Preset', onChange: (p) => S.setPreset(id, p) });
    $('.presets').appendChild(pc);
    const src = select({ options: sourceOptions(), value: null, label: 'Source', prefix: 'Follows', onChange: (s) => S.setSource(id, s) });
    // What the curve acts on now, at the end of the control that picks it.
    const srcNow = h('<span class="now num"></span>');
    src.querySelector('.v').after(srcNow);
    $('.presets').appendChild(src);
    const box = $('.cam-ch-curve'), sparkBox = $('.cam-ch-spark');
    // A fixed speed has no curve to edit; what is worth showing is whether the fan holds it.
    async function spark() {
      if (!S.status) return;
      let r = null;
      try { r = await S.api('GET', `history?span=600&ids=${encodeURIComponent(`${id}.rpm`)}`); } catch (e) { return; }
      const vals = ((r && r.series[`${id}.rpm`]) || { avg: [] }).avg.filter((v) => v != null);
      const top = Math.max(500, Math.ceil((Math.max(0, ...vals) * 1.1) / 500) * 500);
      const labels = sparkBox.querySelector('.y').children;
      labels[0].textContent = K.rpm(top);
      labels[1].textContent = K.rpm(top / 2);
      sparkBox.querySelector('polyline').setAttribute('points', vals.length < 2 ? '' : vals.map((v, i) => `${((100 * i) / (vals.length - 1)).toFixed(1)},${(40 - (40 * v) / top).toFixed(1)}`).join(' '));
    }
    const sparkTimer = setInterval(() => { if (!document.hidden && el.classList.contains('is-fixed')) spark(); }, 30e3);
    track(() => clearInterval(sparkTimer));
    // The page's head has the temperatures and a banner says what went wrong: the card repeats neither.
    const cardOpts = Object.assign(curveOpts(nameOf, id), { liveLabel: () => '', warmFrom: null });
    const ed = new window.CurveEditor(box, Object.assign(cardOpts, { pad: { l: 40, r: 14, t: 8, b: 26 }, pointR: 3, yStep: 25, quiet: true, xStep: (span) => (span > 200 ? 0 : span > 50 ? 20 : 10) }));
    track(() => ed.destroy());
    const note = $('.cam-ch-note'), share = $('.cam-ch-share'), off = $('.cam-ch-off');
    const floorNote = $('.cam-ch-floor'), fixedBox = $('.cam-ch-fixed');
    function setFixed(v, final) {
      const f = S.fan(id);
      const duty = v === 0 && f?.hw?.gpu_control ? 0 : Math.max(v, f?.minDuty || 0);
      editCurve(nameOf(), { duty }, final);
    }
    const fixedSlider = slider({ min: 0, max: 100, value: 0, label: 'Fixed speed', format: (v) => `${v}%`,
      onInput: (v) => setFixed(v, false), onChange: (v) => setFixed(v, true) });
    fixedBox.appendChild(fixedSlider);
    const rpmB = $('.rpm b'), dutyB = $('.duty b');
    more.addEventListener('click', () => fanSettings(id));
    share.addEventListener('click', (e) => { if (e.target.closest('[data-a=fork]')) { S.fork(id); toast(`${S.fanName(id)} has its own curve now.`); } });
    off.addEventListener('click', (e) => {
      if (e.target.closest('[data-a=edit]') && cur()) curveDialog(cur().name);
      if (e.target.closest('[data-a=scan]')) scanDialog(f0.dev);
    });
    $('.cam-ch-edit').addEventListener('click', () => { if (cur()) curveDialog(cur().name); });

    // What stands in the way of a curve here, under the channel's name.
    const stateText = (f) => (f.missing && S.status ? 'Not found now' : f.hw && f.hw.connected === false ? 'No fan detected' : headerText(f.hw));

    function subText(f) {
      const parts = [];
      if (lightId && !nothingOn(lightId)) parts.push(fanText(lightId, false));
      if (f.minDuty) parts.push(f.hw?.gpu_control ? `Manual minimum ${f.minDuty}%, 0% returns control to the card` : `Never below ${f.minDuty}%`);
      if (f.hw && f.hw.connected === false) parts.push('No fan detected');
      if (headerText(f.hw)) parts.push(headerText(f.hw));
      if (f.missing && S.status) parts.push('Not found now');
      return parts.join(', ');
    }

    function refresh(what) {
      if (what === 'drag') {
        const c = cur();
        if (!c || c.name !== dragging) return;
        if (c.kind === 'fixed') fixedSlider.set(c.duty);
        else if (!box.classList.contains('ce-dragging')) ed.updateDrag();
        return;
      }
      const f = S.fan(id) || f0, c = cur(), p = S.preset(id);
      name.textContent = S.fanName(id);
      el.setAttribute('aria-label', fanLabel(id));
      more.setAttribute('aria-label', `${S.fanName(id)} settings`);
      more.title = 'Name, curve and limits';
      // The fan model and the floor are for the tooltip; a port with no fan must be seen.
      name.title = subText(f);
      sub.textContent = stateText(f);
      sub.hidden = !sub.textContent;
      pc.set(p);
      const shown = p !== 'none' && p !== 'advanced';
      const fixed = shown && c.kind === 'fixed';
      src.hidden = !shown;
      // A fixed speed follows nothing, but its tabs stay where they are on every other card.
      src.style.visibility = fixed ? 'hidden' : '';
      box.hidden = !shown || fixed;
      $('.cam-ch-plot').hidden = box.hidden;
      $('.cam-ch-edit').hidden = p !== 'custom';
      sparkBox.hidden = !fixed;
      const wasFixed = el.classList.contains('is-fixed');
      el.classList.toggle('is-fixed', fixed);
      if (fixed && !wasFixed) spark();
      fixedBox.hidden = !fixed;
      if (fixed) fixedSlider.set(c.duty);
      off.hidden = shown;
      const floors = shown && !fixed && !!f.onDeviceCurves && c.kind === 'graph' && c.sensor === `${f.dev}.liquid`;
      const least = shown && !fixed && f.minDuty ? f.minDuty : 0;
      floorNote.hidden = !floors && !least;
      floorNote.classList.toggle('least', !!least);
      if (least) { floorNote.lastElementChild.textContent = `Never below ${least}%`; floorNote.title = 'This device does not run slower than this.'; }
      if (least && f.hw?.gpu_control) {
        floorNote.lastElementChild.textContent = `0% auto · min ${least}%`;
        floorNote.title = 'At 0% the card controls the fans and decides whether to stop them.';
      }
      if (floors) { floorNote.lastElementChild.textContent = `${least ? `Never below ${least}%, cooler` : 'Cooler'} takes over at ${K.temp(45, 0)}`; floorNote.title = `The cooler runs this curve itself, so it keeps working when camless is closed. It speeds up on its own from ${K.temp(45, 0)}, whatever the curve says.`; }
      if (p === 'none' && f.hw?.gpu_control) off.textContent = 'The card controls this fan. Pick a preset to control it.';
      // A preset does nothing on a header no scan has seen a fan follow, so the card does not ask for one.
      else if (p === 'none' && f.hw?.needs_scan && !f.hw.scan) off.innerHTML = 'camless sets a header only after a scan saw a fan follow it. <button type="button" class="cam-link" data-a="scan">Scan the headers</button>';
      // A cooler whose channels share their temperatures: camless stores nothing on it until one has a preset.
      else if (p === 'none' && f.hw?.resets_others) off.innerHTML = S.fans().some((x) => x.dev === f.dev && x.id !== id && x.hw?.resets_others && S.preset(x.id) !== 'none')
        ? '<b class="lead">Running a default curve</b>The cooler needs its pump and fans on the same temperatures, so this one got a default curve with the other\'s preset. Pick a preset above to give it its own.'
        : '<b class="lead">Running the cooler\'s own curves</b>Pick a preset above to control it with camless. That replaces the curves on the pump and the fans, for as long as the cooler has power.';
      else if (p === 'none') off.innerHTML = '<b class="lead">Not managed by camless</b>The device keeps its last setting. Pick a preset above to control it.';
      else if (p === 'advanced') off.innerHTML = `Follows <b>${esc(c.name)}</b>, a ${c.kind} curve: ${esc(describeCurve(c))}. <button type="button" class="cam-link" data-a="edit">Edit curve</button>`;
      if (shown) {
        const sensor = c.kind === 'graph' ? c.sensor : S.defaultSensor(id);
        src.setOptions(sourceOptions(sensor), sensor);
        src.setDisabled(c.kind !== 'graph');
      }
      const u = c ? S.users(c.name) : { fans: [], mixes: [] };
      const others = u.fans.filter((x) => x !== id).map(fanLabel);
      const bits = [];
      if (others.length) bits.push(`Also drives ${esc(listText(others))}.`);
      if (u.mixes.length) bits.push(`Part of ${esc(listText(u.mixes))}.`);
      share.hidden = !bits.length;
      if (bits.length) share.innerHTML = `${I.info}<span>${bits.join(' ')} </span>${others.length ? '<button type="button" class="cam-link" data-a="fork">Give this fan its own curve</button>' : ''}`;
      // While a point is dragged, the editor draws itself; cards sharing the curve follow.
      if (what !== 'drag' || (c && c.name === dragging && !box.classList.contains('ce-dragging'))) ed.render();
      live();
    }

    function live() {
      const f = S.fan(id), v = S.fanValue(id), c = cur();
      rpmB.textContent = K.rpm(f && f.hw ? f.hw.rpm : null);
      const gpu = f?.hw?.gpu_control;
      const duty = gpu ? f.hw.duty : v?.duty ?? f?.hw?.duty;
      if (gpu) {
        const request = v?.duty;
        sub.textContent = gpu.reset_failed ? 'Automatic control could not be restored'
          : gpu.paused ? 'Control paused · GPU automatic'
          : request === 0 ? '0% requested · GPU automatic'
          : request != null ? `Requested ${request}%${gpu.retried ? ' · retried' : ''}` : '';
        sub.hidden = !sub.textContent;
        dutyB.parentElement.title = 'Fan speed reported by the GPU driver';
      } else if (f) {
        // A scan changes what a motherboard header can do while the card is open.
        const t = stateText(f);
        if (sub.textContent !== t) { sub.textContent = t; sub.hidden = !t; name.title = subText(f); }
      }
      dutyB.textContent = duty == null ? '--' : Math.round(duty);
      const reads = c && c.kind === 'graph' ? S.value(c.sensor) : null;
      srcNow.textContent = c && c.kind === 'graph' && reads == null ? 'N/A' : reads == null ? '' : reading(c.sensor, reads, 0);
      const failing = !!(v && v.failsafe);
      // With a plot on the card, its own label says this.
      note.hidden = !failing || !box.hidden;
      el.classList.toggle('failsafe', failing);
      // The line that holds the speed now gets the label; a device's minimum waits.
      floorNote.classList.toggle('hold', failing);
      if (failing) { floorNote.hidden = false; floorNote.classList.add('least'); floorNote.lastElementChild.textContent = `Failsafe ${failsafe()}%`; floorNote.title = ''; }
      // Beside the line it names; under it when the line is too near the top.
      const lineY = ed.y(failsafe());
      floorNote.style.bottom = failing ? `${Math.round(lineY < 17 ? ed.h - lineY - 18 : ed.h - lineY + 3)}px` : '';
      if (failing) {
        const what = c && c.kind === 'graph' ? `No reading from ${S.sourceLabel(c.sensor)}.` : 'This curve has no reading.';
        note.lastElementChild.textContent = what;
      }
    }

    track(S.on('config', refresh));
    track(S.on('state', live));
    track(K.on('prefs', (k) => { if (k === 'unit') ed.render(); else if (k === 'fans') refresh(); }));
    refresh();
    return el;
  }

  /* The hardware on a card: the pump head, or one of the channel's fans spinning at its
     speed and lit as on the Lighting page. A fan opens the model picker. */
  // Makes other channels follow this channel's curve. They share it from then on.
  function applyDialog(id) {
    const name = S.fanCfg(id) && S.fanCfg(id).curve;
    if (!name) return;
    const others = S.fans().filter((f) => f.id !== id);
    const picked = new Set();
    modal({
      title: 'Apply this curve to other channels',
      render(body, api) {
        body.appendChild(h(`<p class="cam-hint cam-lead">The channels you pick follow <b>${esc(name)}</b> (${esc(describeCurve(S.curve(name)))}). It stays one curve: a later change applies to all of them, until one gets its own curve again.</p>`));
        for (const f of others) {
          const c = S.fanCfg(f.id);
          const now = c && c.curve === name ? 'already follows it' : f.hw?.gpu_control ? '0% returns control to the card' : f.minDuty ? `never below ${f.minDuty}%` : c && c.curve ? `follows ${c.curve}` : '';
          const lab = h(`<label class="cam-check"><input type="checkbox"><span>${esc(fanLabel(f.id))}</span><small>${esc(now)}</small></label>`);
          const box = lab.querySelector('input');
          if (c && c.curve === name) { box.checked = true; box.disabled = true; }
          box.addEventListener('change', () => { if (box.checked) picked.add(f.id); else picked.delete(f.id); api.buttons[1].disabled = !picked.size; });
          body.appendChild(lab);
        }
      },
      actions: [
        { label: 'Cancel' },
        { label: 'Apply', primary: true, onClick: () => { if (!picked.size) return false; S.useCurve([...picked], name); toast(`${picked.size} channel${picked.size > 1 ? 's follow' : ' follows'} ${name}.`); } },
      ],
      ready: (api) => { api.buttons[1].disabled = true; },
    });
  }

  // A fan's name, curve and limits.
  function fanSettings(id) {
    const c0 = S.fanCfg(id) || {};
    const f = S.fan(id);
    const d = { name: c0.name || '', curve: c0.curve || '', offset: c0.offset || 0, min: c0.min || 0, max: c0.max ?? 100, step_up: c0.step_up || 0, step_down: c0.step_down || 0 };
    const pct = (v) => `${v}%`;
    modal({
      title: `${S.fanName(id)} settings`,
      render(body) {
        const rows = h('<div class="cam-rows cam-box"></div>');
        const curves = [{ value: '', label: 'Not managed by camless' }].concat(S.curves().map((c) => ({ value: c.name, label: c.name, desc: KIND[c.kind] })));
        rows.append(
          row('Name', 'Shown in camless only.', input({ value: d.name, placeholder: (f && f.hw && f.hw.name.trim()) || id, label: 'Name', width: '200px', onChange: (v) => { d.name = v.trim(); } })),
          row('Curve', 'Channels that pick the same curve share it.', select({ options: curves, value: d.curve, label: 'Curve', onChange: (v) => { d.curve = v; } })),
          row('Offset', 'Added to the curve’s speed.', slider({ min: Math.min(-30, d.offset), max: Math.max(30, d.offset), value: d.offset, label: 'Offset', format: (v) => (v > 0 ? '+' : '') + v + '%', onInput: (v) => { d.offset = v; } })),
          row('Minimum', null, slider({ min: 0, max: 100, value: d.min, label: 'Minimum', format: pct, onInput: (v) => { d.min = v; } })),
          row('Maximum', f?.hw?.gpu_control ? `0% returns control to the card. Manual minimum: ${f.minDuty}%.` : f?.minDuty ? `The device does not go below ${f.minDuty}%.` : null, slider({ min: 0, max: 100, value: d.max, label: 'Maximum', format: pct, onInput: (v) => { d.max = v; } })),
          row('Fastest rise', 'In % per second; 0 is no limit.', numField({ get: () => d.step_up, set: (v) => { d.step_up = v; }, min: 0, max: 100, unit: '% / s', label: 'Fastest rise' })),
          row('Fastest fall', 'In % per second; 0 is no limit.', numField({ get: () => d.step_down, set: (v) => { d.step_down = v; }, min: 0, max: 100, unit: '% / s', label: 'Fastest fall' })),
          c0.curve ? row('Curve details', 'Its name, points and how quickly it follows.', button('Edit curve…', { small: true, onClick: () => { K.closeOverlays(); curveDialog(c0.curve); } })) : '',
          c0.curve ? row('Other channels', 'Give them this channel’s curve.', button('Apply to others…', { small: true, onClick: () => { K.closeOverlays(); applyDialog(id); } })) : '',
          row('Hide', c0.curve ? 'Takes this card off the Cooling page. Its curve keeps running.' : 'Takes this card off the Cooling page, for a port with nothing on it.',
            button('Hide', { small: true, onClick: () => { K.closeOverlays(); hideFan(id, true); toast(`${S.fanName(id)} is hidden. Show brings it back, above its device’s cards.`); } })),
        );
        body.appendChild(rows);
      },
      actions: [{ label: 'Cancel' }, {
        label: 'Save', primary: true, onClick: () => {
          if (d.min > d.max) { toast('The minimum must not be above the maximum.'); return false; }
          S.edit((c) => {
            const x = S.ensureFan(c, id);
            Object.assign(x, { name: d.name, offset: d.offset, min: d.min, max: d.max, step_up: d.step_up, step_down: d.step_down });
            if (d.curve) x.curve = d.curve; else delete x.curve;
            for (const k of ['name', 'offset', 'min', 'step_up', 'step_down']) if (!x[k]) delete x[k];
            if (x.max === 100) delete x.max;
            S.tidyFans(c);
          }, { what: 'cooling', now: true });
        },
      }],
    });
  }

  // The temperatures the cards below act on, beside the title.
  function tiles() {
    const el = h('<div class="cam-tiles"></div>');
    const items = [];
    const add = (k, v, id) => {
      const t = h('<div class="cam-tile"><div class="k"></div><div class="v"></div></div>');
      t.firstElementChild.textContent = k;
      t.title = k;
      el.appendChild(t);
      items.push({ t, v, id });
    };
    // Liquid moves in tenths of a degree; a CPU's tenths are noise.
    const tval = (id) => { const v = S.value(id); return v == null ? 'N/A' : `${K.tnum(v, S.isLiquid(id) ? 1 : 0)}<small>${K.deg()}</small>`; };
    for (const s of S.sensors().filter((x) => S.isLiquid(x.id))) add(S.sourceLabel(s.id), () => tval(s.id), s.id);
    add('CPU', () => tval('cpu.temp'), 'cpu.temp');
    add('GPU', () => tval('gpu.temp'), 'gpu.temp');
    const upd = () => {
      for (const { t, v, id } of items) {
        const html = v();
        if (t.lastElementChild.innerHTML !== html) t.lastElementChild.innerHTML = html;
        t.lastElementChild.style.color = hotInk(id, S.value(id));
        t.classList.toggle('na', html === 'N/A');
      }
    };
    track(S.on('state', upd));
    track(K.on('prefs', upd));
    upd();
    return el;
  }

  function deviceStatus(id, quiet) {
    const el = h('<span class="cam-status"></span>');
    const upd = () => {
      const d = S.device(id);
      const [text, ok] = !S.status ? ['Service not running', false] : !d ? ['Not found', false] : d.error ? ['Not available', false] : d.connected ? ['Ready', true] : ['Not connected', false];
      el.textContent = text;
      el.classList.toggle('off', !ok);
      el.hidden = !!quiet && ok;
      el.title = text;
    };
    track(S.on('state', upd));
    upd();
    return el;
  }

  // Channels with no fan that were opened anyway, for as long as the window is open.
  const setUpAnyway = new Set();
  // Readings of a board's fan chip that showed a speed, for as long as the window is open.
  const sensorsSeen = new Set();
  // Next to the board's own fans, a sensor of its chip with nothing on it is noise; one
  // that stopped is not.
  function quietSensor(fanId) {
    const f = S.fan(fanId);
    if (!f || !S.hostOf(f.dev)) return false;
    if (f.hw && f.hw.rpm) sensorsSeen.add(fanId);
    return !sensorsSeen.has(fanId);
  }

  function cooling(host) {
    const head = K.pageHead(host, 'Cooling', S.config ? profileControls() : null);
    if (!S.config) { emptyState(host, 'Cooling can be changed again once the config file loads.'); return; }
    head.insertBefore(tiles(), head.querySelector('.grow'));
    const fans = S.fans();
    if (!fans.length) {
      emptyState(host, S.status ? 'camless found no cooler or fan controller it supports.' : 'Fans and pumps show up here once the camless service runs.');
    }
    // A board's fan chip is in the section of the board camless drives over USB.
    const sectionOf = (dev) => S.hostOf(dev)?.id || dev;
    const devs = [...new Set(fans.map((f) => sectionOf(f.dev)))];
    for (const dev of devs) {
      const s = K.section(host, devName(dev));
      s.classList.add('cam-dev');
      s.firstElementChild.insertBefore(deviceStatus(dev, true), s.querySelector('header .grow'));
      const grid = h('<div class="cam-grid2 collapse"></div>');
      const idle = [], readOnly = [], hidden = [];
      for (const f of fans.filter((x) => sectionOf(x.dev) === dev)) {
        // A header camless only reads, or one no fan followed in the scan, takes no curve, so it gets no card.
        if (cardless(f)) readOnly.push(f);
        else if (hiddenFans().includes(f.id)) hidden.push(f);
        else if (f.hw?.connected === false && !S.fanCfg(f.id)?.curve && !setUpAnyway.has(f.id)) idle.push(f);
        else grid.appendChild(coolingCard(f.id));
      }
      s.appendChild(grid);
      if (readOnly.length) {
        const list = h('<span class="cam-idle"></span>');
        for (const f of readOnly) {
          const r = h('<span class="cam-inactive"><b></b> <span class="num"></span></span>');
          r.querySelector('b').textContent = S.fanName(f.id);
          const left = !f.hw.read_only;
          const upd = () => {
            const x = S.fan(f.id), rpm = x && x.hw ? x.hw.rpm : null;
            // An empty header reads no speed; a pump that takes its speed over USB reads one and follows nothing.
            r.lastElementChild.textContent = x?.hw?.connected === false ? 'no fan found'
              : left ? (rpm ? `${K.rpm(rpm)} RPM, run by the BIOS` : 'no fan found')
              : rpm != null ? `${K.rpm(rpm)} RPM, speed only` : 'speed only';
            r.hidden = quietSensor(f.id);
          };
          track(S.on('state', upd));
          upd();
          r.title = left ? 'No speed reading followed this header in the scan, so camless leaves it to the BIOS. Scan the headers again in Settings after you plug a fan in.'
            : 'camless reads this header’s speed and cannot set it.';
          list.appendChild(r);
        }
        s.firstElementChild.appendChild(list);
      }
      if (idle.length) {
        const list = h('<span class="cam-idle"></span>');
        for (const f of idle) {
          const r = h('<span class="cam-inactive"><b></b> not detected<button type="button" class="cam-link">Set it up anyway</button></span>');
          r.querySelector('b').textContent = S.fanName(f.id);
          r.querySelector('button').addEventListener('click', () => { setUpAnyway.add(f.id); hideFan(f.id, false); go(); });
          list.appendChild(r);
        }
        s.firstElementChild.appendChild(list);
      }
      if (hidden.length) {
        const list = h('<span class="cam-idle"></span>');
        for (const f of hidden) {
          const r = h('<span class="cam-inactive"><b></b> hidden<button type="button" class="cam-link">Show</button></span>');
          r.querySelector('b').textContent = S.fanName(f.id);
          const c = S.fanCfg(f.id);
          r.title = c && c.curve ? `Hidden by you. It still follows ${c.curve}.` : 'Hidden by you. camless does not manage it.';
          // A port with no fan was hidden from its card, so Show opens that card again.
          r.querySelector('button').addEventListener('click', () => { if (f.hw && f.hw.connected === false) setUpAnyway.add(f.id); hideFan(f.id, false); go(); });
          list.appendChild(r);
        }
        s.firstElementChild.appendChild(list);
      }
    }
    curvesSection(host);
  }

  /* ------------------------------------------------------------- curves */

  function mixesIn(a, b, seen = new Set()) {
    const c = S.curve(a);
    if (!c || c.kind !== 'mix' || seen.has(a)) return false;
    seen.add(a);
    return c.curves.some((n) => n === b || mixesIn(n, b, seen));
  }

  function usersText(name) {
    const u = S.users(name);
    const parts = [];
    if (u.fans.length) parts.push(`Drives ${listText(u.fans.map(fanLabel))}`);
    if (u.mixes.length) parts.push(`part of ${listText(u.mixes)}`);
    return parts.length ? cap(parts.join(', ')) + '.' : 'Not used.';
  }

  // A curve's shape, small: the row names it, this shows it.
  function curveThumb(c) {
    const el = h('<svg class="cam-thumb" viewBox="0 0 56 20" aria-hidden="true"><path d="M0,19.5H56"/><polyline/></svg>');
    if (c.kind === 'graph' && c.points.length > 1) {
      const xs = c.points.map((p) => p[0]), lo = Math.min(...xs), hi = Math.max(...xs);
      el.lastElementChild.setAttribute('points', c.points.map(([t, d]) => `${(1 + ((t - lo) / (hi - lo || 1)) * 54).toFixed(1)},${(18 - (d / 100) * 16).toFixed(1)}`).join(' '));
    } else el.style.visibility = 'hidden';
    return el;
  }

  let curvesOpen = false;
  function curvesSection(host) {
    // Each channel shows its own curve; this is the list of them all, opened when wanted.
    const flip = () => { curvesOpen = !curvesOpen; paintOpen(); };
    const toggle = h(`<button type="button" class="cam-disc" data-a="curves">${I.chevron}<span>Curves</span><small></small></button>`);
    toggle.addEventListener('click', flip);
    const s = K.section(host, 'Curves', button('New curve', { small: true, icon: 'plus', onClick: newCurveDialog }));
    const heading = s.querySelector('h2');
    heading.textContent = '';
    heading.appendChild(toggle);
    const list = h('<div class="cam-panel cam-rows"></div>');
    s.appendChild(list);
    const paintOpen = () => {
      const n = list.querySelectorAll('.cam-row-go').length;
      list.hidden = !!n && !curvesOpen;
      toggle.disabled = !n;
      toggle.lastElementChild.textContent = n ? `${n} saved` : '';
      toggle.setAttribute('aria-label', `${curvesOpen ? 'Hide' : 'Show'} ${n} curves`);
      toggle.setAttribute('aria-expanded', String(curvesOpen));
    };
    const draw = K.region(list);
    let key = null;
    const upd = (what) => {
      if (what === 'drag') return;
      const k = JSON.stringify([S.curves().map((c) => [c.name, describeCurve(c)]), S.curves().map((c) => usersText(c.name))]);
      if (k === key) return;
      key = k;
      draw((el) => {
        if (!S.curves().length) { el.appendChild(row('No curves yet', 'Pick a preset on a channel above, or make a curve here.', null)); return; }
        for (const c of S.curves()) {
          const u = S.users(c.name), used = u.fans.length + u.mixes.length > 0;
          // A fixed speed a channel uses is that channel's slider, not a curve to manage.
          if (c.kind === 'fixed' && u.fans.length && !u.mixes.length) continue;
          const drives = u.fans.map(S.fanName).concat(u.mixes);
          const what = c.kind === 'graph' ? `Follows ${S.sourceLabel(c.sensor)}` : describeCurve(c);
          const r = row(c.name, `${esc(what)}, ${drives.length ? `drives ${esc(listText(drives))}` : 'not used'}`, [h(`<span class="go">${I.chevron}</span>`)]);
          r.classList.add('cam-row-line', 'cam-row-go');
          r.tabIndex = 0;
          r.setAttribute('role', 'button');
          r.setAttribute('aria-label', `Edit ${c.name}`);
          const edit = () => curveDialog(c.name);
          r.addEventListener('click', edit);
          r.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); edit(); } });
          r.querySelector('.txt b').after(curveThumb(c));
          r.querySelector('.txt span').title = usersText(c.name);
          el.appendChild(r);
        }
      });
      paintOpen();
    };
    track(S.on('config', upd));
    track(K.on('prefs', upd));
    upd();
  }

  async function deleteCurve(name) {
    if (await confirmBox({ title: 'Delete curve', text: `Delete <b>${esc(name)}</b>?`, ok: 'Delete' })) S.deleteCurve(name);
  }

  function newCurveDialog() {
    let kind = 'graph';
    const can = { mix: S.curves().length > 0 };
    const KINDS = [
      { value: 'graph', label: 'Graph', hint: 'Speed from a sensor through points you drag.' },
      { value: 'fixed', label: 'Fixed', hint: 'One speed all the time.' },
      { value: 'mix', label: 'Mix', hint: 'The highest, lowest, average or sum of other curves, say of a CPU and a GPU curve.' },
      { value: 'trigger', label: 'Trigger', hint: 'Two speeds: up once a sensor passes one value, back down only below another.' },
    ];
    modal({
      title: 'New curve',
      render(body) {
        const box = h('<div class="cam-rows cam-box" role="radiogroup" aria-label="Kind of curve"></div>');
        for (const k of KINDS) {
          const lab = h(`<label class="cam-check cam-radio"><input type="radio" name="kind" value="${k.value}"><span><b></b><small></small></span></label>`);
          lab.querySelector('b').textContent = k.label;
          lab.querySelector('small').textContent = k.value === 'mix' && !can.mix ? 'Make another curve first.' : k.hint;
          const r = lab.querySelector('input');
          r.checked = k.value === kind;
          r.disabled = k.value === 'mix' && !can.mix;
          r.addEventListener('change', () => { if (r.checked) kind = k.value; });
          box.appendChild(lab);
        }
        body.appendChild(box);
      },
      actions: [{ label: 'Cancel' }, { label: 'Create', primary: true, onClick: () => { const name = S.newCurve(kind); setTimeout(() => curveDialog(name)); } }],
    });
  }

  // Everything about one curve. Changes apply as they are made.
  function curveDialog(name0) {
    let name = name0;
    const c0 = S.curve(name);
    if (!c0) return;
    const change = (fn) => S.edit((c) => { const x = (c.curve || []).find((k) => k.name === name); if (x) fn(x); }, { what: 'curve' });
    // Response settings at their defaults are left out of the file.
    const setResp = (x, k, v, def) => { if (v === def) delete x[k]; else x[k] = v; };
    modal({
      title: 'Edit curve',
      wide: c0.kind === 'graph',
      render(body) {
        const rows = h('<div class="cam-rows cam-box"></div>');
        const err = h('<p class="cam-field-err" role="alert"></p>');
        const nameIn = input({
          value: name, label: 'Name', width: '220px',
          onChange: (v, el) => {
            v = v.trim();
            if (v === name) return;
            if (!v || S.curve(v)) { err.textContent = v ? `There is already a curve called ${v}.` : 'A curve needs a name.'; el.value = name; return; }
            err.textContent = '';
            S.renameCurve(name, v);
            name = v;
          },
        });
        const nameRow = row('Name', null, nameIn);
        rows.appendChild(nameRow);
        const field = (t, c) => { const d = h('<div><b></b></div>'); d.firstElementChild.textContent = t; d.appendChild(c); return d; };
        const c = () => S.curve(name);
        if (c0.kind === 'graph') {
          const src = select({
            options: sourceOptions(c0.sensor), value: c0.sensor, label: 'Source',
            onChange: (s) => S.setCurveSensor(name, s),
          });
          const pair = h('<div class="cam-dlg-pair"></div>');
          pair.append(field('Name', nameIn), field('Source', src));
          rows.replaceChild(pair, nameRow);
          const ed = h('<div class="cam-ch-curve cam-ch-curve-big"></div>');
          const er = h('<div class="cam-editor-row"></div>');
          er.appendChild(ed);
          rows.appendChild(er);
          const editor = new window.CurveEditor(ed, curveOpts(() => name, null));
          track(() => editor.destroy());
          track(S.on('config', (what) => {
            if (what === 'drag') {
              if (dragging === name && !ed.classList.contains('ce-dragging')) editor.updateDrag();
              return;
            }
            editor.render();
          }));
          rows.appendChild(h('<p class="cam-hint cam-pad-x">Drag to move, double-click to add, Delete to remove. Changes apply right away.</p>'));
          const unit = () => (S.unitOf(c().sensor) === 'celsius' ? '°C' : S.UNIT[S.unitOf(c().sensor)]);
          const hy = numField({ get: () => c().hysteresis || 0, set: (v) => change((x) => setResp(x, 'hysteresis', v, 0)), min: 0, max: 50, unit: unit(), label: 'Hysteresis' });
          const cell = (title, hint, field) => { const d = h('<div><b></b><p></p></div>'); d.firstElementChild.textContent = title; d.lastElementChild.textContent = hint; d.insertBefore(field, d.lastElementChild); return d; };
          const resp = h('<div class="cam-resp"></div>');
          resp.append(
            cell('Hysteresis', 'Ignore changes smaller than this.', hy),
            cell('Speed-up time', 'Roughly how long speeding up takes. 0 is instant.', numField({ get: () => c().response_up ?? 2, set: (v) => change((x) => setResp(x, 'response_up', v, 2)), min: 0, max: 600, unit: 's', label: 'Speed-up time' })),
            cell('Slow-down time', 'How long slowing down takes. Short dips stay quiet.', numField({ get: () => c().response_down ?? 10, set: (v) => change((x) => setResp(x, 'response_down', v, 10)), min: 0, max: 600, unit: 's', label: 'Slow-down time' })),
          );
          rows.appendChild(resp);
          track(S.on('config', () => { if (c()) hy.lastElementChild.textContent = unit(); }));
        } else if (c0.kind === 'fixed') {
          rows.appendChild(row('Speed', null, slider({ min: 0, max: 100, value: c0.duty, label: 'Speed', format: (v) => v + '%', onInput: (v) => S.edit((cf) => { const x = cf.curve.find((k) => k.name === name); if (x) x.duty = v; }, { live: true, what: 'curve' }), onChange: () => S.save() })));
        } else if (c0.kind === 'mix') {
          rows.appendChild(row('Function', null, choice({ options: Object.keys(MIX).map((k) => ({ value: k, label: MIX[k] })), value: c0.function, label: 'Function', onChange: (v) => change((x) => { x.function = v; }) })));
          const picks = h('<div class="cam-picks"></div>');
          for (const o of S.curves().filter((k) => k.name !== name && !mixesIn(k.name, name))) {
            const lab = h(`<label class="cam-check"><input type="checkbox"><span></span><small></small></label>`);
            lab.querySelector('span').textContent = o.name;
            lab.querySelector('small').textContent = describeCurve(o);
            const b = lab.querySelector('input');
            b.checked = c0.curves.includes(o.name);
            b.addEventListener('change', () => {
              const now = c().curves;
              if (!b.checked && now.length === 1 && now[0] === o.name) { b.checked = true; toast('A mix needs at least one curve.'); return; }
              change((x) => { x.curves = b.checked ? [...x.curves, o.name] : x.curves.filter((n) => n !== o.name); });
            });
            picks.appendChild(lab);
          }
          const r = row('Curves', null, null);
          r.classList.add('cam-row-stack');
          r.appendChild(picks);
          rows.appendChild(r);
        } else {
          const src = select({ options: sourceOptions(c0.sensor), value: c0.sensor, label: 'Source', onChange: (s) => change((x) => { x.sensor = s; }) });
          const unit = () => (S.unitOf(c().sensor) === 'celsius' ? '°C' : S.UNIT[S.unitOf(c().sensor)]);
          // load_at stays above idle_at; a value that would cross it is refused.
          const at = (k, other, above) => numField({
            get: () => c()[k], label: k === 'load_at' ? 'Up at' : 'Down at', unit: unit(),
            set: (v) => {
              const o = c()[other];
              if (above ? v <= o : v >= o) { err.textContent = 'The speed goes up at a higher value than it goes back down at.'; fields[k].input.value = n1(c()[k]); return; }
              err.textContent = '';
              change((x) => { x[k] = v; });
            },
          });
          const fields = { load_at: at('load_at', 'idle_at', true), idle_at: at('idle_at', 'load_at', false) };
          rows.append(
            row('Source', null, src),
            row('Load speed', null, slider({ min: 0, max: 100, value: c0.load_duty, label: 'Load speed', format: (v) => v + '%', onInput: (v) => S.edit((cf) => { const x = cf.curve.find((k) => k.name === name); if (x) x.load_duty = v; }, { live: true, what: 'curve' }), onChange: () => S.save() })),
            row('Up at', 'The load speed starts when the sensor reaches this.', fields.load_at),
            row('Idle speed', null, slider({ min: 0, max: 100, value: c0.idle_duty, label: 'Idle speed', format: (v) => v + '%', onInput: (v) => S.edit((cf) => { const x = cf.curve.find((k) => k.name === name); if (x) x.idle_duty = v; }, { live: true, what: 'curve' }), onChange: () => S.save() })),
            row('Down at', 'Back to the idle speed only once the sensor falls to this.', fields.idle_at),
          );
          track(S.on('config', () => { if (c()) for (const f of Object.values(fields)) f.lastElementChild.textContent = unit(); }));
        }
        body.append(rows, err);
        const saveErr = () => { if (S.st.saveError && !err.textContent) err.textContent = S.st.saveError; };
        track(S.on('saved', saveErr));
      },
      actions: [{ label: 'Done', primary: true }],
      focusFooter: true,
      ready(api) {
        // A wrong drag is already on the fans, so the way back is one click.
        const opened = JSON.stringify(c0);
        const same = () => { const now = S.curve(name); return !now || JSON.stringify({ ...now, name: c0.name }) === opened; };
        const revert = button('Revert changes', { small: true, onClick: () => {
          S.edit((cf) => { const i = (cf.curve || []).findIndex((k) => k.name === name); if (i >= 0) cf.curve[i] = { ...JSON.parse(opened), name }; }, { what: 'curve', now: true });
          api.close();
          setTimeout(() => curveDialog(name));
        } });
        revert.classList.add('cam-dlg-left');
        revert.disabled = true;
        api.footer.prepend(revert);
        track(S.on('config', () => { revert.disabled = same(); }));
        const u = S.users(name);
        if (u.fans.length + u.mixes.length) return;
        const del = button('Delete curve', { small: true, onClick: () => { api.close(); deleteCurve(name); } });
        del.classList.add('cam-dlg-left');
        api.footer.prepend(del);
      },
    });
  }

  /* -------------------------------------------------------------- lighting */

  const EFFECT_ORDER = ['off', 'fixed', 'temperature', 'breathing', 'fading', 'pulse', 'candle', 'covering-marquee', 'spectrum-wave', 'rainbow-flow', 'super-rainbow', 'rainbow-pulse', 'tai-chi', 'water-cooler'];
  const SPEED_NAME = { slowest: 'Slowest', slower: 'Slow', normal: 'Normal', faster: 'Fast', fastest: 'Fastest' };
  const PALETTE = ['ffffff', 'bf4cbf', '3232de', '21d373', 'ff8a00', 'ff022d', '00c8ff', 'ffd400'];
  const LEAVE = '';

  // The name given in camless, else what is plugged in, else CAM's: Ring, Channel 1,
  // RGB connector.
  const lightLabel = (id) => S.lightName(id) || defaultLightLabel(id);
  // The fan plugged into a light's port, by the number they share.
  function fanOfLight(id) {
    const dev = id.split('/')[0], d = S.device(dev);
    return (d && d.fans.find((x) => !x.pump && lightForFan(`${dev}/${x.id}`) === id)) || null;
  }
  function defaultLightLabel(id) {
    const ch = id.split('/')[1];
    if (ch === 'ring') return 'Ring';
    if (ch === 'rgb') return 'RGB connector';
    const m = /^led(\d+)$/.exec(ch);
    if (m) {
      // The fan on that port goes by the name it was given on Cooling.
      const dev = id.split('/')[0], f = fanOfLight(id), cfg = f && S.fanCfg(`${dev}/${f.id}`);
      if (cfg && cfg.name) return cfg.name;
      // Else what is plugged in, as CAM names it: LED strip, AER RGB 2, F140 RGB. Not
      // when two channels of the device would read the same, or nothing says what it is.
      const what = pluggedName(id);
      const same = what && S.lights().some((l) => l.dev === dev && l.id !== id && pluggedName(l.id) === what);
      return what && !same ? what : `Channel ${m[1]}`;
    }
    const l = S.lights().find((x) => x.id === id);
    return (l && l.hw && l.hw.name) || ch;
  }
  // What a channel's tab can be named after: a reported or chosen strip or RGB fan.
  function pluggedName(id) {
    if (!guessFan(id) && !(K.prefs.fans || {})[id]) return null;
    const f = fanSpec(id);
    return f.model === 'plain' ? null : fanShortName(f);
  }

  /* The colors a channel had before an effect with fewer, or none, took them, so an
     effect that takes more gets them back: Fixed red, then Spectrum Wave, then Fixed
     is red again. By place, so a color used twice comes back twice. Kept for as long
     as the window is open. */
  const colorMemo = {};
  // The channel's colors in their places, then the ones its effect does not show.
  function memoColors(id, had = S.lightOf(id).colors || []) {
    return (colorMemo[id] = had.concat((colorMemo[id] || []).slice(had.length)));
  }
  function fitColors(x) {
    if (x.mode === 'temperature') return;
    const [mn, mx] = S.EFFECTS[S.effectKey(x.mode)].colors;
    x.colors = memoColors(x.channel, x.colors || []).slice(0, mx);
    let i = 0;
    while (x.colors.length < mn) x.colors.push(PALETTE.find((c) => !x.colors.includes(c)) || PALETTE[i++ % PALETTE.length]);
  }

  // CAM's step for telling it which fans are on a channel, with a picture of each look.
  // What a channel is and what it is called: set once, so out of the way of its effect.
  function lightSetup(id) {
    modal({
      title: `${lightLabel(id)} settings`,
      render(body) {
        const rows = h('<div class="cam-rows cam-box"></div>');
        rows.appendChild(row('Name', 'Shown in camless only.', input({ value: S.lightName(id), placeholder: defaultLightLabel(id), label: 'Channel name', width: '200px', onChange: (v) => S.setLightName(id, v.trim()) })));
        if (!onHead(id)) rows.appendChild(row('Plugged in', esc(fanText(id) + fanSource(id)), button('Change', { small: true, onClick: () => { K.closeOverlays(); fanDialog(id); } })));
        body.appendChild(rows);
      },
      actions: [{ label: 'Done', primary: true }],
    });
  }

  function fanDialog(lightId) {
    let pick = fanSpec(lightId);
    const guess = guessFan(lightId);
    const acc = reported(lightId);
    const likely = !guess && likelyStrip(lightId);
    const mine = ownPick(lightId, guess);
    // A choice made by hand stays over what the device says, until it is dropped here.
    // Color is not compared: no device reports it.
    const differs = !!(guess && mine && ['model', 'size', 'count'].some((k) => k in guess && mine[k] !== guess[k]));
    modal({
      title: `What is on ${lightLabel(lightId)}`,
      wide: true,
      render(body) {
        const lead = likely
          ? 'The device didn’t say what is plugged in here, so camless shows a fan. In NZXT cases this channel usually has the case’s LED strip. If that is what you see, pick LED strip.'
          : `${acc.length && !differs ? `The device reports ${esc(listText(acc))}. ` : ''}Pick what is plugged in, so the preview and effects match your case.${guess ? '' : nothingOn(lightId) ? ' The device reports nothing on this channel.' : ' camless could not tell from the device.'}`;
        body.appendChild(h(`<p class="cam-hint cam-lead">${lead}</p>`));
        if (differs) {
          const p = h('<p class="cam-hint cam-lead cam-fanreport"></p>');
          p.textContent = `You set this channel by hand. The device reports ${listText(acc)}. `;
          p.appendChild(button('Use what it reports', { small: true, onClick: () => {
            const fans = Object.assign({}, K.prefs.fans);
            delete fans[lightId];
            K.setPref('fans', fans);
            K.closeOverlays();
            toast(`${lightLabel(lightId)}: ${fanText(lightId, false)}.`);
          } }));
          body.appendChild(p);
        }
        const grid = h('<div class="cam-fanpick" role="radiogroup" aria-label="What is plugged in"></div>');
        const cards = FAN_MODELS.map((m) => {
          const b = h('<button type="button" role="radio"><canvas aria-hidden="true"></canvas><b></b><span></span></button>');
          b.lastElementChild.textContent = likely && m.value === 'strip' ? 'Usual here in NZXT cases' : m.hint;
          b.addEventListener('click', () => { pick = Object.assign({}, pick, { model: m.value }); paint(); });
          grid.appendChild(b);
          return { b, m, cv: b.querySelector('canvas') };
        });
        grid.addEventListener('keydown', (e) => {
          const d = e.key === 'ArrowRight' || e.key === 'ArrowDown' ? 1 : e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 0;
          if (!d) return;
          e.preventDefault();
          const i = cards.findIndex((c) => c.m.value === pick.model);
          const nx = cards[(i + d + cards.length) % cards.length];
          nx.b.click();
          nx.b.focus();
        });
        body.appendChild(grid);
        const opts = h('<div class="cam-rows cam-box"></div>');
        const rSize = row('Size', null, choice({ options: [{ value: 120, label: '120 mm' }, { value: 140, label: '140 mm' }], value: pick.size, label: 'Fan size', onChange: (v) => { pick = Object.assign({}, pick, { size: v }); paint(); } }));
        const rColor = row('Color', null, choice({ options: [{ value: 'black', label: 'Black' }, { value: 'white', label: 'White' }], value: pick.color, label: 'Fan color', onChange: (v) => { pick = Object.assign({}, pick, { color: v }); } }));
        opts.append(
          row('How many', null, choice({ options: Array.from({ length: MOST_ON_CHANNEL }, (_, i) => ({ value: i + 1, label: String(i + 1) })), value: pick.count, label: 'How many', onChange: (v) => { pick = Object.assign({}, pick, { count: v }); } })),
          rSize, rColor,
        );
        body.appendChild(opts);
        function paint() {
          for (const c of cards) {
            const sel = c.m.value === pick.model;
            c.b.setAttribute('aria-checked', String(sel));
            c.b.tabIndex = sel ? 0 : -1;
            c.b.children[1].textContent = c.m.value === 'strip' ? c.m.label : c.m.value === 'plain' ? 'Without RGB'
              : c.m.value === 'rgb' && guess && guess.series && pick.size === guess.size ? guess.series : `F${pick.size} ${c.m.label}`;
          }
          // A strip has no size or color to pick.
          rSize.hidden = rColor.hidden = pick.model === 'strip';
        }
        paint();
        let time = 0, angle = 0;
        const fanId = S.fans().find((f) => lightForFan(f.id) === lightId);
        track(S.on('frame', (dt) => {
          time += dt;
          angle += D.spin(fanId ? rpmOf(fanId.id) : 600) * dt * TAU * 0.5;
          for (const c of cards) {
            if (!D.visible(c.cv)) continue;
            const f = Object.assign({}, pick, { model: c.m.value, count: 1 });
            const leds = fanLeds(lightId, f, time)(0);
            if (f.model === 'strip') D.paint(c.cv, ['strip', leds], (ctx, w, hh) => drawStrips(ctx, w, hh, [leds]));
            else D.paint(c.cv, [angle, f, leds], (ctx, w, hh) => drawFan(ctx, w / 2, hh / 2, Math.min(w, hh) / 2 / 1.12, angle, leds, f));
          }
        }));
      },
      actions: [{ label: 'Cancel' }, { label: 'Save', primary: true, onClick: () => { const { series, ...mine } = pick; K.setPref('fans', Object.assign({}, K.prefs.fans, { [lightId]: { ...mine, of: MOST_ON_CHANNEL } })); toast(`${lightLabel(lightId)}: ${fanText(lightId, false)}.`); } }],
    });
  }

  // CAM's color row: a swatch per color, and + Add a color up to what the effect takes.
  function colorSwatches(id) {
    const sw = h('<div class="cam-swatches"></div>');
    sw.paint = () => {
      const x = S.lightOf(id);
      const [mn, mx] = S.EFFECTS[S.effectKey(x.mode)].colors;
      sw.textContent = '';
      const cols = (x.colors || []).slice(0, mx);
      cols.forEach((c, i) => {
        const s = h(`<span class="cam-swatch" style="--c:#${esc(c)}"><input type="color" value="#${esc(c)}" aria-label="Color ${i + 1}, #${esc(c)}">${cols.length > mn ? `<button type="button" class="x" aria-label="Remove color ${i + 1}">×</button>` : ''}</span>`);
        const inp = s.querySelector('input');
        inp.addEventListener('input', () => { s.style.setProperty('--c', inp.value); S.editLight(id, (y) => { y.colors[i] = inp.value.slice(1); }); memoColors(id); });
        const xb = s.querySelector('.x');
        if (xb) xb.addEventListener('click', (e) => { e.preventDefault(); memoColors(id).splice(i, 1); S.editLight(id, (y) => { y.colors.splice(i, 1); }); sw.paint(); });
        sw.appendChild(s);
      });
      if (cols.length < mx) {
        const add = h('<button type="button" class="cam-link">+ Add a color</button>');
        add.addEventListener('click', () => {
          // A color the effect hid comes back first.
          const kept = memoColors(id);
          S.editLight(id, (y) => { y.colors = (y.colors || []).slice(0, mx); y.colors.push(kept[y.colors.length] || PALETTE.find((c) => !y.colors.includes(c)) || 'ffffff'); });
          memoColors(id);
          sw.paint();
        });
        sw.appendChild(add);
      }
    };
    sw.paint();
    return sw;
  }

  function drawLight(cv, id, time, angles, fanId) {
    if (!D.visible(cv)) return false;
    if (onHead(id) && logoCooler(S.devOf(id))) {
      const o = logoHeadOpts(S.devOf(id), time, { shadowColor: 'rgba(0,0,0,.45)' });
      D.paint(cv, o, (ctx, w, hh) => D.logoHead(ctx, w / 2, hh / 2, Math.min(w, hh) / 2 - 10, o));
      return true;
    }
    if (onHead(id)) {
      const o = headOpts(S.devOf(id), time, { leds: S.renderLight(S.lightOf(id), time, 24), shadowColor: 'rgba(0,0,0,.45)' });
      D.paint(cv, o, (ctx, w, hh) => D.head(ctx, w / 2, hh / 2, Math.min(w, hh) / 2 - 10, o));
      return true;
    }
    if (nothingOn(id)) {
      D.paint(cv, ['nothing', K.prefs.theme], (ctx, w, hh) => {
        const s = Math.min(w, hh) * 0.34;
        ctx.strokeStyle = 'rgba(140,140,155,.55)';
        ctx.lineWidth = 1.5;
        ctx.setLineDash([6, 6]);
        D.roundRect(ctx, w / 2 - s, hh / 2 - s, s * 2, s * 2, s * 0.16);
        ctx.stroke();
        ctx.setLineDash([]);
      });
      return true;
    }
    const f = fanSpec(id);
    if (f.model === 'strip') {
      const leds = fanLeds(id, f, time), strips = Array.from({ length: f.count }, (_, i) => leds(i));
      D.paint(cv, ['strip', strips], (ctx, w, hh) => drawStrips(ctx, w, hh, strips));
      return true;
    }
    const resolvedFanId = fanId !== undefined ? fanId : ((S.fans().find((x) => lightForFan(x.id) === id) || {}).id || null);
    const rpm = lightRpm(id, resolvedFanId);
    const n = f.count;
    const all = fanLeds(id, f, time);
    const leds = Array.from({ length: n }, (_, i) => all(i));
    const at = angles.slice(0, n).map((a) => a || 0);
    D.paint(cv, [f, rpm, at, leds], (ctx, w, hh) => {
      if (n > 1) {
        // One column up to three, then two; an odd last one is in the middle.
        const cols = n > 3 ? 2 : 1, lines = Math.ceil(n / cols);
        const r = Math.min(w / (2.3 * cols + 0.1), hh / (2.3 * lines + 0.1));
        for (let i = 0; i < n; i++) {
          const line = Math.floor(i / cols), here = Math.min(cols, n - line * cols);
          drawFan(ctx, w / 2 + ((i % cols) - (here - 1) / 2) * r * 2.3, hh / 2 + (line - (lines - 1) / 2) * r * 2.3, r, at[i] || 0, leds[i], f, rpm / 1800);
        }
      } else {
        drawFan(ctx, w / 2, hh / 2, Math.min(w, hh) / 2.6, at[0] || 0, leds[0], f, rpm / 1500);
      }
    });
    return true;
  }

  function lightEditor(host, id) {
    const el = h('<div class="cam-panel cam-light"><div class="cam-light-prev"><div class="cam-prev-box"><canvas role="img"></canvas><p></p></div></div><div class="cam-light-ctl cam-rows"></div></div>');
    const cv = el.querySelector('canvas'), cap1 = el.querySelector('.cam-light-prev p');
    const ctl = el.querySelector('.cam-light-ctl');
    const head = onHead(id);
    // A light that lists its modes takes only those; NZXT's Hue 2 lights take them all.
    const hw = (S.lights().find((x) => x.id === id) || {}).hw;
    const takes = (k) => !hw?.modes?.length || hw.modes.includes(k === 'temperature' ? 'fixed' : k);
    const liquids = () => S.sensors().filter(s => S.isLiquid(s.id)).map(s => s.id);
    // Off and Don't change are not effects: they get their own row above the ones that are.
    const named = EFFECT_ORDER.filter((k) => k !== 'off').filter(takes).map((k) => ({ value: k, label: S.EFFECTS[k].label }));
    const opts = [...(takes('off') ? [{ value: 'off', label: S.EFFECTS.off.label }] : []), { value: LEAVE, label: "Don't change" }, ...named];
    const fx = choice({
      options: opts, value: LEAVE, label: 'Effect',
      onChange: (m) => {
        if (m === LEAVE) { memoColors(id); S.leaveLight(id); }
        else S.editLight(id, (x) => {
          if (m === x.mode) return;
          x.mode = m;
          if (m === 'temperature') {
            const own = S.devOf(id) + '.liquid';
            const useLiquid = liquids().includes(own) && (id.endsWith('/logo') || id.startsWith('demo-'));
            x.sensor = useLiquid ? own : id.endsWith('/rgb') ? 'gpu.temp' : 'cpu.temp';
            x.temperatures = defaults(x.sensor);
            x.colors = ['238aff','17d682','ffce21','ff781c','ff173f'];
            delete x.speed; delete x.backward;
          } else fitColors(x);
        });
      },
    });
    fx.classList.add('cam-fx');
    if (named.length) fx.querySelector(`[data-v="${named[0].value}"]`).classList.add('fx-first');
    const rEffect = row('Effect', '', fx);
    rEffect.classList.add('top');
    const sw = colorSwatches(id);
    const rColors = row('Colors', null, sw);
    const speedIx = () => Math.max(0, S.SPEEDS.indexOf(S.lightOf(id).speed || 'normal'));
    const sp = slider({ min: 0, max: 4, step: 1, value: speedIx(), label: 'Speed', format: (i) => SPEED_NAME[S.SPEEDS[i]], onInput: (i) => S.editLight(id, (x) => { x.speed = S.SPEEDS[i]; }) });
    const rSpeed = row('Speed', null, sp);
    const brightness = () => S.lightOf(id).brightness ?? 100;
    const br = slider({ min: 0, max: 100, step: 5, value: brightness(), label: 'Brightness', format: (v) => v + '%', onInput: (v) => S.editLight(id, (x) => { x.brightness = v; }) });
    const brIn = br.querySelector('input');
    const rBr = row('Brightness', '', br);
    const dir = toggle({ checked: !!S.lightOf(id).backward, label: 'Invert direction', onChange: (v) => S.editLight(id, (x) => { x.backward = v; }) });
    const rDir = row('Reverse direction', null, dir);
    const thermal = h('<div class="cam-thermal"></div>');
    const defaults = (s) => S.isLiquid(s) ? [28,35,40,45,50] : s === 'cpu.temp' ? [40,55,65,75,85] : [35,50,60,70,80];
    let liquidIds, renderedPoints;
    function renderThermal() {
      thermal.replaceChildren();
      const x = S.lightOf(id);
      if (x.mode !== 'temperature' || thermal.hidden) return;
      liquidIds = liquids();
      const p = x.temperatures;
      renderedPoints = p;
      const fahrenheit = K.prefs.unit === 'f';
      const display = c => Number(K.tnum(c, fahrenheit ? 1 : 0));
      const source = choice({ label: 'Temperature source', value: x.sensor,
        options: [...new Set(['cpu.temp', 'gpu.temp', ...liquids(), x.sensor])].map(value => ({
          value, label: S.isLiquid(value) && !S.sensor(value) ? value : S.sourceLabel(value),
        })),
        onChange: v => {
          S.editLight(id, y => {
            if (S.util.same(y.temperatures, defaults(y.sensor))) y.temperatures = defaults(v);
            y.sensor = v;
          });
          renderThermal();
        } });
      const live = h('<span class="thermal-live"></span>');
      const top = h('<div class="thermal-top"></div>');
      top.append(source,live);
      const bar = h('<div class="thermal-bar"></div>');
      const paint = () => {
        const y = S.lightOf(id);
        const percent = t => 100 * (t - p[0]) / (p[p.length - 1] - p[0]);
        const stops = y.colors.map((c, i) => '#' + c.replace('#', '') + ' ' + percent(p[i]) + '%');
        bar.style.background = 'linear-gradient(to right,' + stops.join(',') + ')';
      };
      thermal.append(top, bar);
      paint();
      const grid = h('<div class="thermal-grid"></div>');
      thermal.append(grid);
      p.forEach((t,i) => {
        const pair = h('<div><input type="color"><input type="number"><span></span></div>');
        const [color,num] = pair.querySelectorAll('input');
        color.value = '#' + x.colors[i].replace('#','');
        color.setAttribute('aria-label','Color ' + (i+1));
        color.oninput = () => { S.editLight(id,y => { y.colors[i] = color.value.slice(1); }); paint(); };
        pair.querySelector('span').textContent = K.deg();
        num.step = fahrenheit ? '0.1' : '1';
        num.value = display(t);
        num.min = display(i ? p[i - 1] + 1 : 0);
        num.max = display(i + 1 < p.length ? p[i + 1] - 1 : 120);
        num.setAttribute('aria-label','Temperature ' + (i+1));
        num.onchange = () => {
          if (!num.value || !num.checkValidity()) {
            num.value = display(t);
            toast('Use a value from ' + num.min + ' to ' + num.max + K.deg() + '.');
            return;
          }
          // Profiles store whole degrees Celsius. Show the snapped value after each edit.
          const c = fahrenheit ? Math.round((num.valueAsNumber - 32) / 1.8) : num.valueAsNumber;
          S.editLight(id, y => { y.temperatures[i] = c; });
          renderThermal();
        };
        if (p.length > 2) {
          const remove = h('<button type="button">×</button>');
          remove.setAttribute('aria-label','Remove point ' + (i+1));
          remove.onclick = () => { S.editLight(id,y => { y.temperatures.splice(i,1); y.colors.splice(i,1); }); renderThermal(); };
          pair.append(remove);
        }
        grid.append(pair);
      });
      if (p.length < 8) grid.append(button('+ Add point', { small: true, onClick: () => {
        S.editLight(id, S.addTemperaturePoint);
        renderThermal();
      } }));
      updateLive();
    }
    function updateLive() {
      const live = thermal.querySelector('.thermal-live');
      if (!live) return;
      const v = S.value(S.lightOf(id).sensor);
      live.textContent = v == null ? 'No reading' : K.temp(v, 1);
    }
    track(S.on('state', () => {
      if (!thermal.hidden && !S.util.same(liquidIds, liquids())) renderThermal();
      else updateLive();
    }));
    ctl.append(rEffect, thermal, rColors, rBr, rSpeed, rDir);
    const l = S.lights().find((x) => x.id === id);
    const leds = (l && l.leds) || 24;
    cap1.textContent = !head ? '' : id.endsWith('/logo') ? `${leds} LED${leds > 1 ? 's' : ''} behind the logo` : `${leds} LEDs around the ${logoCooler(S.devOf(id)) ? 'logo' : 'screen'}`;

    // The preview's label follows every edit, a new name or color included.
    function label() {
      const x = S.lightOf(id), plain = !head && fanSpec(id).model === 'plain';
      cv.setAttribute('aria-label', `${lightLabel(id)}${head ? '' : ', ' + fanText(id)}: ${plain ? 'no LEDs' : S.describeLight(x)}`);
    }
    // What the light really gets: its own brightness times the global one.
    function brHint() {
      const all = S.allBrightness();
      rBr.hint(!S.takesBrightness(id, S.lightOf(id).mode)
        ? 'This effect makes its own colors on the device, so it runs at full brightness. camless cannot dim it yet.'
        : all < 100 ? globalHint(brightness(), all) : '');
    }
    function refresh() {
      const x = S.lightOf(id), k = S.effectKey(x.mode), E = S.effectOn(id, k);
      const plain = !head && fanSpec(id).model === 'plain';
      fx.set(x.unmanaged ? LEAVE : k);
      rEffect.hint(x.unmanaged ? 'camless leaves this channel as it is. Pick an effect to set it.' : '');
      rEffect.hidden = plain;
      thermal.hidden = plain || k !== 'temperature';
      renderThermal();
      rColors.hidden = plain || x.unmanaged || k === 'temperature' || E.colors[1] === 0;
      rSpeed.hidden = plain || x.unmanaged || !E.speed;
      // The rainbows make their own colors on the device, and no known command dims them.
      const dims = S.takesBrightness(id, k);
      rBr.hidden = plain || x.unmanaged || k === 'off';
      brIn.disabled = !dims;
      br.set(brightness());
      brHint();
      rDir.hidden = plain || x.unmanaged || !E.dir;
      sp.set(speedIx());
      dir.set(!!x.backward);
      if (!head) cap1.textContent = plain ? 'These fans have no LEDs, so this channel has nothing to light.'
        : nothingOn(id) ? 'Nothing detected on this channel. If something is plugged in, pick it in Channel settings.' : fanText(id);
      label();
      sw.paint();
    }
    // Undo can replace a whole curve without changing the mode. In-place color
    // edits keep the same points array, so dragging a color picker leaves it open.
    const findFanId = () => (head ? null : ((S.fans().find((f) => lightForFan(f.id) === id) || {}).id || null));
    let fanId = findFanId();
    let drewOnce = false;
    let lastMode = null;
    track(S.on('state', () => { fanId = findFanId(); }));
    track(S.on('config', (what) => {
      fanId = findFanId();
      drewOnce = false;
      const x = S.lightOf(id), m = x.unmanaged ? LEAVE : x.mode;
      if (what !== 'lighting' || m !== lastMode || (m === 'temperature' && x.temperatures !== renderedPoints)) {
        lastMode = m;
        refresh();
      } else { label(); brHint(); }
    }));
    track(K.on('prefs', (k) => {
      if (k === 'fans') { drewOnce = false; refresh(); }
      if (k === 'unit' && !thermal.hidden) renderThermal();
    }));
    lastMode = S.lightOf(id).unmanaged ? LEAVE : S.lightOf(id).mode;
    refresh();
    let time = 0;
    const angles = Array.from({ length: MOST_ON_CHANNEL }, (_, i) => i * 0.7);
    track(S.on('frame', (dt) => {
      const active = document.hasFocus() && K.prefs.motion !== 'off';
      if (active) {
        time += dt;
        const rpm = head ? 0 : lightRpm(id, fanId);
        if (rpm) {
          const step = D.spin(rpm) * dt * TAU;
          for (let i = 0; i < angles.length; i++) angles[i] += step;
        }
      } else if (drewOnce && dt > 0) {
        return;
      }
      if (drawLight(cv, id, time, angles, fanId)) drewOnce = true;
    }));
    host.appendChild(el);
  }

  /* ------------------------------------------------------------------- LCD */

  const KRAKENDIAL = 'http://127.0.0.1:30640/';
  // Match Lcd::builtin_turns. Switching modes leaves the precise angle saved.
  const builtinAngle = (angle) => (Math.round(angle / 90) * 90) % 360;
  // The service's Local API when camless.toml sets none: camless_core::DEFAULT_API.
  const API_DEFAULT = { enabled: true, listen: '127.0.0.1:30641' };

  // Two sleeved tubes with their fittings, leaving the head at `deg` (0 = to the right).
  function drawTubes(ctx, cx, cy, r, deg) {
    ctx.save();
    ctx.translate(cx, cy);
    ctx.rotate((deg * Math.PI) / 180);
    const tw = r * 0.26, x0 = r * 0.8, len = r * 0.62;
    for (const dy of [-r * 0.33, r * 0.33]) {
      const g = ctx.createLinearGradient(x0, 0, x0 + len, 0);
      g.addColorStop(0, '#4a4d56'); g.addColorStop(0.55, 'rgba(74,77,86,.75)'); g.addColorStop(1, 'rgba(74,77,86,0)');
      ctx.fillStyle = g;
      ctx.fillRect(x0, dy - tw / 2, len, tw);
      ctx.fillStyle = '#5d616b';
      D.roundRect(ctx, r * 0.84, dy - tw * 0.62, r * 0.2, tw * 1.24, r * 0.04);
      ctx.fill();
    }
    ctx.restore();
  }
  // The head as installed: tubes where they leave it, the picture upright.
  function drawHeadInstalled(cv, dev, time, o) {
    if (!D.visible(cv)) return;
    const opts = headOpts(dev, time, { shadow: o.shadow, shadowColor: 'rgba(0,0,0,.4)' });
    // With the picture upright, the fittings move opposite the display rotation.
    // The Z series starts on the right, the other heads at the bottom (protocol.md).
    const tubes = (dev.split('#')[0] === 'kraken-z3' ? 0 : 90) - o.orientation;
    D.paint(cv, [tubes, opts], (ctx, w, hh) => {
      const r = Math.min(w, hh) / 2 / 1.42;
      D.cached(ctx, `tubes|${r}|${tubes}`, w / 2, hh / 2, r * 1.45, (c, x, y) => drawTubes(c, x, y, r, tubes));
      D.head(ctx, w / 2, hh / 2, r, opts);
    });
  }

  // KrakenDial is made for the Kraken Elite's round 640 × 640 screen.
  function dialHint(dev) {
    const d = S.device(dev), lcd = d && d.lcd;
    const fits = !lcd || !!d.z3_web || (lcd.width === 640 && lcd.height === 640 && lcd.round);
    return ` <button type="button" class="cam-link" data-a="krakendial">KrakenDial</button> has ready-made faces.${fits ? '' : ' It is made for the Kraken Elite’s round 640 × 640 screen, so on this one it may not fit.'}`;
  }

  function z3PageControls(dev) {
    let busy = false;
    const state = () => S.device(dev)?.z3_web;
    const limit = () => Math.min(15, S.lcdOf(dev).fps || 10);
    const start = button('Preview on LCD', { small: true, onClick: () => run('preview') });
    const live = button('Start live updates', { small: true, primary: true, onClick: () => run('live') });
    const stop = button('Stop', { small: true, onClick: () => run('stop') });
    const r = row('Web Integration', '', [start, live, stop]);
    const auto = toggle({ checked: !!S.lcdOf(dev).autostart, label: 'Start with the PC', onChange: setAuto });
    const rAuto = row('Start with the PC', '', auto);
    async function setAuto(on) {
      const page = S.lcdOf(dev).url;
      if (on) {
        auto.set(false);
        const accepted = await confirmBox({
          title: 'Show this page whenever the PC starts?',
          text: 'camless will start live updates by itself when its service starts, and after sleep if the page was on. There is no preview then, so do this only if the page and cooling look right now.'
            + '<br><br><b>Each start clears and reuses LCD slots</b>, and the page keeps sending images for as long as the PC is on. Flash wear is possible. A lower frame limit and a page without animation mean fewer writes.'
            + '<br><br>If the cooler or the page fails, camless goes back to liquid temperature and waits for you.',
          ok: 'Start with the PC',
        });
        if (!accepted) return;
        if (page !== S.lcdOf(dev).url || state()?.stage !== 'live') { toast('The page or service changed. Start live updates first.'); return; }
      }
      S.editLcd(dev, (l) => { if (on) l.autostart = true; else delete l.autostart; });
    }
    async function run(action) {
      if (busy) return;
      const preview = action === 'preview';
      const page = S.lcdOf(dev).url, rate = limit();
      if (action !== 'stop') {
        const accepted = await confirmBox({
          title: preview ? 'Preview this page on your Kraken?' : 'Did the page and cooling look right?',
          text: (preview
            ? 'Quit NZXT CAM from the tray and keep the PC idle. Use a page you trust. Watch for up to two images, then liquid temperature after about five seconds. Check colors, orientation, pump and fans.'
            : `Continue only if the page looked right, liquid temperature returned and cooling stayed normal. The limit is ${rate} fps. Closing the window keeps the page running until you press Stop or the service exits.`)
            + '<br><br><b>camless automatically clears and reuses LCD slots as needed.</b> This can replace images left by CAM or a previous session. Images may remain on the cooler after you stop.'
            + '<br><br>NZXT CAM used the same slot commands for Web Integration on the tested Z53. Flash wear is possible. Faster animation can mean more writes.',
          ok: preview ? 'Preview on LCD' : 'Start live updates',
        });
        if (!accepted || busy) return;
        if (page !== S.lcdOf(dev).url || page !== state()?.url || rate !== limit() || rate !== state()?.fps_limit || state()?.stage !== (preview ? 'idle' : 'ready')) {
          toast('The page or service changed. Check the LCD settings first.');
          return;
        }
      }
      busy = true;
      refresh();
      try {
        const confirmation = action === 'stop' ? { confirm: true } : { confirm: true, replace_slots: true };
        await S.api('POST', 'lcd/z3-web/' + action, confirmation);
        if (action === 'stop') toast('Z3 page stopped. Check the LCD.');
      } catch (e) { toast(e.message); }
      finally { busy = false; refresh(); }
    }
    function refresh() {
      const z = state(), l = S.lcdOf(dev);
      r.hidden = rAuto.hidden = !z || l.mode !== 'web';
      if (r.hidden) return;
      start.hidden = z.stage !== 'idle';
      live.hidden = z.stage !== 'ready';
      stop.hidden = z.stage === 'idle';
      stop.disabled = busy;
      const saved = z.url && z.url === l.url && z.fps_limit === limit();
      start.disabled = live.disabled = busy || !saved || !!S.server.service_busy || !!S.status?.header_scan?.running
        || !S.device(dev)?.connected || S.devices().filter(d => d.id.split('#')[0] === 'kraken-z3').length !== 1;
      r.hint(z.error ? `<span class="cam-bad">${esc(z.error)}</span>`
        : !saved ? 'Waiting for the service to load the page settings…'
        : z.stage === 'preview' ? (z.images ? 'Watch the LCD for the page and the return to liquid temperature.' : 'Opening the page…')
        : z.stage === 'ready' ? 'Liquid temperature restored. Check the screen and cooling before starting live updates within 90 seconds.'
        : z.stage === 'live' && !z.images ? 'Waiting for the page. It goes on the LCD as soon as it loads.'
        : z.stage === 'live' ? `Live · ${z.fps.toFixed(1)} fps confirmed · ${z.images} images. Unchanged images are skipped.`
        : 'Preview may replace existing LCD images. Live updates require a second confirmation.');
      auto.set(!!l.autostart);
      // On only from a page that runs now, so what starts unseen has been seen.
      auto.disabled = !l.autostart && (z.stage !== 'live' || !z.images);
      rAuto.hint(l.autostart ? 'Live updates start by themselves with the camless service. Changing the address turns this off.'
        : auto.disabled ? 'Start live updates first. Then you can turn this on.'
        : 'Go on without a click after a restart. Off by default, as each image is a write to the cooler.');
    }
    return { rows: [r, rAuto], refresh };
  }

  function lcdEditor(host, dev) {
    const el = h('<div class="cam-panel cam-lcd"><div class="cam-light-prev"><div class="cam-prev-box"><canvas role="img"></canvas><p></p></div></div><div class="cam-light-ctl cam-rows"></div></div>');
    const cv = el.querySelector('canvas'), cap1 = el.querySelector('.cam-light-prev p');
    const ctl = el.querySelector('.cam-light-ctl');
    const L = () => S.lcdOf(dev);
    const z3 = !linux() && !S.server.sandbox && S.device(dev)?.z3_web ? z3PageControls(dev) : null;
    // The Z3 accepts only its own page control, never arbitrary frames.
    const stills = () => { const d = S.device(dev); return !!(d && d.lcd && d.lcd.frames === false); };
    const precise = () => L().mode !== 'liquid' && (!stills() || (!!z3 && L().mode === 'web'));
    const angle = () => precise() ? L().orientation : builtinAngle(L().orientation);
    const mode = choice({
      options: [{ value: 'liquid', label: 'Liquid temperature' }].concat(z3 ? [{ value: 'web', label: 'Web page (experimental)' }] : stills() ? [] : [{ value: 'web', label: 'Web page' }, { value: 'frames', label: 'Frames from a program' }]),
      value: L().mode, label: 'Display mode',
      onChange: (v) => S.editLcd(dev, (l) => {
        l.mode = v;
        // Web mode needs an address; KrakenDial's until another is entered.
        if (v === 'web' && !/^https?:\/\//.test(l.url || '')) {
          l.url = KRAKENDIAL;
          if (z3) l.fps = 15;
        }
      }),
    });
    const rMode = row('Display mode', '', mode);
    rMode.classList.add('top');
    rMode.addEventListener('click', (e) => { if (e.target.closest('[data-a=krakendial]')) act('open-link', { name: 'krakendial' }); });
    const url = input({
      value: L().url || '', label: 'Page address', width: '100%', placeholder: KRAKENDIAL,
      onChange: (v, inp) => {
        v = v.trim();
        if (!/^https?:\/\/\S+$/.test(v)) { toast('The address starts with http:// or https://.'); inp.value = L().url || ''; return; }
        // Nobody has seen the new page on this cooler yet.
        S.editLcd(dev, (l) => { if (l.url !== v) delete l.autostart; l.url = v; });
      },
    });
    const rUrl = row('Page', '', url);
    const fps = slider({ min: 1, max: z3 ? 15 : 30, value: L().fps || 10, label: 'Frames per second', format: (v) => `${v} fps`, onInput: (v) => S.editLcd(dev, (l) => { l.fps = v; }, { live: true }), onChange: () => S.save() });
    const rFps = row(z3 ? 'Live frame limit' : 'Frame rate', z3
      ? 'Adjust while live. The first images are slower while camless checks the slots. Pages with little movement send fewer images.'
      : 'More frames look smoother and cost the browser more CPU.', fps);
    const br = slider({ min: 0, max: 100, step: 5, value: L().brightness, label: 'Brightness', format: (v) => v + '%', onInput: (v) => S.editLcd(dev, (l) => { l.brightness = v; }, { live: true }), onChange: () => S.save() });
    const rBr = row('Brightness', '', br);
    const rotVal = h('<span class="cam-small num"></span>');
    const rotate = button('Rotate', { icon: 'rotate', small: true, onClick: () => rotateDialog(dev, angle(), precise()) });
    const rRot = row('Rotate display', '', [rotVal, rotate]);
    ctl.append(rMode, rUrl, rFps);
    if (z3) ctl.append(...z3.rows);
    ctl.append(rBr, rRot);
    function refresh() {
      const l = { ...L() };
      if (stills() && (!z3 || l.mode !== 'web')) l.mode = 'liquid';
      mode.set(l.mode);
      if (document.activeElement !== url) url.value = l.url || '';
      br.set(l.brightness);
      // The service dims only a screen it sets, as the preview does.
      const all = S.allBrightness(), managed = ((S.config && S.config.lcd) || []).some((x) => x.device === dev);
      rBr.hint(managed && all < 100 ? globalHint(l.brightness, all) : '');
      fps.set(l.fps || 10);
      rotVal.textContent = angle() + '°';
      rotate.lastElementChild.textContent = precise() ? 'Rotate' : 'Rotate 90°';
      rRot.hint(precise() ? 'Choose a preset or adjust the angle in 0.1° steps.'
        : 'The built-in screen rotates in 90° steps.');
      rUrl.hidden = l.mode !== 'web';
      rFps.hidden = rUrl.hidden;
      const api = Object.assign({}, API_DEFAULT, S.config && S.config.api);
      rMode.hint(z3
        ? `The Z3 can show a web page at 320 × 320, as an experiment. Live updates support up to 15 fps.${dialHint(dev)}`
        : stills()
        ? 'Only the built-in liquid temperature screen is available. Streaming web pages or frames could write to the cooler’s flash memory.'
        : l.mode === 'liquid'
        ? 'The cooler draws this screen itself, so it stays on when camless is closed.'
        : l.mode === 'web'
          ? `CAM's pages work here, in a hidden ${linux() ? 'Chrome, Chromium, Edge or Brave' : 'Edge'} window that takes memory and CPU.${dialHint(dev)}`
          : `A program on this PC posts frames to <code>http://${esc(api.listen)}/v1/lcd/frame</code>. When they stop, the screen goes back to the cooler’s own display.${api.enabled === false ? ' <b>Turn on Local API in Settings first.</b>' : ''}`);
      cap1.textContent = l.mode === 'liquid' ? 'Liquid temperature, drawn by the cooler' : l.mode === 'web' ? '' : 'Frames from a program';
      cv.setAttribute('aria-label', `Screen preview: ${cap1.textContent || 'a web page'}, ${l.brightness}% brightness, rotated ${angle()}°`);
      webState();
    }
    function webState() {
      const l = L(), d = S.device(dev), w = d && d.web;
      if (z3) { z3.refresh(); return; }
      if (l.mode !== 'web' || stills()) return;
      const text = !S.status ? '' : !w ? 'Starting the page…' : w.error ? `<span class="cam-bad">${esc(cap(w.error))}</span>` : w.background_frames === 1 ? 'Over a still background that the page handed over.' : w.background_frames ? `Over a background of ${w.background_frames} frames that the page handed over.` : '';
      rUrl.hint(text);
    }
    track(S.on('config', refresh));
    track(S.on('state', webState));
    refresh();
    let time = 0;
    track(S.on('frame', (dt) => { time += dt; drawHeadInstalled(cv, dev, time, { orientation: angle() }); }));
    host.appendChild(el);
  }

  function rotateDialog(dev, initial, precise) {
    let pick = initial;
    modal({
      title: 'Screen rotation',
      render(body, dialog) {
        body.appendChild(h('<p class="cam-hint cam-lead">Match the tubes to how the cooler is installed.</p>'));
        const grid = h('<div class="cam-rot" role="radiogroup" aria-label="Screen rotation"></div>');
        const presets = [0, 90, 180, 270];
        const cvs = [];
        const rotationHint = () => `Clockwise in 0.1° steps. The built-in screen uses ${builtinAngle(pick)}°.`;
        let preview, range, field, error, hint;
        function choose(degrees, typing = false) {
          pick = degrees;
          presets.forEach((d, i) => grid.children[i].setAttribute('aria-checked', String(d === pick)));
          if (!precise) return;
          if (!typing) field.value = n1(pick);
          range.set(pick);
          field.removeAttribute('aria-invalid');
          error.textContent = '';
          dialog.buttons[1].disabled = false;
          hint.textContent = rotationHint();
          draw();
        }
        for (const d of presets) {
          const b = h(`<button type="button" role="radio" aria-checked="${d === pick}"><canvas aria-hidden="true"></canvas><span>${d}°</span></button>`);
          b.addEventListener('click', () => choose(d));
          grid.appendChild(b);
          cvs.push([b.querySelector('canvas'), d]);
        }
        body.appendChild(grid);
        if (precise) {
          const section = h('<div class="cam-rot-fine"><canvas aria-hidden="true"></canvas><div><div class="cam-rot-heading"><b>Advanced rotation</b><span class="cam-num">°</span></div><p class="cam-field-err" role="alert"></p><p class="cam-hint"></p></div></div>');
          preview = section.querySelector('canvas');
          hint = section.querySelector('.cam-hint');
          hint.textContent = rotationHint();
          error = section.querySelector('.cam-field-err');
          range = slider({ min: 0, max: 359.9, step: 0.1, value: pick, label: 'Screen angle', format: (v) => v + '°', onInput: (v) => choose(v) });
          field = input({ value: n1(pick), label: 'Rotation in degrees', onEnter: () => dialog.buttons[1].click() });
          field.inputMode = 'decimal';
          field.addEventListener('input', () => {
            const text = field.value.trim().replace(',', '.');
            if (/^\d{1,3}(\.\d)?$/.test(text) && Number(text) < 360) {
              choose(Number(text), true);
            } else {
              field.setAttribute('aria-invalid', 'true');
              error.textContent = 'Enter 0 to 359.9 degrees with up to one decimal place.';
              dialog.buttons[1].disabled = true;
            }
          });
          field.addEventListener('keydown', (e) => {
            if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
            e.preventDefault();
            choose((Math.round(pick * 10) + (e.key === 'ArrowUp' ? 1 : -1) + 3600) % 3600 / 10);
          });
          section.querySelector('.cam-num').prepend(field);
          error.before(range);
          body.appendChild(section);
          if (S.device(dev)?.z3_web) {
            body.appendChild(h('<p class="cam-hint">Changing the angle stops live updates. Preview the page again to resume.</p>'));
          }
        }
        function draw() {
          for (const [cv, d] of cvs) drawHeadInstalled(cv, dev, 0, { orientation: d, shadow: false });
          if (preview) drawHeadInstalled(preview, dev, 0, { orientation: pick, shadow: false });
        }
        requestAnimationFrame(draw);
        track(S.on('state', draw));
      },
      actions: [{ label: 'Cancel' }, { label: 'Save', primary: true, onClick: () => {
        // Opening the built-in screen's dialog must not round a saved web angle.
        if (pick === initial && S.config?.lcd?.some((l) => l.device === dev)) return;
        S.editLcd(dev, (l) => { l.orientation = pick; });
        toast(`Screen rotation set to ${pick}°.`);
      } }],
    });
  }

  /* --------------------------------------------------------- lighting page */

  const lightState = { device: null, tab: {} };

  // The Control Hub: a dark box with a lit dot per fan port in use.
  function drawHub(ctx, w, hh, dev) {
    const d = S.device(dev);
    const ports = d ? d.fans : [];
    const bw = Math.min(w * 0.92, hh * 1.4), bh = bw * 0.62;
    const x = (w - bw) / 2, y = (hh - bh) / 2;
    ctx.fillStyle = '#16171b';
    D.roundRect(ctx, x, y, bw, bh, bw * 0.08); ctx.fill();
    ctx.strokeStyle = 'rgba(255,255,255,.14)'; ctx.lineWidth = 1;
    D.roundRect(ctx, x + 0.5, y + 0.5, bw - 1, bh - 1, bw * 0.08); ctx.stroke();
    const n = Math.max(1, ports.length), step = 0.84 / n;
    ports.forEach((p, i) => {
      const px = x + bw * (0.08 + step * (i + 0.5)), py = y + bh * 0.62;
      ctx.fillStyle = '#25272c';
      D.roundRect(ctx, px - bw * step * 0.32, py - bh * 0.16, bw * step * 0.64, bh * 0.32, 2); ctx.fill();
      ctx.fillStyle = p.connected === false ? '#3a3c42' : '#21d373';
      ctx.beginPath(); ctx.arc(px, y + bh * 0.26, Math.max(1.5, bw * 0.025), 0, TAU); ctx.fill();
    });
  }

  function deviceThumb(cv, dev, time) {
    if (!D.visible(cv)) return;
    const d = S.device(dev);
    if (logoCooler(dev)) {
      const o = logoHeadOpts(dev, time, { shadow: false });
      D.paint(cv, o, (ctx, w, hh) => D.logoHead(ctx, w / 2, hh / 2, Math.min(w, hh) / 2 - 2, o));
    } else if ((d && d.lcd) || S.lights().some((l) => l.id === `${dev}/ring`)) {
      const o = headOpts(dev, time, { shadow: false });
      D.paint(cv, o, (ctx, w, hh) => D.head(ctx, w / 2, hh / 2, Math.min(w, hh) / 2 - 2, o));
    } else {
      D.paint(cv, ['hub', ((S.device(dev) || {}).fans || []).map((p) => p.connected !== false)], (ctx, w, hh) => drawHub(ctx, w, hh, dev));
    }
  }

  function globalHint(own, all) { return `${Math.round((own * all) / 100)}% with Global brightness at ${all}%.`; }

  // CAM's global brightness: every light and screen at once, on top of each one's own.
  function allBrightnessControl() {
    const wrap = h('<div class="cam-allbright"><span class="cam-small">Global brightness</span></div>');
    wrap.title = 'Every light and screen at once, on top of each one’s own brightness. Rainbow effects stay at full.';
    const sl = slider({ min: 0, max: 100, step: 5, value: S.allBrightness(), label: 'Global brightness', format: (v) => v + '%', onInput: (v) => S.setAllBrightness(v) });
    wrap.appendChild(sl);
    track(S.on('config', () => { if (+sl.querySelector('input').value !== S.allBrightness()) sl.set(S.allBrightness()); }));
    return wrap;
  }

  function lighting(host) {
    const head = K.pageHead(host, 'Lighting', S.config ? [allBrightnessControl(), profileControls()] : null);
    if (!S.config) { emptyState(host, 'Lighting can be changed again once the config file loads.'); return; }
    const devs = [...new Set(S.lights().map((l) => l.dev).concat(S.screens().map((s) => s.id)))];
    if (!devs.length) { emptyState(host, S.status ? 'camless found no device with lighting or a screen.' : 'Lighting shows up here once the camless service runs.'); return; }
    if (!devs.includes(lightState.device)) lightState.device = devs[0];
    if (devs.length > 1) {
      const pick = h('<div class="cam-devpick" role="group" aria-label="Device"></div>');
      const thumbs = [];
      for (const dev of devs) {
        const b = h(`<button type="button" aria-pressed="${dev === lightState.device}"><canvas aria-hidden="true"></canvas><span><b></b></span></button>`);
        b.querySelector('b').textContent = devName(dev);
        b.lastElementChild.appendChild(deviceStatus(dev, true));
        b.addEventListener('click', () => { lightState.device = dev; pick.querySelectorAll('button').forEach((x, i) => x.setAttribute('aria-pressed', String(devs[i] === dev))); renderDevice(); });
        pick.appendChild(b);
        thumbs.push([b.querySelector('canvas'), dev]);
      }
      head.insertBefore(pick, head.querySelector('.grow'));
      let time = 0;
      track(S.on('frame', (dt) => { time += dt; for (const [cv, dev] of thumbs) deviceThumb(cv, dev, time); }));
    }
    const tabsHost = h('<div class="cam-light-tabs"></div>');
    const body = h('<div></div>');
    host.append(tabsHost, body);
    const draw = K.region(body);
    function renderDevice() {
      const dev = lightState.device;
      const tabs = (S.screens().some((s) => s.id === dev) ? [{ id: 'lcd', label: 'LCD Display' }] : [])
        .concat(S.lights().filter((l) => l.dev === dev).map((l) => {
          // A port with nothing detected on it says so by being dimmer.
          const f = fanOfLight(l.id), absent = !!(f && f.connected === false), nothing = nothingOn(l.id);
          return { id: l.id, label: lightLabel(l.id), muted: absent || nothing, title: absent ? 'No fan detected' : nothing ? 'Nothing detected' : '' };
        }));
      if (!tabs.some((t) => t.id === lightState.tab[dev])) lightState.tab[dev] = tabs[0].id;
      tabsHost.textContent = '';
      tabsHost.appendChild(K.tabStrip(tabs, lightState.tab[dev], (k) => { lightState.tab[dev] = k; showTab(); }, { sub: true, label: `${devName(dev)} channels` }));
      paintDots();
      const fanLights = S.lights().filter((l) => l.dev === dev && (fanOfLight(l.id) || namesFans(l.id)));
      // Copies effect, colors, brightness, speed and direction; for a moment after, the same button takes it back.
      let undo = null, undoTimer = 0;
      const looks = (x) => ({ mode: x.mode, sensor: x.sensor, temperatures: x.temperatures?.slice(), colors: (x.colors || []).slice(), brightness: x.brightness, speed: x.speed, backward: x.backward });
      const allLabel = () => { all.textContent = undo ? `Copied to ${undo.length} fans. Undo` : 'Copy to all fans'; };
      const all = button('Copy to all fans', { small: true, onClick: () => {
        clearTimeout(undoTimer);
        if (undo) {
          for (const [id, was] of undo) S.editLight(id, (x) => Object.assign(x, was));
          undo = null;
          allLabel();
          return;
        }
        const k = lightState.tab[dev], from = looks(S.lightOf(k));
        undo = fanLights.filter(l => l.id !== k &&
          (from.mode !== 'temperature' || !l.hw?.modes?.length || l.hw.modes.includes('fixed')))
          .map(l => [l.id, looks(S.lightOf(l.id))]);
        for (const [id] of undo) S.editLight(id, (x) => { Object.assign(x, looks(from)); fitColors(x); });
        allLabel();
        undoTimer = setTimeout(() => { undo = null; allLabel(); }, 8000);
      } });
      track(() => clearTimeout(undoTimer));
      all.title = 'Effect, colors, brightness, speed and direction';
      all.classList.add('cam-light-all');
      const setup = h(`<button type="button" class="cam-iconbtn" aria-label="Channel settings" title="Channel settings">${I.more}</button>`);
      setup.addEventListener('click', () => lightSetup(lightState.tab[dev]));
      tabsHost.append(all, setup);
      showTab();
      function showTab() {
        const k = lightState.tab[dev];
        all.hidden = fanLights.length < 2 || !fanLights.some((l) => l.id === k);
        setup.hidden = k === 'lcd';
        draw((b) => {
          if (k === 'lcd') { lcdEditor(b, dev); return; }
          if (likelyStrip(k) && !(K.prefs.fans || {})[k] && !(K.prefs.stripAsked || []).includes(k)) b.appendChild(stripAsk(k));
          lightEditor(b, k);
        });
      }
    }
    renderDevice();
    // A channel renamed in its tab: only the tab labels change.
    const paintTabs = () => {
      for (const b of tabsHost.querySelectorAll('[role=tab]')) if (b.dataset.id !== 'lcd') b.textContent = lightLabel(b.dataset.id);
      paintDots();
    };
    // Each channel's colors on its tab, so the whole device reads at a glance.
    function paintDots() {
      for (const b of tabsHost.querySelectorAll('[role=tab]')) {
        b.querySelector('.dots')?.remove();
        const x = b.dataset.id !== 'lcd' && S.lightOf(b.dataset.id);
        if (!x || x.unmanaged || b.classList.contains('muted')) continue;
        const cols = (x.colors || []).slice(0, Math.min(2, S.effectOn(b.dataset.id, x.mode).colors[1]));
        if (!cols.length) continue;
        const d = h('<span class="dots" aria-hidden="true"></span>');
        for (const c of cols) { const i = document.createElement('i'); i.style.background = `#${c}`; d.appendChild(i); }
        b.appendChild(d);
      }
    }
    paintTabs();
    track(S.on('config', (what) => { if (what === 'lighting' || what === 'replace') paintTabs(); }));
    // A channel set to a strip or to fans changes its name, and whether Copy to all fans counts it.
    track(K.on('prefs', (k) => { if (k === 'fans' || k === 'stripAsked') renderDevice(); }));
    // Accessories a device names after it opened change the tabs, the question and Copy to all fans.
    const reports = () => JSON.stringify(S.lights().map((l) => [l.id, reported(l.id), nothingOn(l.id)]));
    let reportKey = reports();
    track(S.on('state', () => { const k = reports(); if (k !== reportKey) { reportKey = k; renderDevice(); } }));
  }

  // Asks once whether a channel the device said nothing about is the case's strip.
  function stripAsk(lightId) {
    const el = h('<div class="cam-panel cam-stripask"><p><b>Is this an LED strip?</b> camless couldn’t read what is plugged in here. In NZXT cases this channel usually has the case’s strip.</p></div>');
    const no = h(`<button type="button" class="cam-iconbtn" aria-label="Don’t ask again" title="Don’t ask again">${I.close}</button>`);
    no.addEventListener('click', () => K.setPref('stripAsked', [...new Set([...(K.prefs.stripAsked || []), lightId])]));
    el.append(button('Change', { small: true, onClick: () => fanDialog(lightId) }), no);
    return el;
  }

  /* ------------------------------------------------------------ monitoring */

  const SERIES_COLORS = [['#b794ff', '#6a14cc'], ['#6ee7c8', '#0b7a5e'], ['#8e8d99', '#6f6d7a'], ['#e1ad63', '#8d5500'], ['#f59aa1', '#9f3e4b'], ['#7fd4f7', '#0a78c2'], ['#f4f3f7', '#15141a'], ['#b5c06b', '#626b00'], ['#8fb8a8', '#3f6b5c'], ['#ff9db8', '#973f6e'], ['#a5b4fc', '#4f5aac'], ['#e9c46a', '#984f1c']];
  const seriesColor = (i) => SERIES_COLORS[i % SERIES_COLORS.length][K.prefs.theme === 'light' ? 1 : 0];
  // A CPU, GPU, liquid or pump has the same color on every chart; fans take what is left.
  // Fan lines keep off the hues that mean CPU, GPU, the liquid or a warning.
  const FAN_SLOTS = [7, 9, 11, 8, 10, 6];
  // Pumps have their own color, so they don't use up a fan's.
  const fanIndex = (series, s) => series.filter((x) => !x.id.includes('/pump')).indexOf(s);
  const seriesSlot = (id, i) => (id.startsWith('cpu.') ? 0 : id.startsWith('gpu.') ? 1 : id.startsWith('ram.') ? 2 : id === 'fps' ? 6 : id.endsWith('.liquid') ? 5 : id.includes('/pump') ? 5 : FAN_SLOTS[i % FAN_SLOTS.length]);

  // Warm and hot, for a temperature's color: liquid at the cooler's own limits, and the
  // chips where they start throttling soon.
  function tempLevel(id, v) {
    if (v == null) return 0;
    const [warm, hot] = tempLimits(id);
    return v >= hot ? 2 : v >= warm ? 1 : 0;
  }
  const tempLimits = (id) => (S.isLiquid(id) ? [45, 55] : id === 'cpu.temp' ? [85, 95] : id === 'gpu.temp' ? [80, 90] : [Infinity, Infinity]);
  /* Temperature as color, the one color in the app that means something by itself: ice
     when cold, nearly white in the normal range, amber when warm, ember when hot. */
  const HEAT_INK = { dark: ['#78b4ff', '#f1eff5', '#ffab1f', '#ff3b2f'], light: ['#2a62d0', '#2b2a33', '#bd6a00', '#cf2a1c'] };
  // The readings those colors stand for, or null for what is not a temperature.
  function heatAt(id) {
    if (S.isLiquid(id)) return [24, 36, 45, 55];
    if (id === 'cpu.temp' || id === 'gpu.temp') { const [warm, hot] = tempLimits(id); return [35, 60, warm, hot]; }
    return S.unitOf(id) === 'celsius' ? [30, 55, 80, 95] : null;
  }
  // A reading turns red only when the part is really hot; warm is said in words at the top of the page.
  const hotInk = (id, v) => (tempLevel(id, v) === 2 ? heatColor(id, v) : '');
  const hexRgb = (c) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16));
  function heatColor(id, v) {
    const at = heatAt(id);
    if (!at || v == null) return null;
    const ink = HEAT_INK[K.prefs.theme === 'light' ? 'light' : 'dark'];
    if (v <= at[0]) return ink[0];
    if (v >= at[3]) return ink[3];
    let i = 0;
    while (v > at[i + 1]) i++;
    const f = (v - at[i]) / (at[i + 1] - at[i]), p = hexRgb(ink[i]), q = hexRgb(ink[i + 1]);
    return `rgb(${p.map((x, k) => Math.round(x + (q[k] - x) * f)).join(',')})`;
  }

  // Beside the page's title: whether anything needs attention.
  function healthStrip() {
    const el = h('<div class="cam-health" role="status"><span class="dot"></span><b></b><button type="button" class="cam-link" hidden>Review cooling</button></div>');
    const b = el.querySelector('b'), btn = el.querySelector('button');
    let lastHtml = null;
    btn.addEventListener('click', () => { location.hash = 'cooling'; });
    const upd = () => {
      const list = currentAlerts();
      const bad = list.some((a) => a.kind === 'error'), n = list.length;
      // The warmest thing past its warm mark, when nothing is wrong otherwise.
      const temps = S.sensors().filter((s) => s.unit === 'celsius').map((s) => ({ s, lv: tempLevel(s.id, S.value(s.id)) })).filter((x) => x.lv).sort((a, b) => b.lv - a.lv);
      const warm = S.status && !n ? temps[0] : null;
      el.dataset.tone = !S.status ? 'off' : bad ? 'bad' : n || warm ? 'warn' : 'ok';
      const html = !S.status ? 'Service not running' : n ? `${n} ${n === 1 ? 'thing needs' : 'things need'} attention`
        : warm ? `${esc(S.sourceLabel(warm.s.id))} is ${warm.lv === 2 ? 'hot' : 'running warm'}: <em>${esc(K.temp(S.value(warm.s.id), 0))}</em>` : 'Running normally';
      if (html !== lastHtml) { lastHtml = html; b.innerHTML = html; }
      btn.hidden = !warm;
    };
    track(S.on('state', upd));
    track(S.on('config', upd));
    upd();
    return el;
  }

  function monitoring(host) {
    const head = K.pageHead(host, 'Monitoring');
    head.insertBefore(healthStrip(), head.querySelector('.grow'));
    const charts = historyCharts();
    // The range picks what every chart on the page shows, so it goes with the page.
    const bar = charts.firstElementChild;
    head.append(...bar.querySelectorAll(':scope > .cam-hist-help, :scope > button, :scope > .cam-choice'));
    bar.remove();
    host.appendChild(charts);
  }

  /* History from the service: the last hour a second at a time, and 30 days of
     minutes. A small chart for each kind of reading, all over the range picked above
     them. The pointer over one shows that moment in it, and a line at that moment in
     the others. A drag across one zooms in: sideways on a stretch of time, for all of
     them, up or down on the values of that one. */
  const HIST_RANGES = [
    { value: 600, label: '10 min' }, { value: 3600, label: '1 hour' }, { value: 86400, label: '24 hours' },
    { value: 604800, label: '7 days' }, { value: 2592000, label: '30 days' },
  ];
  const hasSensor = (id) => S.sensors().some((s) => s.id === id);

  // The charts this PC has readings for, each with its series and the reading now.
  function histPanels() {
    const sensorsOf = (pairs) => pairs.filter(([id]) => hasSensor(id)).map(([id, label]) => ({ id, label, now: () => S.value(id) }));
    const liquid = S.sensors().filter((s) => S.isLiquid(s.id)).map((s) => {
      const d = S.device(s.id.split('.')[0]);
      return { id: s.id, label: d ? d.name : S.sourceLabel(s.id), now: () => S.value(s.id) };
    });
    const fans = S.fans().filter((f) => f.hw && f.hw.connected !== false && !quietSensor(f.id))
      .map((f) => ({ id: `${f.id}.rpm`, label: fanLabel(f.id), now: () => { const x = S.fan(f.id); return x && x.hw ? x.hw.rpm : null; } }));
    const stat = (id, label) => ({ label, value: () => (hasSensor(id) ? reading(id, S.value(id)) : null) });
    const chip = (id, title) => ({ id: `hero:${id}`, title, kind: 'temp', hero: true, mark: tempLimits(id)[0], markWarm: true, series: sensorsOf([[id, title]]), stats: [stat(id.replace('.temp', '.load'), 'Load'), stat(id.replace('.temp', '.power'), 'Power')] });
    const coolers = liquid.map((s) => {
      const d = S.device(s.id.split('.')[0]), pump = d && d.fans.find((f) => f.pump), fans = d ? d.fans.filter((f) => !f.pump) : [];
      const stats = [];
      if (pump) stats.push({ label: 'Pump', value: () => `${K.rpm(rpmOf(`${d.id}/${pump.id}`))} RPM` });
      for (const f of fans.slice(0, 2)) stats.push({ label: fans.length > 1 ? f.name.trim() : 'Fan', value: () => `${K.rpm(rpmOf(`${d.id}/${f.id}`))} RPM` });
      return { id: `hero:${s.id}`, title: 'Liquid', sub: d ? d.name : '', kind: 'temp', hero: true, mark: 55, series: [s], stats };
    });
    return [
      chip('cpu.temp', 'CPU'), chip('gpu.temp', 'GPU'), ...coolers,
      { id: 'load', title: 'Load, %', kind: 'load', series: sensorsOf([['cpu.load', 'CPU'], ['gpu.load', 'GPU'], ['ram.load', 'Memory']]) },
      { id: 'power', title: 'Power, W', kind: 'power', series: sensorsOf([['cpu.power', 'CPU'], ['gpu.power', 'GPU']]) },
      { id: 'fans', title: 'Fans and pump, RPM', kind: 'rpm', series: fans },
      // Frame rates are recorded only while Games is on.
      gamesOn() ? { id: 'fps', title: 'Frame rate, fps', kind: 'fps', series: [{ id: 'fps', label: 'Game in front', now: () => { const g = S.status && S.status.game; return g ? g.fps : null; } }] } : null,
    ].filter((p) => p && p.series.length);
  }

  // A temperature is drawn in the unit picked in Settings, so its grid lines are round.
  const histConv = (kind) => (kind === 'temp' ? K.toUnit : (v) => v);
  const NICE = [0.1, 0.2, 0.25, 0.5, 1, 2, 2.5, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000, 10000];
  // A round step that fits `range` in at most `most` steps, a power of ten past the table.
  const niceStep = (range, most) => NICE.filter((k) => k !== 2.5 || most > 4).find((k) => range / k <= most) ?? 10 ** Math.ceil(Math.log10(range / most));
  // The least a chart zooms in to on its values, in drawn units.
  const HIST_LEAST = { temp: 0.5, load: 1, power: 2, rpm: 20, fps: 2 };

  /* { lo, hi, step, label } of an axis around the readings from lo0 to hi0 (drawn
     units), in at most `most` steps, or over `zoom`, [lo, hi], when the chart is zoomed
     in on its values. Grid lines go on the multiples of `step` from lo to hi. */
  function histAxis(kind, lo0, hi0, most = 5, zoom = null, span0 = 0) {
    let lo, hi, step;
    if (zoom) {
      [lo, hi] = zoom;
      step = niceStep(hi - lo, most);
    } else if (kind === 'load') {
      [lo, hi, step] = [0, 100, most < 5 ? 50 : 25];
    } else if (kind === 'temp') {
      // Close around the readings, so that a change of a degree shows, and at least
      // 10 degrees tall, so that noise does not fill the chart.
      let a = lo0 ?? 30, b = hi0 ?? 50;
      const pad = Math.max(1, (b - a) * 0.15);
      a -= pad; b += pad;
      const least = (K.prefs.unit === 'f' ? 1.8 : 1) * Math.max(10, span0);
      if (b - a < least) { const m = (a + b) / 2; a = m - least / 2; b = m + least / 2; }
      step = niceStep(b - a, most);
      // The ends need not be on a labelled value: a whole step of nothing would flatten the lines.
      const half = step / 2;
      [lo, hi] = [Math.floor(a / half) * half, Math.ceil(b / half) * half];
    } else {
      const least = kind === 'power' ? 50 : kind === 'rpm' ? 1000 : 60;
      const want = Math.max(least, (hi0 ?? 0) * 1.06);
      step = niceStep(want, most);
      [lo, hi] = [0, Math.ceil(want / (step / 4)) * (step / 4)];
    }
    const dp = (String(step).split('.')[1] || '').length;
    const unit = kind === 'temp' ? '°' : kind === 'load' ? '%' : kind === 'power' ? ' W' : '';
    return { lo, hi, step, label: kind === 'rpm' ? (v) => K.rpm(v) : (v) => `${v.toFixed(dp)}${unit}` };
  }

  function histValue(kind, id, v) {
    if (v == null) return 'N/A';
    if (kind === 'rpm') return `${K.rpm(v)} RPM`;
    if (kind === 'fps') return `${Math.round(v)} fps`;
    return reading(id, v, kind === 'temp' && S.isLiquid(id) ? 1 : 0);
  }

  /* The charts over the range picked above them, or over a window of their own, `win`:
     { from, to, panels }, a game session's in ms. A window without an end goes on to
     now and loads again every few seconds, for the game being played. A session's
     readings load from SESSION_AROUND before it to as long after it, to show the PC
     warm up and cool down; `win.around` shows that much of them, or only the game
     when false. The game's time is shaded. A session's charts are only those with
     readings; their time runs from the session's start, and `win.cmp`, another
     session { from, to, label }, is drawn dashed under them, lined up at the game's
     start and at its end (see lineUp); its `lo` and `hi` are where the games next to
     it end and begin, past which it is left out.
     `win.near` are other games played around this one, { from, to, label }, shaded
     and named.
     `win.onData(points, cmpPoints, step)` hears of each load, the compared session's
     points at their own times, and
     `win.tools` go in the header.
     A drag across a chart zooms in: sideways on a stretch of time, for all the charts,
     up or down on the values of that one, far both ways on both. A chart's button
     makes it bigger. */
  // O(N) sliding mean for y and rolling min for ym over [i - reach, i + reach].
  function smoothTrend(r, reach) {
    const n = r.length;
    if (!reach || n < 2) return r;
    const out = new Array(n);
    const dq = new Int32Array(n);
    let qh = 0, qt = 0, sumY = 0, wLo = 0, wHi = -1;
    for (let i = 0; i < n; i++) {
      const tLo = i > reach ? i - reach : 0;
      const tHi = i + reach < n ? i + reach : n - 1;
      while (wHi < tHi) {
        const v = r[++wHi];
        sumY += v[1];
        while (qt > qh && r[dq[qt - 1]][2] >= v[2]) qt--;
        dq[qt++] = wHi;
      }
      while (wLo < tLo) sumY -= r[wLo++][1];
      while (qh < qt && dq[qh] < tLo) qh++;
      out[i] = [r[i][0], sumY / (tHi - tLo + 1), r[dq[qh]][2]];
    }
    return out;
  }

  // O(N) sliding mean for the peak edge over [i - reach, i + reach].
  function smoothEdge(trend, reach) {
    const n = trend.length;
    if (!reach || n < 2) return trend;
    const out = new Array(n);
    let sumM = 0, wLo = 0, wHi = -1;
    for (let i = 0; i < n; i++) {
      const tLo = i > reach ? i - reach : 0;
      const tHi = i + reach < n ? i + reach : n - 1;
      while (wHi < tHi) sumM += trend[++wHi][2];
      while (wLo < tLo) sumM -= trend[wLo++][2];
      out[i] = [trend[i][0], trend[i][1], sumM / (tHi - tLo + 1)];
    }
    return out;
  }

  // Binary search on time-sorted points; ties go to the earlier point.
  function nearestPoint(list, targetT, maxDist) {
    const n = list.length;
    if (!n) return null;
    let lo = 0, hi = n - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (list[mid].t < targetT) lo = mid + 1; else hi = mid;
    }
    let best = list[lo];
    if (lo > 0 && Math.abs(list[lo - 1].t - targetT) <= Math.abs(best.t - targetT)) best = list[lo - 1];
    return maxDist == null || Math.abs(best.t - targetT) <= maxDist ? best : null;
  }

  function historyCharts(win) {
    const el = h(`<section class="cam-section cam-hist${win ? ' win' : ''}"><header><h2 class="cam-h2"></h2><span class="grow"></span></header><p class="cam-hint cam-hist-note" hidden></p><div class="cam-hzoom" hidden><span></span><span class="grow"></span></div><div class="cam-hgrid"></div><p class="cam-hint cam-hist-help" hidden>Drag to zoom</p></section>`);
    el.querySelector('h2').textContent = win ? (win.around ? 'Before, during and after the game' : 'During the game') : 'History';
    el.firstElementChild.insertBefore(el.querySelector('.cam-hist-help'), el.querySelector('header .grow'));
    const head = el.firstElementChild, grid = el.querySelector('.cam-hgrid'), note = el.querySelector('.cam-hist-note'), zoomBar = el.querySelector('.cam-hzoom'), help = el.querySelector('.cam-hist-help');
    let span = HIST_RANGES.some((r) => r.value === K.prefs.histSpan) ? K.prefs.histSpan : 600;
    let panels = [], key = '', data = null, cdata = null, live = [], asked = 0, frame = 0;
    // Cached unpacked series so pointermove and 1s ticks do not rebuild them.
    let unpackedData = [], unpackedCdata = [], linedUpCdata = [], firstReadingT = null;
    let dataVer = 0, liveVer = 0, cachedPts = [], cachedPtsVer = '';
    let viewNow = Date.now(), lastWinTo = win ? win.to : null;
    let viewSlice = { key: '', pts: [], cpts: [] };
    let lastZoomHtml = null;
    // Cached theme CSS colors, read once per theme switch.
    let chartColors = null, chartTheme = null;
    function themeColors() {
      const th = K.prefs.theme || 'dark';
      if (chartColors && chartTheme === th) return chartColors;
      chartTheme = th;
      const css = getComputedStyle(root);
      const get = (v) => css.getPropertyValue(v).trim();
      chartColors = {
        grid: get('--ce-grid'),
        t2: get('--t2'),
        t3: get('--t3'),
        rule: get('--tick-major'),
        alert: get('--alert'),
        band: get('--ce-band'),
        bandEdge: get('--ce-band-edge'),
        accent: get('--accent'),
        accentSoft: get('--accent-soft'),
      };
      return chartColors;
    }
    // Skip drawing charts scrolled out of view; redraw as soon as they appear.
    const vis = new IntersectionObserver((entries) => {
      let appeared = false;
      for (const e of entries) {
        const p = panels.find((x) => x.cv === e.target);
        if (!p) continue;
        p.inView = e.isIntersecting;
        if (e.isIntersecting && p.stale) appeared = true;
      }
      if (appeared) redraw();
    });
    track(() => vis.disconnect());
    // The moment under the pointer, the chart it is over and how high on it.
    let hoverT = null, hoverP = null, hoverY = 0;
    // The stretch of time zoomed in on, [from, to] in ms, for all the charts, and a drag
    // in progress. What each chart is zoomed in on of its values goes by its id, in
    // drawn units.
    let zoom = null, drag = null;
    const yZoom = new Map();
    // What the legends switched off, a session's not kept, and the charts made bigger,
    // a session's apart from the monitoring page's.
    const hidden = new Set(win ? [] : K.prefs.histHidden || []);
    const bigPref = win ? 'histBigSession' : 'histBig';
    const big = new Set(K.prefs[bigPref] || []);
    // Monitoring zooms out with a button in the header, a session in the bar over its
    // charts.
    const unzoom = button('Reset zoom', { small: true, onClick: () => resetZoom() });
    unzoom.hidden = true;
    // A single plot can resize without changing the grid's outer bounds.
    // Wait for the canvas observers to cache the new sizes before drawing.
    const ro = new ResizeObserver(() => { if (document.hidden) return; alignLegends(); editor?.dividers(); redraw(); });
    ro.observe(grid);
    track(() => ro.disconnect());
    const editor = win ? null : window.chartLayout(el, grid, ro, () => {
      big.clear();
      K.setPref(bigPref, []);
      layout();
    });
    if (!win) {
      head.appendChild(unzoom);
      head.appendChild(choice({ options: HIST_RANGES, value: span, label: 'Range', onChange: (v) => { span = v; zoom = null; viewNow = Date.now(); K.setPref('histSpan', v); load(); } }));
      head.appendChild(editor.button);
    }
    if (win) {
      zoomBar.appendChild(button('See it all', { small: true, onClick: () => resetZoom() }));
      if (win.tools) head.append(...[].concat(win.tools));
    }
    // The game, the readings loaded around it, the part of them shown, and the part
    // the charts show now, in ms. Nothing is asked for after now.
    const game = () => [win.from, win.to ?? viewNow];
    const loaded = () => { const [a, b] = game(); return [a - SESSION_AROUND, Math.min(viewNow, b + SESSION_AROUND)]; };
    // Around the game, from the first reading: the service may have started with it.
    const firstT = () => firstReadingT;
    const whole = () => {
      if (!win) return null;
      if (!win.around) return game();
      const [a, b] = loaded();
      return [Math.min(win.from, Math.max(a, firstT() ?? a)), b];
    };
    const range = () => zoom || (win ? whole() : [viewNow - span * 1000, viewNow]);
    // A session's time, from its start: "1:05" is an hour and five minutes in.
    const elapsed = (t) => sinceStart(t, win.from);
    // A session zooms in on a stretch of a minute or more, within what it shows.
    function zoomTo(r) {
      const [a, b] = whole();
      zoom = r && r[1] - r[0] >= 60e3 ? [Math.max(a, r[0]), Math.min(b, r[1])] : null;
      drawAll();
    }
    el.zoomTo = zoomTo;
    // Zooms out of the time, and of the values of chart `p`, or of every chart's.
    function resetZoom(p) {
      const time = !!zoom;
      zoom = null;
      viewNow = Date.now();
      if (p) yZoom.delete(p.id); else yZoom.clear();
      if (time && !win) load(); else drawAll();
    }
    // What is zoomed in on, over a session's charts, and whether there is anything to
    // zoom out of.
    function zoomState() {
      const ys = panels.filter((p) => yZoom.has(p.id));
      unzoom.hidden = !zoom && !ys.length;
      if (!win) return;
      zoomBar.hidden = !zoom && !ys.length;
      const html = zoom ? `Zoomed in on <b class="num">${elapsed(zoom[0])} to ${elapsed(zoom[1])}</b>; the numbers on the left are the averages of that part.`
        : `Zoomed in on the values of ${esc(ys.map((p) => p.title).join(', '))}.`;
      if (html !== lastZoomHtml) { lastZoomHtml = html; zoomBar.firstElementChild.innerHTML = html; }
    }
    const during = () => (zoom ? (win ? `from ${elapsed(zoom[0])} to ${elapsed(zoom[1])}` : `from ${histTime(zoom[0], (zoom[1] - zoom[0]) / 1000)} to ${histTime(zoom[1], (zoom[1] - zoom[0]) / 1000)}`)
      : win ? 'during the game' : `over the last ${HIST_RANGES.find((r) => r.value === span).label}`);
    const keyOf = (list) => list.map((p) => `${p.id}:${p.series.map((s) => s.id).join(',')}`).join('|');
    // A board sensor that read nothing but 0 has no readings to show.
    const has = (id) => { const least = /\.rpm$/.test(id) && S.hostOf(S.devOf(id)) ? 0 : -Infinity; return !!data && !!data.series[id] && data.series[id].avg.some((v) => v != null && v > least); };
    const wanted = () => (win ? win.panels.map((p) => ({ ...p, series: p.series.filter((s) => has(s.id)) })).filter((p) => p.series.length) : histPanels());
    // Pointer moves draw once a frame.
    const redraw = () => { if (!frame) frame = requestAnimationFrame(() => { frame = 0; drawAll(); }); };
    track(() => cancelAnimationFrame(frame));

    // A session's charts are strips under each other on one time axis, each named on
    // its left with its readings; the others are a grid of panels.
    if (win) grid.className = 'cam-panel cam-strips';
    // The large numbers, in the color of the temperature they say.
    function heroRead() {
      for (const p of panels) {
        if (!p.hero) continue;
        const s = p.series[0], v = s.now(), text = v == null ? 'N/A' : K.tnum(v, S.isLiquid(s.id) ? 1 : 0);
        const html = v == null ? text : `${esc(text)}<small>${esc(K.deg())}</small>`;
        if (p.numHtml !== html) { p.numHtml = html; p.num.innerHTML = html; }
        p.num.classList.toggle('na', v == null);
        p.num.style.color = hotInk(s.id, v);
        for (const x of p.stats) { const t = x.st.value(); x.row.hidden = t == null; x.row.style.display = t == null ? 'none' : 'contents'; if (x.dd.textContent !== t) x.dd.textContent = t; }
      }
    }
    function build(list) {
      vis.disconnect();
      key = keyOf(list);
      grid.textContent = '';
      grid.hidden = !list.length;
      hoverP = null; drag = null;
      panels = list.map((p) => {
        const box = h(`<section class="${win ? `cam-strip k-${p.id}` : p.hero ? 'cam-hero' : 'cam-panel cam-hpanel'}"><header><div class="cam-hhead"><h3></h3><span class="grow"></span><button type="button" class="cam-iconbtn cam-hbig"></button></div><div class="cam-hlegend"${p.hero ? ' hidden' : ''}></div></header>${p.hero ? '<div class="cam-hero-read"><div class="cam-hero-num"></div><dl class="cam-hero-stats"></dl></div>' : ''}<div class="cam-chart-plot"><canvas role="img"></canvas><div class="cam-chart-tip" hidden></div><p class="cam-chart-note" hidden>No readings in this range.</p></div></section>`);
        box.querySelector('h3').textContent = p.title;
        if (p.sub) box.querySelector('h3').appendChild(h(`<small>${esc(p.sub)}</small>`));
        const cv = box.querySelector('canvas'), grow = box.querySelector('.cam-hbig');
        // A legend leaves out what is in brackets, the device, while the names stay apart.
        const short = (l) => l.replace(/\s*\(.*\)$/, '');
        const shorten = new Set(p.series.map((s) => short(s.label))).size === p.series.length;
        const items = p.series.map((s, i) => {
          const b = h('<button type="button" class="cam-legend"><i></i><span></span><b class="num"></b><small class="num"></small></button>');
          b.children[1].textContent = shorten ? short(s.label) : s.label;
          b.firstElementChild.style.setProperty('--c', seriesColor(seriesSlot(s.id, fanIndex(p.series, s))));
          b.setAttribute('aria-pressed', String(!hidden.has(s.id)));
          b.addEventListener('click', () => {
            if (hidden.has(s.id)) hidden.delete(s.id); else hidden.add(s.id);
            if (!win) K.setPref('histHidden', [...hidden]);
            b.setAttribute('aria-pressed', String(!hidden.has(s.id)));
            drawAll();
          });
          box.querySelector('.cam-hlegend').appendChild(b);
          box.querySelector('.cam-hlegend').classList.toggle('dense', !win && p.series.length > 3);
          box.querySelector('.cam-hlegend').classList.toggle('two', !!win && p.series.length > 3);
          return { s, b, now: b.children[2], stat: b.children[3] };
        });
        const panel = Object.assign({}, p, {
          box, cv, grow, items, geo: null, tip: box.querySelector('.cam-chart-tip'), empty: box.querySelector('.cam-chart-note'),
          base: null, baseKey: null, seriesStats: null, hadOverlay: false,
          inView: true, stale: false, tipKey: null, tipW: 0, tipH: 0, tipLeft: '', tipTop: '', ariaLabel: '', numHtml: null,
        });
        grow.setAttribute('aria-label', `Enlarge ${p.title}`);
        grow.addEventListener('click', () => {
          if (big.has(p.id)) big.delete(p.id); else big.add(p.id);
          K.setPref(bigPref, [...big]);
          layout(); alignLegends();
          box.scrollIntoView({ block: 'nearest' });
        });
        cv.addEventListener('pointerdown', (e) => dragStart(panel, e));
        cv.addEventListener('pointermove', (e) => pointerAt(panel, e));
        cv.addEventListener('pointerup', (e) => dragEnd(panel, e));
        cv.addEventListener('pointercancel', dragCancel);
        cv.addEventListener('pointerleave', () => { if (!drag && hoverP === panel) { hoverT = null; hoverP = null; redraw(); } });
        cv.addEventListener('dblclick', () => resetZoom(panel));
        if (p.hero) {
          panel.num = box.querySelector('.cam-hero-num');
          panel.stats = (p.stats || []).map((st) => {
            const row = h('<div></div>'), dt = h('<dt></dt>'), dd = h('<dd></dd>');
            dt.textContent = st.label; row.style.display = 'contents'; row.append(dt, dd);
            box.querySelector('.cam-hero-stats').appendChild(row);
            return { st, row, dd };
          });
        }
        if (win) grid.appendChild(box);
        vis.observe(cv);
        return panel;
      });
      editor?.build(panels);
      heroRead();
      layout(); alignLegends();
      help.hidden = !!win || !panels.length;
    }

    // A bigger chart takes a row of its own, and so does a panel left alone beside it.
    // Legends of one row end level, so its plots start level.
    function alignLegends() {
      if (win) return;
      const ls = panels.filter((p) => !p.hero).map((p) => p.box.querySelector('.cam-hlegend'));
      for (const l of ls) l.style.minHeight = '';
      const tops = ls.map((l) => Math.round(l.getBoundingClientRect().top)), tall = new Map();
      ls.forEach((l, i) => tall.set(tops[i], Math.max(tall.get(tops[i]) || 0, l.offsetHeight)));
      ls.forEach((l, i) => { l.style.minHeight = `${tall.get(tops[i])}px`; });
    }
    function layout() {
      for (const p of panels) {
        const b = big.has(p.id);
        p.box.classList.toggle('big', b);
        p.grow.setAttribute('aria-pressed', String(b));
        p.grow.title = b ? 'Make smaller' : 'Enlarge';
        p.grow.setAttribute('aria-label', b ? `Make ${p.title} smaller` : `Enlarge ${p.title}`);
        p.grow.innerHTML = b ? I.shrink : I.expand;
      }
      editor?.arrange();
    }

    async function load() {
      const ask = ++asked;
      viewNow = Date.now();
      // A board sensor that is still now may have run in this time, and is shown then.
      const quiet = win ? [] : S.fans().filter((f) => quietSensor(f.id)).map((f) => f.id);
      const ids = [...new Set((win ? win.panels : panels).flatMap((p) => p.series.map((s) => s.id)).concat(quiet.map((id) => `${id}.rpm`)))].map(encodeURIComponent).join(',');
      const between = ([t0, t1]) => `from=${Math.floor(t0 / 1000)}&to=${Math.ceil(t1 / 1000)}`;
      // Monitoring zoomed in on a stretch of time loads it again, finer where the
      // service has it.
      const window_ = win ? between(loaded()) : zoom ? between(zoom) : `span=${span}`;
      let r = null, c = null, err = null;
      if (ids && S.status) {
        try { r = await S.api('GET', `history?${window_}&ids=${ids}`); } catch (e) { err = e; }
        // The session compared with: its readings, if they are still kept.
        if (win && win.cmp) { try { c = await S.api('GET', `history?${between([win.cmp.from - SESSION_AROUND, win.cmp.to + SESSION_AROUND])}&ids=${ids}`); } catch (e) { c = null; } }
      }
      if (ask !== asked) return;
      viewNow = Date.now();
      data = r;
      cdata = c;
      live = [];
      unpackedData = unpack(data);
      const firstQ = unpackedData.find((x) => Object.keys(x.v).length);
      firstReadingT = firstQ ? firstQ.t : null;
      unpackedCdata = unpack(cdata);
      lastWinTo = win ? win.to : null;
      linedUpCdata = win && win.cmp ? lineUp(unpackedCdata) : [];
      dataVer++;
      cachedPtsVer = '';
      for (const id of quiet) if (unpackedData.some((q) => q.v[`${id}.rpm`]?.[1] > 0)) sensorsSeen.add(id);
      if ((win || quiet.some((id) => sensorsSeen.has(id))) && keyOf(wanted()) !== key) build(wanted());
      const step = data ? data.step : 0;
      const every = step >= 7200 ? `${step / 3600} hours` : step >= 3600 ? 'an hour' : step > 60 ? `${step / 60} minutes` : 'a minute';
      note.textContent = !S.status ? (win ? 'The service is not running, so the readings of the session cannot be read now.' : 'The service records history while it runs. It is not running now.')
        : err ? `No history: ${err.message}`
        : !panels.length ? (win ? 'No readings were kept for this session: camless keeps them for 30 days, while the service runs.' : 'Nothing to show here on this PC.')
        : win ? `${step >= 60 ? `Every point is the average of ${step === 60 ? 'a minute' : `${step / 60} minutes`}. ` : ''}Averages on the left. Drag to zoom.`
        : step >= 60 ? `Every point stands for ${every}: the line is the average, and the shade above it how high the readings went.` : '';
      note.hidden = !note.textContent;
      if (win && win.cmp && cdata && panels.length) note.textContent += ` ${cmpNote()}`;
      if (win && win.onData) win.onData(points(), win.cmp ? unpackedCdata : [], data ? data.step * 1000 : 60e3);
      drawAll();
    }

    /* The compared session's points lined up with this game: its game and what came
       before from this game's start, and what came after from this game's end, so
       that warming up lies over warming up and cooling down over cooling down. A
       longer game is cut where this one ends. While this game is played, it has no
       end to line up with, and the compared session shows up to its own end. */
    function lineUp(list) {
      const c = win.cmp, end = win.to, half = (cdata ? cdata.step : 60) * 500, out = [];
      for (const q of list) {
        if (q.t + half < (c.lo ?? -Infinity) || q.t + half >= (c.hi ?? Infinity)) continue;
        if (q.t + half <= c.to) { const t = q.t + win.from - c.from; if (end == null || t <= end) out.push({ t, v: q.v }); }
        else if (end != null) out.push({ t: q.t + end - c.to, v: q.v });
      }
      return out;
    }
    // What the dashed lines are, and how the two games' lengths differ.
    function cmpNote() {
      const c = win.cmp, mins = Math.round(Math.abs((c.to - c.from) - ((win.to ?? viewNow) - win.from)) / 60e3);
      if (win.to == null) return `The dashed lines are ${c.label}, from its start.`;
      const diff = mins < 1 ? '' : (c.to - c.from) < win.to - win.from ? `; it ended ${plural(mins, 'minute')} sooner` : `; it went on ${plural(mins, 'minute')} longer, which is left out`;
      return `The dashed lines are ${c.label}, lined up with this game at its start and at its end${diff}.`;
    }

    // [{ t (ms), v: { id: [average, highest] } }] of a load, oldest first.
    function unpack(d) {
      const out = [];
      if (!d) return out;
      const ids = Object.keys(d.series);
      for (let i = 0; i < d.count; i++) {
        const v = {};
        for (const id of ids) { const x = d.series[id]; if (x.avg[i] != null) v[id] = [x.avg[i], x.max[i]]; }
        out.push({ t: (d.from + i * d.step) * 1000, v });
      }
      return out;
    }

    // The service's points, then the readings since they were loaded.
    function points() {
      const ver = `${dataVer}:${liveVer}`;
      if (cachedPtsVer === ver) return cachedPts;
      cachedPtsVer = ver;
      if (!live.length) return (cachedPts = unpackedData);
      const after = unpackedData.length && data ? unpackedData[unpackedData.length - 1].t + data.step * 1000 : 0;
      cachedPts = unpackedData.concat(live.filter((p) => p.t >= after));
      return cachedPts;
    }

    function drawAll() {
      if (document.hidden) return;
      if (win && win.to !== lastWinTo) {
        lastWinTo = win.to;
        linedUpCdata = win.cmp ? lineUp(unpackedCdata) : [];
        dataVer++;
      }
      const [t0, t1] = range();
      const sliceKey = `${dataVer}:${liveVer}:${t0}:${t1}`;
      if (viewSlice.key !== sliceKey) {
        const pad = data ? data.step * 1000 : 0;
        const inside = (p) => p.t >= t0 - pad && p.t <= t1 + pad;
        viewSlice = {
          key: sliceKey,
          pts: points().filter(inside),
          cpts: win && win.cmp ? linedUpCdata.filter(inside) : [],
        };
      }
      const { pts, cpts } = viewSlice;
      const duringText = during();
      const col = themeColors();
      // A drag sideways shows on every chart, as the time zooms in on all of them.
      const sel = drag && selection();
      for (const p of panels) drawPanel(p, pts, t0, t1, cpts, sel, duringText, col);
      zoomState();
    }

    function drawPanel(p, pts, t0, t1, cpts, sel, duringText, col) {
      const { cv } = p;
      if (!cv.isConnected) return;
      if (!p.inView) { D.fit(cv); p.stale = true; if (!p.tip.hidden) { p.tip.hidden = true; p.tipKey = null; } return; }
      p.stale = false;
      const { ctx, w, h: hh } = D.fit(cv);
      if (w <= 0 || hh <= 0) return;
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      const conv = histConv(p.kind);
      const shown = p.series.filter((s) => !hidden.has(s.id));
      const color = (s) => seriesColor(seriesSlot(s.id, fanIndex(p.series, s)));
      const yz = yZoom.get(p.id);
      const yzKey = yz ? `${yz[0]},${yz[1]}` : '';
      const hiddenKey = p.series.map((s) => (hidden.has(s.id) ? '0' : '1')).join('');
      const first = p === panels[0], last = p === panels[panels.length - 1];
      const bigOn = p.box.classList.contains('big') ? 1 : 0;
      const tick = (S.config && S.config.interval_ms) || 1000;
      const baseKey = `${cv.width}x${cv.height}|${dpr}|${dataVer}:${liveVer}|${t0}:${t1}|${yzKey}|${hiddenKey}|${K.prefs.theme || 'dark'}|${K.prefs.unit || 'c'}|${first ? 1 : 0}${last ? 1 : 0}${bigOn}|${data ? data.step : 0}|${tick}`;
      const baseDirty = p.baseKey !== baseKey || !p.base || !p.geo;

      if (baseDirty) {
        // Per series over the game, or the part zoomed in on: lowest and mean of the
        // averages, highest of the peaks. The axis takes in the whole range, of the shown
        // series only; `has` is any series, for the note.
        const [s0, s1] = win && !zoom ? game() : [t0, t1];
        let lo0 = null, hi0 = null, has = false;
        const seriesStats = new Array(p.items.length);
        for (let idx = 0; idx < p.items.length; idx++) {
          const it = p.items[idx];
          let mn = Infinity, mx = -Infinity, sum = 0, n = 0, amn = Infinity, amx = -Infinity;
          for (const pt of pts) {
            const v = pt.v[it.s.id];
            if (!v || pt.t < t0 || pt.t > t1) continue;
            amn = Math.min(amn, v[0]); amx = Math.max(amx, v[1] ?? v[0]);
            if (pt.t < s0 || pt.t > s1) continue;
            mn = Math.min(mn, v[0]); mx = Math.max(mx, v[1] ?? v[0]); sum += v[0]; n++;
          }
          seriesStats[idx] = { mn, mx, sum, n };
          if (amn <= amx) has = true;
          if (amn <= amx && !hidden.has(it.s.id)) { lo0 = Math.min(lo0 ?? Infinity, conv(amn)); hi0 = Math.max(hi0 ?? -Infinity, conv(amx)); }
          if (!hidden.has(it.s.id)) for (const q of cpts) { const v = q.v[it.s.id]; if (v) { lo0 = Math.min(lo0 ?? Infinity, conv(v[0])); hi0 = Math.max(hi0 ?? -Infinity, conv(v[0])); } }
        }
        p.seriesStats = seriesStats;
        p.empty.hidden = has || !data;

        if (!p.base) p.base = document.createElement('canvas');
        if (p.base.width !== cv.width || p.base.height !== cv.height) {
          p.base.width = cv.width;
          p.base.height = cv.height;
        }
        const bctx = p.base.getContext('2d');
        bctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        bctx.clearRect(0, 0, w, hh);

        const gridC = col.grid, text = col.t3, rule = col.rule;
        // A short strip takes fewer, rounder steps.
        const most = win && hh < 130 ? 3 : win ? 5 : 4;
        let ax = histAxis(p.kind, lo0, hi0, p.hero ? 3 : most, yz, p.hero && !S.isLiquid(p.series[0].id) ? 20 : 0);
        // A session's frame rate from near its lowest, so that a drop shows. Before and
        // after the game there are no frame rates, so these are the game's.
        if (win && !yz && p.kind === 'fps' && lo0 != null) {
          const a = lo0 * 0.85, b = Math.max(hi0 * 1.08, a + 30), step = niceStep(b - a, Math.max(most, 4));
          ax = { ...ax, lo: Math.floor(a / step) * step, hi: Math.ceil(b / step) * step, step };
        }
        // A strip has its values on the right, the names of before, the game and after
        // over the first, and the time under the last.
        const pl = win ? 0 : p.hero ? 34 : 46, pr = win ? 44 : p.hero ? 2 : 8, pt = win ? (first ? 30 : 14) : 8, pb = win ? (last ? 28 : 10) : 25, bottom = hh - pb;
        const X = (t) => pl + ((t - t0) / (t1 - t0)) * (w - pl - pr);
        // Zoomed in on values, the lines go on past the plot and are cut at its edges.
        const Y = (v) => pt + (1 - (conv(v) - ax.lo) / (ax.hi - ax.lo)) * (bottom - pt);
        p.geo = { pl, pr, pt, bottom, w, t0, t1, lo: ax.lo, hi: ax.hi, ax };

        bctx.font = `500 12px ${FONT}`;
        bctx.textAlign = win ? 'left' : 'right';
        // On a short strip, every other value is named. `+ 0` makes the -0 that
        // Math.ceil gives just under zero a 0.
        const every = (bottom - pt) / ((ax.hi - ax.lo) / ax.step) < 18 || (!win && (ax.hi - ax.lo) / ax.step > 4) ? 2 : 1;
        const lowest = Math.ceil(ax.lo / ax.step - 1e-9), highest = Math.floor(ax.hi / ax.step + 1e-9);
        const mid = Math.round((lowest + highest) / 2);
        // A warm mark names its own value on the axis; a value right next to it gives way.
        const markY = p.markWarm && p.mark != null && conv(p.mark) >= ax.lo && conv(p.mark) <= ax.hi ? Y(p.mark) : null;
        for (let i = lowest; i * ax.step <= ax.hi + 1e-9; i++) {
          const v = i * ax.step + 0;
          const y = Math.round(pt + (1 - (v - ax.lo) / (ax.hi - ax.lo)) * (bottom - pt)) + 0.5;
          bctx.lineWidth = 1;
          // The plot keeps one line across its middle; the rest of the values are the ruler's.
          if (i === mid) { bctx.strokeStyle = gridC; bctx.beginPath(); bctx.moveTo(pl, y); bctx.lineTo(w - pr, y); bctx.stroke(); }
          const edge = win ? w - pr : pl, out = win ? 1 : -1;
          bctx.strokeStyle = rule;
          bctx.beginPath(); bctx.moveTo(edge, y); bctx.lineTo(edge + out * 5, y); bctx.stroke();
          if ((i - lowest) % every || (markY != null && Math.abs(y - markY) < 16)) continue;
          // The chart's title carries the unit.
          bctx.fillStyle = text; bctx.fillText(ax.label(v).replace(/[^\d.,k]+$/, ''), win ? w - pr + 8 : pl - 8, y + 3.5);
        }
        bctx.strokeStyle = rule; bctx.lineWidth = 1;
        bctx.beginPath(); bctx.moveTo(pl, bottom + 0.5); bctx.lineTo(w - pr, bottom + 0.5); bctx.stroke();
        const ticks = win ? elapsedTicks(t0, t1, win.from) : zoom ? clockTicks(t0, t1) : histTicks(span, t1);
        // Strips share the time's lines, so a moment reads down all of them.
        if (win) {
          bctx.strokeStyle = gridC;
          for (const [t] of ticks) { const x = Math.round(X(t)) + 0.5; bctx.beginPath(); bctx.moveTo(x, pt); bctx.lineTo(x, bottom); bctx.stroke(); }
        }
        // Time labels from the right, leaving out those that would touch the one before.
        bctx.textAlign = 'center';
        let room = Infinity;
        // Time labels from the right, the first of them, which names the unit, always.
        const stops = (!win || last ? ticks : []).map(([t, s]) => [X(t), s]).sort((a, b) => a[0] - b[0]);
        let floor = -Infinity;
        if (stops.length) {
          const [x0, s] = stops.shift(), half = bctx.measureText(s).width / 2, x = clamp(x0, pl + half, w - pr - half);
          bctx.fillStyle = text;
          bctx.fillText(s, x, hh - 5);
          floor = x + half;
        }
        for (const [x0, s] of stops.reverse()) {
          const half = bctx.measureText(s).width / 2, x = clamp(x0, pl + half, w - pr - half);
          if (x + half > room - 8 || x - half < floor + 8) continue;
          bctx.fillStyle = text;
          bctx.fillText(s, x, hh - 5);
          room = x - half;
        }
        // The time ruler: the labelled moments and a finer step between them.
        if ((!win || last) && ticks.length > 1) {
          const ts = ticks.map(([t]) => t).sort((a, b) => a - b), major = ts[1] - ts[0];
          const sub = (major / (t1 - t0)) * (w - pl - pr) >= 120 ? 4 : 2, step = major / sub;
          bctx.strokeStyle = rule; bctx.lineWidth = 1;
          for (let k = Math.ceil((t0 - ts[0]) / step); ts[0] + k * step <= t1 + 1; k++) {
            const x = Math.round(X(ts[0] + k * step)) + 0.5;
            bctx.globalAlpha = k % sub ? 0.55 : 1;
            bctx.beginPath(); bctx.moveTo(x, bottom + 1); bctx.lineTo(x, bottom + (k % sub ? 4 : 7)); bctx.stroke();
          }
          bctx.globalAlpha = 1;
        }
        // Where camless sends every fan to 100%, when the readings come near it.
        if (p.mark != null && conv(p.mark) >= ax.lo && conv(p.mark) <= ax.hi) {
          const y = Math.round(Y(p.mark)) + 0.5;
          bctx.save();
          const markInk = p.markWarm ? col.t3 : col.alert;
          bctx.strokeStyle = markInk; bctx.globalAlpha = 0.7; bctx.setLineDash([4, 4]);
          bctx.beginPath(); bctx.moveTo(pl, y); bctx.lineTo(w - pr, y); bctx.stroke();
          bctx.setLineDash([]); bctx.globalAlpha = 1; bctx.fillStyle = markInk; bctx.textAlign = 'left';
          // A warm mark says its value on the axis, clear of the line at the plot's right edge.
          if (p.markWarm) { bctx.textAlign = 'right'; bctx.clearRect(0, y - 8, pl - 2, 16); bctx.fillText(ax.label(conv(p.mark)).replace(/[^\d.,k]+$/, ''), pl - 8, y + 3.5); }
          else bctx.fillText(`${K.temp(p.mark, 0)}: every fan at 100%`, pl + 6, y < 17 ? y + 14 : y - 5);
          bctx.restore();
        }
        // A gap in the readings, such as the service being off, breaks the line; a second
        // without a sample, which a reading taken a little late leaves, does not.
        const gap = Math.max(3e3, tick * 2.5, (data ? data.step : 1) * 2000);
        const runs = (s, list = pts) => {
          const out = [];
          let cur = null, lastT = -Infinity;
          for (const pt of list) {
            const v = pt.v[s.id];
            if (!v) continue;
            if (pt.t - lastT > gap) cur = null;
            lastT = pt.t;
            if (!cur) out.push((cur = []));
            cur.push([X(pt.t), Y(v[0]), Y(v[1] ?? v[0])]);
          }
          return out;
        };
        // Zoomed in, the lines stop at the plot's edges: its sides in time, its top and
        // bottom in values.
        bctx.save();
        bctx.beginPath(); bctx.rect(pl, 0, w - pl - pr, hh); bctx.clip();
        // The game's time, a column down every strip, when they go on before or after it,
        // and fainter, the other games played around it.
        if (win && (t0 < win.from || t1 > game()[1])) {
          const [a, b] = game(), xa = Math.max(pl, X(a)), xb = Math.min(w - pr, X(b));
          const others = (win.near || []).map((n) => ({ ...n, xa: Math.max(pl, X(n.from)), xb: Math.min(w - pr, X(n.to ?? viewNow)) })).filter((n) => n.xb > n.xa);
          bctx.fillStyle = col.band;
          bctx.fillRect(xa, 0, xb - xa, hh);
          bctx.globalAlpha = 0.5;
          for (const n of others) bctx.fillRect(n.xa, 0, n.xb - n.xa, hh);
          bctx.globalAlpha = 1;
          bctx.strokeStyle = col.bandEdge; bctx.lineWidth = 1;
          for (const x of win.to == null ? [X(a)] : [X(a), X(b)]) { bctx.beginPath(); bctx.moveTo(Math.round(x) + 0.5, 0); bctx.lineTo(Math.round(x) + 0.5, hh); bctx.stroke(); }
          bctx.save(); bctx.globalAlpha = 0.5;
          for (const n of others) for (const t of n.to == null ? [n.from] : [n.from, n.to]) { const x = Math.round(X(t)) + 0.5; bctx.beginPath(); bctx.moveTo(x, 0); bctx.lineTo(x, hh); bctx.stroke(); }
          bctx.restore();
          // Where a shorter compared game ended, dashed down every strip.
          const cEnd = win.cmp && cdata && win.to != null && win.from + (win.cmp.to - win.cmp.from);
          const xc = cEnd && cEnd < b - 60e3 ? X(cEnd) : null;
          if (xc != null) {
            bctx.save(); bctx.strokeStyle = col.bandEdge; bctx.setLineDash([2, 3]);
            bctx.beginPath(); bctx.moveTo(Math.round(xc) + 0.5, first ? 26 : 0); bctx.lineTo(Math.round(xc) + 0.5, hh); bctx.stroke();
            bctx.restore();
          }
          // Over the first strip: before, the game, after and the games around them, each
          // named where it fits, and the end of the compared game where it does not touch
          // them. Before and after stop at those games.
          if (first) {
            bctx.font = `600 11px ${FONT}`; bctx.textAlign = 'center';
            const lo = Math.max(pl, ...others.filter((n) => n.xb <= xa).map((n) => n.xb)), hi = Math.min(w - pr, ...others.filter((n) => n.xa >= xb).map((n) => n.xa));
            const parts = [[lo, X(a), 'Before', text], [xa, xb, win.to == null ? 'Playing now' : 'Game', col.t2], [X(b), hi, 'After', text], ...others.map((n) => [n.xa, n.xb, n.label, text, true])];
            const taken = [];
            for (const [l, r, s0, c, cut] of parts) {
              // Another game's name is cut short where it does not fit.
              const room = Math.min(w - pr, r) - Math.max(pl, l) - 16;
              let s = s0;
              if (cut) while (s.length > 3 && bctx.measureText(s).width > room) s = `${s0.slice(0, s.length - 2).trimEnd()}…`;
              const tw = bctx.measureText(s).width;
              if (tw > room) continue;
              const x = (Math.max(pl, l) + Math.min(w - pr, r)) / 2;
              bctx.fillStyle = c; bctx.fillText(s, x, 18);
              taken.push([x - tw / 2, x + tw / 2]);
            }
            if (xc != null) {
              bctx.font = `500 12px ${FONT}`; bctx.textAlign = 'right';
              const s = `${win.cmp.label} ends`, tw = bctx.measureText(s).width, l = xc - 5 - tw, r = xc - 5;
              if (l > xa + 4 && !taken.some(([p0, q0]) => l < q0 + 8 && r > p0 - 8)) { bctx.fillStyle = text; bctx.fillText(s, r, 18); }
            }
            bctx.font = `500 12px ${FONT}`;
          }
        }
        bctx.save();
        bctx.beginPath(); bctx.rect(pl, pt - 2, w - pl - pr, bottom - pt + 2); bctx.clip();
        // The compared session, dashed and dimmer, under this one.
        for (const s of cpts.length ? shown : []) {
          bctx.strokeStyle = color(s); bctx.lineWidth = 1.4; bctx.globalAlpha = 0.55; bctx.setLineDash([4, 3]);
          for (const r of runs(s, cpts)) { bctx.beginPath(); r.forEach(([x, y], i) => (i ? bctx.lineTo(x, y) : bctx.moveTo(x, y))); bctx.stroke(); }
          bctx.setLineDash([]); bctx.globalAlpha = 1;
        }
        for (const s of shown) {
          const c = color(s);
          const rs = runs(s);
          for (const r of rs) {
            // More readings than a line can show: their mean over about 3 px, so the trend
            // reads, and the highest of them for the shade. A run is as dense as its own
            // width says, however much of the chart the gaps around it take. The pointer
            // still gets the readings.
            const reach = Math.round((r.length * 3) / Math.max(1, r[r.length - 1][0] - r[0][0])) >> 1;
            const trend = smoothTrend(r, reach);
            if (p.hero) {
              bctx.beginPath();
              trend.forEach(([x, y], i) => (i ? bctx.lineTo(x, y) : bctx.moveTo(x, y)));
              bctx.lineTo(r[r.length - 1][0], bottom); bctx.lineTo(r[0][0], bottom); bctx.closePath();
              const [cr, cg, cb] = hexRgb(c), fade = bctx.createLinearGradient(0, pt, 0, bottom);
              fade.addColorStop(0, `rgba(${cr},${cg},${cb},.22)`); fade.addColorStop(1, `rgba(${cr},${cg},${cb},0)`);
              bctx.fillStyle = fade; bctx.fill();
            }
            // How high the readings went within each point, over several minutes a point:
            // a faint band, and on a chart of one line a hairline along its top. Several
            // lines get the band alone, so their bands do not add up to a block. A day
            // among thirty is too narrow for a hairline to read as an edge, so its band
            // is a little stronger instead; a few minutes among days get no band at all.
            const across = r[r.length - 1][0] - r[0][0];
            if (data && data.step >= 60 && !win && across >= 4) {
              // The shade's top is the highest reading near each point, evened out so it reads as one edge.
              const edge = smoothEdge(trend, reach);
              const solo = shown.length === 1, wide = across >= 14;
              bctx.beginPath();
              edge.forEach(([x, , ym], i) => (i ? bctx.lineTo(x, ym) : bctx.moveTo(x, ym)));
              for (let i = edge.length - 1; i >= 0; i--) bctx.lineTo(edge[i][0], edge[i][1]);
              bctx.closePath();
              bctx.globalAlpha = !solo ? 0.05 : wide ? 0.1 : 0.13; bctx.fillStyle = c; bctx.fill();
              if (solo && wide) {
                bctx.globalAlpha = 0.38; bctx.strokeStyle = c; bctx.lineWidth = 1; bctx.lineJoin = 'round';
                bctx.beginPath(); edge.forEach(([x, , ym], i) => (i ? bctx.lineTo(x, ym) : bctx.moveTo(x, ym))); bctx.stroke();
              }
              bctx.globalAlpha = 1;
            }
            bctx.strokeStyle = c; bctx.lineJoin = 'round';
            bctx.lineWidth = reach ? 1.7 : 1.8;
            bctx.beginPath(); trend.forEach(([x, y], i) => (i ? bctx.lineTo(x, y) : bctx.moveTo(x, y))); bctx.stroke();
            if (r.length === 1) { bctx.fillStyle = c; bctx.beginPath(); bctx.arc(r[0][0], r[0][1], 2, 0, TAU); bctx.fill(); }
            // Where the line is now.
            if (p.hero && !zoom && r === rs[rs.length - 1]) { const [x, y] = trend[trend.length - 1]; bctx.fillStyle = c; bctx.beginPath(); bctx.arc(x - 1, y, 3, 0, TAU); bctx.fill(); }
          }
        }
        bctx.restore();
        bctx.restore();
        p.baseKey = baseKey;
        p.hadOverlay = true;
        const aria = `${p.title} ${duringText}`;
        if (p.ariaLabel !== aria) { p.ariaLabel = aria; cv.setAttribute('aria-label', aria); }
      }

      // In a session, the legend says each reading where the pointer is, and the
      // compared session's after it; the pointer shows no tip.
      // The point nearest the pointer, if one is within a step and a half of it: none
      // where the compared game had ended.
      const reachMs = (data ? data.step : 1) * 1500;
      const at = win && hoverT != null ? nearestPoint(pts, hoverT, reachMs) : null;
      const cat = win && hoverT != null && cpts.length ? nearestPoint(cpts, hoverT, reachMs) : null;
      for (let idx = 0; idx < p.items.length; idx++) {
        const it = p.items[idx], st = p.seriesStats[idx];
        const { mn, mx, sum, n } = st;
        const val = (q) => (q && q.v[it.s.id] ? histValue(p.kind, it.s.id, q.v[it.s.id][0]) : '');
        // A strip says the reading where the pointer is, or else the average.
        // Six speeds would repeat RPM six times, so their title says it once.
        const shownText = win ? (at ? val(at) : n ? histValue(p.kind, it.s.id, sum / n) : '') : it.s.now ? histValue(p.kind, it.s.id, it.s.now()) : '';
        const nowText = p.kind === 'rpm' ? shownText.replace(/ RPM$/, '') : shownText;
        if (it.now.textContent !== nowText) it.now.textContent = nowText;
        const vs = val(cat);
        const statText = win ? (at && vs ? `vs ${vs}` : '') : at ? (vs ? `vs ${vs}` : '') : n && bigOn ? `avg ${histValue(p.kind, it.s.id, sum / n)}, max ${histValue(p.kind, it.s.id, mx)}` : '';
        if (it.stat.textContent !== statText) it.stat.textContent = statText;
        const titleText = n ? `${it.s.label} ${duringText}: lowest ${histValue(p.kind, it.s.id, mn)}, average ${histValue(p.kind, it.s.id, sum / n)}, highest ${histValue(p.kind, it.s.id, mx)}` : it.s.label;
        if (it.b.title !== titleText) it.b.title = titleText;
      }

      const { pl, pr, pt, bottom, ax } = p.geo;
      const X = (t) => pl + ((t - t0) / (t1 - t0)) * (w - pl - pr);
      const Y = (v) => pt + (1 - (conv(v) - ax.lo) / (ax.hi - ax.lo)) * (bottom - pt);
      const hasSel = !!(sel && (sel.p === p || sel.mode !== 'y'));
      const best = hoverT != null && pts.length ? nearestPoint(pts, hoverT, null) : null;
      const on = best ? shown.filter((s) => best.v[s.id]) : [];
      const hx = best ? X(best.t) : -1;
      const hasHover = !!(best && on.length && hx >= pl && hx <= w - pr);
      const mine = win || hoverP === p;
      const hasOverlay = hasSel || hasHover;

      if (baseDirty || hasOverlay || p.hadOverlay) {
        ctx.save();
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.clearRect(0, 0, cv.width, cv.height);
        ctx.drawImage(p.base, 0, 0);
        ctx.restore();
        // The part being dragged across, to zoom in on: its box on the chart dragged
        // across, and the stretch of time on the others.
        if (hasSel) {
          ctx.save();
          ctx.beginPath(); ctx.rect(pl, 0, w - pl - pr, hh); ctx.clip();
          const [a, b] = sel.p === p ? [sel.x0, sel.x1] : [X(sel.t0), X(sel.t1)];
          const [ya, yb] = sel.p === p ? [sel.y0, sel.y1] : [pt, bottom];
          ctx.fillStyle = col.accentSoft; ctx.fillRect(a, ya, b - a, yb - ya);
          ctx.strokeStyle = col.accent; ctx.lineWidth = 1; ctx.strokeRect(Math.round(a) + 0.5, Math.round(ya) + 0.5, Math.round(b - a), Math.round(yb - ya) - 1);
          ctx.restore();
        }
        if (hasHover) {
          // A session's strips show the moment down all of them; on the monitoring page the
          // chart under the pointer shows it, and the others only mark it.
          ctx.strokeStyle = col.t3; ctx.lineWidth = 1; ctx.globalAlpha = mine ? 1 : 0.45;
          ctx.beginPath(); ctx.moveTo(Math.round(hx) + 0.5, win ? 0 : pt); ctx.lineTo(Math.round(hx) + 0.5, win ? hh : bottom); ctx.stroke();
          ctx.globalAlpha = 1;
          if (mine) {
            for (const s of on) {
              const y = Y(best.v[s.id][0]);
              if (y >= pt - 2 && y <= bottom) { ctx.fillStyle = color(s); ctx.beginPath(); ctx.arc(hx, y, 3, 0, TAU); ctx.fill(); }
            }
          }
        }
        p.hadOverlay = hasOverlay;
      }

      if (!win && hasHover && mine) {
        const tipKey = `${best.t}|${hiddenKey}|${K.prefs.unit || 'c'}|${t1 - t0}|${dataVer}:${liveVer}`;
        if (p.tipKey !== tipKey || p.tip.hidden) {
          // A point that stands for several samples also says how high it went.
          const many = data && data.step > 1 && best.t < (data.from + data.count * data.step) * 1000;
          p.tip.innerHTML = `<time>${esc(histTime(best.t, (t1 - t0) / 1000))}</time>` + on.map((s) => {
            const [avg, max] = best.v[s.id];
            const peak = many && max != null && histValue(p.kind, s.id, max) !== histValue(p.kind, s.id, avg) ? `<small>max ${esc(histValue(p.kind, s.id, max))}</small>` : '';
            return `<div><i style="--c:${color(s)}"></i><span>${esc(s.label)}</span><b>${esc(histValue(p.kind, s.id, avg))}</b>${peak}</div>`;
          }).join('');
          p.tip.hidden = false;
          p.tipW = p.tip.offsetWidth;
          p.tipH = p.tip.offsetHeight;
          p.tipKey = tipKey;
        }
        // Beside the line, on the side with room, and level with the pointer, inside the
        // plot as long as it fits.
        const leftPx = `${hx + 14 + p.tipW <= w ? hx + 14 : Math.max(0, hx - 14 - p.tipW)}px`;
        const topPx = `${clamp(hoverY - p.tipH / 2, 0, Math.max(0, bottom - p.tipH))}px`;
        if (p.tipLeft !== leftPx) { p.tipLeft = leftPx; p.tip.style.left = leftPx; }
        if (p.tipTop !== topPx) { p.tipTop = topPx; p.tip.style.top = topPx; }
      } else if (!p.tip.hidden) {
        p.tip.hidden = true;
        p.tipKey = null;
      }
    }

    /* Zoom. A drag mostly sideways picks a stretch of time, one mostly up or down a
       band of values, and one that goes far both ways a box of both. */
    const spot = (p, e) => { const r = p.cv.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
    const timeAt = (g, x) => g.t0 + ((x - g.pl) / (g.w - g.pl - g.pr)) * (g.t1 - g.t0);
    function pointerAt(p, e) {
      const [x, y] = spot(p, e), g = p.geo;
      if (drag) { [drag.x1, drag.y1] = [x, y]; if (selection()) hoverT = null; redraw(); return; }
      if (!g) return;
      hoverP = p; hoverY = y;
      hoverT = x < g.pl || x > g.w - g.pr ? null : timeAt(g, x);
      redraw();
    }
    // What the drag would zoom in on: { p, mode 'x', 'y' or 'xy', its box on the
    // plot, x0 to x1 and y0 to y1, and the time it covers, t0 to t1 }, or null while
    // it is too short to be one.
    function selection() {
      const g = drag.p.geo, dx = Math.abs(drag.x1 - drag.x0), dy = Math.abs(drag.y1 - drag.y0);
      if (dx < 6 && dy < 6) return null;
      const mode = dx >= dy ? (dy < 16 ? 'x' : 'xy') : (dx < 16 ? 'y' : 'xy');
      const L = g.pl, R = g.w - g.pr;
      let [x0, x1] = [drag.x0, drag.x1].map((v) => clamp(v, L, R)).sort((a, b) => a - b);
      let [y0, y1] = [drag.y0, drag.y1].map((v) => clamp(v, g.pt, g.bottom)).sort((a, b) => a - b);
      if (mode === 'x') [y0, y1] = [g.pt, g.bottom];
      if (mode === 'y') [x0, x1] = [L, R];
      return { p: drag.p, mode, x0, x1, y0, y1, t0: timeAt(g, x0), t1: timeAt(g, x1) };
    }
    function dragStart(p, e) {
      const g = p.geo;
      if (e.button !== 0 || !g) return;
      const [x, y] = spot(p, e);
      if (x < g.pl || x > g.w - g.pr || y < g.pt || y > g.bottom) return;
      drag = { p, x0: x, y0: y, x1: x, y1: y };
      p.cv.setPointerCapture(e.pointerId);
    }
    function dragEnd(p, e) {
      if (!drag) return;
      const s = selection(), g = drag.p.geo;
      drag = null;
      hoverT = null;
      if (s && s.mode !== 'x') {
        const V = (y) => g.hi - ((y - g.pt) / (g.bottom - g.pt)) * (g.hi - g.lo);
        let lo = V(s.y1), hi = V(s.y0);
        const least = HIST_LEAST[p.kind] || 1;
        if (hi - lo < least) { const m = (lo + hi) / 2; lo = m - least / 2; hi = m + least / 2; }
        yZoom.set(p.id, [lo, hi]);
      }
      if (s && s.mode !== 'y') {
        let [a, b] = [s.t0, s.t1];
        const least = win ? 60e3 : Math.max(10e3, (data ? data.step : 1) * 4000);
        if (b - a < least) { const m = (a + b) / 2; a = m - least / 2; b = m + least / 2; }
        if (win) zoomTo([a, b]);
        else { zoom = [a, b]; load(); }
      }
      pointerAt(p, e);
    }
    function dragCancel() {
      if (!drag) return;
      drag = null;
      redraw();
    }
    const onKey = (e) => { if (e.key === 'Escape' && drag) { e.preventDefault(); dragCancel(); } };
    document.addEventListener('keydown', onKey);
    track(() => document.removeEventListener('keydown', onKey));

    // When restored from minimized, reload if away long enough to have a gap; else redraw.
    let hiddenAt = 0, wasStatus = !!S.status;
    const onVis = () => {
      if (document.hidden) { hiddenAt = Date.now(); return; }
      const away = hiddenAt ? Date.now() - hiddenAt : 0;
      hiddenAt = 0;
      if (away > 2000 && S.status && !(zoom && !win && zoom[1] < Date.now() - 120e3)) {
        if (!win || win.to == null || Date.now() < win.to + SESSION_AROUND + 60e3) { load(); return; }
      }
      redraw();
    };
    document.addEventListener('visibilitychange', onVis);
    track(() => document.removeEventListener('visibilitychange', onVis));

    // The last hour moves with every reading; every range loads again each minute, and
    // the session being played every few seconds.
    track(S.on('state', () => {
      if (document.hidden) {
        if (!win && S.status && span <= 3600 && panels.length) {
          const v = {};
          for (const p of panels) for (const s of p.series) { const x = s.now(); if (x != null) v[s.id] = [x, x]; }
          const now = Date.now();
          live.push({ t: now, v });
          while (live.length && live[0].t < now - span * 1000) live.shift();
          liveVer++;
        }
        return;
      }
      heroRead();
      const up = !!S.status;
      if (!up) {
        if (wasStatus) { wasStatus = false; drawAll(); }
        return;
      }
      wasStatus = true;
      if (!data && note.textContent.startsWith('The service')) { load(); return; }
      if (win) {
        if (win.to !== lastWinTo) { viewNow = Date.now(); drawAll(); }
        return;
      }
      const k = keyOf(histPanels());
      if (k !== key) { build(histPanels()); load(); return; }
      if (span <= 3600) {
        const v = {};
        for (const p of panels) for (const s of p.series) { const x = s.now(); if (x != null) v[s.id] = [x, x]; }
        const now = Date.now();
        live.push({ t: now, v });
        while (live.length && live[0].t < now - span * 1000) live.shift();
        liveVer++;
        viewNow = now;
      }
      drawAll();
    }));
    // A session loads again while it is played, and while its cooling down is still
    // coming in; a stretch zoomed in on that has passed does not change.
    const timer = setInterval(() => {
      if (document.hidden || (zoom && !win && zoom[1] < Date.now() - 120e3)) return;
      if (!win || win.to == null || Date.now() < win.to + SESSION_AROUND + 60e3) load();
    }, win ? 10e3 : 60e3);
    track(() => clearInterval(timer));
    track(K.on('prefs', (k) => {
      if (k === 'theme') { chartColors = null; build(win ? wanted() : histPanels()); }
      heroRead();
      // Values zoomed in on are in the unit drawn.
      if (k === 'unit') for (const p of panels) if (p.kind === 'temp') yZoom.delete(p.id);
      drawAll();
    }));
    if (!win) build(histPanels());
    load();
    return el;
  }

  // How long the charts of a session go on before and after it, in ms.
  const SESSION_AROUND = 30 * 60e3;
  // How long the service keeps its history, in ms: KEEP_DAYS in src/history.rs.
  const HISTORY_KEPT = 30 * 86_400e3;

  // A time from a session's start at `origin`, in hours and minutes: "1:05" is an hour
  // and five minutes in, "−0:20" twenty minutes before.
  function sinceStart(t, origin) {
    const m = Math.round((t - origin) / 60e3), a = Math.abs(m);
    return `${m < 0 ? '−' : ''}${Math.floor(a / 60)}:${String(a % 60).padStart(2, '0')}`;
  }

  // A session's time across a window, from its start at `origin`: [ms, "1:20"].
  function elapsedTicks(t0, t1, origin) {
    const every = [1, 2, 5, 10, 15, 20, 30, 60, 120, 180].find((m) => (t1 - t0) / 60e3 / m <= 6) || 360;
    const out = [];
    for (let m = Math.ceil((t0 - origin) / 60e3 / every) * every; origin + m * 60e3 <= t1; m += every) out.push([origin + m * 60e3, sinceStart(origin + m * 60e3, origin)]);
    return out;
  }

  // Where the time axis is labelled: [ms, text].
  function histTicks(span, now) {
    const out = [];
    if (span <= 3600) {
      const every = span <= 600 ? 300 : 600;
      for (let s = 0; s <= span; s += every) out.push([now - s * 1000, s === span ? (s >= 3600 ? `${s / 3600} h` : `${s / 60} min`) : s ? (span <= 600 ? `${s / 60} min` : String(s / 60)) : 'now']);
      return out;
    }
    if (span <= 86400) {
      const hour = new Date(now);
      hour.setMinutes(0, 0, 0);
      for (let t = hour.getTime(); t > now - span * 1000; t -= 3600e3) {
        const d = new Date(t);
        if (d.getHours() % 4 === 0) out.push([t, d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })]);
      }
      return out;
    }
    const week = span <= 604800;
    const d = new Date(now);
    d.setHours(0, 0, 0, 0);
    for (let i = 0; d.getTime() > now - span * 1000; d.setDate(d.getDate() - 1), i++) {
      if (!week && i % 5) continue;
      out.push([d.getTime(), d.toLocaleDateString(undefined, week ? { weekday: 'short' } : { month: 'short', day: 'numeric' })]);
    }
    return out;
  }

  // Clock times across a window, about five of them: [ms, text]. Days go by their date.
  function clockTicks(t0, t1) {
    const every = [5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200, 86400, 172800, 432000, 864000]
      .find((k) => (t1 - t0) / 1000 / k <= 5) || 864000;
    const out = [];
    const day = (t) => new Date(t).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
    if (every >= 86400) {
      const d = new Date(t0);
      d.setHours(0, 0, 0, 0);
      for (let i = 0; d.getTime() <= t1; d.setDate(d.getDate() + 1), i++) {
        if (d.getTime() >= t0 && i % (every / 86400) === 0) out.push([d.getTime(), day(d)]);
      }
      return out;
    }
    // On round times of the clock here, not of UTC.
    const off = -new Date(t0).getTimezoneOffset() * 60e3, ms = every * 1000;
    for (let t = Math.ceil((t0 + off) / ms) * ms - off; t <= t1; t += ms) {
      const d = new Date(t);
      const text = every >= 21600 && !d.getHours() && !d.getMinutes() ? day(t)
        : d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: every < 60 ? '2-digit' : undefined });
      out.push([t, text]);
    }
    return out;
  }

  // A moment on a chart that covers `span` seconds: to the second over an hour or less,
  // with the day when it is not today.
  function histTime(t, span) {
    const d = new Date(t), today = d.toDateString() === new Date().toDateString();
    const second = span <= 3600 ? '2-digit' : undefined;
    if (today && second) return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second });
    return d.toLocaleString(undefined, { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', second });
  }

  /* ----------------------------------------------------------------- games */

  // "1 h 04 min", or "12 min" under an hour.
  // A duration with its units set small, as the dials set theirs.
  const durationHtml = (t) => K.esc(t).replace(/(\d)\s(h|min)\b/g, '$1<small class="u">$2</small>');

  function playTime(s) {
    const m = Math.floor((s || 0) / 60);
    return m >= 60 ? `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, '0')} min` : `${m} min`;
  }
  const fpsText = (v) => (v == null ? 'N/A' : String(Math.round(v)));
  // The highest temperature of a session among the sensors `pick` takes, or null.
  function sessionPeak(s, pick) {
    let top = null;
    for (const [id, t] of Object.entries(s.temps || {})) if (pick(id) && (top == null || t.max > top)) top = t.max;
    return top;
  }
  // The average of the sensor `pick` takes, the warmest if it takes several.
  function sessionAvg(s, pick) {
    let top = null;
    for (const [id, t] of Object.entries(s.temps || {})) if (pick(id) && (top == null || t.avg > top)) top = t.avg;
    return top;
  }
  // A session's peak is colored only when it was really hot.
  function peakTint(label, v) {
    const id = label === 'CPU max' ? 'cpu.temp' : label === 'GPU max' ? 'gpu.temp' : (S.sensors().find((x) => S.isLiquid(x.id)) || {}).id;
    return (id && hotInk(id, v)) || null;
  }
  const PEAKS = [['CPU max', (id) => id === 'cpu.temp'], ['GPU max', (id) => id === 'gpu.temp'], ['Liquid max', S.isLiquid]];
  const clock = (ms) => new Date(ms).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  const shortDay = (ms) => new Date(ms).toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
  const plural = (n, one) => `${n} ${one}${n === 1 ? '' : 's'}`;
  // Today, Yesterday, or the date.
  function dayLabel(ms, short) {
    const d = new Date(ms), today = new Date();
    d.setHours(0, 0, 0, 0);
    today.setHours(0, 0, 0, 0);
    if (d.getTime() === today.getTime()) return 'Today';
    today.setDate(today.getDate() - 1);
    if (d.getTime() === today.getTime()) return 'Yesterday';
    return d.toLocaleDateString(undefined, { weekday: short ? 'short' : 'long', day: 'numeric', month: short ? 'short' : 'long', year: d.getFullYear() === today.getFullYear() ? undefined : 'numeric' });
  }

  // Each game's sessions, play time and frames, when it was last played and its Steam
  // app id. The average weighs each session by its frames, and so does the 1 % low,
  // which is the sessions' lows averaged, not the low of all the frames together.
  function byGame(sessions) {
    const m = new Map();
    for (const s of sessions) {
      const g = m.get(s.game) || { game: s.game, n: 0, played: 0, frames: 0, secs: 0, lows: 0, lowFrames: 0, last: 0, steam: null };
      g.n++;
      g.played += s.played;
      g.last = Math.max(g.last, s.end);
      g.steam = g.steam || s.steam || null;
      g.icon = g.icon || s.icon || null;
      if (s.fps) { g.frames += s.frames; g.secs += s.frames / s.fps; }
      if (s.low1 && s.frames) { g.lows += s.low1 * s.frames; g.lowFrames += s.frames; }
      m.set(s.game, g);
    }
    return [...m.values()].sort((a, b) => b.last - a.last);
  }
  const avgFps = (g) => (g.secs ? g.frames / g.secs : null);

  // A game's cover from Steam's cache on this PC when there is one, or the icon of its
  // program over a blur of it, and a plain gamepad without either. Nothing is downloaded.
  // A picture that is not wide, such as Steam's tall capsule, is shown whole like an icon.
  // Pages redraw their lists, so a picture seen before goes in at once, with no flash.
  const coverSeen = new Map();
  function cover(name, steam, cls, icon) {
    const el = h(`<div class="cam-cover${cls ? ` ${cls}` : ''}" aria-hidden="true">${I.games}</div>`);
    const src = steam ? `/api/game-art?steam=${encodeURIComponent(steam)}` : icon;
    if (!src) return el;
    const img = new Image();
    img.alt = '';
    const place = (wide) => {
      el.classList.add('art');
      if (wide) { el.appendChild(img); return; }
      const blur = new Image();
      blur.alt = '';
      blur.className = 'blur';
      blur.src = src;
      el.classList.add('icon');
      el.append(blur, img);
    };
    if (coverSeen.has(src)) place(coverSeen.get(src));
    else img.addEventListener('load', () => {
      const wide = !!steam && img.naturalWidth / img.naturalHeight > 1.5;
      coverSeen.set(src, wide);
      el.classList.add('fresh');
      place(wide);
    });
    img.src = src;
    return el;
  }

  // A card for each game; picking one shows only its sessions.
  function gameCards(list, picked, pick) {
    const el = h('<div class="cam-gcards"></div>');
    for (const g of list) {
      const b = h('<button type="button" class="cam-panel cam-gcard"><div class="body"><h3></h3><p class="fps"></p><p class="meta"></p></div></button>');
      b.prepend(cover(g.game, g.steam, '', g.icon));
      b.querySelector('h3').textContent = g.game;
      const avg = avgFps(g), fps = b.querySelector('.fps');
      if (avg == null) fps.innerHTML = '<span>No frame rates</span>';
      else {
        fps.innerHTML = `<span>Avg FPS</span><b class="num">${fpsText(avg)}</b>${g.lowFrames ? `<small class="num">1% low ${fpsText(g.lows / g.lowFrames)}</small>` : ''}`;
        if (g.lowFrames) fps.title = 'The 1% lows of its sessions, averaged over their frames.';
      }
      b.querySelector('.meta').textContent = `${playTime(g.played)} in ${plural(g.n, 'session')}, ${shortDay(g.last)}`;
      b.setAttribute('aria-pressed', String(picked === g.game));
      b.addEventListener('click', () => pick(picked === g.game ? null : g.game));
      el.appendChild(b);
    }
    return el;
  }

  // One table of sessions, newest first; each opens its own view.
  function sessionList(list, open) {
    const el = h('<div class="cam-slist"></div>');
    const box = h('<div class="cam-panel cam-sbox"></div>');
    let day = null;
    for (const s of list) {
      const d = dayLabel(s.start);
      if (d !== day) {
        day = d;
        if (!el.children.length) {
          // The columns are named once, as the table's first row.
          const top = h('<div class="cam-shead"><span></span></div>');
          for (const [label, cls] of [['Played', ''], ['Avg FPS', ''], ['1% low', ''], ...PEAKS.map(([x]) => [x, 'temp'])]) { const lb = h(`<span class="st ${cls}"></span>`); lb.textContent = label; top.appendChild(lb); }
          top.appendChild(h('<span></span>'));
          box.appendChild(top);
          el.appendChild(box);
        }
      }
      const b = h('<button type="button" class="cam-srow"><span class="what"><b></b><small></small></span></button>');
      b.prepend(cover(s.game, s.steam, 'small', s.icon));
      b.querySelector('.what b').textContent = s.game;
      b.querySelector('.what small').textContent = `${dayLabel(s.start, true)}, ${clock(s.start)} to ${clock(s.end)}`;
      const stats = [['Played', playTime(s.played)], ['Avg FPS', fpsText(s.fps)], ['1% low', fpsText(s.low1)], ...PEAKS.map(([label, pick]) => {
        const v = sessionPeak(s, pick);
        return [label, v == null ? 'N/A' : K.temp(v, 0), 'temp', v == null ? null : peakTint(label, v)];
      })];
      for (const [label, v, cls, tint] of stats) {
        const st = h(`<span class="st${cls ? ` ${cls}` : ''}"><b class="num"></b></span>`);
        st.firstElementChild.textContent = v;
        if (tint) st.firstElementChild.style.color = tint;
        st.title = label;
        b.appendChild(st);
      }
      b.insertAdjacentHTML('beforeend', `<span class="go">${I.chevron}</span>`);
      b.addEventListener('click', () => open(s));
      box.appendChild(b);
    }
    return el;
  }

  // The charts of a session: the frame rate, then what it may have held it back; the
  // detailed view adds the load and the fans and pump that cooled it.
  function sessionPanels(s, detailed) {
    const liquids = [...new Set([...Object.keys(s.temps || {}), ...S.sensors().map((x) => x.id)])].filter(S.isLiquid);
    const liquid = liquids.map((id) => { const d = S.device(id.split('.')[0]); return { id, label: d ? d.name : id.split('.')[0] }; });
    const fans = S.fans().filter((f) => f.hw && f.hw.connected !== false).map((f) => ({ id: `${f.id}.rpm`, label: fanLabel(f.id) }));
    return [
      { id: 'fps', title: 'Frame rate, fps', kind: 'fps', wide: true, series: [{ id: 'fps', label: 'FPS' }] },
      { id: 'temp', title: `Temperature, ${K.deg()}`, kind: 'temp', series: [{ id: 'cpu.temp', label: 'CPU' }, { id: 'gpu.temp', label: 'GPU' }] },
      { id: 'liquid', title: `Liquid temperature, ${K.deg()}`, kind: 'temp', mark: 55, series: liquid },
      detailed ? { id: 'load', title: 'Load, %', kind: 'load', series: [{ id: 'cpu.load', label: 'CPU' }, { id: 'gpu.load', label: 'GPU' }] } : null,
      detailed ? { id: 'fans', title: 'Fan and pump, RPM', kind: 'rpm', series: fans } : null,
    ].filter((p) => p && p.series.length);
  }

  // Where a session's frame rate fell under 85% of its average for a minute or more:
  // [{ from, to, low, at }], from the history's points.
  function fpsDrops(points, avg) {
    const out = [];
    let cur = null;
    for (const q of points) {
      const v = q.v.fps && q.v.fps[0];
      if (v != null && avg && v < avg * 0.85) {
        if (!cur) out.push((cur = { from: q.t, to: q.t, low: v, at: q }));
        cur.to = q.t;
        if (v < cur.low) { cur.low = v; cur.at = q; }
      } else cur = null;
    }
    return out;
  }

  // The share of a session's points in each band of a temperature: under 60, 60 to
  // 70, 70 to 80 and over 80 °C.
  const TEMP_BANDS = [70, 80];
  function tempBands(points, id) {
    const n = Array(TEMP_BANDS.length + 1).fill(0);
    let all = 0;
    for (const q of points) { const v = q.v[id] && q.v[id][0]; if (v == null) continue; n[TEMP_BANDS.filter((b) => v >= b).length]++; all++; }
    return all ? n.map((x) => x / all) : null;
  }

  /* How a temperature `id` warmed up in a game from `s0` to `s1` (ms) and cooled down
     after it, from the history's points `step` ms apart:
     { before, game, top, rise, warm, cool, still, after }. `before` is the average of
     the half hour before, or null with under 3 minutes of it. `warm` is how long it
     took to reach 90% of its rise, `cool` how long after the game it took to come
     within 2 °C, or a tenth of the rise, of before; null when it did not. `still` is
     how far above before it was at the last reading after the game, `after` when.
     Before starts at `b0` and after stops at `a1`, where other games end and begin
     (see aroundBounds). `rest` is false when a game ended in the half hour before, so
     that before may still be warm: then there is no `cool` or `still`. `fell` is how
     far the last reading after the game was under the game's average, `after` when,
     and `next` how long after the game the next one began. */
  function warmCool(points, id, s0, s1, step, b0 = -Infinity, a1 = Infinity) {
    const before = [], during = [], after = [];
    for (const q of points) {
      const v = q.v[id];
      if (!v) continue;
      const m = q.t + step / 2;
      if (m < b0 || m >= a1) continue;
      (m < s0 ? before : m <= s1 ? during : after).push([m, v[0], v[1] ?? v[0]]);
    }
    if (!during.length) return null;
    const mean = (l) => l.reduce((a, x) => a + x[1], 0) / l.length;
    const out = { before: before.length >= 3 ? mean(before) : null, game: mean(during), top: Math.max(...during.map((x) => x[2])), warm: null, cool: null, still: null, fell: null, after: null, next: null, rest: !(b0 > s0 - SESSION_AROUND) };
    const last = after[after.length - 1];
    if (last) { out.fell = out.game - last[1]; out.after = last[0] - s1; }
    if (a1 <= Date.now()) out.next = a1 - s1;
    if (out.before == null) return out;
    out.rise = out.game - out.before;
    if (out.rise < 2) return out;
    const hit = during.find((x) => x[1] >= out.before + out.rise * 0.9);
    if (hit) out.warm = hit[0] - s0;
    if (!out.rest) return out;
    const back = after.find((x) => x[1] <= out.before + Math.max(2, out.rise * 0.1));
    if (back) out.cool = back[0] - s1;
    else if (last) out.still = last[1] - out.before;
    return out;
  }

  /* Where the readings around session `x` stop for the other games played near it,
     `near` [{ from, to, label }] with `to` null for the one being played: [the end of
     the last one before it, the start of the first one after it], in ms. */
  function aroundBounds(x, near) {
    let lo = -Infinity, hi = Infinity;
    for (const n of near) { if (n.from < x.start) lo = Math.max(lo, n.to ?? Date.now()); else hi = Math.min(hi, n.from); }
    return [lo, hi];
  }
  const minutes = (ms) => `${Math.max(1, Math.round(ms / 60e3))} min`;
  // A difference of temperatures in the unit picked, in whole degrees.
  const degrees = (d) => Math.round(K.toUnit(d) - K.toUnit(0));

  /* One session: what it came to, and the readings over it from the history. `s` is a
     kept session, or { live: true, ... } for the game being played, which goes on
     until it closes. `others` are the game's other sessions, to compare with. `again`
     builds the view again, after a pick above it. `near(x)` are the games, of any
     kind, played within SESSION_AROUND of session `x`: { from, to, label }. */
  function sessionView(host, s, others, setTitle, again, near) {
    setTitle(s.game);
    const detailed = K.prefs.sessionView !== 'summary';
    const cmp = others.find((x) => x.start === gameCmp) || null;
    const bar = h('<div class="cam-sback"></div>');
    bar.appendChild(choice({ options: [{ value: 'summary', label: 'Summary' }, { value: 'detailed', label: 'Detailed' }], value: detailed ? 'detailed' : 'summary', label: 'View', onChange: (v) => { K.setPref('sessionView', v); again(); } }));
    if (others.length) {
      const opts = [{ value: 0, label: 'Compare' }].concat([...others].sort((a, b) => b.start - a.start)
        .map((x) => ({ value: x.start, label: `Compare with ${shortDay(x.start)}, ${clock(x.start)}`, desc: `${playTime(x.played)}${x.fps ? ` · ${fpsText(x.fps)} fps` : ''}${x.end < Date.now() - HISTORY_KEPT ? ' · no charts kept' : ''}` })));
      bar.appendChild(select({ options: opts, value: cmp ? cmp.start : 0, label: 'Compare with', onChange: (v) => { gameCmp = v || null; again(); } }));
    }
    const hero = h('<section class="cam-panel cam-shero"><div class="info"><p class="when"></p><p class="verdict" hidden></p><div class="cam-stiles"></div></div></section>');
    hero.prepend(cover(s.game, s.steam, 'big', s.icon));
    const whenEl = hero.querySelector('.when'), tiles = hero.querySelector('.cam-stiles');
    const tile = (label) => {
      const t = h('<div><small></small><b class="num"></b><span></span></div>');
      t.firstElementChild.textContent = label;
      tiles.appendChild(t);
      return t;
    };
    const set = (t, v, sub, cls) => { if (t === played) t.children[1].innerHTML = durationHtml(v); else t.children[1].innerHTML = esc(v).replace(/(\d)\s?(°[CF])$/, '$1<small class="u">$2</small>'); t.children[2].textContent = sub || ''; t.children[2].className = cls || ''; };
    const [played, avg, low1, low01] = ['Played', 'Avg FPS', '1% low', '0.1% low'].map(tile);
    host.append(bar, hero);
    // How this session compares: with the one picked, or with the game's others.
    const usual = avgFps(byGame(others)[0] || {});
    const cmpDay = cmp ? shortDay(cmp.start) : '';
    const delta = (v, w, unit, higherIsBetter) => {
      if (v == null || w == null) return ['', ''];
      const d = Math.round((v - w) * 10) / 10;
      if (Math.abs(d) < 0.5) return [`same as ${cmpDay}`, ''];
      const txt = `${d > 0 ? '+' : ''}${Math.abs(d) >= 10 ? Math.round(d) : d}${unit} vs ${cmpDay}`;
      return [txt, (d > 0) === higherIsBetter ? 'good' : 'bad'];
    };
    const versus = (fps) => {
      if (cmp) return delta(fps, cmp.fps, '', true);
      if (fps == null || usual == null) return ['', ''];
      const d = Math.round(((fps - usual) / usual) * 100);
      return [d === 0 ? 'as usual for this game' : `${d > 0 ? '+' : ''}${d}% vs usual`, ''];
    };
    const around = K.prefs.sessionAround !== false;
    const tools = choice({ options: [{ value: 'around', label: '30 min around' }, { value: 'game', label: 'Game only' }], value: around ? 'around' : 'game', label: 'Charts', onChange: (v) => { K.setPref('sessionAround', v === 'around'); again(); } });
    // Games played just before or after this one, and the compared one: their before
    // and after stop there.
    const nearS = near(s), [b0, a1] = aroundBounds(s, nearS);
    const nearC = cmp ? near(cmp) : [], [cb0, ca1] = cmp ? aroundBounds(cmp, nearC) : [];
    const win = { from: s.start, to: s.live ? null : s.end, around, tools, panels: sessionPanels(s, detailed), near: nearS, cmp: cmp ? { from: cmp.start, to: cmp.end, label: cmpDay, lo: cb0, hi: ca1 } : null };
    function fill() {
      const g = s.live && S.status && S.status.game;
      if (s.live && g && g.start === s.start) Object.assign(s, { played: g.played, fps: g.avg_fps, low1: g.low1 });
      else if (s.live && win.to == null) win.to = Date.now();
      const end = win.to == null ? 'now' : clock(win.to);
      whenEl.textContent = `${dayLabel(s.start)}, ${clock(s.start)} to ${end}${s.exe ? `, ${s.exe}` : ''}${s.live && win.to != null ? '. The game has closed.' : ''}`;
      set(played, playTime(s.played), cmp ? `${playTime(cmp.played)} on ${cmpDay}` : '');
      set(avg, fpsText(s.fps), ...versus(s.fps));
      set(low1, fpsText(s.low1), ...(cmp ? delta(s.low1, cmp.low1, '', true) : []));
      set(low01, fpsText(s.low01), ...(cmp ? delta(s.low01, cmp.low01, '', true) : []));
    }
    for (const [label, pick] of PEAKS) {
      const v = sessionPeak(s, pick);
      if (v == null) continue;
      const w = cmp ? sessionPeak(cmp, pick) : null;
      const mean = sessionAvg(s, pick);
      set(tile(label), K.temp(v, 0), ...(w != null ? delta(K.toUnit(v), K.toUnit(w), '°', false) : mean != null ? [`avg ${K.temp(mean, 0)}`] : []));
    }
    fill();
    if (s.live) track(S.on('state', fill));
    // Every temperature here is in the unit picked.
    track(K.on('prefs', (k) => { if (k === 'unit') again(); }));
    // What happened: where the frame rate fell, and how long it ran how warm.
    const what = h('<div class="cam-swhat"><section class="cam-panel cam-sdrops"><h3>Worst frame rate drops</h3><div></div></section><section class="cam-panel cam-sbands"><h3>Time at temperature</h3><div></div></section></div>');
    // Warming up and cooling down, of each temperature charted.
    const warmBox = h('<div></div>');
    const warmIds = win.panels.filter((p) => p.kind === 'temp').flatMap((p) => p.series);
    win.onData = (all, call, step) => {
      const end = win.to ?? Date.now();
      showWarm(all, call, step, end);
      // The rest is about the games only.
      const pts = all.filter((q) => q.t + step / 2 >= s.start && q.t + step / 2 <= end);
      const cpts = cmp ? call.filter((q) => q.t + step / 2 >= cmp.start && q.t + step / 2 <= cmp.end) : [];
      const drops = fpsDrops(pts, s.fps), box = what.querySelector('.cam-sdrops div');
      box.textContent = '';
      if (!pts.some((q) => q.v.fps)) box.innerHTML = '<p class="cam-muted">No frame rates were kept for this session.</p>';
      else if (!drops.length) box.innerHTML = `<p class="cam-muted">It never fell under 85% of its average, ${fpsText(s.fps * 0.85)} fps, for a minute.</p>`;
      // The worst first; the rest stay one click away.
      const worst = drops.slice().sort((a, b) => a.low - b.low);
      const lastedOf = (d) => Math.round((d.to - d.from) / 60e3) + 1;
      // A column that says the same thing on every row says nothing.
      const sameLen = new Set(worst.map(lastedOf)).size < 2;
      box.classList.toggle('same-len', sameLen);
      const dropRow = (d) => {
        const gpu = d.at.v['gpu.load'] && d.at.v['gpu.load'][0];
        const temp = (id) => (d.at.v[id] ? K.temp(d.at.v[id][0], 0) : '—');
        const mins = lastedOf(d);
        const r = h(`<button type="button" class="cam-sdrop"><time class="num"></time><b class="num">${fpsText(d.low)} fps</b><span class="num">${mins} min</span><span class="num">${temp('cpu.temp')}</span><span class="num">${temp('gpu.temp')}</span><span class="num${gpu >= 95 ? ' hot' : ''}">${gpu == null ? '—' : `${Math.round(gpu)}%`}</span></button>`);
        r.querySelector('time').textContent = elapsedOf(d.from);
        r.title = 'Zoom the charts in on it';
        r.addEventListener('click', () => { charts.zoomTo([d.from - 6 * 60e3, d.to + 6 * 60e3]); charts.scrollIntoView({ block: 'start', behavior: 'smooth' }); });
        box.appendChild(r);
      };
      if (worst.length) box.appendChild(h('<div class="cam-sdrop head"><span>At</span><span>Fell to</span><span>Lasted</span><span>CPU</span><span>GPU</span><span>GPU load</span></div>'));
      worst.slice(0, 3).forEach(dropRow);
      const head = what.querySelector('.cam-sdrops h3');
      head.querySelector('button')?.remove();
      head.querySelector('small')?.remove();
      if (sameLen && worst.length) head.appendChild(h(`<small>${lastedOf(worst[0])} min each</small>`));
      if (worst.length > 3) {
        const more = h('<button type="button" class="cam-link cam-sdrop-more"></button>');
        more.textContent = `Show all ${worst.length}`;
        more.addEventListener('click', () => { more.remove(); worst.slice(3).forEach(dropRow); });
        head.appendChild(more);
      }
      const bands = what.querySelector('.cam-sbands div');
      bands.textContent = '';
      const rows = [['CPU', 'cpu.temp', pts], ['GPU', 'gpu.temp', pts]].flatMap(([label, id, list]) => [[label, id, list], ...(cpts.length ? [[cmpDay, id, cpts, true]] : [])]);
      for (const [label, id, list, dim] of rows) {
        const b = tempBands(list, id);
        if (!b) continue;
        const hottest = b.reduce((top, x, i) => (x > 0.005 ? i : top), 0);
        const r = h(`<div class="cam-sband${dim ? ' dim' : ''}"><span></span><div class="stack">${b.map((x, i) => `<i class="b${i}" style="flex-grow:${x}" title="${Math.round(x * 100)}%"></i>`).join('')}</div><small class="num"></small></div>`);
        r.firstElementChild.textContent = label;
        r.lastElementChild.textContent = hottest ? `${Math.round(b[hottest] * 100)}% over ${K.temp(TEMP_BANDS[hottest - 1], 0)}` : `all under ${K.temp(TEMP_BANDS[0], 0)}`;
        bands.appendChild(r);
      }
      if (!bands.children.length) bands.innerHTML = '<p class="cam-muted">No CPU or GPU temperatures were kept for this session.</p>';
      else bands.insertAdjacentHTML('beforeend', `<p class="cam-sbandkey">${['', '', ''].map((w, i) => `<span><i class="b${i}"></i>${i === 0 ? `under ${K.temp(TEMP_BANDS[0], 0)}` : i === 2 ? `over ${K.temp(TEMP_BANDS[1], 0)}` : `${K.temp(TEMP_BANDS[0], 0)}–${K.temp(TEMP_BANDS[1], 0)}`}</span>`).join('')}</p>`);
    };
    function showWarm(all, call, step, end) {
      const deg = (d) => { const n = degrees(d); return `${n > 0 ? '+' : n < 0 ? '−' : ''}${Math.abs(n)}°`; };
      const rows = warmIds.flatMap((x) => {
        const w = warmCool(all, x.id, s.start, end, step, b0, a1);
        const c = cmp ? warmCool(call, x.id, cmp.start, cmp.end, step, cb0, ca1) : null;
        return [w && [x.label, w, s.live && win.to == null, end, false, b0 > s.start - SESSION_AROUND], c && [`${x.label}, ${cmpDay}`, c, false, cmp.end, true, cb0 > cmp.start - SESSION_AROUND]].filter(Boolean);
      });
      warmBox.textContent = '';
      if (!rows.length) { warmBox.innerHTML = '<p class="cam-muted">No temperatures were kept for this game.</p>'; return; }
      const warmCols = [
        { label: 'Sensor', value: ([label]) => label },
        { label: 'Before', num: true, value: ([, w, , , , cut]) => (w.before != null ? K.temp(w.before, 0) : cut ? 'Right after a game' : 'No readings') },
        { label: 'In game', num: true, value: ([, w]) => `${K.temp(w.game, 0)}${w.before == null ? '' : Math.abs(w.rise) < 0.5 ? '' : ` (${deg(w.rise)})`}` },
        { label: 'Highest', num: true, value: ([, w]) => K.temp(w.top, 0) },
        { label: 'Warmed up in', num: true, value: ([, w]) => (w.before == null ? '—' : w.rise < 2 ? 'Hardly warmed' : w.warm == null ? 'Kept rising' : minutes(w.warm)) },
        { label: 'Cooled down in', num: true, value: ([, w, playing, e]) => {
          if (playing) return 'Still playing';
          if (w.cool != null) return minutes(w.cool);
          // After another game, or up to the next one, only how far it fell.
          if (!w.rest || w.next != null) {
            if (w.after == null) return w.next != null ? 'Next game right after' : 'No readings after';
            return degrees(w.fell) >= 1 ? `Fell ${degrees(w.fell)}° in ${minutes(w.after)}` : `No cooler in ${minutes(w.after)}`;
          }
          if (w.before == null || w.rise < 2) return '—';
          if (w.still == null) return Date.now() - e < 2 * 60e3 ? 'Just ended' : 'No readings after';
          return Date.now() - e < SESSION_AROUND ? `${deg(w.still)} so far` : `${deg(w.still)} after ${minutes(w.after)}`;
        } },
      ];
      // Columns with nothing to say are left out; a game that hardly warmed anything says so once.
      const [warmCol, coolCol] = warmCols.slice(-2);
      const flat = rows.every((r) => warmCol.value(r) === 'Hardly warmed');
      const idle = rows.every((r) => coolCol.value(r) === '—');
      // Nothing moved and nothing to compare: the highest readings say all that is left.
      const plain = flat && idle && !cmp;
      if (!plain) warmBox.appendChild(table(warmCols.filter((c) => !(c === warmCol && flat) && !(c === coolCol && idle)), rows, ([, , , , dim]) => (dim ? 'dim' : '')));
      // What the games just before and after this one did to its numbers.
      const prev = nearS.find((n) => n.from < s.start && (n.to ?? Date.now()) === b0), next = nearS.find((n) => n.from === a1);
      const cuts = [];
      if (prev) cuts.push(b0 >= s.start ? `${prev.label} was still open when this game began, so there is no before, and cooling down says how far it fell.` : `${prev.label} ended ${minutes(s.start - b0)} before this game, so the PC may not have been at rest: before is only the time between them, and cooling down says how far it fell.`);
      if (next) cuts.push(`${next.label} began ${minutes(a1 - end)} after it, so cooling down stops there.`);
      if (flat && !plain) {
        const lead = h('<p class="cam-warm-lead"></p>');
        lead.textContent = 'Temperatures hardly moved in this game.';
        warmBox.prepend(lead);
      }
      // With nothing else to say, the sentence goes in the header and the section goes.
      const verdict = hero.querySelector('.verdict');
      verdict.hidden = !plain;
      verdict.textContent = plain ? 'Temperatures hardly moved in this game.' : '';
      const hint = h('<p class="cam-hint"></p>');
      hint.textContent = `${plain ? '' : 'Before is the average of the 30 minutes before the game.'}${flat && idle ? '' : ` Warmed up is when a temperature reached 90% of its rise in the game; cooled down is when it came back within ${degrees(2)}° of before.`}${cuts.length ? ` ${cuts.join(' ')}` : ''}`;
      if (hint.textContent) warmBox.appendChild(hint);
      warmSec.hidden = plain && !warmBox.children.length;
    }
    const elapsedOf = (t) => sinceStart(t, s.start);
    const charts = historyCharts(win);
    const warmSec = K.section(host, 'How the game ran');
    warmSec.appendChild(warmBox);
    host.appendChild(what);
    host.appendChild(charts);
    // Every temperature the session kept, also once the history of it is gone.
    // Those the tiles above already give alone are left out.
    const shownAbove = PEAKS.flatMap(([, pick]) => { const m = Object.keys(s.temps || {}).filter(pick); return m.length === 1 ? m : []; });
    const temps = Object.entries(s.temps || {}).filter(([id]) => !shownAbove.includes(id));
    if (temps.length && detailed) {
      const order = (id) => (id === 'cpu.temp' ? 0 : id === 'gpu.temp' ? 1 : S.isLiquid(id) ? 2 : 3);
      temps.sort(([a], [b]) => order(a) - order(b) || a.localeCompare(b));
      K.section(host, 'Temperatures while in front').appendChild(table([
        { label: 'Sensor', value: ([id]) => S.sourceLabel(id) },
        { label: 'Average', num: true, value: ([, t]) => K.temp(t.avg, 1) },
        { label: 'Highest', num: true, value: ([, t]) => K.temp(t.max, 1) },
      ], temps));
    }
  }

  // A table of `rows`, a column for each of `cols`: { label, value(row), num }, and
  // each row's class from `rowClass(row)`.
  function table(cols, rows, rowClass) {
    const el = h('<div class="cam-panel cam-tablewrap"><table class="cam-table"><thead><tr></tr></thead><tbody></tbody></table></div>');
    const head = el.querySelector('tr'), body = el.querySelector('tbody');
    for (const c of cols) { const th = h(`<th scope="col"${c.num ? ' class="num"' : ''}></th>`); th.textContent = c.label; head.appendChild(th); }
    for (const r of rows) {
      const tr = h('<tr></tr>');
      if (rowClass && rowClass(r)) tr.className = rowClass(r);
      cols.forEach((c, i) => { const td = h(`<td class="${c.num ? 'num' : i === 0 ? 'name' : ''}"></td>`); td.textContent = c.value(r); tr.appendChild(td); });
      body.appendChild(tr);
    }
    return el;
  }

  function games(host) {
    const heading = K.pageHead(host, 'Games').firstElementChild;
    // The page's title says where a session is, and leads back to the list.
    const setTitle = (name) => {
      heading.textContent = name ? '' : 'Games';
      if (!name) return;
      const up = h('<button type="button" class="cam-crumb">Games</button>');
      up.addEventListener('click', back);
      const here = h('<span></span>');
      here.textContent = name;
      heading.append(up, h('<span class="sep" aria-hidden="true">›</span>'), here);
    };
    const body = h('<div></div>');
    host.appendChild(body);
    const draw = K.region(body);
    let sessions = null, err = null, all = false, picked = null, had = false, asked = 0, shown = '';

    const open = (s) => { gameOpen = s === 'now' ? 'now' : s.start; show(); main.scrollTop = 0; };
    // A game's Steam app id from any of its sessions, for those kept before camless
    // recorded it.
    const steamOf = (game) => { const x = (sessions || []).find((y) => y.game === game && y.steam); return x ? x.steam : null; };
    const back = () => { gameOpen = null; show(); };
    // The other games, of any kind, played within SESSION_AROUND of session `x`, the
    // one being played too: { from, to, label }, `to` null while it is played.
    const near = (x) => {
      const a = x.start - SESSION_AROUND, b = (x.end ?? Date.now()) + SESSION_AROUND, g = S.status && S.status.game;
      const list = (sessions || []).map((y) => ({ from: y.start, to: y.end, label: y.game }));
      if (g && !list.some((y) => y.from === g.start)) list.push({ from: g.start, to: null, label: g.name });
      return list.filter((y) => y.from !== x.start && y.from < b && (y.to ?? Date.now()) > a);
    };

    // The list, or the session that is open.
    function show() {
      const g = S.status && S.status.game;
      setTitle(null);
      if (gameOpen === 'now' && g) {
        const s = { live: true, game: g.name, exe: g.exe, steam: g.steam || steamOf(g.name), start: g.start, end: null, played: g.played, fps: g.avg_fps, low1: g.low1, low01: null, temps: {} };
        shown = 'now';
        draw((el) => sessionView(el, s, (sessions || []).filter((x) => x.game === g.name), setTitle, show, near));
        return;
      }
      const s = gameOpen != null && sessions && sessions.find((x) => x.start === gameOpen);
      if (s) {
        s.steam = s.steam || steamOf(s.game);
        shown = `s${s.start}`;
        draw((el) => sessionView(el, s, sessions.filter((x) => x.game === s.game && x !== s), setTitle, show, near));
        return;
      }
      // Until the sessions load, the one asked for.
      if (gameOpen !== 'now' && gameOpen != null && !sessions && !err && S.status) return;
      gameOpen = null;
      shown = 'list';
      draw(list);
    }

    function list(el) {
      const off = h('<div class="cam-panel cam-gamenote" hidden></div>');
      const now = h('<section class="cam-panel cam-moncard cam-game"><header><h3></h3><span></span><span class="live" hidden>Playing now</span><span class="grow"></span></header><div class="cam-monstats"></div><p class="cam-muted"></p></section>');
      el.append(off, now);
      const head = now.querySelector('header'), stats = now.querySelector('.cam-monstats'), idle = now.querySelector('p');
      const stat = (label) => { const x = h('<span></span>'); x.textContent = label; const b = h('<b></b>'); x.appendChild(b); stats.appendChild(x); return b; };
      const [fpsB, avgB, lowB, playedB] = ['FPS', 'Avg FPS', '1% low', 'Played'].map(stat);
      const charts = button('Open session', { small: true, onClick: () => open('now') });
      head.appendChild(charts);
      let art = null;
      const lists = h('<div></div>');
      const hint = h('<p class="cam-hint cam-gamehint"></p>');
      hint.innerHTML = `${linux() ? 'Games from Steam, Proton\'s included, are found on their own.' : 'Games from Steam, Epic Games and Xbox are found on their own.'} <button type="button" class="cam-link">Add a game or hide one</button>`;
      const how = h('<p class="cam-hint" hidden></p>');
      how.innerHTML = `For another game, add its program or folder to <code>[games] add</code> in camless.toml; <code>[games] skip</code> leaves one out. ${linux() ? 'Linux does not say which window is in front, so a session lasts while the game runs.' : 'A session ends when the game closes or after 3 minutes in the background.'} Sessions under a minute are not kept. Covers come from Steam's own cache on this PC; camless downloads none.`;
      hint.querySelector('button').addEventListener('click', () => { how.hidden = !how.hidden; });
      el.append(lists, hint, how);

      function live() {
        const g = S.status && S.status.game, info = S.status && S.status.service, why = info && info.fps_error;
        off.hidden = !why;
        off.textContent = !why ? '' : why === 'needs administrator rights'
          ? 'Frame rates need the service to run as administrator. Play time and temperatures are still recorded.'
          : why === 'frame rates are counted on Windows only'
          ? 'camless counts frame rates on Windows only. Play time and temperatures are still recorded.'
          : `No frame rates: ${why}. Play time and temperatures are still recorded.`;
        now.querySelector('h3').textContent = g ? g.name : 'Now playing';
        head.children[1].textContent = g ? (g.in_front ? g.exe : `${g.exe}, in the background`) : '';
        head.querySelector('.live').hidden = !g;
        charts.hidden = !g;
        const want = g ? `${g.name}|${g.steam || steamOf(g.name) || ''}` : '';
        if ((art ? art.dataset.key : '') !== want) {
          if (art) art.remove();
          art = g ? cover(g.name, g.steam || steamOf(g.name), 'small') : null;
          if (art) { art.dataset.key = want; now.prepend(art); }
          now.classList.toggle('has-art', !!art);
        }
        stats.hidden = !g;
        idle.hidden = !!g;
        idle.textContent = S.status ? 'No game is running.' : 'Games show up here while the camless service runs.';
        if (g) {
          fpsB.textContent = fpsText(g.fps);
          avgB.textContent = fpsText(g.avg_fps);
          lowB.textContent = fpsText(g.low1);
          playedB.innerHTML = durationHtml(playTime(g.played));
        }
      }

      function render() {
        lists.textContent = '';
        if (err) { emptyState(lists, `The sessions could not be loaded: ${esc(err.message)}`); return; }
        if (!sessions) return;
        if (!sessions.length) { emptyState(lists, 'No sessions yet. A game played for a minute or more shows up here.'); return; }
        for (const x of sessions) x.steam = x.steam || steamOf(x.game);
        const gamesList = byGame(sessions);
        if (picked && !gamesList.some((g) => g.game === picked)) picked = null;
        K.section(lists, 'Your games').appendChild(gameCards(gamesList, picked, (g) => { picked = g; all = false; render(); }));
        const mine = picked ? sessions.filter((s) => s.game === picked) : sessions;
        const shownList = all ? mine : mine.slice(0, 20);
        const extra = [];
        if (picked) extra.push(button('All games', { small: true, onClick: () => { picked = null; render(); } }));
        if (mine.length > shownList.length) extra.push(button(`Show all ${mine.length}`, { small: true, onClick: () => { all = true; render(); } }));
        K.section(lists, picked ? `Sessions of ${picked}` : 'Sessions', extra).appendChild(sessionList(shownList, open));
      }
      track(S.on('state', live));
      track(K.on('prefs', (k) => { if (k === 'unit') render(); }));
      live();
      render();
    }

    async function load() {
      const ask = ++asked;
      let r = null, e = null;
      try { r = await S.api('GET', 'games'); } catch (x) { e = x; }
      if (ask !== asked || !body.isConnected) return;
      sessions = r ? r.sessions : null;
      err = e;
      // A session that just ended is in the list now; the open one stays as it is.
      if (shown === 'list' || shown === '') show();
    }

    track(S.on('state', () => {
      const g = S.status && S.status.game;
      // A session that just ended is in the list now, and so is a service that came back.
      if ((had && !g) || (S.status && !sessions && !err && !asked)) load();
      had = !!g;
    }));
    show();
    if (S.status) load();
  }

  /* -------------------------------------------------------------- settings */

  // Remain visible while the daemon is stopped and the device list is empty.
  function memoryRow() {
    const power = 'Disable automatic startup for NZXT CAM. Shut down Windows, switch the power supply off for 60 seconds, then power up and return here without opening CAM. A restart alone is not enough.';
    let busy = false;
    async function run(step) {
      busy = true;
      refresh();
      try {
        const result = await S.api('POST', 'capture/memory', { step });
        if (step === 'discard') return;
        const c = result.comparison;
        if (!c) {
          modal({ title: 'First reading saved', render(body) {
            body.textContent = result.occupied + ' of 16 slots occupied. ' + power;
          }, actions: [{ label: 'Done', primary: true }] });
          return;
        }
        const summary = c.occupied_after == null
          ? 'All 16 slots were already empty. No need to shut down.'
          : c.occupied_before + ' slots were occupied before power off and ' + c.occupied_after
            + ' after power up. ' + c.unchanged_occupied_slots + ' occupied entries stayed the same.';
        modal({ title: 'LCD memory report saved', render(body) {
          body.appendChild(h(`<p class="cam-hint cam-lead">${esc(summary)} This check cannot prove whether the cooler writes to flash.<br><br>Review <b>${esc(result.file)}</b> in the config folder before sharing it. Nothing was uploaded.</p>`));
        }, actions: [{ label: 'Done' }, { label: 'Open config folder', primary: true, onClick: () => act('open-folder', {}) }] });
      } catch (e) {
        if (step === 'discard') return toast(e.message);
        const title = step === 'before' ? 'Could not save the first reading' : 'Could not compare LCD memory';
        modal({ title, render(body) {
          const pre = h('<pre class="cam-report" tabindex="0"></pre>');
          pre.textContent = e.message;
          body.append(pre, h('<p class="cam-hint">No need to power off. Review the error before sharing it.</p>'));
        }, actions: [{ label: 'Copy error', onClick() {
          navigator.clipboard.writeText(title + '\n' + e.message)
            .then(() => toast('Error copied.'), () => toast('Select the error text and copy it manually.'));
          return false;
        } }, { label: 'Done', primary: true }] });
      } finally { busy = false; await S.poll(); refresh(); }
    }

    const read = button('Check LCD memory', { small: true, onClick: async () => {
      const after = S.server.memory_pending;
      const ok = await confirmBox(after ? {
        title: 'Compare after a full power cut?',
        text: power + '<br><br>Continue only if the Kraken lost power and CAM has not run since. Otherwise discard the first reading and start again.',
        ok: 'I powered off. Compare',
      } : {
        title: 'Check Kraken Z3 LCD memory?',
        text: 'Keep the PC idle. If you have not run KrakenDial yet, use Settings → Service → Stop before opening NZXT CAM. Show KrakenDial for 30 seconds, quit CAM from the tray, then start the camless service again.<br><br>camless reads the LCD slot table without sending pictures. It keeps a device hash locally to match the second reading. The report contains slot details and firmware version, with no pictures or device hash. Nothing is uploaded.',
        ok: 'Save first reading',
      });
      if (ok) await run(after ? 'after' : 'before');
    } });
    const discard = button('Discard', { small: true, onClick: async () => {
      if (await confirmBox({ title: 'Discard the first reading?', text: 'This removes the local reading. Saved ZIP reports stay in the config folder.', ok: 'Discard reading' })) await run('discard');
    } });
    const r = row('Kraken Z3 LCD memory', '', [discard, read]);
    function refresh() {
      const sv = S.server;
      const devices = S.devices().filter((d) => d.id.split('#')[0] === 'kraken-z3');
      const ready = devices.length === 1 && devices[0].connected && devices[0].firmware === '5.11.0';
      discard.hidden = !sv.memory_pending;
      read.lastElementChild.textContent = sv.memory_pending ? 'Compare LCD memory' : 'Check LCD memory';
      discard.disabled = busy || !!sv.service_busy;
      read.disabled = discard.disabled || !ready || !!S.status?.header_scan?.running;
      r.hint(esc(busy ? 'Checking…' : !ready ? 'Connect one Kraken Z3 with firmware 5.11.0.'
        : sv.memory_pending ? 'First reading saved. ' + power
          : 'Compare image slots before and after a full power cut. Use only if asked for diagnostics.'));
    }
    track(S.on('state', refresh));
    refresh();
    return r;
  }

  function lcdTestRow() {
    let active = false;
    const start = button('Test LCD', { small: true, onClick: async () => {
      const ok = await confirmBox({
        title: 'Show a previous CAM image for 5 seconds?',
        text: 'Keep the PC idle and quit NZXT CAM from the tray first. Leave the camless service running.<br><br>The Kraken may show an older, private image from its memory. Watch the LCD for a still image and then the liquid temperature.<br><br>camless checks USB access and keeps cooling active. It sends no pictures, deletes no slots and does not upload the result.',
        ok: 'Start test',
      });
      if (!ok || active) return;
      active = true;
      refresh();
      let title, text;
      try {
        const result = await S.api('POST', 'capture/test', { confirm: true });
        title = result.ok ? 'LCD switches confirmed' : 'LCD test incomplete';
        text = `WinUSB: ${result.usb}\n${result.message}`;
      } catch (e) {
        title = 'Could not complete the LCD test';
        text = e.message;
      } finally {
        active = false;
        refresh();
      }
      modal({ title, render(body) {
        const pre = h('<pre class="cam-report" tabindex="0"></pre>');
        pre.textContent = text;
        body.append(pre, h('<p class="cam-hint">Check the LCD and fan speeds. If you share the result, please describe what appeared and whether liquid temperature came back. No photo needed.</p>'));
      }, actions: [{ label: 'Copy result', onClick() {
        navigator.clipboard.writeText(title + '\n' + text)
          .then(() => toast('Result copied.'), () => toast('Select the result and copy it manually.'));
        return false;
      } }, { label: 'Done', primary: true }] });
    } });
    const r = row('Kraken Z3 display test', '', start);
    function refresh() {
      const sv = S.server;
      const devices = S.devices().filter(d => d.id.split('#')[0] === 'kraken-z3');
      const ready = devices.length === 1 && devices[0].connected && devices[0].firmware === '5.11.0';
      start.disabled = active || !ready || !!sv.service_busy || !!S.status?.header_scan?.running;
      r.hint(esc(active || sv.service_busy === 'testing LCD' ? 'Watch the LCD. Cooling stays active.'
        : !ready ? 'Connect one Kraken Z3 with firmware 5.11.0.'
          : 'Check USB access and show a still image left by CAM for 5 seconds.'));
    }
    track(S.on('state', refresh));
    refresh();
    return r;
  }

  function captureRow() {
    const start = button('Capture NZXT CAM', { small: true, onClick: async () => {
      const ok = await confirmBox({
        title: 'Record CAM commands and Kraken Z3 replies?',
        text: 'Quit NZXT CAM from its tray icon first. Keep the PC idle.<br><br>camless downloads temporary copies of Python and Frida (75 MB) from python.org and PyPI and verifies both. Frida observes USB calls inside NZXT CAM.<br><br>The camless service stops and its software curves pause. CAM opens and can change cooling and lighting. Show a web page on the LCD for 30 seconds, then quit CAM from the tray so camless can resume.<br><br>Recording ends after 90 seconds. The local ZIP contains display commands, selected reply fields, transfer sizes and timing, including when sensor reports arrive. It excludes pictures, sensor readings and device identifiers. Nothing is uploaded.',
        ok: 'Download and record',
      });
      if (ok) await act('capture/start', {});
    } });
    const r = row('Kraken Z3 diagnostics', '', start);
    const refresh = () => {
      const sv = S.server;
      const ready = S.devices().some((d) => d.connected && d.id.split('#')[0] === 'kraken-z3');
      start.disabled = !ready || !!sv.service_busy || !!S.status?.header_scan?.running;
      r.hint(esc(sv.capture.message || (ready ? 'Record only if requested for troubleshooting. Review the ZIP before sharing it.' : 'Connect a Kraken Z3 to record CAM display commands.')));
    };
    track(S.on('state', refresh));
    refresh();
    return r;
  }

  function settings(page) {
    const host = h('<div class="cam-settings"></div>');
    page.appendChild(host);
    K.pageHead(host, 'Settings');
    const sv = S.server;
    const panel = (title, rows) => { const s = K.section(host, title); const p = h('<div class="cam-panel cam-rows"></div>'); p.append(...rows.filter(Boolean)); s.appendChild(p); return s; };
    const editCfg = (fn, o) => S.edit(fn, Object.assign({ what: 'settings' }, o));

    // The switches show what the system has, read again every second.
    const sandboxHint = linux() ? 'In this test copy the switch changes nothing on this PC.' : 'In this test copy the switch changes nothing in Windows.';
    const autoHint = () => sv.sandbox ? sandboxHint
      : linux() ? 'camless starts in the tray when you log in, and starts the service if it does not run yet.'
      : S.server.admin_task ? 'Starts in the tray when you sign in, with the service running as administrator.' : 'Starts in the tray when you sign in. The service asks for administrator rights.';
    const autoTitle = linux() ? 'Start at login' : 'Start with Windows';
    const autoRow = row(autoTitle, autoHint(), null);
    const autoT = toggle({ checked: sv.autostart, label: autoTitle, onChange: (v) => setAutostart(v, autoT) });
    autoRow.lastElementChild.appendChild(autoT);
    track(S.on('state', () => { if (!autoT.dataset.busy) autoT.set(S.server.autostart); autoRow.hint(autoHint()); }));

    panel('Service', [serviceRow(), autoRow, linux() ? null : adminRow()]);
    requirementsPanel(host);

    const general = panel('General', [
      row('Temperature display', null, choice({ options: [{ value: 'c', label: 'Celsius' }, { value: 'f', label: 'Fahrenheit' }], value: K.prefs.unit, label: 'Temperature display', onChange: (v) => K.setPref('unit', v) })),
      row('Dark mode', null, toggle({ checked: K.prefs.theme !== 'light', label: 'Dark mode', onChange: (v) => K.setPref('theme', v ? 'dark' : 'light') })),
      row('Animations', 'How smoothly fans and lights move in this window. Lower uses less CPU and GPU.', choice({
        options: [{ value: 'smooth', label: 'Smooth' }, { value: 'balanced', label: 'Balanced' }, { value: 'low', label: 'Low' }, { value: 'off', label: 'Off' }],
        value: K.prefs.motion || 'balanced', label: 'Animations', onChange: (v) => K.setPref('motion', v),
      })),
    ]);
    general.appendChild(Object.assign(h('<p class="cam-hint cam-under"></p>'), { textContent: linux()
      ? 'Closing the window keeps camless in the tray if the desktop shows tray icons. Fans keep following their curves either way.'
      : 'Closing the window keeps camless in the tray and your fans on their curves. Exit from the tray icon’s menu.' }));

    if (S.config) {
      const c = S.config;
      const fsMin = Math.min(30, c.failsafe_duty);
      const intervals = [250, 500, 1000, 2000, 5000];
      if (!intervals.includes(c.interval_ms)) intervals.push(c.interval_ms);
      intervals.sort((a, b) => a - b);
      const hot = () => `The Kraken raises its own pump and fan speeds from ${K.temp(45, 0)} liquid, even when camless is closed. At ${K.temp(55, 0)} every fan camless controls runs at 100%.`;
      const hotRow = row('Hot liquid', hot(), h('<span class="cam-status">Always on</span>'));
      track(K.on('prefs', (k) => { if (k === 'unit') hotRow.hint(hot()); }));
      panel('Fan safety', [
        row('Failsafe speed', 'Channels hold this speed when their sensor has no reading or the service stops.', slider({ min: fsMin, max: 100, value: c.failsafe_duty, label: 'Failsafe speed', format: (v) => v + '%', onInput: (v) => editCfg((x) => { x.failsafe_duty = v; }, { live: true }), onChange: () => S.save() })),
        row('Update interval', 'How often camless reads the sensors and sets the speeds.', select({ options: intervals.map((v) => ({ value: v, label: v < 1000 ? `${v} ms` : `${v / 1000} s` })), value: c.interval_ms, label: 'Update interval', onChange: (v) => editCfg((x) => { x.interval_ms = v; }) })),
        hotRow,
      ]);
      // What protects the hardware comes before how the window looks.
      host.appendChild(general);

      const api = Object.assign({}, API_DEFAULT, c.api);
      panel('Local API', [
        row('Local API', 'This window and LCD pages such as KrakenDial read the service through it. Only this PC can reach it. A change takes effect when the service restarts.', toggle({
          checked: api.enabled !== false, label: 'Local API',
          onChange: async (v) => {
            if (!v && !(await confirmBox({ title: 'Turn off Local API', text: 'After the service restarts, this window can no longer show readings or the service’s state, and pages on the LCD stop working. Settings are still saved and applied.', ok: 'Turn off' }))) { go(); return; }
            editCfg((x) => { x.api = Object.assign({}, x.api || { listen: api.listen }, { enabled: v }); if (v && x.api.listen === API_DEFAULT.listen) delete x.api; });
          },
        })),
        row('Address', null, h(`<code>http://${esc(api.listen)}</code>`)),
      ]);
    }

    if (S.config) {
      const gamesRow = row('Games', '', toggle({
        checked: gamesOn(), label: 'Games',
        onChange: (v) => {
          editCfg((x) => { x.games = Object.assign({}, x.games, { enabled: v }); if (!v) delete x.games.enabled; if (!Object.keys(x.games).length) delete x.games; });
          toast(v ? 'Games is at the bottom of the sidebar now.' : 'Games is off. Sessions recorded so far stay on this PC.');
        },
      }));
      gamesRow.hint(linux()
        ? 'New, and off until you turn it on. The service then watches which games run and keeps each game session: play time and temperatures. Frame rates are counted on Windows only. Sessions stay on this PC.'
        : 'New, and off until you turn it on. The service then watches which program is in front and keeps each game session: play time, frame rates and temperatures. Frame rates need the service to run as administrator. Sessions stay on this PC.');
      panel('Experimental', [gamesRow]);
    }

    panel('Profiles and backup', [
      S.config ? row('Profiles', `Running: <b>${esc((S.config.profile) || 'no profile')}</b>.`, button('Manage profiles', { small: true, onClick: profilesDialog })) : null,
      S.config && !linux() ? row('Import from NZXT CAM', "Make a profile from CAM's curves, fan names, lighting and LCD mode.", button('Import', { small: true, onClick: importCam })) : null,
      S.config ? row('Import a file', 'Make a profile from a <code>camless.toml</code> saved earlier.', button('Import file', { small: true, onClick: importFile })) : null,
      row('Config folder', `<code>${esc(sv.config_path)}</code>`, sv.sandbox ? null : button('Open folder', { small: true, onClick: () => act('open-folder', {}) })),
    ]);

    const chipsOf = (d) => S.devices().filter((x) => S.hostOf(x.id)?.id === d.id).map((x) => x.name.slice(d.name.length).replace(/[ ()]/g, ''));
    const chipText = (d) => { const c = chipsOf(d); return c.length ? ` Also reads fan speeds from the board’s ${esc(listText(c))} chip.` : ''; };
    const devRows = S.devices().filter((d) => !S.hostOf(d.id)).map((d) => row(d.name, `Firmware ${esc(d.firmware || 'unknown')}. ${d.verified ? 'Verified: reported working on this model.' : `${d.experimental ? EXPERIMENTAL : 'Not verified yet: this driver follows other projects’ notes and captures of CAM.'} <button type="button" class="cam-link" data-a="verify">Tell us how it works</button>`}${chipText(d)}`, deviceStatus(d.id)));
    for (const r of devRows) r.addEventListener('click', (e) => { if (e.target.closest('[data-a=verify]')) verifyDialog(); });
    const unsupported = ((S.status && S.status.unsupported) || []).map((u) => row(u.product || 'NZXT device', `No camless driver yet (${usbId(u)}).`, null));
    // Off by default: other brands' own apps drive these hubs too.
    const brands = S.config && row('Other brands', 'camless also drives other brands’ fan hubs and LED controllers it has a driver for, experimental: Lian Li, Asiahorse, Nollie, Corsair iCUE LINK, HYTE and iBUYPOWER. Never keyboards, mice or other input devices. While the brand’s own app runs, such as L-Connect or iCUE, camless leaves the hub to it.', toggle({
      checked: !!(S.config.devices && S.config.devices.other_brands), label: 'Other brands',
      onChange: async (v) => {
        if (v && !(await confirmBox({ title: 'Drive other brands’ hubs', text: 'camless then sets the fans you give a curve and the lights you set on these hubs, and leaves the rest as the hub runs it. Some hubs take all their fans’ duties at once: there the fans without a curve run at 50 to 70 %, on a Corsair iCUE LINK hub from the start. Nobody has reported camless working on one of these hubs yet. Turning this off hands the fans camless set back to the hub or the motherboard.', ok: 'Turn on' }))) { go(); return; }
        editCfg((x) => setDevice(x, 'other_brands', v));
      },
    }));
    // Off by default: the BIOS drives the headers.
    const boardHintText = linux()
      ? 'camless also sets the motherboard’s fan headers you give a curve, experimental: a CPU fan, case fans, or an AIO pump on a header. The BIOS keeps the others, and gets each header back when camless stops. While another fan program runs, such as FanControl or CoolerControl, camless leaves the headers to it.'
      : 'camless also reads the motherboard’s fan headers, and on boards with a Nuvoton NCT67xx fan chip sets the ones you give a curve, experimental. It needs PawnIO and <code>LpcIO.bin</code> in camless’s folder, listed above. A header takes a curve only after a scan saw a fan follow it. The BIOS keeps the others, and gets each header back when camless stops. While another fan program runs, such as FanControl, camless leaves the headers to it.';
    const boardAsk = linux()
      ? 'camless then sets each header you give a curve, through the kernel’s driver for the board’s fan chip, and hands it back to the BIOS when it stops. A header that runs a pump should keep a curve that never goes low: the BIOS no longer protects it. Nobody has reported camless working on a motherboard yet.'
      : 'camless then reads the board’s fan chip through PawnIO, the way LibreHardwareMonitor and FanControl do. It sets nothing until you scan the headers here in Settings, and after that only the headers a fan followed and you gave a curve. Each header goes back to the BIOS when camless stops. A header that runs a pump should keep a curve that never goes low: the BIOS no longer protects it. Nobody has reported camless setting a motherboard’s fans on Windows yet.';
    const board = S.config && row('Motherboard fans', boardHintText, toggle({
      checked: !!(S.config.devices && S.config.devices.motherboard), label: 'Motherboard fans',
      onChange: async (v) => {
        if (v && !(await confirmBox({ title: linux() ? 'Drive the motherboard’s fan headers' : 'Read and drive the motherboard’s fan headers', text: boardAsk, ok: 'Turn on' }))) { go(); return; }
        editCfg((x) => setDevice(x, 'motherboard', v));
      },
    }));
    // Off by default: the card's own curve drives its fans. NVIDIA on Windows, AMD on Linux.
    const gpu = S.config && row('GPU fans', linux()
      ? 'camless also sets the fans of an AMD graphics card you give a curve, experimental, through the amdgpu driver. The card’s own curve keeps the others, and gets each fan back when camless stops.'
      : 'Experimental support for NVIDIA (NVML, requires administrator rights) and AMD cards with direct percentage control (ADL). Assign a curve to control a fan. At 0% the card decides whether it can stop.', toggle({
      checked: !!(S.config.devices && S.config.devices.gpu), label: 'GPU fans',
      onChange: async (v) => {
        if (v && !(await confirmBox({ title: 'Drive the graphics card’s fans', text: 'camless then sets each fan you give a curve and hands it back to the card when it stops. Give them a curve on the GPU’s temperature. Keep other fan control apps closed and check that the fans respond.', ok: 'Turn on' }))) { go(); return; }
        editCfg((x) => setDevice(x, 'gpu', v));
      },
    }));
    panel('Devices', devRows.concat(unsupported, [
      !devRows.length && !unsupported.length ? row(S.status ? 'No devices found' : 'The service is not running', null, null) : null,
      brands,
      board,
      board && !linux() ? boardRows() : null,
      gpu,
      !linux() && !sv.sandbox && sv.capture && S.devices().some((d) => d.id.split('#')[0] === 'kraken-z3') ? lcdTestRow() : null,
      !linux() && !sv.sandbox && sv.capture && (sv.memory_pending || S.devices().some((d) => d.id.split('#')[0] === 'kraken-z3')) ? memoryRow() : null,
      !linux() && !sv.sandbox && sv.capture && (sv.capture.message || S.devices().some((d) => d.id.split('#')[0] === 'kraken-z3')) ? captureRow() : null,
      row('Hardware report', 'A device camless does not drive yet, a wrong reading, or an LCD that stays dark: a report opens a GitHub issue with what a fix needs. You see all of it first.', button('Create report', { small: true, onClick: reportDialog })),
      row('Firmware updates', `camless shows firmware versions but does not install updates. To update, open NZXT CAM${linux() ? ' on Windows' : ''} once.`, null),
    ]));

    panel('About', [
      row('camless', `Window ${esc(sv.app_version)}${S.status ? `, service ${esc(S.status.version)}` : ''}.`, null),
      S.config ? channelRow() : null,
      updateRow(),
    ]);
  }

  // One `[devices]` switch on or off; the table goes when nothing in it is on.
  function setDevice(x, key, on) {
    x.devices = Object.assign({}, x.devices);
    if (on) x.devices[key] = true; else delete x.devices[key];
    if (!Object.keys(x.devices).length) delete x.devices;
  }

  // Stable offers releases only; Beta offers betas too, the GitHub pre-releases such
  // as 0.5.0-beta.1. Switching checks again at once.
  function channelRow() {
    return row('Update channel', 'Beta also offers betas: new features before a release, tried by fewer people. Back on Stable, camless keeps the version it has until a newer release comes out.', select({
      options: [{ value: 'stable', label: 'Stable' }, { value: 'beta', label: 'Beta' }],
      value: S.config.updates === 'beta' ? 'beta' : 'stable',
      label: 'Update channel',
      onChange: (v) => {
        S.edit((x) => { if (v === 'beta') x.updates = 'beta'; else delete x.updates; }, { what: 'settings' });
        act('update/check', {});
      },
    }));
  }

  // The latest release on GitHub: what the check found, Check now, and Update when it is newer.
  function updateRow() {
    const r = row('Updates', '', null), ctl = r.lastElementChild;
    const upd = () => {
      const sv = S.server, u = sv.update;
      let hint;
      if (u.busy === 'checking') hint = 'Checking GitHub for a newer camless…';
      else if (u.busy) hint = `${cap(u.busy)} camless ${esc(u.latest)}…`;
      else if (u.available) hint = `camless ${esc(u.latest)}${betaTag(u)} is out. Updating installs the app and the service together, then opens camless again.`;
      else if (u.latest) hint = u.latest === sv.app_version ? 'This is the latest version.' : `The latest ${u.beta ? 'beta' : 'release'} is ${esc(u.latest)}.`;
      else hint = '';
      if (!u.busy) hint += `${hint ? ' ' : ''}camless checks GitHub once each time it starts.`;
      if (u.error && !u.busy) hint += `<span class="cam-err">${esc(u.error)}</span>`;
      r.hint(hint);
      const key = JSON.stringify([u.busy || null, !!u.available]);
      if (ctl.dataset.key === key) return;
      ctl.dataset.key = key;
      ctl.replaceChildren();
      if (u.busy) return;
      if (u.available) ctl.append(button('Release notes', { small: true, onClick: () => act('update/notes', {}) }), button('Update', { small: true, primary: true, onClick: updateNow }));
      else ctl.append(button('Check now', { small: true, onClick: () => act('update/check', {}) }));
    };
    track(S.on('state', upd));
    upd();
    return r;
  }

  async function updateNow() {
    const sv = S.server, v = esc(sv.update.latest);
    const ok = await confirmBox({
      title: `Update to camless ${sv.update.latest}`,
      text: `camless downloads ${v}, closes, installs the app and the service together, and opens again.${linux() ? '' : sv.admin_task ? ' Windows asks for administrator rights for the setup.' : ' Windows asks for administrator rights twice: for the setup, then for the service, as at every start.'} For those few seconds, fans that camless sets run at the failsafe speed; curves stored on a cooler keep running.`,
      ok: 'Update',
    });
    if (ok) act('update/install', {});
  }

  // The service's state, with Start, Restart and Stop; the app runs them in the background.
  function serviceRow() {
    const r = row('camless service', '', null), ctl = r.lastElementChild;
    const stopIt = async () => {
      const ok = await confirmBox({ title: 'Stop the service', text: 'Fans that camless sets go to the failsafe speed and the LCD shows its own screen until the service starts again. Curves stored on a cooler keep running.', ok: 'Stop' });
      if (ok) act('service/stop', {});
    };
    const upd = () => {
      const sv = S.server, st = S.status, info = st && st.service, busy = sv.service_busy;
      let hint;
      if (busy === 'capturing') hint = esc(sv.capture.message);
      else if (busy) hint = `${cap(busy)}…`;
      else if (!st) hint = 'Not running, so curves that camless sets are not applied. Curves stored on a cooler keep running.';
      else if (!info) hint = 'Running. This service is older than the app, so it does not say whether it has administrator rights.';
      else if (linux()) hint = info.cpu_sensor_error ? `Running, but CPU temperature is off: ${esc(sentence(info.cpu_sensor_error))}` : 'Running as you, with the devices through camless’s udev rules.';
      else if (!info.elevated) hint = 'Running without administrator rights, so CPU temperature and power are off. Restart asks Windows for them.';
      else if (info.cpu_sensor_error) hint = `Running as administrator, but CPU temperature is off: ${esc(sentence(info.cpu_sensor_error))}`;
      else hint = 'As administrator, with CPU temperature and power.';
      r.hint(hint);
      const key = JSON.stringify([!!st, busy || null, !!sv.can_start]);
      if (ctl.dataset.key === key) return;
      ctl.dataset.key = key;
      ctl.replaceChildren();
      if (!busy) ctl.append(h(`<span class="cam-status${st ? '' : ' off'}">${st ? 'Running' : 'Not running'}</span>`));
      if (!sv.can_start || busy) return;
      if (!st) ctl.append(button('Start', { small: true, primary: true, onClick: () => act('service/start', {}) }));
      else ctl.append(button('Restart', { small: true, onClick: () => act('service/restart', {}) }), button('Stop', { small: true, onClick: stopIt }));
    };
    track(S.on('state', upd));
    upd();
    return r;
  }

  // Off until the user turns it on. Windows asks first, so it is set up in the background.
  function adminRow() {
    const title = 'Start as administrator without asking';
    const r = row(title, '', null);
    const t = toggle({ checked: S.server.admin_task, label: title, onChange: (v) => setAdminTask(v, t) });
    r.lastElementChild.appendChild(t);
    const upd = () => {
      const sv = S.server;
      if (!t.dataset.busy && !sv.admin_task_busy) t.set(sv.admin_task);
      let hint;
      if (sv.sandbox) hint = 'In this test copy the switch changes nothing in Windows.';
      else if (sv.admin_task_busy) hint = 'Waiting for Windows…';
      else hint = 'Windows asks once, then camless starts the service as administrator on its own.';
      if (sv.admin_task_error && !sv.admin_task_busy) hint += `<span class="cam-err">${esc(sv.admin_task_error)}</span>`;
      r.hint(hint);
    };
    track(S.on('state', upd));
    upd();
    return r;
  }

  async function setAdminTask(on, t) {
    t.dataset.busy = '1';
    try {
      if ((await act('admin-task', { on })) === null) t.set(!on);
    } finally {
      delete t.dataset.busy;
    }
  }

  async function setAutostart(on, t) {
    t.dataset.busy = '1';
    try {
      const r = await S.api('PUT', 'autostart', { on });
      t.set(r.autostart);
    } catch (e) {
      toast(e.message);
      t.set(!on);
    } finally {
      delete t.dataset.busy;
    }
  }

  boot();
})();
