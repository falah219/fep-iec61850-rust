'use strict';
/* IEC 61850 Studio — HMI single line diagram.
   Shares the globals of app.js (S, h, btn, card, sel, chk, inp, toast, call, tryCall, openModal, ...). */

const HMI_KEY = 'hmi.v1';
S.hmi = {
  diagram: null,
  binds: {},           // IED name -> connId ('' = auto)
  states: {},          // probe key -> SLDState
  events: [],
  pollMs: 1000,
  colors: 'red-closed', // red-closed (closed = red) | green-closed
  edit: false,
  zoom: 1,
  busy: false,
  lastPoll: '',
  pollErr: '',
  ctl: { test: false, interlock: true, synchro: false, orCat: 2, orIdent: 'IEC61850-Studio HMI', ctlNum: 1 },
  dlg: null,           // open control dialog {el, bay, ctlModel, phase, value, result}
};
(function loadHmi() {
  try {
    const raw = localStorage.getItem(HMI_KEY);
    if (!raw) return;
    const v = JSON.parse(raw);
    if (v.diagram) S.hmi.diagram = v.diagram;
    if (v.binds) S.hmi.binds = v.binds;
    if (v.pollMs) S.hmi.pollMs = v.pollMs;
    if (v.colors) S.hmi.colors = v.colors;
  } catch {}
})();
function saveHmi() {
  const m = S.hmi;
  try { localStorage.setItem(HMI_KEY, JSON.stringify({ diagram: m.diagram, binds: m.binds, pollMs: m.pollMs, colors: m.colors })); } catch {}
}

// ---------------------------------------------------------------- SVG helpers
const SVGNS = 'http://www.w3.org/2000/svg';
function sv(tag, attrs, ...kids) {
  const el = document.createElementNS(SVGNS, tag);
  if (attrs) for (const [k, v] of Object.entries(attrs)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith('on') && typeof v === 'function') el.addEventListener(k.slice(2).toLowerCase(), v);
    else el.setAttribute(k, v);
  }
  for (const kid of kids.flat(Infinity)) {
    if (kid === null || kid === undefined || kid === false) continue;
    el.append(kid instanceof Node ? kid : document.createTextNode(String(kid)));
  }
  return el;
}

const SWITCHES = new Set(['CBR', 'DIS', 'ES']);
const SIDE = new Set(['ES', 'VTR']);
const TERMINAL = new Set(['LINE', 'CAB', 'LOAD', 'GEN']);
const SLOT = { CBR: 64, DIS: 58, ES: 56, CTR: 40, VTR: 50, LINE: 46, CAB: 46, LOAD: 46, GEN: 50, CAP: 46, REA: 46, SAR: 46, OTHER: 44 };
const KIND_LABEL = { CBR: 'PMT (CB)', DIS: 'PMS (DS)', ES: 'PMS tanah (ES)', CTR: 'CT', VTR: 'VT', LINE: 'Saluran', CAB: 'Kabel', LOAD: 'Beban', GEN: 'Generator', CAP: 'Kapasitor', REA: 'Reaktor', SAR: 'Arrester', OTHER: 'Lainnya' };
const POS_TEXT = { closed: 'TERTUTUP', open: 'TERBUKA', intermediate: 'TRANSISI (00)', bad: 'BAD STATE (11)' };
const COL_W = 180, LEFT = 200, TRAFO_H = 78, MEAS_LH = 15;

function voltColor(kv) {
  if (kv >= 400) return 'var(--v-500)';
  if (kv >= 200) return 'var(--v-275)';
  if (kv >= 100) return 'var(--v-150)';
  if (kv >= 50) return 'var(--v-70)';
  if (kv >= 6) return 'var(--v-20)';
  if (kv > 0) return 'var(--v-lv)';
  return 'var(--v-any)';
}
function posColor(pos) {
  const red = S.hmi.colors === 'red-closed';
  if (pos === 'closed') return red ? 'var(--sw-red)' : 'var(--sw-green)';
  if (pos === 'open') return red ? 'var(--sw-green)' : 'var(--sw-red)';
  if (pos === 'intermediate') return 'var(--sw-trans)';
  if (pos === 'bad') return 'var(--sw-bad)';
  return 'var(--sw-unk)';
}

// ---------------------------------------------------------------- connection binding
function diagramIEDs(d) {
  const set = new Set();
  if (!d) return [];
  for (const l of d.levels || []) for (const b of l.bays || []) {
    if (b.ied) set.add(b.ied);
    for (const e of b.elements || []) if (e.ied) set.add(e.ied);
    for (const m of b.meas || []) if (m.ied) set.add(m.ied);
  }
  return [...set];
}
function connFor(ied, domain) {
  const m = S.hmi;
  const b = m.binds[ied || ''];
  if (b && S.conns.find((c) => c.id === b)) return b;
  if (ied) {
    const c = S.conns.find((c) => c.name === ied || c.name === 'SIM ' + ied || c.name.endsWith(' ' + ied));
    if (c) return c.id;
  }
  if (domain) {
    for (const c of S.conns) {
      const md = S.models[c.id];
      if (md && md.domains && md.domains.some((d) => d.name === domain)) return c.id;
    }
  }
  return S.active || (S.conns[0] && S.conns[0].id) || '';
}
const elemKey = (e) => 'e:' + e.id;
const measKey = (lvl, bay, m) => `m:${lvl.name}|${bay.name}|${m.label}|${m.item}`;

