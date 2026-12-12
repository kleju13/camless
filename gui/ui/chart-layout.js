/* Monitoring only. Keep the chart nodes (including their zoom and legends) alive
   when moving them. Store choices by sensor id so a missing device can return. */
window.chartLayout = function (charts, grid, observer, resetEnlarged) {
  'use strict';
  const K = window.K;
  const { h, uid, choice, toggle, button, track } = K;
  const { clamp } = window.S.util;
  const options = ['Compact', 'Default', 'Large'].map((label) => ({ label, value: label.toLowerCase() }));
  const preset = (v) => options.some((o) => o.value === v);
  const saved = K.prefs.histLayout;
  let size = preset(saved?.size) ? saved.size : 'default';
  let borders = saved?.borders === true;
  let order = Array.isArray(saved?.order) ? [...new Set(saved.order.filter((id) => typeof id === 'string'))] : [];
  const heights = new Map(Object.entries(saved?.heights || {}));
  const widths = new Map(Object.entries(saved?.widths || {}));
  const save = () => K.setPref('histLayout', {
    size, borders, order, heights: Object.fromEntries(heights), widths: Object.fromEntries(widths),
  });

  const panel = h(`<div class="cam-hlayout" id="${uid('layout')}" hidden><span>Base size</span><label>Chart borders</label></div>`);
  const sizes = choice({ label: 'Chart size', options, value: size, onChange: (v) => {
    size = v;
    apply();
    save();
  } });
  const borderSwitch = toggle({ label: 'Chart borders', checked: borders, onChange: (v) => {
    borders = v;
    apply();
    save();
  } });
  const reset = button('Reset layout', { small: true, onClick: () => {
    order = [];
    heights.clear();
    widths.clear();
    size = 'default';
    borders = false;
    apply();
    resetEnlarged();
    save();
  } });
  const label = panel.querySelector('label');
  label.before(sizes);
  label.appendChild(borderSwitch);
  panel.appendChild(reset);
  panel.appendChild(h('<div class="cam-hinstructions">Drag a grip to move a chart or an edge to resize it. Auto follows the base size.</div>'));
  charts.firstElementChild.after(panel);
  const open = button('Layout', { small: true, icon: 'panel', onClick: () => {
    panel.hidden = !panel.hidden;
    open.setAttribute('aria-expanded', String(!panel.hidden));
    charts.classList.toggle('editing', !panel.hidden);
    dividers();
  } });
  open.classList.add('cam-layout-btn');
  open.setAttribute('aria-controls', panel.id);
  open.setAttribute('aria-expanded', 'false');

  let items = [], visible = [];
  const firstRow = h('<div class="cam-heroes"></div>');
  function apply() {
    charts.dataset.size = size;
    charts.classList.toggle('bordered', borders);
    sizes.set(size);
    borderSwitch.set(borders);
    for (const p of items) {
      const w = widths.get(p.id);
      p.box.style.setProperty('--share', Number.isFinite(w) ? clamp(w, 1, 10000) : 100);
      setHeight(p, heights.get(p.id));
    }
  }

  function setHeight(p, v) {
    const manual = Number.isFinite(v);
    p.box.dataset.size = preset(v) ? v : size;
    p.manual.hidden = !manual;
    if (manual) {
      const px = clamp(Math.round(v), 100, 600);
      p.manual.textContent = px + ' px';
      p.box.style.setProperty('--manual-height', px + 'px');
    } else p.box.style.removeProperty('--manual-height');
    p.select.value = manual ? 'manual' : preset(v) ? v : 'auto';
  }

  // Keep the original row break, even if a chart from the second row replaces
  // a temperature. Once the user has sorted, full-width charts keep their place.
  function arrange() {
    const split = items.filter((p) => p.hero).length;
    if (order.length) {
      const rank = (p) => order.includes(p.id) ? order.indexOf(p.id) : order.length;
      visible = items.slice().sort((a, b) => rank(a) - rank(b));
    } else {
      const big = (p) => Number(p.box.classList.contains('big'));
      visible = items.slice().sort((a, b) => Number(b.hero) - Number(a.hero) || big(a) - big(b));
    }
    if (split) grid.prepend(firstRow);
    visible.forEach((p, i) => (i < split ? firstRow : grid).appendChild(p.box));
    dividers();
  }

  function move(p, target) {
    if (!target || target === p) return;
    const ids = visible.map((x) => x.id);
    // Keep slots for devices which are temporarily absent.
    const all = [...new Set([...order, ...ids])];
    const dest = ids.indexOf(target.id);
    ids.splice(ids.indexOf(p.id), 1);
    ids.splice(dest, 0, p.id);
    const present = new Set(ids);
    let slot = 0;
    order = all.map((id) => present.has(id) ? ids[slot++] : id);
    arrange();
    save();
    p.grip.focus({ preventScroll: true });
    p.box.scrollIntoView({ block: 'nearest' });
  }

  // Flex distributes the space above each chart's minimum width. Trading the
  // two neighbours' shares leaves the other charts and the row breaks alone.
  function dividers() {
    if (panel.hidden) return;
    visible.forEach((p, i) => {
      const next = visible[i + 1];
      p.right.hidden = !next || Math.abs(next.box.getBoundingClientRect().top - p.box.getBoundingClientRect().top) > 1;
    });
  }

  function splitter(p) {
    const next = visible[visible.indexOf(p) + 1];
    if (!next || p.right.hidden) return () => {};
    const extra = (x) => Math.max(0, x.box.getBoundingClientRect().width - parseFloat(getComputedStyle(x.box).flexBasis));
    const a = extra(p), total = a + extra(next);
    const shares = parseFloat(getComputedStyle(p.box).flexGrow) + parseFloat(getComputedStyle(next.box).flexGrow);
    return (dx) => {
      if (total < 1) return;
      const left = clamp((a + dx) / total * shares, 1, shares - 1);
      p.box.style.setProperty('--share', left);
      next.box.style.setProperty('--share', shares - left);
      return () => { widths.set(p.id, left); widths.set(next.id, shares - left); };
    };
  }

  // Preview changes during capture and commit once on release. Losing capture
  // (including a device disappearing mid-drag) restores the saved layout.
  let cancel;
  function start(e, p, kind) {
    if (cancel || !e.isPrimary || e.button !== 0) return;
    const handle = e.currentTarget;
    const scroller = charts.closest('.cam-main');
    const top = scroller.scrollTop, height = p.cv.clientHeight;
    const split = kind === 'width' && splitter(p);
    let target, commit, frame, badge, last = e;
    const origin = kind === 'move' && K.viewBox();
    handle.setPointerCapture(e.pointerId);
    handle.classList.add('active');
    function preview(event) {
      if (event.pointerId !== e.pointerId) return;
      if (last === e) {
        if (Math.hypot(event.clientX - e.clientX, event.clientY - e.clientY) < 3) return;
        if (!split) frame = requestAnimationFrame(scroll);
      }
      last = event;
      if (split) commit = split(event.clientX - e.clientX);
      else if (kind === 'height') {
        const px = clamp(Math.round(height + event.clientY - e.clientY + scroller.scrollTop - top), 100, 600);
        setHeight(p, px);
        commit = () => heights.set(p.id, px);
      } else {
        if (!badge) {
          badge = h('<div class="cam-hmoving" aria-hidden="true"></div>');
          badge.textContent = p.title;
          charts.appendChild(badge);
        }
        badge.style.left = event.clientX - origin.ox + 12 + 'px';
        badge.style.top = event.clientY - origin.oy + 12 + 'px';
        const box = document.elementFromPoint(event.clientX, event.clientY)?.closest('.cam-hero, .cam-hpanel');
        target?.box.classList.remove('insert-before', 'insert-after');
        target = visible.find((x) => x !== p && x.box === box);
        target?.box.classList.add(visible.indexOf(target) < visible.indexOf(p) ? 'insert-before' : 'insert-after');
      }
    }
    function scroll() {
      const r = scroller.getBoundingClientRect();
      const dy = last.clientY < r.top + 24 ? -8 : last.clientY > r.bottom - 24 ? 8 : 0;
      const before = scroller.scrollTop;
      if (dy && (kind === 'move' || (dy < 0 ? p.cv.clientHeight > 100 : p.cv.clientHeight < 600))) {
        scroller.scrollTop += dy;
      }
      if (before !== scroller.scrollTop) preview(last);
      frame = requestAnimationFrame(scroll);
    }
    function finish(accept) {
      cancelAnimationFrame(frame);
      handle.onpointerup = handle.onpointermove = handle.onlostpointercapture = handle.onpointercancel = null;
      handle.classList.remove('active');
      target?.box.classList.remove('insert-before', 'insert-after');
      badge?.remove();
      if (handle.hasPointerCapture(e.pointerId)) handle.releasePointerCapture(e.pointerId);
      cancel = null;
      if (!accept) apply();
      else if (target) move(p, target);
      else if (commit) { commit(); save(); }
    }
    cancel = () => finish(false);
    handle.onlostpointercapture = handle.onpointercancel = cancel;
    handle.onpointermove = preview;
    handle.onpointerup = (event) => { if (event.pointerId === e.pointerId) { preview(event); finish(true); } };
  }

  function build(list) {
    cancel?.();
    for (const p of items) observer.unobserve(p.cv);
    firstRow.textContent = '';
    items = list;
    for (const p of items) {
      const title = [p.title, p.sub].filter(Boolean).join(' ');
      const grip = h('<button type="button" class="cam-iconbtn cam-hgrip"></button>');
      grip.title = 'Move ' + title + ' (drag or use arrow keys)';
      grip.setAttribute('aria-label', 'Move ' + title);
      p.grip = grip;
      grip.onpointerdown = (e) => start(e, p, 'move');
      grip.onkeydown = (e) => {
        const delta = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[e.key];
        if (!delta) return;
        e.preventDefault();
        move(p, visible[visible.indexOf(p) + delta]);
      };
      p.grow.parentElement.prepend(grip);
      const select = h('<select class="cam-hsize"><option value="auto">Auto</option></select>');
      select.setAttribute('aria-label', 'Size of ' + title);
      for (const o of options) select.add(new Option(o.label, o.value));
      p.manual = new Option('', 'manual');
      select.add(p.manual);
      p.select = select;
      select.onchange = () => {
        if (select.value === 'manual') return;
        if (select.value === 'auto') heights.delete(p.id);
        else heights.set(p.id, select.value);
        setHeight(p, heights.get(p.id));
        save();
      };
      p.box.appendChild(select);
      for (const kind of ['width', 'height']) {
        const edge = h(`<button type="button" class="cam-hedge ${kind}"></button>`);
        edge.title = 'Adjust ' + title + ' ' + kind + ' (drag or use arrow keys)';
        edge.setAttribute('aria-label', 'Adjust ' + title + ' ' + kind);
        if (kind === 'width') p.right = edge;
        edge.onpointerdown = (e) => start(e, p, kind);
        edge.onkeydown = (e) => {
          const delta = kind === 'width' ? { ArrowLeft: -16, ArrowRight: 16 }[e.key] : { ArrowUp: -16, ArrowDown: 16 }[e.key];
          if (!delta) return;
          e.preventDefault();
          if (kind === 'width') splitter(p)(delta)?.();
          else {
            const px = clamp(p.cv.clientHeight + delta, 100, 600);
            setHeight(p, px);
            heights.set(p.id, px);
          }
          save();
        };
        p.box.appendChild(edge);
      }
      observer.observe(p.cv);
    }
    apply();
  }

  const escape = (e) => { if (e.key === 'Escape') cancel?.(); };
  document.addEventListener('keydown', escape);
  track(() => { cancel?.(); document.removeEventListener('keydown', escape); });
  return { button: open, build, arrange, dividers };
};