// ---------------------------------------------------------------- polling
let hmiTimer = null;
function scheduleHmiPoll(delay) {
  clearTimeout(hmiTimer);
  hmiTimer = setTimeout(hmiPoll, delay ?? S.hmi.pollMs);
}
async function hmiPoll() {
  const m = S.hmi;
  const d = m.diagram;
  if (!d || S.view !== 'hmi' || !S.conns.length || !m.pollMs) { if (m.pollMs) scheduleHmiPoll(); return; }
  const groups = {};
  const add = (conn, p) => { if (!conn) return; (groups[conn] = groups[conn] || []).push(p); };
  for (const l of d.levels || []) for (const b of l.bays || []) {
    for (const e of b.elements || []) if (e.status && e.domain) add(connFor(e.ied || b.ied, e.domain), { key: elemKey(e), domain: e.domain, status: e.status });
    for (const x of b.meas || []) if (x.item && x.domain) add(connFor(x.ied || b.ied, x.domain), { key: measKey(l, b, x), domain: x.domain, item: x.item });
  }
  let err = '';
  for (const [conn, probes] of Object.entries(groups)) {
    try {
      const res = await api().SLDRead(conn, probes);
      for (const st of res || []) hmiApplyState(st);
    } catch (e) { err = String(e && e.message ? e.message : e); }
  }
  m.pollErr = err;
  m.lastPoll = now();
  hmiRefresh();
  scheduleHmiPoll();
}
function findElem(key) {
  const d = S.hmi.diagram;
  for (const l of d.levels || []) for (const b of l.bays || []) for (const e of b.elements || []) if (elemKey(e) === key) return { e, b, l };
  return null;
}
function hmiApplyState(st) {
  const m = S.hmi;
  const old = m.states[st.key];
  m.states[st.key] = st;
  if (!st.key.startsWith('e:') || !old) return;
  const f = findElem(st.key);
  if (!f) return;
  if (old.pos !== st.pos && st.ok) {
    const alarm = st.pos === 'bad' || st.pos === 'intermediate';
    hmiEvent(f.b.name, f.e.name, `${POS_TEXT[old.pos] || old.pos || '?'} → ${POS_TEXT[st.pos] || st.pos}`, alarm ? 'alarm' : 'status', st.time);
  }
  if ((old.valid || 'good') !== (st.valid || 'good')) {
    hmiEvent(f.b.name, f.e.name, `Kualitas ${old.valid || '?'} → ${st.valid || '?'}${st.quality ? ' (' + st.quality + ')' : ''}`, st.valid === 'good' ? 'status' : 'alarm', st.time);
  }
  if (old.ok && !st.ok) hmiEvent(f.b.name, f.e.name, 'Gagal dibaca: ' + (st.error || '?'), 'alarm');
}
function hmiEvent(bay, elem, text, kind, devTime) {
  S.hmi.events.unshift({ time: now(), devTime: devTime || '', bay, elem, text, kind });
  if (S.hmi.events.length > 500) S.hmi.events.length = 500;
}
function hmiRefresh() {
  if (S.view !== 'hmi') return;
  const box = $('#sldBox');
  if (box) box.replaceChildren(drawSLD());
  const ev = $('#hmiEvents');
  if (ev) ev.replaceChildren(eventTable());
  const st = $('#hmiStatus');
  if (st) st.replaceChildren(...statusLine().filter(Boolean));
  if (S.hmi.dlg) { const c = $('#hmiDlgState'); if (c) c.replaceChildren(dlgState()); }
}

// ---------------------------------------------------------------- layout & drawing
function bayHeight(b) {
  let hgt = 26;
  for (const e of b.elements || []) hgt += SLOT[e.kind] || 44;
  return hgt;
}
function trafoOf(d, level, bay) {
  for (const t of d.transformers || []) {
    if (t.hv.level === level && t.hv.bay === bay) return { t, side: 'hv' };
    if (t.lv.level === level && t.lv.bay === bay) return { t, side: 'lv' };
  }
  return null;
}
function levelByName(d, n) { return (d.levels || []).find((l) => l.name === n); }

// layout computes the busbar y of every level.
function layout(d) {
  const levels = d.levels || [];
  const ys = [];
  let y = 54;
  for (let i = 0; i < levels.length; i++) {
    const l = levels[i];
    // room needed above this bus for incomers drawn upwards
    if (i > 0) {
      const prev = levels[i - 1];
      let need = 0;
      for (const b of prev.bays || []) {
        const extra = (b.meas && b.meas.length && !trafoOf(d, prev.name, b.name)) ? 18 + b.meas.length * MEAS_LH : 0;
        need = Math.max(need, bayHeight(b) + extra);
      }
      for (const b of l.bays || []) if (b.up) {
        const tr = trafoOf(d, l.name, b.name);
        let hvH = 0;
        if (tr) { const hv = levelByName(d, tr.t.hv.level); const hb = hv && hv.bays.find((x) => x.name === tr.t.hv.bay); if (hb) hvH = bayHeight(hb); }
        need = Math.max(need, hvH + TRAFO_H + bayHeight(b));
      }
      y = ys[i - 1] + need + 56;
    } else {
      let upNeed = 0;
      for (const b of l.bays || []) if (b.up) upNeed = Math.max(upNeed, bayHeight(b) + 30);
      y += upNeed;
    }
    ys.push(y);
  }
  let bottom = 0;
  const last = levels[levels.length - 1];
  if (last) {
    let need = 0;
    for (const b of last.bays || []) if (!b.up) need = Math.max(need, bayHeight(b) + (b.meas ? b.meas.length * MEAS_LH + 22 : 0));
    bottom = ys[ys.length - 1] + need + 30;
  }
  const cols = Math.max(1, ...levels.map((l) => (l.bays || []).length));
  return { ys, width: LEFT + cols * COL_W + 40, height: Math.max(bottom, 200) };
}

function drawSLD() {
  const m = S.hmi;
  const d = m.diagram;
  if (!d || !(d.levels || []).length) return h('div', { class: 'empty' }, 'Belum ada diagram.');
  const L = layout(d);
  const g = sv('g', null);
  const trafoLive = {};
  const busLive = {};
  // energisation, level by level (top = highest voltage)
  (d.levels || []).forEach((l) => {
    const ups = (l.bays || []).filter((b) => b.up);
    if (!ups.length) busLive[l.name] = true;
    else busLive[l.name] = ups.some((b) => {
      const tr = trafoOf(d, l.name, b.name);
      const src = tr ? trafoLive[tr.t.name] : true;
      return src && chainClosed(b.elements);
    });
    for (const b of l.bays || []) {
      const tr = trafoOf(d, l.name, b.name);
      if (tr && tr.side === 'hv') trafoLive[tr.t.name] = busLive[l.name] && chainClosed(b.elements);
    }
  });
  (d.levels || []).forEach((l, li) => {
    const y = L.ys[li];
    const color = voltColor(l.kv);
    const n = Math.max(1, (l.bays || []).length);
    const x0 = LEFT - 30, x1 = LEFT + n * COL_W - 40;
    const live = busLive[l.name];
    g.append(sv('line', { x1: x0, y1: y, x2: x1, y2: y, class: 'bus', stroke: live ? color : 'var(--dead)' }));
    g.append(sv('text', { x: x0 - 8, y: y - 6, class: 'bus-label', 'text-anchor': 'end' }, l.name));
    g.append(sv('text', { x: x0 - 8, y: y + 10, class: 'bus-sub', 'text-anchor': 'end' }, l.kv ? `${l.kv} kV` : (l.desc || '')));
    (l.bays || []).forEach((b, bi) => {
      const x = LEFT + bi * COL_W;
      g.append(sv('circle', { cx: x, cy: y, r: 3.5, fill: live ? color : 'var(--dead)' }));
      drawBay(g, d, l, b, x, y, color, live, L, li);
    });
  });
  // transformers
  for (const t of d.transformers || []) {
    const hv = levelByName(d, t.hv.level), lv = levelByName(d, t.lv.level);
    if (!hv || !lv) continue;
    const hi = hv.bays.findIndex((b) => b.name === t.hv.bay), lo = lv.bays.findIndex((b) => b.name === t.lv.bay);
    if (hi < 0 || lo < 0) continue;
    const xh = LEFT + hi * COL_W, xl = LEFT + lo * COL_W;
    const yh = L.ys[d.levels.indexOf(hv)] + bayHeight(hv.bays[hi]);
    const yl = L.ys[d.levels.indexOf(lv)] - bayHeight(lv.bays[lo]);
    const live = trafoLive[t.name];
    const ch = live ? voltColor(hv.kv) : 'var(--dead)';
    const cl = live ? voltColor(lv.kv) : 'var(--dead)';
    const cy = yh + TRAFO_H / 2;
    g.append(sv('line', { x1: xh, y1: yh, x2: xh, y2: cy - 30, class: 'wire', stroke: ch }));
    g.append(sv('circle', { cx: xh, cy: cy - 10, r: 19, class: 'trafo', stroke: ch }));
    g.append(sv('circle', { cx: xh, cy: cy + 12, r: 19, class: 'trafo', stroke: cl }));
    if (xl !== xh) g.append(sv('polyline', { points: `${xh},${cy + 31} ${xh},${cy + 38} ${xl},${cy + 38} ${xl},${yl}`, class: 'wire', stroke: cl, fill: 'none' }));
    else g.append(sv('line', { x1: xh, y1: cy + 31, x2: xl, y2: yl, class: 'wire', stroke: cl }));
    g.append(sv('text', { x: xh - 28, y: cy - 4, class: 'el-label', 'text-anchor': 'end' }, t.name));
    if (t.desc) g.append(sv('text', { x: xh - 28, y: cy + 10, class: 'el-sub', 'text-anchor': 'end' }, t.desc));
  }
  const svg = sv('svg', { class: 'sld', viewBox: `0 0 ${L.width} ${L.height}`, width: L.width * m.zoom, height: L.height * m.zoom, role: 'img', 'aria-label': 'Single line diagram' }, g);
  return svg;
}

function stateOf(e) { return e.status ? S.hmi.states[elemKey(e)] : null; }
function isClosed(e) {
  if (!SWITCHES.has(e.kind) || e.kind === 'ES') return true;
  const st = stateOf(e);
  if (!e.status) return true; // unbound switch: assume closed
  return !!(st && st.ok && st.pos === 'closed');
}
function chainClosed(els) { return (els || []).every(isClosed); }

function drawBay(g, d, l, b, x, busY, color, busLive, L, li) {
  const up = !!b.up;
  const dir = up ? -1 : 1;
  const tr = trafoOf(d, l.name, b.name);
  // flow direction: down bays are fed from the bus; up bays (incomers) from the transformer
  let live;
  const els = b.elements || [];
  const liveAt = [];
  if (!up) {
    live = busLive;
    for (const e of els) { liveAt.push(live); if (!isClosed(e)) live = false; }
  } else {
    // energised from the transformer side (end of chain) towards the bus
    let src = true;
    if (tr) {
      const hv = levelByName(d, tr.t.hv.level);
      const hb = hv && hv.bays.find((x) => x.name === tr.t.hv.bay);
      src = !!(hv && hb && chainClosed(hb.elements) && hvBusLive(d, hv));
    }
    const arr = new Array(els.length);
    live = src;
    for (let i = els.length - 1; i >= 0; i--) { arr[i] = live; if (!isClosed(els[i])) live = false; }
    // the bus side of an incomer is live when the bus is live
    for (let i = 0; i < els.length; i++) liveAt.push(arr[i] || (busLive && els.slice(0, i).every(isClosed)));
  }
  g.append(sv('text', { x: x + 7, y: busY + (up ? -8 : 16), class: 'bay-label' }, b.name));
  if (b.desc) g.append(sv('text', { x: x + 7, y: busY + (up ? -20 : 28), class: 'bay-sub' }, b.desc));
  let y = busY + dir * 26;
  g.append(sv('line', { x1: x, y1: busY, x2: x, y2: y, class: 'wire', stroke: (up ? liveAt[0] : busLive) ? color : 'var(--dead)' }));
  els.forEach((e, i) => {
    const hgt = SLOT[e.kind] || 44;
    const y2 = y + dir * hgt;
    const isLive = liveAt[i];
    const after = i + 1 < els.length ? liveAt[i + 1] : (isLive && isClosed(e));
    drawElement(g, e, b, x, y, y2, dir, isLive ? color : 'var(--dead)', after ? color : 'var(--dead)');
    y = y2;
  });
  // measurements
  if ((b.meas || []).length) {
    let mx, my;
    if (tr && tr.side === 'hv') { mx = x + 40; my = busY + bayHeight(b) + 2; }
    else if (up) { mx = x + 92; my = busY - bayHeight(b) - 4; }
    else { mx = x + 16; my = y - 40; }
    const rows = b.meas.map((m) => {
      const st = S.hmi.states[measKey(l, b, m)];
      const bad = st && st.ok && st.valid && st.valid !== 'good';
      const val = st && st.ok ? fmtNum(st.value) : '—';
      return { m, val, bad, err: st && !st.ok };
    });
    const w = 106, hh = rows.length * MEAS_LH + 8;
    g.append(sv('rect', { x: mx, y: my, width: w, height: hh, rx: 4, class: 'meas-box' }));
    rows.forEach((r, i) => {
      const ty = my + 15 + i * MEAS_LH;
      g.append(sv('text', { x: mx + 7, y: ty, class: 'meas-l' }, r.m.label));
      g.append(sv('text', { x: mx + w - 38, y: ty, class: 'meas-v' + (r.bad ? ' bad' : '') + (r.err ? ' err' : ''), 'text-anchor': 'end' }, r.val + (r.bad ? '?' : '')));
      g.append(sv('text', { x: mx + w - 34, y: ty, class: 'meas-u' }, r.m.unit || ''));
    });
  }
}
function hvBusLive(d, lvl) {
  const ups = (lvl.bays || []).filter((b) => b.up);
  return !ups.length || ups.some((b) => chainClosed(b.elements));
}
function fmtNum(v) {
  if (v === undefined || v === null || isNaN(v)) return '—';
  const a = Math.abs(v);
  return v.toFixed(a >= 1000 ? 0 : a >= 100 ? 1 : 2);
}

function drawElement(g, e, b, x, y1, y2, dir, cIn, cOut) {
  const mid = (y1 + y2) / 2;
  const st = stateOf(e);
  const pos = st && st.ok ? st.pos : (e.status ? 'unknown' : 'none');
  const invalid = st && st.ok && st.valid && st.valid !== 'good';
  const clickable = SWITCHES.has(e.kind);
  const grp = sv('g', { class: 'el' + (clickable ? ' sw' : '') + (S.hmi.dlg && S.hmi.dlg.el.id === e.id ? ' selected' : ''),
    onClick: clickable ? () => openSwitch(e, b) : undefined });
  const label = (txt, yy, cls = 'el-label') => grp.append(sv('text', { x: x - 20, y: yy, class: cls, 'text-anchor': 'end' }, txt));
  const tip = [e.name, KIND_LABEL[e.kind], e.desc, e.domain && e.status ? `${e.domain}/${e.status}` : '', st ? (POS_TEXT[st.pos] || st.error || '') : '', st && st.quality ? 'q: ' + st.quality : '', st && st.time ? 't: ' + st.time : ''].filter(Boolean).join('\n');
  grp.append(sv('title', null, tip));
  const sc = e.status ? posColor(pos) : 'var(--text-2)';
  const top = Math.min(y1, y2), bot = Math.max(y1, y2);
  const cTop = dir > 0 ? cIn : cOut, cBot = dir > 0 ? cOut : cIn;
  switch (e.kind) {
    case 'CBR': {
      const s = 24;
      grp.append(sv('line', { x1: x, y1: top, x2: x, y2: mid - s / 2, class: 'wire', stroke: cTop }));
      grp.append(sv('line', { x1: x, y1: mid + s / 2, x2: x, y2: bot, class: 'wire', stroke: cBot }));
      grp.append(sv('rect', { x: x - s / 2, y: mid - s / 2, width: s, height: s, rx: 2, class: 'cb ' + pos, stroke: sc, fill: pos === 'closed' ? sc : 'var(--panel)' }));
      if (pos === 'intermediate' || pos === 'bad') grp.append(sv('text', { x, y: mid + 4, class: 'cb-mark', 'text-anchor': 'middle' }, pos === 'bad' ? '!' : '?'));
      grp.append(sv('rect', { x: x - 30, y: mid - 20, width: 60, height: 40, class: 'hit' }));
      label(e.name, mid - 2); label(POS_TEXT[pos] ? shortPos(pos) : '', mid + 11, 'el-sub');
      break;
    }
    case 'DIS': {
      const a = mid - 13, z = mid + 13; // fixed contact (a) / pivot (z), in drawing direction
      grp.append(sv('line', { x1: x, y1: top, x2: x, y2: a, class: 'wire', stroke: cTop }));
      grp.append(sv('line', { x1: x - 7, y1: a, x2: x + 7, y2: a, class: 'contact', stroke: sc }));
      grp.append(sv('line', { x1: x, y1: z, x2: x, y2: bot, class: 'wire', stroke: cBot }));
      drawBlade(grp, x, a, z, pos, sc);
      grp.append(sv('rect', { x: x - 30, y: mid - 20, width: 60, height: 40, class: 'hit' }));
      label(e.name, mid - 2); label(shortPos(pos), mid + 11, 'el-sub');
      break;
    }
    case 'ES': {
      grp.append(sv('line', { x1: x, y1: top, x2: x, y2: bot, class: 'wire', stroke: cIn }));
      const bx = x + 38;
      grp.append(sv('polyline', { points: `${x},${mid - 18} ${bx},${mid - 18} ${bx},${mid - 12}`, class: 'wire', stroke: cIn, fill: 'none' }));
      grp.append(sv('circle', { cx: x, cy: mid - 18, r: 2.5, fill: cIn }));
      grp.append(sv('line', { x1: bx - 7, y1: mid - 12, x2: bx + 7, y2: mid - 12, class: 'contact', stroke: sc }));
      drawBlade(grp, bx, mid - 12, mid + 12, pos, sc);
      grp.append(sv('line', { x1: bx - 9, y1: mid + 14, x2: bx + 9, y2: mid + 14, class: 'gnd' }));
      grp.append(sv('line', { x1: bx - 6, y1: mid + 18, x2: bx + 6, y2: mid + 18, class: 'gnd' }));
      grp.append(sv('line', { x1: bx - 3, y1: mid + 22, x2: bx + 3, y2: mid + 22, class: 'gnd' }));
      grp.append(sv('rect', { x: bx - 18, y: mid - 20, width: 40, height: 46, class: 'hit' }));
      grp.append(sv('text', { x: bx + 12, y: mid - 1, class: 'el-label' }, e.name));
      grp.append(sv('text', { x: bx + 12, y: mid + 11, class: 'el-sub' }, shortPos(pos)));
      break;
    }
    case 'CTR':
      grp.append(sv('line', { x1: x, y1: top, x2: x, y2: bot, class: 'wire', stroke: cIn }));
      grp.append(sv('circle', { cx: x, cy: mid, r: 9, class: 'ct', stroke: cIn }));
      label(e.name, mid + 4, 'el-sub');
      break;
    case 'VTR': {
      grp.append(sv('line', { x1: x, y1: top, x2: x, y2: bot, class: 'wire', stroke: cIn }));
      const bx = x + 38;
      grp.append(sv('polyline', { points: `${x},${mid - 12} ${bx},${mid - 12} ${bx},${mid - 6}`, class: 'wire', stroke: cIn, fill: 'none' }));
      grp.append(sv('circle', { cx: x, cy: mid - 12, r: 2.5, fill: cIn }));
      grp.append(sv('circle', { cx: bx, cy: mid + 2, r: 8, class: 'ct', stroke: cIn }));
      grp.append(sv('circle', { cx: bx, cy: mid + 12, r: 8, class: 'ct', stroke: cIn }));
      grp.append(sv('text', { x: bx + 12, y: mid + 10, class: 'el-sub' }, e.name || 'VT'));
      break;
    }
    case 'LINE': case 'CAB': case 'LOAD': {
      const tip = y1 + dir * 30;
      grp.append(sv('line', { x1: x, y1, x2: x, y2: tip - dir * 8, class: 'wire', stroke: cIn }));
      grp.append(sv('polygon', { points: `${x - 7},${tip - dir * 9} ${x + 7},${tip - dir * 9} ${x},${tip + dir * 2}`, fill: cIn }));
      if (e.kind === 'CAB') grp.append(sv('circle', { cx: x, cy: tip + dir * 8, r: 4, class: 'ct', stroke: cIn }));
      if (e.name) label(e.name, tip, 'el-sub');
      break;
    }
    case 'GEN':
      grp.append(sv('line', { x1: x, y1, x2: x, y2: y1 + dir * 14, class: 'wire', stroke: cIn }));
      grp.append(sv('circle', { cx: x, cy: y1 + dir * 30, r: 15, class: 'ct', stroke: cIn }));
      grp.append(sv('text', { x, y: y1 + dir * 30 + 5, class: 'gen', 'text-anchor': 'middle' }, 'G'));
      break;
    case 'CAP':
      grp.append(sv('line', { x1: x, y1: top, x2: x, y2: mid - 4, class: 'wire', stroke: cIn }));
      grp.append(sv('line', { x1: x - 12, y1: mid - 4, x2: x + 12, y2: mid - 4, class: 'contact', stroke: cIn }));
      grp.append(sv('line', { x1: x - 12, y1: mid + 4, x2: x + 12, y2: mid + 4, class: 'contact', stroke: cIn }));
      label(e.name, mid + 4, 'el-sub');
      break;
    default:
      grp.append(sv('line', { x1: x, y1: top, x2: x, y2: bot, class: 'wire', stroke: cIn }));
      grp.append(sv('rect', { x: x - 9, y: mid - 9, width: 18, height: 18, class: 'ct', stroke: cIn }));
      label(e.name, mid + 4, 'el-sub');
  }
  if (invalid || (st && st.test)) {
    grp.append(sv('text', { x: x + 16, y: mid - 12, class: 'q-flag' }, invalid ? st.valid === 'invalid' ? 'INV' : 'Q?' : 'TEST'));
  }
  if (e.status && !st) grp.append(sv('text', { x: x + 16, y: mid - 12, class: 'q-flag muted' }, '…'));
  if (st && !st.ok) grp.append(sv('text', { x: x + 16, y: mid - 12, class: 'q-flag' }, 'ERR'));
  g.append(grp);
}
function drawBlade(grp, x, a, z, pos, sc) {
  grp.append(sv('circle', { cx: x, cy: z, r: 2.6, fill: sc }));
  const dy = a - z;
  if (pos === 'closed') grp.append(sv('line', { x1: x, y1: z, x2: x, y2: a, class: 'blade', stroke: sc }));
  else if (pos === 'open') grp.append(sv('line', { x1: x, y1: z, x2: x + 15, y2: z + dy * 0.82, class: 'blade', stroke: sc }));
  else if (pos === 'intermediate') grp.append(sv('line', { x1: x, y1: z, x2: x + 7, y2: z + dy * 0.95, class: 'blade blink', stroke: sc }));
  else grp.append(sv('line', { x1: x, y1: z, x2: x + 9, y2: z + dy * 0.9, class: 'blade dashed', stroke: sc }));
}
function shortPos(pos) { return { closed: 'tutup', open: 'buka', intermediate: 'transisi', bad: 'bad', unknown: '?', none: '' }[pos] ?? ''; }

// ---------------------------------------------------------------- control dialog
async function openSwitch(e, b) {
  const m = S.hmi;
  const conn = connFor(e.ied || b.ied, e.domain);
  m.dlg = { el: e, bay: b, conn, ctlModel: null, phase: 'idle', value: null, result: null, cmModel: '' };
  showSwitchDialog();
  if (e.control && conn) {
    const ln = e.control.split('$')[0];
    const r = await tryCall('Read', conn, e.domain, `${ln}$CF$Pos$ctlModel`);
    if (m.dlg && m.dlg.el === e) { m.dlg.ctlModel = r && r.ok ? Number(r.value.raw) : -1; showSwitchDialog(); }
  }
  hmiRefresh();
}
function dlgState() {
  const dl = S.hmi.dlg;
  if (!dl) return h('span');
  const st = stateOf(dl.el);
  const pos = st && st.ok ? st.pos : 'unknown';
  return h('div', { class: 'hmi-state' },
    h('span', { class: 'pos-chip', style: { background: posColor(pos) } }, POS_TEXT[pos] || (st && st.error) || 'belum terbaca'),
    st && st.quality ? badge('q: ' + st.quality, st.valid === 'good' ? 'ok' : 'warn') : null,
    st && st.time ? h('span', { class: 'mono muted' }, st.time) : null);
}
function showSwitchDialog() {
  const m = S.hmi, dl = m.dlg;
  if (!dl) return;
  const e = dl.el, c = m.ctl;
  const cm = dl.ctlModel;
  const sbo = cm === 2 || cm === 4;
  const canCtl = !!e.control && cm !== 0;
  const conn = S.conns.find((x) => x.id === dl.conn);
  const cmd = (v) => (v ? 'TUTUP' : 'BUKA');
  let actions;
  if (!e.control) actions = h('div', { class: 'callout' }, 'Elemen ini tidak terikat ke objek kontrol (CSWI). Isi referensi kontrol di mode Edit.');
  else if (cm === null) actions = h('div', { class: 'muted' }, 'Membaca ctlModel…');
  else if (cm === 0) actions = h('div', { class: 'callout' }, 'ctlModel = status-only: objek tidak dapat dikontrol.');
  else if (dl.phase === 'selected') {
    actions = h('div', { class: 'stack' },
      h('div', { class: 'sel-banner' }, `TERPILIH: ${cmd(dl.value)} ${e.name} — tekan EKSEKUSI untuk operate, atau BATAL.`),
      h('div', { class: 'ctl-big' },
        btn('✓ EKSEKUSI ' + cmd(dl.value), () => hmiControl('operate', dl.value), 'primary', { disabled: dl.pending }),
        btn('✕ BATAL', () => hmiControl('cancel', dl.value), '', { disabled: dl.pending })));
  } else if (dl.phase === 'confirm') {
    actions = h('div', { class: 'stack' },
      h('div', { class: 'sel-banner' }, `Konfirmasi: ${cmd(dl.value)} ${e.name} (direct operate)?`),
      h('div', { class: 'ctl-big' },
        btn('✓ Ya, ' + cmd(dl.value), () => hmiControl('direct', dl.value), 'primary', { disabled: dl.pending }),
        btn('Batal', () => { dl.phase = 'idle'; showSwitchDialog(); })));
  } else {
    const ask = (v) => {
      if (sbo) hmiControl(cm === 4 ? 'selectw' : 'select', v);
      else { dl.phase = 'confirm'; dl.value = v; showSwitchDialog(); }
    };
    actions = h('div', { class: 'stack' },
      h('div', { class: 'ctl-big' },
        btn((sbo ? 'Pilih ' : '') + 'BUKA (open)', () => ask(false), 'danger', { disabled: !canCtl || dl.pending }),
        btn((sbo ? 'Pilih ' : '') + 'TUTUP (close)', () => ask(true), 'ok', { disabled: !canCtl || dl.pending })),
      h('div', { class: 'muted' }, sbo ? 'Select-before-operate: pilih dulu, lalu eksekusi.' : 'Direct operate: perintah dikirim setelah konfirmasi.'));
  }
  const res = dl.result;
  openModal(h('div', { class: 'stack hmi-dlg' },
    h('div', { class: 'row' }, h('h3', { style: { margin: 0 } }, `${dl.bay.name} · ${e.name}`), badge(KIND_LABEL[e.kind] || e.kind, 'acc'), h('span', { class: 'spacer' }), btn('✕', closeSwitchDialog, 'sm')),
    e.desc ? h('div', { class: 'muted' }, e.desc) : null,
    h('div', { id: 'hmiDlgState' }, dlgState()),
    h('dl', { class: 'kv' },
      h('dt', null, 'Koneksi'), h('dd', null, conn ? `${conn.id} · ${conn.name}` : h('span', { class: 'hint' }, 'tidak ada koneksi')),
      h('dt', null, 'Status'), h('dd', { class: 'mono' }, e.status ? `${e.domain}/${e.status}` : '—'),
      h('dt', null, 'Kontrol'), h('dd', { class: 'mono' }, e.control ? `${e.domain}/${e.control}` : '—'),
      h('dt', null, 'ctlModel'), h('dd', null, cm === null ? '…' : (CTL_MODELS[cm] || '?'))),
    canCtl ? h('div', { class: 'row' },
      chk(c, 'interlock', 'Interlock-check'), chk(c, 'synchro', 'Synchro-check'), chk(c, 'test', 'Test'),
      h('label', { class: 'f', style: { minWidth: '170px' } }, 'orCat', sel(c, 'orCat', OR_CATS))) : null,
    actions,
    res ? h('div', { class: 'result-card ' + (res.ok ? 'ok' : 'err') },
      h('div', { class: 'big' }, res.ok ? '✓ ' + res.label : '✕ ' + res.label + ' ditolak: ' + (res.causeText || res.error || '')),
      h('div', { class: 'muted' }, `AddCause ${res.cause} (${res.causeText}) · ${res.ms} ms`),
      (res.steps || []).map((s) => h('div', { class: 'mono' }, '• ' + s))) : null,
    h('div', { class: 'callout' }, '⚠ Perintah ke perangkat nyata menggerakkan peralatan primer. Pastikan izin kerja / mode uji.')));
}
async function hmiControl(mode, value) {
  const m = S.hmi, dl = m.dlg, c = m.ctl, e = dl.el;
  dl.pending = true; dl.value = value;
  showSwitchDialog();
  const req = { connId: dl.conn, domain: e.domain, item: e.control, mode, valueKind: 'boolean', value: String(value),
    orCat: Number(c.orCat), orIdent: c.orIdent, ctlNum: Number(c.ctlNum), test: c.test, interlockCheck: c.interlock, synchroCheck: c.synchro };
  const res = await tryCall('Control', req);
  if (!S.hmi.dlg) return;
  dl.pending = false;
  const label = { selectw: 'Select', select: 'Select', operate: 'Eksekusi', direct: 'Operate', cancel: 'Batal' }[mode] + ' ' + (value ? 'TUTUP' : 'BUKA');
  dl.result = res ? { ...res, label } : { ok: false, label, error: 'gagal memanggil backend', steps: [] };
  hmiEvent(dl.bay.name, e.name, `${label} (${mode}${c.test ? ', test' : ''}) → ${res && res.ok ? 'OK' : 'DITOLAK ' + ((res && (res.causeText || res.error)) || '')}`, res && res.ok ? 'cmd' : 'alarm');
  if (mode === 'selectw' || mode === 'select') dl.phase = res && res.ok ? 'selected' : 'idle';
  else { dl.phase = 'idle'; c.ctlNum = (Number(c.ctlNum) + 1) % 256; }
  showSwitchDialog();
  scheduleHmiPoll(250);
}
// releaseSelection cancels a pending select when the dialog is closed
// without executing, so the IED does not stay selected until sboTimeout.
async function releaseSelection(dl) {
  if (!dl || dl.phase !== 'selected') return;
  const c = S.hmi.ctl;
  const res = await tryCall('Control', { connId: dl.conn, domain: dl.el.domain, item: dl.el.control, mode: 'cancel', valueKind: 'boolean', value: String(dl.value),
    orCat: Number(c.orCat), orIdent: c.orIdent, ctlNum: Number(c.ctlNum), test: c.test });
  hmiEvent(dl.bay.name, dl.el.name, 'Dialog ditutup → Cancel select ' + (res && res.ok ? 'OK' : 'gagal'), res && res.ok ? 'cmd' : 'alarm');
  hmiRefresh();
}
function closeSwitchDialog() {
  const dl = S.hmi.dlg;
  S.hmi.dlg = null;
  closeModal();
  releaseSelection(dl);
  hmiRefresh();
}
// dismissing the dialog by clicking the backdrop
$('#modal').addEventListener('click', (ev) => {
  if (ev.target.id === 'modal' && S.hmi.dlg) {
    const dl = S.hmi.dlg;
    S.hmi.dlg = null;
    releaseSelection(dl);
    hmiRefresh();
  }
});

// ---------------------------------------------------------------- diagram sources
function setDiagram(d, why) {
  const m = S.hmi;
  m.diagram = d;
  m.states = {};
  m.edit = false;
  saveHmi();
  hmiEvent('-', '-', why, 'info');
  render();
  scheduleHmiPoll(50);
}
async function hmiFromModel() {
  if (!S.active) return toast('Hubungkan ke IED dulu (menu Koneksi)', 'err');
  m_busy(true);
  const d = await tryCall('SLDAuto', S.active);
  m_busy(false);
  if (!d) return;
  if (!(d.levels[0] || {}).bays || !d.levels[0].bays.length) return toast('Tidak ditemukan XCBR / XSWI / CSWI pada model IED', 'err');
  const conn = S.conns.find((c) => c.id === S.active);
  d.levels[0].name = conn ? conn.name : 'Bus';
  setDiagram(d, 'Diagram dibuat dari model ' + (conn ? conn.name : S.active));
}
async function hmiFromSCL(path) {
  if (!path) { path = await tryCall('OpenSCLDialog'); if (!path) return; }
  const d = await tryCall('SLDFromSCL', path);
  if (!d) return;
  setDiagram(d, 'Diagram dari SCL: ' + (d.title || path));
}
async function hmiImport() {
  const t = await tryCall('OpenTextFile', 'Buka diagram HMI (JSON)');
  if (!t) return;
  try {
    const d = JSON.parse(t);
    if (!Array.isArray(d.levels)) throw new Error('format tidak dikenal (butuh "levels")');
    d.source = 'file';
    setDiagram(d, 'Diagram dimuat dari file');
  } catch (e) { toast('JSON tidak valid: ' + e.message, 'err'); }
}
function m_busy(v) { S.hmi.busy = v; render(); }

// ---------------------------------------------------------------- view
function statusLine() {
  const m = S.hmi;
  const n = Object.values(m.states);
  const bad = n.filter((s) => !s.ok || (s.valid && s.valid !== 'good')).length;
  return [
    h('span', { class: 'dot ' + (m.pollErr ? 'err' : m.lastPoll ? 'ok' : '') }),
    h('span', { class: 'muted' }, m.lastPoll ? `update ${m.lastPoll}` : 'menunggu data…'),
    h('span', { class: 'muted' }, `${n.length} titik`),
    bad ? badge(`${bad} invalid / error`, 'warn') : null,
    m.pollErr ? h('span', { class: 'hint' }, m.pollErr) : null,
  ];
}
function eventTable() {
  const ev = S.hmi.events;
  if (!ev.length) return h('div', { class: 'muted' }, 'Belum ada kejadian.');
  return h('table', { class: 'tbl compact' },
    h('tr', null, ['Waktu', 'Waktu IED', 'Bay', 'Elemen', 'Kejadian'].map((x) => h('th', null, x))),
    ev.slice(0, 200).map((x) => h('tr', { class: 'ev-' + x.kind },
      h('td', { class: 'mono' }, x.time), h('td', { class: 'mono muted' }, x.devTime), h('td', null, x.bay), h('td', { class: 'mono' }, x.elem), h('td', null, x.text))));
}
function legend() {
  const sw = (pos, txt) => h('span', { class: 'lg' }, h('i', { style: { background: posColor(pos) } }), txt);
  return h('div', { class: 'row legend' },
    sw('closed', 'Tertutup'), sw('open', 'Terbuka'), sw('intermediate', 'Transisi'), sw('bad', 'Bad state'), sw('unknown', 'Tidak terbaca'),
    h('span', { class: 'lg' }, h('i', { style: { background: 'var(--dead)' } }), 'Tidak bertegangan'),
    h('span', { class: 'lg' }, h('b', { class: 'qf' }, 'INV'), 'kualitas invalid'));
}
function bindingRow() {
  const m = S.hmi;
  const ieds = diagramIEDs(m.diagram);
  if (!ieds.length) return null;
  return h('div', { class: 'row' }, h('span', { class: 'muted' }, 'Koneksi per IED:'),
    ieds.map((ied) => h('label', { class: 'chk' }, h('b', { class: 'mono' }, ied),
      h('select', { onChange: (ev) => { m.binds[ied] = ev.target.value; saveHmi(); m.states = {}; scheduleHmiPoll(10); } },
        h('option', { value: '', selected: !m.binds[ied] }, `otomatis (${connFor(ied) || '—'})`),
        S.conns.map((c) => h('option', { value: c.id, selected: m.binds[ied] === c.id }, `${c.id} · ${c.name}`))))));
}

views.hmi = () => {
  const m = S.hmi;
  const d = m.diagram;
  const head = h('div', { class: 'view-head' },
    h('div', null, h('h2', null, 'HMI · Single Line Diagram'),
      h('p', { class: 'sub' }, 'Status PMT/PMS real-time, pengukuran, dan kontrol (SBO/direct) langsung dari diagram. Klik simbol switch untuk mengoperasikan.')),
    h('div', { class: 'row' },
      btn(m.busy ? 'Membuat…' : 'Buat dari model IED aktif', hmiFromModel, 'primary', { disabled: m.busy || !S.active }),
      btn('Dari file SCL (Substation)…', () => hmiFromSCL()),
      btn('Contoh GI 150/20 kV', () => hmiFromSCL('builtin-gi')),
      btn('Buka JSON…', hmiImport),
      d ? btn('Simpan JSON…', () => download('diagram-hmi.json', JSON.stringify(d, null, 2))) : null));
  if (!d) {
    return h('div', null, head, h('section', { class: 'card empty' },
      h('p', null, 'Belum ada diagram. Pilih sumber diagram:'),
      h('ul', { class: 'muted', style: { textAlign: 'left', display: 'inline-block' } },
        h('li', null, h('b', null, 'Model IED aktif'), ' — bay dibuat dari logical node XCBR / XSWI / CSWI / TCTR / TVTR / MMXU tiap LD.'),
        h('li', null, h('b', null, 'File SCL'), ' — dari bagian <Substation> (SSD / SCD): voltage level, bay, peralatan, trafo, beserta LNode-nya.'),
        h('li', null, h('b', null, 'Contoh GI'), ' — gardu induk 150/20 kV 6 bay; jalankan simulator dengan contoh yang sama untuk mencoba.')),
      h('div', { class: 'row', style: { justifyContent: 'center' } },
        btn('▶ Coba cepat: simulator GI + HMI', hmiQuickDemo, 'primary big'))));
  }
  const tools = h('div', { class: 'row' },
    h('b', null, d.title || 'Diagram'), badge(d.source || '', 'acc'),
    h('span', { class: 'spacer' }),
    h('label', { class: 'chk' }, 'Polling', sel(m, 'pollMs', [[0, 'stop'], [500, '0.5 s'], [1000, '1 s'], [2000, '2 s'], [5000, '5 s']], () => { saveHmi(); scheduleHmiPoll(10); })),
    h('label', { class: 'chk' }, 'Warna', sel(m, 'colors', [['red-closed', 'merah = tutup'], ['green-closed', 'hijau = tutup']], () => { saveHmi(); hmiRefresh(); })),
    btn('−', () => { m.zoom = Math.max(0.5, m.zoom - 0.1); hmiRefresh(); }, 'sm'),
    btn('+', () => { m.zoom = Math.min(2, m.zoom + 0.1); hmiRefresh(); }, 'sm'),
    btn(m.edit ? 'Selesai edit' : 'Edit binding', () => { m.edit = !m.edit; render(); }, m.edit ? 'sm primary' : 'sm'),
    btn('Hapus diagram', () => { if (confirm('Hapus diagram HMI?')) { m.diagram = null; saveHmi(); render(); } }, 'sm danger'));
  return h('div', null, head,
    h('section', { class: 'card flush' },
      h('div', { class: 'card-head' }, tools),
      h('div', { class: 'card-body stack' },
        h('div', { class: 'row', id: 'hmiStatus' }, statusLine()),
        bindingRow(),
        h('div', { class: 'sld-wrap', id: 'sldBox' }, drawSLD()),
        legend())),
    m.edit ? editor() : null,
    card('Daftar kejadian (event / alarm)', h('div', { class: 'tbl-wrap', id: 'hmiEvents', style: { maxHeight: '260px' } }, eventTable()),
      [btn('Ekspor CSV', () => download('hmi-events.csv', 'waktu,waktu_ied,bay,elemen,jenis,kejadian\n' + m.events.map((x) => [x.time, x.devTime, x.bay, x.elem, x.kind, x.text].map(csvEscape).join(',')).join('\n')), 'sm'),
        btn('Bersihkan', () => { m.events = []; hmiRefresh(); }, 'sm')]));
};

async function hmiQuickDemo() {
  const port = 10150 + Math.floor(Math.random() * 50);
  let si;
  try { si = await call('StartSimulator', { path: 'builtin-gi', ied: 'RTU1', bind: '127.0.0.1', port, gooseMode: 'none', drift: true }); } catch { return; }
  await refreshSims();
  let info;
  try { info = await call('Connect', { name: 'RTU1', host: '127.0.0.1', port, fullStack: true, timeoutMs: 3000 }); } catch { return; }
  S.active = info.id;
  await refreshConns();
  const d = await tryCall('SLDFromSCL', 'builtin-gi');
  if (d) setDiagram(d, `Demo: simulator ${si.id} (port ${port}) + diagram GI`);
}

// ---------------------------------------------------------------- binding editor
function editor() {
  const d = S.hmi.diagram;
  const changed = () => { saveHmi(); S.hmi.states = {}; hmiRefresh(); scheduleHmiPoll(50); };
  const kinds = Object.keys(KIND_LABEL).map((k) => [k, `${k} · ${KIND_LABEL[k]}`]);
  const rows = [];
  (d.levels || []).forEach((l, li) => {
    rows.push(h('tr', { class: 'grp' }, h('td', { colspan: 7 },
      h('div', { class: 'row' }, h('b', null, 'Level'), inp(l, 'name', { onChange: changed }), h('span', { class: 'muted' }, 'kV'), inp(l, 'kv', { type: 'number', onChange: changed, style: { width: '80px' } }),
        h('span', { class: 'spacer' }),
        btn('+ Bay', () => { l.bays.push({ name: 'BAY' + (l.bays.length + 1), elements: [{ id: 'n' + Date.now(), kind: 'CBR', name: 'QA1' }, { id: 'n' + Date.now() + 1, kind: 'LINE', name: '' }] }); changed(); render(); }, 'sm'),
        btn('Hapus level', () => { d.levels.splice(li, 1); changed(); render(); }, 'sm danger')))));
    (l.bays || []).forEach((b, bi) => {
      rows.push(h('tr', { class: 'grp2' }, h('td', { colspan: 7 },
        h('div', { class: 'row' }, h('span', { class: 'muted' }, 'Bay'), inp(b, 'name', { onChange: changed }), inp(b, 'desc', { placeholder: 'deskripsi', onChange: changed }),
          h('span', { class: 'muted' }, 'IED'), inp(b, 'ied', { onChange: changed, style: { width: '110px' } }),
          chk(b, 'up', 'arah ke atas (incomer)', changed),
          h('span', { class: 'spacer' }),
          btn('◀', () => { if (bi > 0) { [l.bays[bi - 1], l.bays[bi]] = [l.bays[bi], l.bays[bi - 1]]; changed(); render(); } }, 'sm'),
          btn('▶', () => { if (bi < l.bays.length - 1) { [l.bays[bi + 1], l.bays[bi]] = [l.bays[bi], l.bays[bi + 1]]; changed(); render(); } }, 'sm'),
          btn('+ Elemen', () => { b.elements.push({ id: 'n' + Date.now(), kind: 'DIS', name: 'Q' + (b.elements.length + 1), domain: (b.elements[0] || {}).domain || '' }); changed(); render(); }, 'sm'),
          btn('Hapus bay', () => { l.bays.splice(bi, 1); changed(); render(); }, 'sm danger')))));
      (b.elements || []).forEach((e, ei) => {
        rows.push(h('tr', null,
          h('td', null, sel(e, 'kind', kinds, changed)),
          h('td', null, inp(e, 'name', { onChange: changed, style: { width: '80px' } })),
          h('td', null, inp(e, 'domain', { placeholder: 'IEDLD', onChange: changed })),
          h('td', null, inp(e, 'status', { placeholder: 'XCBR1$ST$Pos', onChange: changed })),
          h('td', null, inp(e, 'control', { placeholder: 'CSWI1$CO$Pos', onChange: changed })),
          h('td', null, inp(e, 'ied', { placeholder: '(ikut bay)', onChange: changed, style: { width: '90px' } })),
          h('td', { class: 'nowrap' },
            btn('↑', () => { if (ei > 0) { [b.elements[ei - 1], b.elements[ei]] = [b.elements[ei], b.elements[ei - 1]]; changed(); render(); } }, 'sm'),
            btn('↓', () => { if (ei < b.elements.length - 1) { [b.elements[ei + 1], b.elements[ei]] = [b.elements[ei], b.elements[ei + 1]]; changed(); render(); } }, 'sm'),
            btn('✕', () => { b.elements.splice(ei, 1); changed(); render(); }, 'sm danger'))));
      });
      if ((b.meas || []).length) rows.push(h('tr', null, h('td', { colspan: 7, class: 'muted mono' }, 'Pengukuran: ' + b.meas.map((x) => `${x.label}=${x.domain}/${x.item}`).join(' · '))));
    });
  });
  return card('Edit diagram & binding', h('div', { class: 'stack' },
    h('div', { class: 'muted' }, 'Ubah urutan dan referensi MMS tiap elemen (dari busbar ke ujung bay). Status: DO posisi (XCBR/XSWI…$ST$Pos), Kontrol: DO kontrol (CSWI…$CO$Pos). Perubahan langsung dipakai dan disimpan.'),
    h('div', { class: 'tbl-wrap', style: { maxHeight: '520px' } }, h('table', { class: 'tbl compact hmi-edit' },
      h('tr', null, ['Jenis', 'Nama', 'Domain (LD)', 'Status', 'Kontrol', 'IED', ''].map((x) => h('th', null, x))), rows)),
    h('div', { class: 'row' }, btn('+ Voltage level', () => { d.levels.push({ name: 'Level ' + (d.levels.length + 1), kv: 20, bays: [] }); changed(); render(); }, 'sm'))));
}

// the poll loop runs continuously and only reads while the HMI view is open
scheduleHmiPoll(500);
