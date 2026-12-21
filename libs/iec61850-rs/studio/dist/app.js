'use strict';
/* IEC 61850 Studio — frontend (vanilla JS, no build step).
   Backend methods: window.go.main.App.*, events: window.runtime.EventsOn.
   Both are provided by tauri-bridge.js, which maps them onto Tauri's IPC. */

const api = () => window.go.main.App;
const onEvent = (name, fn) => window.runtime.EventsOn(name, fn);

// ---------------------------------------------------------------- state
const S = {
  view: 'connections',
  conns: [],
  active: '',
  models: {},            // connId -> ServerModel
  expanded: new Set(),   // tree node keys
  filter: '',
  sel: null,             // {domain, item, kind}
  detail: null,
  watch: [],             // {domain,item,value,time,err,changed}
  pollMs: 1000,
  reports: [],
  reportPaused: false,
  reportSel: null,
  rcbSel: null,
  rcbAttrs: null,
  ctl: { domain: '', item: '', mode: 'sbow', valueKind: 'boolean', value: 'true', orCat: 3, orIdent: 'IEC61850-Studio',
         ctlNum: 1, autoNum: true, test: false, interlockCheck: false, synchroCheck: false, ctlModel: -1 },
  ctlResult: null,
  ctlStatus: null,
  ctlHistory: [],
  logs: [],
  logFilter: { level: '', source: '', text: '' },
  sims: [],
  simSel: '',
  simModel: null,
  simExpanded: new Set(),
  simEdit: null,
  sclInfo: null,
  simForm: { path: 'builtin', ied: '', bind: '0.0.0.0', port: 102, gooseMode: 'udp', gooseIface: '', udpGroup: '239.192.0.1:8102', drift: true },
  goose: { on: false, mode: 'raw', iface: '', group: '239.192.0.1:8102', streams: [], open: new Set(), tab: 'monitor' },
  gpub: { mode: 'raw', iface: '', group: '239.192.0.1:8102', goCbRef: 'TESTIED1LD0/LLN0$GO$gcbTest', goId: 'TEST_GOOSE',
          dataSet: 'TESTIED1LD0/LLN0$dsTest', appId: '0x1000', dstMac: '01-0C-CD-01-00-01', vlanId: 0, vlanPrio: 4,
          confRev: 1, test: false, minTimeMs: 4, maxTimeMs: 1000,
          entries: [{ kind: 'boolean', value: 'false' }, { kind: 'quality', value: 'good' }], running: false, state: [-1, -1] },
  ifaces: [],
  profiles: [],
  form: { name: '', host: '', port: 102, fullStack: true, timeoutMs: 5000, tls: false, caFile: '', certFile: '', keyFile: '',
          serverName: '', skipVerify: false, autoDiscover: true },
  plan: { name: 'Uji Fungsional IED', device: '', stopOnFail: false, repeat: 1, steps: [] },
  testRunning: false,
  testResults: [],
  testReport: null,
};

// ---------------------------------------------------------------- helpers
function h(tag, props, ...kids) {
  const el = document.createElement(tag);
  if (props) {
    for (const [k, v] of Object.entries(props)) {
      if (v === undefined || v === null || v === false) continue;
      if (k === 'class') el.className = v;
      else if (k === 'style' && typeof v === 'object') Object.assign(el.style, v);
      else if (k.startsWith('on') && typeof v === 'function') el.addEventListener(k.slice(2).toLowerCase(), v);
      else if (k === 'value') el.value = v;
      else if (k === 'checked') el.checked = !!v;
      else if (k === 'html') el.innerHTML = v; // only used with static markup
      else el.setAttribute(k, v === true ? '' : v);
    }
  }
  for (const kid of kids.flat(Infinity)) {
    if (kid === null || kid === undefined || kid === false) continue;
    el.append(kid instanceof Node ? kid : document.createTextNode(String(kid)));
  }
  return el;
}
const $ = (s) => document.querySelector(s);

function toast(msg, kind = '') {
  const t = h('div', { class: 'toast ' + kind }, msg);
  $('#toasts').append(t);
  setTimeout(() => t.remove(), kind === 'err' ? 7000 : 3500);
}

async function call(name, ...args) {
  try {
    return await api()[name](...args);
  } catch (e) {
    toast(String(e && e.message ? e.message : e), 'err');
    throw e;
  }
}
async function tryCall(name, ...args) {
  try { return await call(name, ...args); } catch { return undefined; }
}

function field(label, input, cls) { return h('label', { class: 'f ' + (cls || '') }, label, input); }
function inp(obj, key, attrs = {}) {
  const type = attrs.type || (typeof obj[key] === 'number' ? 'number' : 'text');
  return h('input', { ...attrs, type, value: obj[key] ?? '', onInput: (e) => {
    obj[key] = type === 'number' ? Number(e.target.value) : e.target.value;
    attrs.onChange && attrs.onChange(e);
  } });
}
function chk(obj, key, label, onChange) {
  return h('label', { class: 'chk' }, h('input', { type: 'checkbox', checked: obj[key], onChange: (e) => {
    obj[key] = e.target.checked; onChange && onChange(e);
  } }), label);
}
function sel(obj, key, options, onChange) {
  const s = h('select', { onChange: (e) => { obj[key] = isNaN(Number(e.target.value)) || e.target.value === '' || typeof obj[key] === 'string' ? e.target.value : Number(e.target.value); onChange && onChange(e); } },
    options.map((o) => {
      const [v, l] = Array.isArray(o) ? o : [o, o];
      return h('option', { value: v, selected: String(obj[key]) === String(v) }, l);
    }));
  return s;
}
function btn(label, onClick, cls = '', attrs = {}) {
  return h('button', { class: 'btn ' + cls, onClick, ...attrs }, label);
}
function card(title, body, actions) {
  return h('section', { class: 'card flush' },
    h('div', { class: 'card-head' }, h('h3', null, title), actions ? h('div', { class: 'row' }, actions) : null),
    h('div', { class: 'card-body' }, body));
}
function badge(text, cls = '') { return h('span', { class: 'badge ' + cls }, text); }
// hintsOf collects the semantic hints (Dbpos, quality, ctlModel…) of a value tree.
function hintsOf(v) {
  if (!v) return '';
  if (v.hint) return v.hint;
  if (!v.children) return '';
  return v.children.map(hintsOf).filter(Boolean).join(' · ');
}
function valText(v) { return v ? (v.text + (v.hint ? '  · ' + v.hint : '')) : ''; }
function now() { return new Date().toLocaleTimeString('id-ID', { hour12: false }) + '.' + String(new Date().getMilliseconds()).padStart(3, '0'); }
function download(name, content) { return tryCall('SaveTextFile', name, content); }
function csvEscape(s) { s = String(s ?? ''); return /[",\n]/.test(s) ? '"' + s.replace(/"/g, '""') + '"' : s; }

const OR_CATS = [[0, '0 not-supported'], [1, '1 bay-control'], [2, '2 station-control'], [3, '3 remote-control'],
  [4, '4 automatic-bay'], [5, '5 automatic-station'], [6, '6 automatic-remote'], [7, '7 maintenance'], [8, '8 process']];
const CTL_MODELS = { '-1': '?', 0: 'status-only', 1: 'direct-normal', 2: 'sbo-normal', 3: 'direct-enhanced', 4: 'sbo-enhanced' };
const VALUE_KINDS = ['boolean', 'integer', 'unsigned', 'float', 'double', 'visible-string', 'octet-string', 'bit-string', 'utc-time'];

// ---------------------------------------------------------------- routing
const views = {};
function show(view) {
  S.view = view;
  document.querySelectorAll('#nav button').forEach((b) => b.classList.toggle('active', b.dataset.view === view));
  render();
}
function render() {
  const main = $('#main');
  const scroll = main.scrollTop;
  main.replaceChildren(views[S.view]());
  main.scrollTop = scroll;
}
function rerenderIf(view) { if (S.view === view) render(); }

function activeModel() { return S.models[S.active]; }
function needConn() {
  return h('div', { class: 'card empty' },
    h('p', null, 'Belum ada koneksi aktif ke IED / RTU.'),
    btn('Buka halaman Koneksi', () => show('connections'), 'primary'));
}
function needModel() {
  return h('div', { class: 'card empty' },
    h('p', null, 'Model perangkat belum di-discover.'),
    btn('Discover model sekarang', discover, 'primary'));
}

// ---------------------------------------------------------------- connections
async function refreshConns() {
  S.conns = (await tryCall('ListConnections')) || [];
  if (S.active && !S.conns.find((c) => c.id === S.active)) S.active = '';
  if (!S.active && S.conns.length) S.active = S.conns[0].id;
  updateTopbar();
}

function updateTopbar() {
  const selEl = $('#activeConn');
  selEl.replaceChildren(h('option', { value: '' }, S.conns.length ? '— pilih koneksi —' : '— belum terhubung —'),
    ...S.conns.map((c) => h('option', { value: c.id, selected: c.id === S.active }, `${c.id} · ${c.name} (${c.addr})${c.alive ? '' : ' ✕'}`)));
  const pc = $('#pillConn'); pc.textContent = 'MMS ' + S.conns.length; pc.classList.toggle('on', S.conns.length > 0);
  const ps = $('#pillSim'); ps.textContent = 'SIM ' + S.sims.length; ps.classList.toggle('on', S.sims.length > 0);
  const pg = $('#pillGoose'); pg.textContent = 'GOOSE ' + (S.goose.on ? S.goose.streams.length + ' stream' : 'off'); pg.classList.toggle('on', S.goose.on);
}

async function connect() {
  const f = S.form;
  if (!f.host) return toast('Isi alamat IP / host perangkat', 'err');
  const btnEl = $('#btnConnect'); if (btnEl) { btnEl.disabled = true; btnEl.textContent = 'Menghubungkan…'; }
  try {
    const info = await call('Connect', { ...f, port: Number(f.port), timeoutMs: Number(f.timeoutMs) });
    S.active = info.id;
    await refreshConns();
    toast(`Terhubung ke ${info.name}`, 'ok');
    if (f.autoDiscover) { show('browser'); await discover(); } else render();
  } catch { render(); }
}

async function disconnect(id) {
  await tryCall('Disconnect', id);
  delete S.models[id];
  await refreshConns();
  render();
}

async function saveProfile() {
  const f = { ...S.form };
  if (!f.host) return toast('Isi host terlebih dulu', 'err');
  f.name = f.name || `${f.host}:${f.port}`;
  S.profiles = S.profiles.filter((p) => p.name !== f.name).concat([f]);
  await tryCall('SaveProfiles', S.profiles);
  toast('Profil disimpan', 'ok');
  render();
}

async function importFromSCL() {
  const path = await tryCall('OpenSCLDialog');
  if (!path) return;
  const info = await tryCall('InspectSCL', path);
  if (!info) return;
  openModal(h('div', null,
    h('h3', null, 'IED dalam ' + info.file),
    h('p', { class: 'muted' }, 'Pilih IED untuk mengisi form koneksi (alamat IP dari bagian Communication).'),
    h('table', { class: 'tbl' }, h('tr', null, h('th', null, 'IED'), h('th', null, 'Vendor / tipe'), h('th', null, 'IP'), h('th', null, 'LD'), h('th', null, '')),
      info.ieds.map((i) => h('tr', null, h('td', { class: 'mono' }, i.name), h('td', null, [i.manufacturer, i.type].filter(Boolean).join(' · ')),
        h('td', { class: 'mono' }, i.ip || '-'), h('td', null, i.lds.length),
        h('td', null, btn('Pakai', () => { S.form.name = i.name; if (i.ip) S.form.host = i.ip; closeModal(); render(); }, 'sm primary'))))),
    h('div', { class: 'row end', style: { marginTop: '12px' } }, btn('Tutup', closeModal))));
}

views.connections = () => {
  const f = S.form;
  const tlsFields = f.tls ? h('div', { class: 'fgrid', style: { marginTop: '10px' } },
    field('CA (PEM)', inp(f, 'caFile', { placeholder: '/path/ca.pem' }), 'span2'),
    field('Sertifikat klien (PEM)', inp(f, 'certFile', { placeholder: 'opsional' })),
    field('Private key (PEM)', inp(f, 'keyFile', { placeholder: 'opsional' })),
    field('Server name (SNI)', inp(f, 'serverName', { placeholder: 'default: host' })),
    h('div', { class: 'row', style: { alignSelf: 'end' } }, chk(f, 'skipVerify', 'Lewati verifikasi sertifikat'))) : null;

  const form = h('div', { class: 'stack' },
    h('div', { class: 'fgrid' },
      field('Nama perangkat', inp(f, 'name', { placeholder: 'mis. BCU Bay 1' }), 'span2'),
      field('Alamat IP / host', inp(f, 'host', { placeholder: '192.168.1.10', onKeydown: (e) => e.key === 'Enter' && connect() })),
      field('Port MMS', inp(f, 'port', { type: 'number', min: 1, max: 65535 })),
      field('Stack', sel(f, 'fullStack', [['true', 'Full OSI (Session+Presentation+ACSE)'], ['false', 'Compact (COTP+MMS)']], (e) => { f.fullStack = e.target.value === 'true'; })),
      field('Timeout (ms)', inp(f, 'timeoutMs', { type: 'number', min: 500, step: 500 }))),
    h('div', { class: 'row' },
      chk(f, 'tls', 'Gunakan TLS (IEC 62351-4)', render),
      chk(f, 'autoDiscover', 'Discover model otomatis setelah terhubung')),
    tlsFields,
    h('div', { class: 'row' },
      btn('Hubungkan', connect, 'primary big', { id: 'btnConnect' }),
      btn('Simpan profil', saveProfile),
      btn('Impor dari file SCL…', importFromSCL),
      h('span', { class: 'spacer' }),
      btn('Hubungkan ke simulator lokal', () => { Object.assign(f, { name: 'Simulator lokal', host: '127.0.0.1', port: 102, fullStack: true }); connect(); }, 'sm')));

  const connTable = S.conns.length ? h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
    h('tr', null, ['', 'ID', 'Perangkat', 'Alamat', 'Stack', 'Sejak', 'Req', 'Err', 'Report', ''].map((x) => h('th', null, x))),
    S.conns.map((c) => h('tr', { class: c.id === S.active ? 'sel' : '' },
      h('td', null, h('span', { class: 'dot ' + (c.alive ? 'ok' : 'err') })),
      h('td', { class: 'mono' }, c.id), h('td', null, c.name), h('td', { class: 'mono' }, c.addr),
      h('td', null, badge(c.fullStack ? 'OSI' : 'compact'), c.tls ? [' ', badge('TLS', 'ok')] : null),
      h('td', { class: 'mono' }, c.connectedAt), h('td', { class: 'num' }, c.requests), h('td', { class: 'num' }, c.errors),
      h('td', { class: 'num' }, c.reports),
      h('td', null, h('div', { class: 'row' },
        btn('Pilih', () => { S.active = c.id; updateTopbar(); render(); }, 'sm'),
        btn('Browse', () => { S.active = c.id; updateTopbar(); show('browser'); if (!S.models[c.id]) discover(); }, 'sm'),
        btn('Putus', () => disconnect(c.id), 'sm danger'))))))) :
    h('div', { class: 'empty' }, 'Belum ada koneksi terbuka.');

  const profiles = S.profiles.length ? h('table', { class: 'tbl compact' },
    S.profiles.map((p) => h('tr', null,
      h('td', null, h('b', null, p.name)), h('td', { class: 'mono' }, `${p.host}:${p.port}`),
      h('td', null, badge(p.fullStack ? 'OSI' : 'compact'), p.tls ? badge('TLS', 'ok') : null),
      h('td', null, h('div', { class: 'row end' },
        btn('Muat', () => { S.form = { ...S.form, ...p }; render(); }, 'sm'),
        btn('Hubungkan', () => { S.form = { ...S.form, ...p }; connect(); }, 'sm primary'),
        btn('✕', async () => { S.profiles = S.profiles.filter((x) => x !== p); await tryCall('SaveProfiles', S.profiles); render(); }, 'sm danger')))))) :
    h('div', { class: 'muted' }, 'Belum ada profil. Isi form lalu klik "Simpan profil".');

  return h('div', null,
    h('div', { class: 'view-head' }, h('div', null, h('h2', null, 'Koneksi ke IED / RTU'),
      h('p', { class: 'sub' }, 'Hubungkan ke perangkat IEC 61850 yang ada (MMS, port 102). Beberapa koneksi dapat dibuka bersamaan.'))),
    h('div', { class: 'grid cols-2' },
      card('Perangkat baru', form),
      h('div', { class: 'stack' },
        card('Profil tersimpan', profiles),
        h('div', { class: 'callout' }, h('b', null, 'Tips interoperabilitas: '),
          'IED komersial (ABB, Siemens, SEL, GE, Schneider, dll.) hampir selalu memerlukan ', h('b', null, 'Full OSI stack'),
          '. Pastikan firewall mengizinkan TCP 102 dan IED tidak membatasi jumlah klien MMS.'))),
    h('div', { style: { marginTop: '14px' } }, card('Koneksi terbuka', h('div', { id: 'connTable' }, connTable))));
};

// ---------------------------------------------------------------- browser
async function discover() {
  if (!S.active) return toast('Tidak ada koneksi aktif', 'err');
  const id = S.active;
  S.models[id] = { loading: true };
  rerenderIf('browser');
  try {
    const m = await call('Discover', id);
    S.models[id] = m;
    for (const d of m.domains) S.expanded.add(id + '|' + d.name);
    toast(`Discovery: ${m.domains.length} LD, ${m.total} variabel (${m.ms} ms)`, 'ok');
  } catch { delete S.models[id]; }
  render();
}

// Build a trie of MMS names per domain (cached on the model object).
function domainTree(dm) {
  if (dm._tree) return dm._tree;
  const root = { name: dm.name, item: '', kids: new Map() };
  for (const it of dm.items || []) {
    const parts = it.split('$');
    let n = root;
    let path = '';
    for (const p of parts) {
      path = path ? path + '$' + p : p;
      if (!n.kids.has(p)) n.kids.set(p, { name: p, item: path, kids: new Map() });
      n = n.kids.get(p);
    }
  }
  dm._tree = root;
  return root;
}

const FC_NAMES = { ST: 'status', MX: 'measurand', CO: 'control', CF: 'configuration', DC: 'description', SP: 'setpoint',
  SV: 'substitution', SG: 'setting group', SE: 'setting edit', BR: 'buffered report', RP: 'unbuffered report', LG: 'log',
  GO: 'GOOSE', MS: 'SV ctrl', US: 'USV ctrl', EX: 'ext. def', SR: 'service tracking' };

function treeNode(connId, domain, n, depth) {
  const key = connId + '|' + domain + '|' + n.item;
  const open = S.expanded.has(key);
  const hasKids = n.kids.size > 0;
  const selected = S.sel && S.sel.domain === domain && S.sel.item === n.item && S.sel.kind === 'var';
  const tags = [];
  if (depth === 1 && n.name.length === 2 && FC_NAMES[n.name]) tags.push(h('span', { class: 'tag fc', title: FC_NAMES[n.name] }, n.name));
  const parts = n.item.split('$');
  if (parts.length === 3 && (parts[1] === 'BR' || parts[1] === 'RP')) tags.push(h('span', { class: 'tag' }, 'RCB'));
  if (parts.length === 3 && parts[1] === 'CO') tags.push(h('span', { class: 'tag' }, 'ctl'));
  const label = depth === 1 && n.name.length === 2 && FC_NAMES[n.name] ? null : n.name;
  const row = h('div', { class: 'node' + (selected ? ' sel' : ''), onClick: () => {
    if (hasKids) { open ? S.expanded.delete(key) : S.expanded.add(key); }
    selectVar(domain, n.item);
  } }, h('span', { class: 'tw' }, hasKids ? (open ? '▾' : '▸') : '·'), label, tags);
  if (!open || !hasKids) return row;
  return h('div', null, row, h('div', { class: 'kids' }, [...n.kids.values()].map((k) => treeNode(connId, domain, k, depth + 1))));
}

function renderTree(m) {
  const id = S.active;
  const q = S.filter.trim().toLowerCase();
  if (q.length >= 2) {
    const hits = [];
    for (const d of m.domains) for (const it of d.items || []) {
      if ((d.name + '/' + it).toLowerCase().includes(q)) { hits.push([d.name, it]); if (hits.length >= 500) break; }
    }
    return h('div', { class: 'tree' }, hits.length ? hits.map(([d, it]) => h('div', {
      class: 'node' + (S.sel && S.sel.domain === d && S.sel.item === it ? ' sel' : ''), onClick: () => selectVar(d, it) },
    h('span', { class: 'tw' }, '·'), h('span', { class: 'muted' }, d + '/'), it)) : h('div', { class: 'empty' }, 'Tidak ada yang cocok'),
    hits.length >= 500 ? h('div', { class: 'muted' }, 'Menampilkan 500 hasil pertama…') : null);
  }
  return h('div', { class: 'tree' }, m.domains.map((d) => {
    const key = id + '|' + d.name;
    const open = S.expanded.has(key);
    const t = domainTree(d);
    const dsKey = key + '|#ds';
    const dsOpen = S.expanded.has(dsKey);
    return h('div', null,
      h('div', { class: 'node' + (S.sel && S.sel.kind === 'ld' && S.sel.domain === d.name ? ' sel' : ''), onClick: () => {
        open ? S.expanded.delete(key) : S.expanded.add(key); S.sel = { kind: 'ld', domain: d.name }; S.detail = null; render();
      } }, h('span', { class: 'tw' }, open ? '▾' : '▸'), h('span', { class: 'tag ld' }, 'LD'), h('b', null, d.name),
      h('span', { class: 'muted' }, ` ${d.items ? d.items.length : 0}`), d.error ? h('span', { class: 'hint' }, ' ⚠') : null),
      open ? h('div', { class: 'kids' },
        d.dataSets && d.dataSets.length ? h('div', null,
          h('div', { class: 'node', onClick: () => { dsOpen ? S.expanded.delete(dsKey) : S.expanded.add(dsKey); render(); } },
            h('span', { class: 'tw' }, dsOpen ? '▾' : '▸'), h('span', { class: 'tag' }, 'DataSet'), h('span', { class: 'muted' }, d.dataSets.length)),
          dsOpen ? h('div', { class: 'kids' }, d.dataSets.map((ds) => h('div', {
            class: 'node' + (S.sel && S.sel.kind === 'ds' && S.sel.item === ds && S.sel.domain === d.name ? ' sel' : ''),
            onClick: () => selectDataSet(d.name, ds) }, h('span', { class: 'tw' }, '·'), ds))) : null) : null,
        [...t.kids.values()].map((k) => treeNode(id, d.name, k, 0))) : null);
  }));
}

async function selectVar(domain, item) {
  if (item.split('$').length < 3) { // LN or LN$FC: summarise, reading these can be huge on real IEDs
    S.sel = { kind: 'var', domain, item };
    S.detail = { summary: true };
    render();
    return;
  }
  S.sel = { kind: 'var', domain, item };
  S.detail = { loading: true };
  render();
  const d = await tryCall('ReadDetail', S.active, domain, item);
  if (!S.sel || S.sel.item !== item || S.sel.domain !== domain) return;
  S.detail = d || { error: 'Gagal membaca' };
  if (d) S.detail.wKind = d.writeKind || guessKind(d.value);
  rerenderIf('browser');
}
async function selectDataSet(domain, ds) {
  S.sel = { kind: 'ds', domain, item: ds };
  S.detail = { loading: true };
  render();
  const members = await tryCall('DataSetDirectory', S.active, domain, ds);
  S.detail = { members: members || [], error: members ? '' : 'Tidak dapat membaca direktori dataset' };
  rerenderIf('browser');
}
function guessKind(v) {
  if (!v) return 'visible-string';
  return { boolean: 'boolean', integer: 'integer', unsigned: 'unsigned', float: 'float', 'bit-string': 'bit-string',
    'octet-string': 'octet-string', 'utc-time': 'utc-time' }[v.kind] || 'visible-string';
}

function vtree(v, name, depth = 0) {
  if (!v) return null;
  const rows = [];
  const indent = '  '.repeat(depth);
  const label = indent + (v.name || name || '');
  if (v.children && v.children.length) {
    rows.push(h('div', { class: 'vr' }, h('span', { class: 'vn' }, label), h('span', { class: 'vk' }, v.type || v.kind), h('span', { class: 'vv muted' }, '')));
    v.children.forEach((c, i) => rows.push(...vtree(c, c.name || `[${i}]`, depth + 1)));
  } else {
    rows.push(h('div', { class: 'vr' }, h('span', { class: 'vn', title: label.trim() }, label), h('span', { class: 'vk' }, v.type || v.kind),
      h('span', { class: 'vv' }, v.text, v.hint ? h('span', { class: 'hint' }, '  ' + v.hint) : null)));
  }
  return rows;
}

function detailPanel() {
  const s = S.sel;
  if (!s) return h('div', { class: 'empty' }, 'Pilih node di pohon model untuk membaca nilainya.');
  const d = S.detail || {};
  if (s.kind === 'ld') {
    const dm = activeModel().domains.find((x) => x.name === s.domain) || {};
    return h('div', { class: 'stack' },
      h('dl', { class: 'kv' }, h('dt', null, 'Logical Device'), h('dd', null, s.domain),
        h('dt', null, 'Variabel'), h('dd', null, (dm.items || []).length),
        h('dt', null, 'DataSet'), h('dd', null, (dm.dataSets || []).join(', ') || '-'),
        h('dt', null, 'RCB'), h('dd', null, (dm.rcbs || []).join(', ') || '-'),
        h('dt', null, 'Objek kontrol'), h('dd', null, (dm.controls || []).map((c) => `${c} [${CTL_MODELS[dm.ctlModels?.[c] ?? -1]}]`).join(', ') || '-'),
        dm.error ? [h('dt', null, 'Error'), h('dd', { class: 'hint' }, dm.error)] : null));
  }
  if (s.kind === 'ds') {
    if (d.loading) return h('div', { class: 'muted' }, 'Membaca direktori dataset…');
    return h('div', { class: 'stack' },
      h('div', { class: 'mono' }, s.domain + '/' + s.item),
      d.error ? h('div', { class: 'hint' }, d.error) : null,
      h('table', { class: 'tbl compact' }, h('tr', null, h('th', null, '#'), h('th', null, 'Member (FCDA)'), h('th', null, '')),
        (d.members || []).map((m, i) => {
          const [dom, it] = m.split('/');
          return h('tr', null, h('td', { class: 'num' }, i), h('td', { class: 'mono' }, m),
            h('td', null, h('div', { class: 'row end' }, btn('Baca', () => selectVar(dom, it), 'sm'), btn('+ Watch', () => addWatch(dom, it), 'sm'))));
        })),
      h('div', { class: 'row' }, btn('Watch semua member', () => (d.members || []).forEach((m) => { const [dom, it] = m.split('/'); addWatch(dom, it); }))));
  }
  const parts = s.item.split('$');
  if (d.summary) {
    const dm = activeModel().domains.find((x) => x.name === s.domain) || {};
    const prefix = s.item + '$';
    const kids = new Map();
    for (const it of dm.items || []) if (it.startsWith(prefix)) { const k = it.slice(prefix.length).split('$')[0]; kids.set(k, (kids.get(k) || 0) + 1); }
    return h('div', { class: 'stack' },
      h('div', { class: 'row' }, h('span', { class: 'mono', style: { fontSize: '13px' } }, s.domain + '/' + s.item),
        badge(parts.length === 1 ? 'Logical Node' : 'Functional Constraint ' + parts[1] + (FC_NAMES[parts[1]] ? ' · ' + FC_NAMES[parts[1]] : ''), 'acc')),
      h('div', { class: 'muted' }, parts.length === 1 ? 'Pilih FC lalu Data Object untuk membaca nilai.' : 'Pilih Data Object / atribut untuk membaca nilai.'),
      h('div', { class: 'row' }, [...kids.entries()].map(([k, n]) => btn(`${k}${n > 1 ? ' (' + n + ')' : ''}`, () => {
        S.expanded.add(S.active + '|' + s.domain + '|' + s.item); selectVar(s.domain, s.item + '$' + k);
      }, 'sm'))));
  }
  const isRCB = parts.length === 3 && (parts[1] === 'BR' || parts[1] === 'RP');
  const isCO = parts.length === 3 && parts[1] === 'CO';
  const w = S.detail || {};
  return h('div', { class: 'stack' },
    h('div', { class: 'row' }, h('span', { class: 'mono', style: { fontSize: '13px' } }, s.domain + '/' + s.item),
      d.typeLabel ? badge(d.typeLabel, 'acc') : null, d.ms !== undefined ? h('span', { class: 'muted' }, ` ${d.ms} ms`) : null),
    h('div', { class: 'row' },
      btn('↻ Baca ulang', () => selectVar(s.domain, s.item)),
      btn('+ Watch', () => addWatch(s.domain, s.item)),
      isRCB ? btn('Kelola report…', () => { S.rcbSel = { domain: s.domain, rcb: s.item }; S.rcbAttrs = null; show('reports'); loadRCB(); }, 'primary') : null,
      isCO ? btn('Buka kontrol…', () => { pickControl(s.domain, s.item); show('control'); }, 'primary') : null,
      btn('Salin referensi', () => navigator.clipboard && navigator.clipboard.writeText(s.domain + '/' + s.item), 'sm')),
    d.loading ? h('div', { class: 'muted' }, 'Membaca…') :
      d.error ? h('div', { class: 'hint' }, '✕ ' + d.error) :
        h('div', { class: 'vtree' }, vtree(d.value, parts[parts.length - 1])),
    d.typeError ? h('div', { class: 'muted' }, 'Type description tidak tersedia: ' + d.typeError) : null,
    !d.loading && d.ok && !(d.value && d.value.children && d.value.children.length) ? h('div', null, h('hr'),
      h('h3', null, 'Tulis nilai (MMS Write)'),
      h('div', { class: 'row' },
        sel(w, 'wKind', VALUE_KINDS),
        h('input', { id: 'wVal', placeholder: 'nilai baru', value: w.wVal ?? (d.value ? (d.value.kind === 'utc-time' ? 'now' : d.value.text) : ''),
          onInput: (e) => { w.wVal = e.target.value; }, style: { flex: 1 }, onKeydown: (e) => e.key === 'Enter' && doWrite() }),
        btn('Write', doWrite, 'primary')),
      h('div', { class: 'muted', style: { marginTop: '4px' } }, 'Format: boolean true/false · bit-string 0101 · octet-string hex · utc-time "now" atau RFC3339')) : null);
}

async function doWrite() {
  const s = S.sel; const w = S.detail;
  const val = w.wVal ?? $('#wVal').value;
  try { await call('Write', S.active, s.domain, s.item, w.wKind, val); toast('Write berhasil', 'ok'); selectVar(s.domain, s.item); } catch {}
}

function addWatch(domain, item) {
  if (S.watch.find((w) => w.domain === domain && w.item === item)) return toast('Sudah ada di watch list');
  S.watch.push({ domain, item, value: null, time: '', err: '' });
  toast('Ditambahkan ke watch: ' + item);
  rerenderIf('browser');
}

let pollTimer = null;
function schedulePoll() {
  clearTimeout(pollTimer);
  if (!S.pollMs) return;
  pollTimer = setTimeout(async () => {
    if (S.active && S.watch.length) {
      for (let i = 0; i < S.watch.length; i += 40) {
        const chunk = S.watch.slice(i, i + 40);
        try {
          const res = await api().ReadMany(S.active, chunk.map((w) => ({ domain: w.domain, item: w.item })), false);
          res.forEach((r, k) => {
            const w = chunk[k];
            const txt = r.ok ? valText(r.value) : '';
            w.changed = w.value !== null && txt !== w.lastTxt;
            if (w.changed) w.changes = (w.changes || 0) + 1;
            w.lastTxt = txt; w.value = r.ok ? r.value : null; w.err = r.ok ? '' : r.error; w.time = now();
          });
        } catch (e) { chunk.forEach((w) => { w.err = String(e); }); }
      }
      updateWatchTable();
    }
    schedulePoll();
  }, S.pollMs);
}

function watchTable() {
  return h('table', { class: 'tbl compact', id: 'watchTbl' },
    h('tr', null, h('th', null, 'Referensi'), h('th', null, 'Nilai'), h('th', null, 'Arti'), h('th', null, 'Δ'), h('th', null, 'Update'), h('th', null, '')),
    S.watch.map((w, i) => h('tr', null,
      h('td', { class: 'mono clickable', onClick: () => selectVar(w.domain, w.item) }, h('span', { class: 'muted' }, w.domain + '/'), w.item),
      h('td', { class: 'v-text', id: 'wv' + i }, w.err ? h('span', { class: 'hint' }, w.err) : (w.value ? w.value.text : '…')),
      h('td', { class: 'hint', id: 'wh' + i }, hintsOf(w.value)),
      h('td', { class: 'num', id: 'wc' + i }, w.changes || 0),
      h('td', { class: 'mono muted', id: 'wt' + i }, w.time),
      h('td', null, btn('✕', () => { S.watch.splice(i, 1); render(); }, 'sm danger')))));
}
function updateWatchTable() {
  if (S.view !== 'browser' || !$('#watchTbl')) return;
  S.watch.forEach((w, i) => {
    const v = $('#wv' + i); if (!v) return;
    v.replaceChildren(w.err ? h('span', { class: 'hint' }, w.err) : (w.value ? w.value.text : '…'));
    if (w.changed) { v.classList.remove('changed'); void v.offsetWidth; v.style.animation = 'flash 1s ease-out'; setTimeout(() => { v.style.animation = ''; }, 1000); }
    $('#wh' + i).textContent = hintsOf(w.value);
    $('#wc' + i).textContent = w.changes || 0;
    $('#wt' + i).textContent = w.time;
  });
}

views.browser = () => {
  if (!S.active) return needConn();
  const m = activeModel();
  const conn = S.conns.find((c) => c.id === S.active) || {};
  const head = h('div', { class: 'view-head' },
    h('div', null, h('h2', null, 'Browser Model · ' + (conn.name || S.active)),
      h('p', { class: 'sub' }, m && !m.loading ? `${m.domains.length} logical device, ${m.total} variabel MMS · discovery ${m.ms} ms` : 'Telusuri LD / LN / FC / DO / DA, baca & tulis nilai, pantau perubahan.')),
    h('div', { class: 'row' }, btn(m && m.loading ? 'Discovering…' : '↻ Discover', discover, 'primary', { disabled: m && m.loading })));
  if (!m) return h('div', null, head, needModel());
  if (m.loading) return h('div', null, head, h('div', { class: 'card empty' }, 'Membaca daftar nama dari perangkat (GetNameList)…'));

  const filter = h('input', { placeholder: 'Cari (mis. XCBR, stVal, Pos)…', value: S.filter, style: { width: '100%' },
    onInput: (e) => { S.filter = e.target.value; const box = $('#treeBox'); if (box) box.replaceChildren(renderTree(m)); } });
  const watchCard = card(`Watch list (${S.watch.length})`,
    S.watch.length ? h('div', { class: 'tbl-wrap', style: { maxHeight: '320px' } }, watchTable()) : h('div', { class: 'muted' }, 'Tambahkan variabel dengan tombol "+ Watch" untuk polling berkala.'),
    [h('label', { class: 'chk' }, 'Polling', sel(S, 'pollMs', [[0, 'off'], [250, '250 ms'], [500, '500 ms'], [1000, '1 s'], [2000, '2 s'], [5000, '5 s']], schedulePoll)),
      btn('Export CSV', () => download('watch.csv', 'reference,value,meaning,changes,time\n' + S.watch.map((w) => [w.domain + '/' + w.item, w.value?.text, w.value?.hint, w.changes || 0, w.time].map(csvEscape).join(',')).join('\n')), 'sm'),
      btn('Kosongkan', () => { S.watch = []; render(); }, 'sm danger')]);
  return h('div', null, head,
    h('div', { class: 'grid cols-side-wide' },
      h('section', { class: 'card flush' }, h('div', { class: 'card-head' }, filter),
        h('div', { class: 'tree-box', id: 'treeBox' }, renderTree(m))),
      h('div', { class: 'stack' }, card('Detail', detailPanel()), watchCard)));
};

// ---------------------------------------------------------------- reports
function allRCBs() {
  const m = activeModel();
  if (!m || !m.domains) return [];
  const out = [];
  for (const d of m.domains) for (const r of d.rcbs || []) out.push({ domain: d.name, rcb: r });
  return out;
}
async function loadRCB() {
  if (!S.rcbSel) return;
  S.rcbAttrs = { loading: true };
  rerenderIf('reports');
  try {
    S.rcbAttrs = (await call('ReadRCB', S.active, S.rcbSel.domain, S.rcbSel.rcb)) || { error: 'respons kosong' };
  } catch (e) {
    S.rcbAttrs = { error: String(e && e.message ? e.message : e) };
  }
  rerenderIf('reports');
}
async function rcbAction(action) {
  const r = S.rcbSel;
  if (!r) return;
  if (action === 'enable') await tryCall('SetReport', S.active, r.domain, r.rcb, true);
  if (action === 'disable') await tryCall('SetReport', S.active, r.domain, r.rcb, false);
  if (action === 'gi') await tryCall('GeneralInterrogation', S.active, r.domain, r.rcb);
  loadRCB();
}
let reportRenderPending = false;
function onReport(ev) {
  if (S.reportPaused) return;
  S.reports.unshift(ev);
  if (S.reports.length > 1000) S.reports.length = 1000;
  if (S.view === 'reports' && !reportRenderPending) {
    reportRenderPending = true;
    setTimeout(() => { reportRenderPending = false; const box = $('#repStream'); if (box) box.replaceChildren(reportStream()); }, 200);
  }
}
function reportStream() {
  if (!S.reports.length) return h('div', { class: 'empty' }, 'Belum ada report. Enable RCB lalu kirim GI.');
  return h('table', { class: 'tbl compact' },
    h('tr', null, ['Diterima', 'Koneksi', 'RptID', 'Seq', 'Alasan', 'Entri', 'Waktu entri'].map((x) => h('th', null, x))),
    S.reports.slice(0, 300).map((r) => h('tr', { class: 'clickable' + (S.reportSel === r ? ' sel' : ''), onClick: () => { S.reportSel = r; render(); } },
      h('td', { class: 'mono' }, r.received), h('td', { class: 'mono' }, r.connId), h('td', { class: 'mono' }, r.rptId),
      h('td', { class: 'num' }, r.seqNum), h('td', null, badge(r.reasons || '-', r.reasons.includes('GI') ? 'acc' : r.reasons.includes('integrity') ? '' : 'ok')),
      h('td', { class: 'num' }, r.entries.length), h('td', { class: 'mono muted' }, r.time))));
}
function reportDetail(r) {
  return h('div', { class: 'stack' },
    h('dl', { class: 'kv' }, h('dt', null, 'RptID'), h('dd', null, r.rptId), h('dt', null, 'DataSet'), h('dd', null, r.dataSet || '-'),
      h('dt', null, 'SeqNum'), h('dd', null, r.seqNum), h('dt', null, 'ConfRev'), h('dd', null, r.confRev),
      h('dt', null, 'EntryID'), h('dd', null, r.entryId || '-'), h('dt', null, 'OptFlds'), h('dd', null, (r.optFlds || []).join(' ')),
      r.bufOvfl ? [h('dt', null, 'BufOvfl'), h('dd', { class: 'hint' }, 'TRUE — buffer overflow')] : null),
    h('table', { class: 'tbl compact' }, h('tr', null, ['#', 'Member', 'Nilai', 'Arti', 'Alasan'].map((x) => h('th', null, x))),
      r.entries.map((e) => h('tr', null, h('td', { class: 'num' }, e.index), h('td', { class: 'mono' }, e.ref || '(member ' + e.index + ')'),
        h('td', { class: 'v-text' }, e.value.text), h('td', { class: 'hint' }, hintsOf(e.value)), h('td', null, e.reason)))));
}
function exportReports() {
  const rows = ['received,conn,rptId,seqNum,reasons,dataSet,index,member,value,meaning,reason'];
  for (const r of S.reports) for (const e of r.entries) rows.push([r.received, r.connId, r.rptId, r.seqNum, r.reasons, r.dataSet, e.index, e.ref, e.value.text, hintsOf(e.value), e.reason].map(csvEscape).join(','));
  download('reports.csv', rows.join('\n'));
}
views.reports = () => {
  if (!S.active) return needConn();
  const m = activeModel();
  if (!m || m.loading) return h('div', null, h('h2', null, 'Report'), needModel());
  const rcbs = allRCBs();
  const a = S.rcbAttrs;
  const r = S.rcbSel;
  const edit = { attr: 'IntgPd', kind: 'unsigned', value: '' };
  const attrsView = !r ? h('div', { class: 'muted' }, 'Pilih RCB di daftar.') :
    !a || a.loading ? h('div', { class: 'muted' }, 'Membaca atribut RCB…') :
      a.error ? h('div', { class: 'stack' }, h('div', { class: 'hint' }, 'Gagal membaca RCB: ' + a.error), h('div', { class: 'row' }, btn('↻ Coba lagi', loadRCB))) :
        h('div', { class: 'stack' },
          h('dl', { class: 'kv' }, Object.entries(a).map(([k, v]) => [h('dt', null, k),
            h('dd', null, v.text, v.hint ? h('span', { class: 'hint' }, '  ' + v.hint) : null)])),
          h('div', { class: 'row' },
            btn('Enable', () => rcbAction('enable'), 'primary'), btn('Disable', () => rcbAction('disable')),
            btn('GI', () => rcbAction('gi')), btn('↻', loadRCB)),
          h('hr'), h('h3', null, 'Ubah konfigurasi (saat RptEna = false)'),
          h('div', { class: 'row' },
            sel(edit, 'attr', ['IntgPd', 'BufTm', 'TrgOps', 'OptFlds', 'RptID', 'DatSet', 'PurgeBuf', 'Resv', 'EntryID'], (e) => {
              edit.kind = { IntgPd: 'unsigned', BufTm: 'unsigned', TrgOps: 'bit-string', OptFlds: 'bit-string', RptID: 'visible-string',
                DatSet: 'visible-string', PurgeBuf: 'boolean', Resv: 'boolean', EntryID: 'octet-string' }[edit.attr];
              $('#rcbKind').value = edit.kind;
            }),
            h('select', { id: 'rcbKind', onChange: (e) => { edit.kind = e.target.value; } }, VALUE_KINDS.map((k) => h('option', { value: k, selected: k === edit.kind }, k))),
            h('input', { placeholder: 'IntgPd ms / TrgOps 011111', onInput: (e) => { edit.value = e.target.value; }, style: { flex: 1 } }),
            btn('Write', async () => { await tryCall('WriteRCB', S.active, r.domain, r.rcb, edit.attr, edit.kind, edit.value); loadRCB(); })),
          h('div', { class: 'muted' }, 'TrgOps bit: 0 reserved · 1 dchg · 2 qchg · 3 dupd · 4 period · 5 gi  (mis. 011011)'));
  return h('div', null,
    h('div', { class: 'view-head' }, h('div', null, h('h2', null, 'Report (BRCB / URCB)'),
      h('p', { class: 'sub' }, 'Enable report control block, kirim General Interrogation, dan pantau report data-change / integrity / GI.'))),
    h('div', { class: 'grid cols-side' },
      h('div', { class: 'stack' },
        card(`Report Control Block (${rcbs.length})`, rcbs.length ? h('table', { class: 'tbl compact' },
          rcbs.map((x) => h('tr', { class: 'clickable' + (r && r.rcb === x.rcb && r.domain === x.domain ? ' sel' : ''),
            onClick: () => { S.rcbSel = x; loadRCB(); } },
          h('td', null, badge(x.rcb.includes('$BR$') ? 'BR' : 'RP', x.rcb.includes('$BR$') ? 'acc' : '')),
          h('td', { class: 'mono' }, h('span', { class: 'muted' }, x.domain + '/'), x.rcb.split('$')[2])))) : h('div', { class: 'muted' }, 'Tidak ada RCB ditemukan.'),
        [btn('Enable semua', async () => { for (const x of rcbs) await tryCall('SetReport', S.active, x.domain, x.rcb, true); }, 'sm'),
          btn('GI semua', async () => { for (const x of rcbs) await tryCall('GeneralInterrogation', S.active, x.domain, x.rcb); }, 'sm')]),
        card(r ? r.rcb : 'Atribut RCB', attrsView)),
      h('div', { class: 'stack' },
        card(`Aliran report (${S.reports.length})`, h('div', { class: 'tbl-wrap', id: 'repStream', style: { maxHeight: '360px' } }, reportStream()),
          [chk(S, 'reportPaused', 'Jeda'), btn('Export CSV', exportReports, 'sm'), btn('Bersihkan', () => { S.reports = []; S.reportSel = null; render(); }, 'sm danger')]),
        S.reportSel ? card('Isi report', reportDetail(S.reportSel)) : null)));
};

// ---------------------------------------------------------------- control
function pickControl(domain, item) {
  const m = activeModel();
  const d = m && m.domains ? m.domains.find((x) => x.name === domain) : null;
  const cm = d && d.ctlModels ? d.ctlModels[item] : undefined;
  Object.assign(S.ctl, { domain, item, ctlModel: cm ?? -1 });
  S.ctl.mode = { 1: 'direct', 2: 'sbo', 3: 'direct', 4: 'sbow' }[cm] || S.ctl.mode;
  S.ctlResult = null;
  S.ctlStatus = null;
  readCtlStatus();
}
async function readCtlStatus() {
  const c = S.ctl;
  if (!c.domain || !c.item || !S.active) return;
  const base = c.item.replace('$CO$', '$ST$');
  const res = await api().ReadMany(S.active, [{ domain: c.domain, item: base + '$stVal' }, { domain: c.domain, item: base + '$q' }, { domain: c.domain, item: base + '$t' }], false).catch(() => null);
  S.ctlStatus = res;
  rerenderIf('control');
}
async function runControl(valueOverride) {
  const c = S.ctl;
  if (!c.domain || !c.item) return toast('Pilih objek kontrol', 'err');
  if (valueOverride !== undefined) c.value = valueOverride;
  const req = { connId: S.active, domain: c.domain, item: c.item, mode: c.mode, valueKind: c.valueKind, value: String(c.value),
    orCat: Number(c.orCat), orIdent: c.orIdent, ctlNum: Number(c.ctlNum), test: c.test, interlockCheck: c.interlockCheck, synchroCheck: c.synchroCheck };
  S.ctlResult = { pending: true };
  render();
  const res = await tryCall('Control', req);
  S.ctlResult = res || { error: 'gagal' };
  if (res) S.ctlHistory.unshift({ time: now(), ...req, res });
  if (c.autoNum) c.ctlNum = (Number(c.ctlNum) + 1) % 256;
  render();
  setTimeout(readCtlStatus, 300);
}
views.control = () => {
  if (!S.active) return needConn();
  const m = activeModel();
  const c = S.ctl;
  const objs = [];
  if (m && m.domains) for (const d of m.domains) for (const it of d.controls || []) objs.push({ domain: d.name, item: it, cm: d.ctlModels?.[it] ?? -1 });
  const st = S.ctlStatus;
  const res = S.ctlResult;
  const list = card(`Objek kontrol (${objs.length})`, objs.length ? h('div', { class: 'tbl-wrap', style: { maxHeight: '520px' } }, h('table', { class: 'tbl compact' },
    objs.map((o) => h('tr', { class: 'clickable' + (c.domain === o.domain && c.item === o.item ? ' sel' : ''), onClick: () => { pickControl(o.domain, o.item); render(); } },
      h('td', { class: 'mono' }, h('span', { class: 'muted' }, o.domain + '/'), o.item.replace('$CO$', '.')),
      h('td', null, badge(CTL_MODELS[o.cm], o.cm === 0 ? 'warn' : o.cm > 0 ? 'acc' : '')))))) :
    h('div', { class: 'muted' }, m ? 'Tidak ada objek dengan Oper.' : 'Discover model dulu, atau isi referensi manual.'));
  const isBool = c.valueKind === 'boolean';
  const form = h('div', { class: 'stack' },
    h('div', { class: 'fgrid' },
      field('Logical device', inp(c, 'domain', { placeholder: 'IEDLD0' })),
      field('Objek (LN$CO$DO)', inp(c, 'item', { placeholder: 'CSWI1$CO$Pos' }), 'span2'),
      field('ctlModel', h('input', { value: CTL_MODELS[c.ctlModel] || '?', disabled: true })),
      field('Mode layanan', sel(c, 'mode', [['direct', 'Direct operate (Oper)'], ['sbo', 'SBO normal (baca SBO → Oper)'], ['sbow', 'SBOw enhanced (SBOw → Oper)'],
        ['selectw', 'Select saja (SBOw)'], ['select', 'Select saja (SBO read)'], ['operate', 'Operate saja (Oper)'], ['cancel', 'Cancel']]), 'span2'),
      field('Tipe ctlVal', sel(c, 'valueKind', [['boolean', 'BOOLEAN (SPC/DPC)'], ['integer', 'INT (INC/ISC/BSC)'], ['analogue', 'AnalogueValue (APC)'], ['float', 'FLOAT32'], ['unsigned', 'UNSIGNED']], render)),
      !isBool ? field('ctlVal', inp(c, 'value')) : null,
      field('orCat', sel(c, 'orCat', OR_CATS)),
      field('orIdent', inp(c, 'orIdent')),
      field('ctlNum', inp(c, 'ctlNum', { type: 'number', min: 0, max: 255 }))),
    h('div', { class: 'row' }, chk(c, 'autoNum', 'ctlNum otomatis +1'), chk(c, 'test', 'Test (tidak menggerakkan proses)'),
      chk(c, 'interlockCheck', 'Interlock-check'), chk(c, 'synchroCheck', 'Synchro-check')),
    isBool ? h('div', { class: 'ctl-big' },
      btn('OPEN / OFF  (false)', () => runControl('false'), 'danger', { disabled: res && res.pending }),
      btn('CLOSE / ON  (true)', () => runControl('true'), 'ok', { disabled: res && res.pending })) :
      h('div', { class: 'row' }, btn('Eksekusi', () => runControl(), 'primary big', { disabled: res && res.pending })),
    h('div', { class: 'callout' }, '⚠ Perintah kontrol ke perangkat nyata dapat menggerakkan peralatan primer. Gunakan flag ', h('b', null, 'Test'),
      ' atau pastikan bay dalam kondisi aman / mode uji.'));
  const resultView = !res ? null : res.pending ? h('div', { class: 'result-card' }, 'Mengirim perintah…') :
    h('div', { class: 'result-card ' + (res.ok ? 'ok' : 'err') },
      h('div', { class: 'big' }, res.ok ? '✓ Berhasil' : '✕ Ditolak: ' + (res.causeText || res.error || '')),
      h('div', { class: 'muted' }, `AddCause ${res.cause} (${res.causeText}) · ${res.ms} ms`),
      (res.steps || []).map((s) => h('div', { class: 'mono' }, '• ' + s)),
      res.error ? h('div', { class: 'hint' }, res.error) : null);
  const statusView = h('div', { class: 'row' },
    st ? st.map((r, i) => h('div', { class: 'stat' }, h('span', { class: 'l' }, ['stVal', 'q', 't'][i]),
      h('span', { class: 'mono' }, r.ok ? r.value.text : '—'), r.ok && r.value.hint ? h('span', { class: 'hint' }, r.value.hint) : !r.ok ? h('span', { class: 'muted' }, r.error) : null)) :
      h('span', { class: 'muted' }, 'Status belum dibaca'),
    btn('↻ Status', readCtlStatus, 'sm'));
  const hist = S.ctlHistory.length ? h('table', { class: 'tbl compact' },
    h('tr', null, ['Waktu', 'Objek', 'Mode', 'ctlVal', 'ctlNum', 'Test', 'Hasil', 'ms'].map((x) => h('th', null, x))),
    S.ctlHistory.slice(0, 50).map((x) => h('tr', null, h('td', { class: 'mono' }, x.time), h('td', { class: 'mono' }, x.domain + '/' + x.item),
      h('td', null, x.mode), h('td', { class: 'mono' }, x.value), h('td', { class: 'num' }, x.ctlNum), h('td', null, x.test ? 'ya' : ''),
      h('td', { class: x.res.ok ? 'st-pass' : 'st-fail' }, x.res.ok ? 'OK' : x.res.causeText), h('td', { class: 'num' }, x.res.ms)))) :
    h('div', { class: 'muted' }, 'Belum ada perintah.');
  return h('div', null,
    h('div', { class: 'view-head' }, h('div', null, h('h2', null, 'Kontrol (Direct / SBO / SBOw)'),
      h('p', { class: 'sub' }, 'Uji layanan kontrol IEC 61850-7-2: select-before-operate, direct operate, cancel, dengan AddCause dari LastApplError.'))),
    h('div', { class: 'grid cols-side' }, list,
      h('div', { class: 'stack' }, card('Perintah', form), resultView ? card('Hasil', resultView) : null,
        card('Status objek (' + (c.item ? c.item.replace('$CO$', '$ST$') : '-') + ')', statusView), card('Riwayat', hist))));
};

// ---------------------------------------------------------------- GOOSE
async function loadIfaces() {
  S.ifaces = (await tryCall('ListInterfaces')) || [];
  const hasV4 = (i) => (i.addrs || []).some((a) => /^\d+\.\d+\.\d+\.\d+\//.test(a) && !a.startsWith('127.') && !a.startsWith('169.254.'));
  const first = S.ifaces.find((i) => i.up && i.mac && hasV4(i) && /^(en|eth|em|eno|ens|enp)/.test(i.name)) ||
    S.ifaces.find((i) => i.up && i.mac && hasV4(i)) || S.ifaces.find((i) => i.up && i.mac) || S.ifaces[0];
  if (first) { S.goose.iface = S.goose.iface || first.name; S.gpub.iface = S.gpub.iface || first.name; S.simForm.gooseIface = S.simForm.gooseIface || ''; }
}
function ifaceSelect(obj, key, allowEmpty) {
  return sel(obj, key, [...(allowEmpty ? [['', '(default)']] : []), ...S.ifaces.map((i) => [i.name, `${i.name}${i.up ? '' : ' (down)'} ${i.addrs && i.addrs.length ? '· ' + i.addrs[0] : ''}`])]);
}
async function toggleGooseMon() {
  const g = S.goose;
  if (g.on) { await tryCall('StopGooseMonitor'); g.on = false; }
  else {
    try { await call('StartGooseMonitor', g.mode, g.iface, g.group); g.on = true; } catch {}
  }
  updateTopbar(); render();
}
function gooseStreams() {
  const g = S.goose;
  if (!g.streams.length) return h('div', { class: 'empty' }, g.on ? 'Menunggu frame GOOSE…' : 'Monitor belum aktif.');
  return h('table', { class: 'tbl compact' },
    h('tr', null, ['', 'GoCBRef / GoID', 'APPID', 'Sumber → Tujuan', 'VLAN', 'stNum', 'sqNum', 'TAL', 'confRev', 'Flag', 'Frame', 'Δst', 'Gap', 'Terakhir'].map((x) => h('th', null, x))),
    g.streams.map((s) => {
      const open = g.open.has(s.key);
      const rows = [h('tr', { class: 'clickable', onClick: () => { open ? g.open.delete(s.key) : g.open.add(s.key); render(); } },
        h('td', null, s.expired ? badge('TIMEOUT', 'err') : badge('OK', 'ok')),
        h('td', { class: 'mono' }, s.goCbRef, h('div', { class: 'muted' }, s.goId + (s.dataSet ? ' · ' + s.dataSet : ''))),
        h('td', { class: 'mono' }, s.appId), h('td', { class: 'mono' }, s.src, h('div', { class: 'muted' }, '→ ' + s.dst)),
        h('td', { class: 'mono' }, s.vlan), h('td', { class: 'num' }, s.stNum), h('td', { class: 'num' }, s.sqNum),
        h('td', { class: 'num' }, s.tal), h('td', { class: 'num' }, s.confRev),
        h('td', null, s.test ? badge('test', 'warn') : null, s.ndsCom ? badge('ndsCom', 'err') : null),
        h('td', { class: 'num' }, s.frames), h('td', { class: 'num' }, s.stChanges), h('td', { class: 'num' }, s.sqGaps),
        h('td', { class: 'mono muted' }, s.lastSeen))];
      if (open) rows.push(h('tr', null, h('td', { colspan: 14 }, h('table', { class: 'tbl compact' },
        h('tr', null, h('th', null, '#'), h('th', null, 'Tipe'), h('th', null, 'Nilai'), h('th', null, 'Arti')),
        s.values.map((v, i) => h('tr', null, h('td', { class: 'num' }, i), h('td', { class: 'muted' }, v.kind), h('td', { class: 'v-text' }, v.text), h('td', { class: 'hint' }, hintsOf(v))))),
      h('div', { class: 'muted' }, `Waktu event (t): ${s.t || '-'} · entri dataset: ${s.entries} · TAL habis: ${s.expiries}×`))));
      return rows;
    }));
}
let gpubTimer = null;
async function toggleGpub() {
  const p = S.gpub;
  if (p.running) { await tryCall('StopGoosePublisher'); p.running = false; clearInterval(gpubTimer); }
  else {
    try {
      await call('StartGoosePublisher', { ...p, vlanId: Number(p.vlanId), vlanPrio: Number(p.vlanPrio), confRev: Number(p.confRev), minTimeMs: Number(p.minTimeMs), maxTimeMs: Number(p.maxTimeMs) });
      p.running = true;
      clearInterval(gpubTimer);
      gpubTimer = setInterval(async () => { p.state = await api().GoosePublisherState(); const el = $('#gpubState'); if (el) el.textContent = `stNum ${p.state[0]} · sqNum ${p.state[1]}`; }, 500);
    } catch {}
  }
  render();
}
views.goose = () => {
  const g = S.goose;
  const p = S.gpub;
  const tabs = h('div', { class: 'tabs' },
    [['monitor', 'Monitor / Sniffer'], ['publisher', 'Publisher (uji subscriber)']].map(([k, l]) => h('button', { class: g.tab === k ? 'active' : '', onClick: () => { g.tab = k; render(); } }, l)));
  const transportHelp = h('div', { class: 'callout' }, h('b', null, 'Transport: '),
    '"raw" = Ethernet asli (EtherType 0x88B8) — Linux butuh root/CAP_NET_RAW, macOS butuh akses /dev/bpf* (jalankan sebagai root atau pasang ChmodBPF dari Wireshark). ',
    '"udp" = multicast UDP untuk simulasi antar-simulator tanpa hak akses khusus.');
  let body;
  if (g.tab === 'monitor') {
    body = h('div', { class: 'stack' },
      card('Capture', h('div', { class: 'stack' },
        h('div', { class: 'row' },
          field('Transport', sel(g, 'mode', [['raw', 'raw (Ethernet)'], ['udp', 'udp (simulasi)']], render)),
          field('Interface', ifaceSelect(g, 'iface', g.mode === 'udp')),
          g.mode === 'udp' ? field('Grup multicast', inp(g, 'group')) : null,
          h('div', { class: 'row', style: { alignSelf: 'end' } },
            btn(g.on ? '■ Stop' : '▶ Start', toggleGooseMon, g.on ? 'danger' : 'primary'),
            btn('Reset statistik', () => tryCall('ClearGooseStreams'), 'sm'),
            btn('↻ Interface', async () => { await loadIfaces(); render(); }, 'sm'))),
        transportHelp)),
      card(`Stream GOOSE (${g.streams.length})`, h('div', { class: 'tbl-wrap', id: 'gooseBox' }, gooseStreams()),
        [h('span', { class: 'muted' }, 'Klik baris untuk melihat nilai dataset')]));
  } else {
    const entries = h('table', { class: 'tbl compact' },
      h('tr', null, h('th', null, '#'), h('th', null, 'Tipe'), h('th', null, 'Nilai'), h('th', null, '')),
      p.entries.map((e, i) => h('tr', null, h('td', { class: 'num' }, i),
        h('td', null, sel(e, 'kind', ['boolean', 'integer', 'unsigned', 'float', 'dbpos', 'quality', 'bit-string', 'visible-string', 'octet-string', 'utc-time'])),
        h('td', null, inp(e, 'value', { placeholder: { dbpos: 'on/off/intermediate/bad', quality: 'good/invalid/questionable/test' }[e.kind] || '' })),
        h('td', null, btn('✕', () => { p.entries.splice(i, 1); render(); }, 'sm danger')))));
    body = h('div', { class: 'grid cols-2' },
      card('Konfigurasi GoCB', h('div', { class: 'stack' },
        h('div', { class: 'fgrid' },
          field('Transport', sel(p, 'mode', [['raw', 'raw (Ethernet)'], ['udp', 'udp (simulasi)']], render)),
          field('Interface', ifaceSelect(p, 'iface', p.mode === 'udp')),
          p.mode === 'udp' ? field('Grup multicast', inp(p, 'group')) : null,
          field('GoCBRef', inp(p, 'goCbRef'), 'span2'), field('GoID (appID)', inp(p, 'goId')),
          field('DatSet', inp(p, 'dataSet'), 'span2'), field('APPID', inp(p, 'appId')),
          field('MAC tujuan', inp(p, 'dstMac')), field('VLAN ID', inp(p, 'vlanId', { type: 'number' })),
          field('VLAN prio', inp(p, 'vlanPrio', { type: 'number' })), field('confRev', inp(p, 'confRev', { type: 'number' })),
          field('MinTime (ms)', inp(p, 'minTimeMs', { type: 'number' })), field('MaxTime (ms)', inp(p, 'maxTimeMs', { type: 'number' }))),
        chk(p, 'test', 'Flag test'),
        h('div', { class: 'callout' }, 'Konfigurasi harus sama dengan yang diharapkan subscriber (GoCBRef, APPID, DatSet, confRev, MAC) — sesuai file SCD.'))),
      card('Dataset & kendali', h('div', { class: 'stack' }, entries,
        h('div', { class: 'row' }, btn('+ Entri', () => { p.entries.push({ kind: 'boolean', value: 'false' }); render(); }, 'sm')),
        h('hr'),
        h('div', { class: 'row' },
          btn(p.running ? '■ Stop publish' : '▶ Mulai publish', toggleGpub, p.running ? 'danger' : 'primary big'),
          btn('⚡ Kirim perubahan (stNum+1)', () => tryCall('UpdateGoosePublisher', p.entries), 'ok', { disabled: !p.running }),
          h('span', { class: 'mono muted', id: 'gpubState' }, p.running ? `stNum ${p.state[0]} · sqNum ${p.state[1]}` : 'tidak aktif')),
        h('div', { class: 'muted' }, 'Ubah nilai entri lalu klik "Kirim perubahan" untuk mensimulasikan event (burst retransmisi cepat).'))));
  }
  return h('div', null,
    h('div', { class: 'view-head' }, h('div', null, h('h2', null, 'GOOSE'),
      h('p', { class: 'sub' }, 'Pantau publikasi GOOSE di jaringan (stNum/sqNum, TAL, test, nilai) dan kirim GOOSE uji ke IED subscriber.'))),
    tabs, body, h('div', { style: { marginTop: '12px' } }, g.tab === 'publisher' ? transportHelp : null));
};

// ---------------------------------------------------------------- simulator
async function refreshSims() {
  S.sims = (await tryCall('ListSimulators')) || [];
  if (S.simSel && !S.sims.find((s) => s.id === S.simSel)) { S.simSel = ''; S.simModel = null; }
  updateTopbar();
}
async function pickSCL(builtin) {
  let path = typeof builtin === 'string' ? builtin : 'builtin';
  if (!builtin) { path = await tryCall('OpenSCLDialog'); if (!path) return; }
  const info = await tryCall('InspectSCL', path);
  if (!info) return;
  S.sclInfo = info;
  S.simForm.path = info.path;
  S.simForm.ied = info.ieds.length ? info.ieds[0].name : '';
  render();
}
async function startSim() {
  const f = S.simForm;
  try {
    const info = await call('StartSimulator', { ...f, port: Number(f.port) });
    toast(`Simulator ${info.ied} berjalan di ${info.addr}`, 'ok');
    await refreshSims();
    S.simSel = info.id;
    await loadSimModel();
  } catch {}
  render();
}
async function loadSimModel() {
  if (!S.simSel) return;
  S.simModel = await tryCall('SimModel', S.simSel);
  if (S.simModel) for (const ld of S.simModel) S.simExpanded.add(ld.ref);
}
function simTreeNode(n) {
  const has = n.children && n.children.length;
  const open = S.simExpanded.has(n.ref);
  const selected = S.simEdit && S.simEdit.ref === n.ref;
  const row = h('div', { class: 'node' + (selected ? ' sel' : ''), onClick: () => {
    if (has) { open ? S.simExpanded.delete(n.ref) : S.simExpanded.add(n.ref); }
    else S.simEdit = { ...n, input: n.value ? (n.value.kind === 'quality' ? 'good' : n.value.text) : '' };
    render();
  } }, h('span', { class: 'tw' }, has ? (open ? '▾' : '▸') : '·'), n.name,
  n.cdc ? h('span', { class: 'tag' }, n.cdc) : null, n.type && has && !n.cdc && n.type.length === 4 ? h('span', { class: 'tag' }, n.type) : null,
  n.fc ? h('span', { class: 'tag fc' }, n.fc) : null,
  n.value ? h('span', { class: 'val', 'data-ref': n.ref }, n.value.text + (n.value.hint ? ' · ' + n.value.hint : '')) : null);
  if (!has || !open) return row;
  return h('div', null, row, h('div', { class: 'kids' }, n.children.map(simTreeNode)));
}
async function simSet(ref, value) {
  await tryCall('SimSetValue', S.simSel, ref, String(value));
  refreshSimValues();
}
async function refreshSimValues() {
  if (S.view !== 'simulator' || !S.simSel) return;
  const vals = await api().SimValues(S.simSel).catch(() => null);
  if (!vals) return;
  document.querySelectorAll('.val[data-ref]').forEach((el) => {
    const v = vals[el.dataset.ref];
    if (!v) return;
    const t = v.text + (v.hint ? ' · ' + v.hint : '');
    if (el.textContent !== t) { el.textContent = t; el.classList.remove('changed'); void el.offsetWidth; el.classList.add('changed'); }
  });
}
function simEditor() {
  const e = S.simEdit;
  if (!e) return h('div', { class: 'muted' }, 'Klik atribut (daun) untuk mengubah nilainya — mensimulasikan perubahan proses (status, pengukuran, kualitas). Report & GOOSE akan terkirim otomatis.');
  const quick = [];
  if (e.type === 'BOOLEAN') quick.push(btn('true', () => simSet(e.ref, 'true'), 'ok'), btn('false', () => simSet(e.ref, 'false'), 'danger'));
  if (e.type === 'CODED-ENUM' && e.name === 'stVal') quick.push(...[['0', 'intermediate'], ['1', 'off'], ['2', 'on'], ['3', 'bad']].map(([v, l]) => btn(l, () => simSet(e.ref, v), 'sm')));
  if (e.type === 'QUALITY') quick.push(...['good', 'invalid', 'questionable', 'test', 'substituted', 'oldData'].map((q) => btn(q, () => simSet(e.ref, q), 'sm')));
  if (e.type === 'TIMESTAMP') quick.push(btn('Set ke sekarang', () => simSet(e.ref, 'now'), 'sm'));
  return h('div', { class: 'stack' },
    h('div', { class: 'row' }, h('span', { class: 'mono' }, e.ref), badge(e.type), e.fc ? badge(e.fc, 'warn') : null),
    quick.length ? h('div', { class: 'row' }, quick) : null,
    h('div', { class: 'row' },
      h('input', { value: e.input, style: { flex: 1 }, onInput: (ev) => { e.input = ev.target.value; }, onKeydown: (ev) => ev.key === 'Enter' && simSet(e.ref, e.input) }),
      btn('Set nilai', () => simSet(e.ref, e.input), 'primary')));
}
views.simulator = () => {
  const f = S.simForm;
  const info = S.sclInfo;
  const startCard = card('Jalankan IED virtual dari SCL', h('div', { class: 'stack' },
    h('div', { class: 'row' }, btn('Pilih file SCL (ICD/CID/SCD)…', () => pickSCL(false), 'primary'), btn('Gunakan contoh bawaan (bay controller)', () => pickSCL(true)), btn('Contoh GI 150/20 kV (6 bay, untuk HMI)', () => pickSCL('builtin-gi'))),
    info ? h('div', { class: 'stack' },
      h('dl', { class: 'kv' }, h('dt', null, 'File'), h('dd', null, info.file), h('dt', null, 'Header'), h('dd', null, `${info.header} v${info.version}`),
        h('dt', null, 'IED'), h('dd', null, info.ieds.map((i) => i.name).join(', ')), h('dt', null, 'GOOSE / SV'), h('dd', null, `${info.goose} GSE · ${info.sv} SMV`),
        h('dt', null, 'Single line'), h('dd', null, info.substation ? h('span', null, 'ada bagian <Substation> · ', h('button', { class: 'link', onClick: () => { show('hmi'); hmiFromSCL(info.path); } }, 'buka di HMI')) : 'tidak ada (HMI bisa dibuat dari model)')),
      h('div', { class: 'fgrid' },
        field('IED yang disimulasikan', sel(f, 'ied', info.ieds.map((i) => [i.name, `${i.name} (${i.lds.length} LD${i.manufacturer ? ', ' + i.manufacturer : ''})`]))),
        field('IP bind', inp(f, 'bind', { placeholder: '0.0.0.0' })),
        field('Port MMS', inp(f, 'port', { type: 'number' })),
        field('GOOSE', sel(f, 'gooseMode', [['none', 'tidak publish'], ['udp', 'udp (simulasi)'], ['raw', 'raw (Ethernet)']], render)),
        f.gooseMode !== 'none' ? field('Interface', ifaceSelect(f, 'gooseIface', f.gooseMode === 'udp')) : null,
        f.gooseMode === 'udp' ? field('Grup multicast', inp(f, 'udpGroup')) : null),
      h('div', { class: 'row' }, chk(f, 'drift', 'Nilai analog (MX) berubah acak (drift)'), h('span', { class: 'spacer' }), btn('▶ Start simulator', startSim, 'primary big')),
      h('div', { class: 'muted' }, 'Port 102 standar; gunakan port lain (mis. 10102) jika 102 sudah dipakai. Bind 0.0.0.0 agar SCADA / RTU lain di jaringan bisa terhubung.')) :
      h('div', { class: 'muted' }, 'Muat file ICD/CID/SCD dari IED yang ingin disimulasikan. Model data (DataTypeTemplates), dataset, RCB, GOOSE dan objek kontrol dibuat otomatis.')));
  const simCards = S.sims.length ? S.sims.map((s) => h('section', { class: 'card', style: { borderColor: S.simSel === s.id ? 'var(--accent)' : '' } },
    h('div', { class: 'row' }, h('span', { class: 'dot ' + (s.running ? 'ok' : 'err') }), h('b', null, s.ied), h('span', { class: 'mono muted' }, `${s.id} · ${s.addr}`),
      h('span', { class: 'spacer' }), badge(`${s.clients ? s.clients.length : 0} klien`, s.clients && s.clients.length ? 'ok' : '')),
    s.error ? h('div', { class: 'hint' }, s.error) : null,
    h('div', { class: 'muted', style: { margin: '6px 0' } }, `${s.file} · ${s.controls.length} kontrol · ${s.rcbs.length} RCB · ${s.goose.length} GOOSE (${s.gooseMode || 'none'}) · sejak ${s.started}`),
    s.goose.length ? h('div', { class: 'mono muted' }, s.goose.map((g) => `${g.goCbRef} APPID 0x${g.appId.toString(16).padStart(4, '0')} st=${g.stNum} sq=${g.sqNum}`).join('\n')) : null,
    s.clients && s.clients.length ? h('div', { class: 'mono muted' }, 'Klien: ' + s.clients.join(', ')) : null,
    h('div', { class: 'row', style: { marginTop: '8px' } },
      btn('Model & nilai', async () => { S.simSel = s.id; S.simEdit = null; await loadSimModel(); render(); }, S.simSel === s.id ? 'primary sm' : 'sm'),
      btn('Hubungkan klien', () => { const port = s.addr.split(':').pop(); Object.assign(S.form, { name: 'SIM ' + s.ied, host: '127.0.0.1', port: Number(port), fullStack: true, autoDiscover: true }); connect(); }, 'sm'),
      h('label', { class: 'chk' }, h('input', { type: 'checkbox', checked: s.blocked, onChange: async (e) => { await tryCall('SimSetOptions', s.id, e.target.checked, s.drift); await refreshSims(); render(); } }), 'Tolak semua kontrol'),
      h('label', { class: 'chk' }, h('input', { type: 'checkbox', checked: s.drift, onChange: async (e) => { await tryCall('SimSetOptions', s.id, s.blocked, e.target.checked); await refreshSims(); render(); } }), 'Drift analog'),
      h('span', { class: 'spacer' }),
      btn('■ Stop', async () => { await tryCall('StopSimulator', s.id); await refreshSims(); render(); }, 'sm danger')))) :
    h('div', { class: 'card empty' }, 'Belum ada simulator berjalan.');
  const modelCard = S.simSel && S.simModel ? h('div', { class: 'grid cols-2', style: { marginTop: '14px' } },
    h('section', { class: 'card flush' }, h('div', { class: 'card-head' }, h('h3', null, 'Model data · ' + S.simSel), h('span', { class: 'muted' }, 'nilai diperbarui tiap 1 s')),
      h('div', { class: 'tree-box tree' }, S.simModel.map(simTreeNode))),
    card('Ubah nilai proses', simEditor())) : null;
  return h('div', null,
    h('div', { class: 'view-head' }, h('div', null, h('h2', null, 'Simulator IED'),
      h('p', { class: 'sub' }, 'Jalankan IED virtual (server MMS + report + kontrol + GOOSE) dari file SCL untuk menguji SCADA / gateway / RTU master.'))),
    h('div', { class: 'grid cols-2' }, startCard, h('div', { class: 'stack' }, simCards)), modelCard);
};

// ---------------------------------------------------------------- tests
const STEP_TYPES = [['read', 'Read & bandingkan'], ['write', 'Write'], ['control', 'Kontrol'], ['enable-report', 'Enable report'],
  ['gi', 'General Interrogation'], ['expect-report', 'Tunggu report'], ['disable-report', 'Disable report'], ['wait', 'Tunggu (delay)'], ['discover', 'Discovery']];
function newStep(type) {
  const base = { type, domain: '', item: '', valueKind: 'boolean', value: '', op: '==', expect: '', tol: '', mode: 'sbow', orCat: 3, orIdent: 'IEC61850-Studio',
    ctlNum: 1, test: false, interlock: false, synchro: false, expectCause: '', ms: 1000, timeoutMs: 5000, contains: '', note: '' };
  if (S.ctl.domain && (type === 'control')) Object.assign(base, { domain: S.ctl.domain, item: S.ctl.item });
  if (S.sel && S.sel.kind === 'var' && (type === 'read' || type === 'write')) Object.assign(base, { domain: S.sel.domain, item: S.sel.item });
  if (S.rcbSel && ['enable-report', 'gi', 'disable-report', 'expect-report'].includes(type)) Object.assign(base, { domain: S.rcbSel.domain, item: S.rcbSel.rcb });
  return base;
}
function stepFields(st) {
  const small = (k, attrs = {}) => inp(st, k, { style: { width: attrs.w || '120px' }, list: attrs.list, placeholder: attrs.ph || k, type: attrs.type });
  const dom = small('domain', { list: 'dlDomains', w: '130px', ph: 'LD' });
  const item = small('item', { list: 'dlItems', w: '260px', ph: 'LN$FC$DO$DA' });
  switch (st.type) {
    case 'read': return [dom, item, sel(st, 'op', ['exists', '==', '!=', '>', '<', '>=', '<=', 'range', 'contains', 'absent']), small('expect', { w: '90px', ph: 'nilai / min' }), small('tol', { w: '70px', ph: 'tol / max' })];
    case 'write': return [dom, item, sel(st, 'valueKind', VALUE_KINDS), small('value', { w: '90px', ph: 'nilai' }), sel(st, 'expectCause', [['', 'harus OK'], ['fail', 'harus ditolak']])];
    case 'control': return [dom, small('item', { list: 'dlCtl', w: '200px', ph: 'LN$CO$DO' }), sel(st, 'mode', ['direct', 'sbo', 'sbow', 'selectw', 'select', 'operate', 'cancel']),
      sel(st, 'valueKind', ['boolean', 'integer', 'analogue', 'float']), small('value', { w: '70px', ph: 'ctlVal' }), sel(st, 'orCat', OR_CATS.map(([v, l]) => [v, l.split(' ')[1]])),
      small('ctlNum', { type: 'number', w: '60px' }), chk(st, 'test', 'test'), small('expectCause', { w: '150px', ph: 'success / fail / cause' })];
    case 'enable-report': case 'disable-report': case 'gi': return [dom, small('item', { list: 'dlRcb', w: '240px', ph: 'LLN0$BR$rcb' })];
    case 'expect-report': return [small('item', { list: 'dlRcb', w: '200px', ph: 'nama RCB / RptID (opsional)' }), small('contains', { w: '160px', ph: 'berisi teks (opsional)' }), small('timeoutMs', { type: 'number', w: '80px' }), h('span', { class: 'muted' }, 'ms')];
    case 'wait': return [small('ms', { type: 'number', w: '90px' }), h('span', { class: 'muted' }, 'ms')];
    case 'discover': return [small('expect', { w: '160px', ph: 'LD yang harus ada (opsional)' })];
  }
  return [];
}
function generatePlan() {
  const m = activeModel();
  if (!m || !m.domains) return toast('Discover model dulu', 'err');
  const steps = [newStep('discover')];
  for (const d of m.domains) {
    const has = (it) => (d.items || []).includes(it);
    for (const it of ['LLN0$ST$Mod$stVal', 'LLN0$ST$Beh$stVal', 'LLN0$ST$Health$stVal']) if (has(it)) steps.push({ ...newStep('read'), domain: d.name, item: it, op: 'exists', note: 'Status LD' });
    if (has('LLN0$ST$Beh$stVal')) steps.push({ ...newStep('read'), domain: d.name, item: 'LLN0$ST$Beh$stVal', op: '==', expect: '1', note: 'Beh = on' });
    for (const it of ['LPHD1$DC$PhyNam$vendor', 'LLN0$DC$NamPlt$vendor', 'LLN0$DC$NamPlt$swRev']) if (has(it)) steps.push({ ...newStep('read'), domain: d.name, item: it, op: 'exists', note: 'Nameplate' });
    for (const r of d.rcbs || []) {
      steps.push({ ...newStep('enable-report'), domain: d.name, item: r });
      steps.push({ ...newStep('gi'), domain: d.name, item: r });
      steps.push({ ...newStep('expect-report'), item: r.split('$')[2], timeoutMs: 5000, note: 'GI harus menghasilkan report' });
      steps.push({ ...newStep('disable-report'), domain: d.name, item: r });
    }
  }
  S.plan.steps = steps;
  S.plan.device = (S.conns.find((c) => c.id === S.active) || {}).name || '';
  toast(`Skenario dibuat: ${steps.length} langkah (tanpa perintah kontrol — tambahkan manual)`, 'ok');
  render();
}
async function runPlan() {
  if (!S.active) return toast('Tidak ada koneksi aktif', 'err');
  if (!S.plan.steps.length) return toast('Skenario kosong', 'err');
  S.testRunning = true; S.testResults = []; S.testReport = null; render();
  const plan = { ...S.plan, repeat: Number(S.plan.repeat) || 1, steps: S.plan.steps.map((s) => ({ ...s, orCat: Number(s.orCat), ctlNum: Number(s.ctlNum), ms: Number(s.ms), timeoutMs: Number(s.timeoutMs) })) };
  S.testReport = await tryCall('RunTest', S.active, plan);
  S.testRunning = false;
  render();
}
function onTestStep(r) {
  S.testResults.push(r);
  const box = $('#testResults');
  if (box) box.replaceChildren(testResultsView());
}
function testResultsView() {
  const res = S.testReport ? S.testReport.results : S.testResults;
  const pass = res.filter((r) => r.status === 'pass').length;
  const fail = res.filter((r) => r.status === 'fail' || r.status === 'error').length;
  return h('div', { class: 'stack' },
    h('div', { class: 'row' }, h('div', { class: 'stat ok' }, h('span', { class: 'n' }, pass), h('span', { class: 'l' }, 'lulus')),
      h('div', { class: 'stat err' }, h('span', { class: 'n' }, fail), h('span', { class: 'l' }, 'gagal / error')),
      h('div', { class: 'stat' }, h('span', { class: 'n' }, res.length), h('span', { class: 'l' }, 'langkah dieksekusi')),
      S.testReport ? h('div', { class: 'stat' }, h('span', { class: 'n' }, (S.testReport.durationMs / 1000).toFixed(1) + 's'), h('span', { class: 'l' }, S.testReport.aborted ? 'dihentikan' : 'durasi')) : null),
    res.length ? h('table', { class: 'tbl compact' }, h('tr', null, ['#', 'Langkah', 'Status', 'Detail', 'ms'].map((x) => h('th', null, x))),
      res.map((r) => h('tr', null, h('td', { class: 'mono' }, `${r.run}.${r.index}`), h('td', null, r.desc), h('td', { class: 'st-' + r.status }, r.status.toUpperCase()),
        h('td', { class: 'mono', style: { wordBreak: 'break-word' } }, r.detail), h('td', { class: 'num' }, r.ms)))) : h('div', { class: 'muted' }, S.testRunning ? 'Menjalankan…' : 'Belum dijalankan.'));
}
views.tests = () => {
  const p = S.plan;
  const m = activeModel();
  const lists = [];
  if (m && m.domains) {
    lists.push(h('datalist', { id: 'dlDomains' }, m.domains.map((d) => h('option', { value: d.name }))));
    const items = []; const ctl = []; const rcb = [];
    for (const d of m.domains) {
      for (const it of d.items || []) { if (items.length < 4000 && it.split('$').length >= 4) items.push(it); }
      ctl.push(...(d.controls || [])); rcb.push(...(d.rcbs || []));
    }
    lists.push(h('datalist', { id: 'dlItems' }, items.map((i) => h('option', { value: i }))));
    lists.push(h('datalist', { id: 'dlCtl' }, ctl.map((i) => h('option', { value: i }))));
    lists.push(h('datalist', { id: 'dlRcb' }, rcb.map((i) => h('option', { value: i }))));
  }
  const stepsTbl = h('table', { class: 'tbl steps-tbl' },
    h('tr', null, h('th', null, '#'), h('th', null, 'Tipe'), h('th', null, 'Parameter'), h('th', null, 'Catatan'), h('th', null, '')),
    p.steps.map((st, i) => h('tr', null,
      h('td', { class: 'num' }, i + 1),
      h('td', null, sel(st, 'type', STEP_TYPES, () => { Object.assign(st, { ...newStep(st.type), domain: st.domain, item: st.item, note: st.note }); render(); })),
      h('td', null, h('div', { class: 'row' }, stepFields(st))),
      h('td', null, inp(st, 'note', { placeholder: 'catatan', style: { width: '140px' } })),
      h('td', null, h('div', { class: 'row' },
        btn('↑', () => { if (i > 0) { [p.steps[i - 1], p.steps[i]] = [p.steps[i], p.steps[i - 1]]; render(); } }, 'sm'),
        btn('↓', () => { if (i < p.steps.length - 1) { [p.steps[i + 1], p.steps[i]] = [p.steps[i], p.steps[i + 1]]; render(); } }, 'sm'),
        btn('⧉', () => { p.steps.splice(i + 1, 0, JSON.parse(JSON.stringify(st))); render(); }, 'sm'),
        btn('✕', () => { p.steps.splice(i, 1); render(); }, 'sm danger'))))));
  const addRow = { t: 'read' };
  return h('div', null, lists,
    h('div', { class: 'view-head' }, h('div', null, h('h2', null, 'Skenario Test'),
      h('p', { class: 'sub' }, 'Susun langkah uji (read/compare, write, kontrol, report) lalu jalankan otomatis terhadap perangkat. Hasil dapat diekspor sebagai laporan HTML.'))),
    card('Skenario', h('div', { class: 'stack' },
      h('div', { class: 'row' },
        field('Nama skenario', inp(p, 'name', { style: { width: '260px' } })), field('Perangkat (DUT)', inp(p, 'device', { style: { width: '200px' } })),
        field('Ulangi', inp(p, 'repeat', { type: 'number', min: 1, style: { width: '70px' } })),
        h('div', { style: { alignSelf: 'end' } }, chk(p, 'stopOnFail', 'Berhenti saat gagal'))),
      p.steps.length ? h('div', { class: 'tbl-wrap', style: { maxHeight: '420px' } }, stepsTbl) : h('div', { class: 'empty' }, 'Belum ada langkah. Tambahkan langkah atau klik "Buat dari model".'),
      h('div', { class: 'row' },
        sel(addRow, 't', STEP_TYPES), btn('+ Tambah langkah', () => { p.steps.push(newStep(addRow.t)); render(); }),
        btn('Buat dari model', generatePlan), h('span', { class: 'spacer' }),
        btn('Impor JSON…', async () => { const t = await tryCall('OpenTextFile', 'Impor skenario test'); if (t) { try { S.plan = { ...S.plan, ...JSON.parse(t) }; render(); } catch (e) { toast('JSON tidak valid: ' + e, 'err'); } } }),
        btn('Ekspor JSON', () => download((p.name || 'skenario').replace(/\W+/g, '_') + '.json', JSON.stringify(p, null, 2))),
        btn('Hapus semua', () => { p.steps = []; render(); }, 'danger')))),
    h('div', { style: { marginTop: '14px' } }, card('Eksekusi', h('div', { class: 'stack' },
      h('div', { class: 'row' },
        S.testRunning ? btn('■ Hentikan', () => tryCall('StopTest'), 'danger big') : btn('▶ Jalankan terhadap ' + (S.active || '(tidak ada koneksi)'), runPlan, 'primary big', { disabled: !S.active }),
        S.testReport ? btn('Ekspor laporan HTML', () => tryCall('ExportTestReport', S.testReport, 'html')) : null,
        S.testReport ? btn('Ekspor hasil JSON', () => tryCall('ExportTestReport', S.testReport, 'json')) : null),
      h('div', { id: 'testResults' }, testResultsView())))));
};

// ---------------------------------------------------------------- log
function logLine(e) {
  return h('div', { class: 'log-line lv-' + e.level }, h('span', { class: 't' }, e.time), h('span', { class: 'lv' }, e.level.toUpperCase()),
    h('span', { class: 'src' }, e.source), h('span', { class: 'm' }, e.msg));
}
function filteredLogs() {
  const f = S.logFilter;
  const q = f.text.toLowerCase();
  return S.logs.filter((e) => (!f.level || e.level === f.level) && (!f.source || e.source === f.source) && (!q || e.msg.toLowerCase().includes(q)));
}
let logRenderPending = false;
function onLog(e) {
  S.logs.push(e);
  if (S.logs.length > 5000) S.logs.splice(0, S.logs.length - 5000);
  $('#logLast').textContent = `${e.time.slice(11)} ${e.source}: ${e.msg}`;
  if (logRenderPending) return;
  logRenderPending = true;
  setTimeout(() => {
    logRenderPending = false;
    const mini = $('#logMini');
    const atBottom = mini.scrollHeight - mini.scrollTop - mini.clientHeight < 30;
    mini.replaceChildren(...S.logs.slice(-200).map(logLine));
    if (atBottom) mini.scrollTop = mini.scrollHeight;
    const full = $('#logFull');
    if (full && S.view === 'log') {
      const ab = full.scrollHeight - full.scrollTop - full.clientHeight < 30;
      full.replaceChildren(...filteredLogs().slice(-2000).map(logLine));
      if (ab) full.scrollTop = full.scrollHeight;
    }
  }, 150);
}
views.log = () => {
  const f = S.logFilter;
  const sources = [...new Set(S.logs.map((e) => e.source))].sort();
  const box = h('div', { class: 'log-full', id: 'logFull' }, filteredLogs().slice(-2000).map(logLine));
  setTimeout(() => { box.scrollTop = box.scrollHeight; }, 0);
  const refresh = () => { box.replaceChildren(...filteredLogs().slice(-2000).map(logLine)); };
  return h('div', null,
    h('div', { class: 'view-head' }, h('div', null, h('h2', null, 'Log kejadian'), h('p', { class: 'sub' }, 'Semua transaksi MMS, report, kontrol, GOOSE dan simulator.')),
      h('div', { class: 'row' },
        sel(f, 'level', [['', 'semua level'], 'ok', 'info', 'tx', 'rx', 'warn', 'error'], refresh),
        sel(f, 'source', [['', 'semua sumber'], ...sources], refresh),
        h('input', { placeholder: 'cari teks…', value: f.text, onInput: (e) => { f.text = e.target.value; refresh(); } }),
        btn('Ekspor CSV', () => tryCall('ExportLogs')),
        btn('Bersihkan', async () => { await tryCall('ClearLogs'); S.logs = []; render(); $('#logMini').replaceChildren(); }, 'danger'))),
    box);
};

// ---------------------------------------------------------------- modal
function openModal(content) { const m = $('#modal'); m.replaceChildren(h('div', { class: 'dlg' }, content)); m.classList.remove('hidden'); }
function closeModal() { $('#modal').classList.add('hidden'); }
$('#modal').addEventListener('click', (e) => { if (e.target.id === 'modal') closeModal(); });

// ---------------------------------------------------------------- boot
function initTheme() {
  let t = null;
  try { t = localStorage.getItem('theme'); } catch {}
  if (t) document.documentElement.dataset.theme = t;
  $('#themeBtn').addEventListener('click', () => {
    const next = document.documentElement.dataset.theme === 'light' ? 'dark' : 'light';
    document.documentElement.dataset.theme = next;
    try { localStorage.setItem('theme', next); } catch {}
  });
}

async function boot() {
  initTheme();
  document.querySelectorAll('#nav button').forEach((b) => b.addEventListener('click', () => show(b.dataset.view)));
  $('#activeConn').addEventListener('change', (e) => { S.active = e.target.value; S.sel = null; S.detail = null; render(); });
  $('#logToggle').addEventListener('click', () => {
    const lb = $('#logbar'); lb.classList.toggle('collapsed');
    $('#logToggle').textContent = lb.classList.contains('collapsed') ? '▸ Log terbaru' : '▾ Log terbaru';
  });
  onEvent('log', onLog);
  onEvent('report', onReport);
  onEvent('test-step', onTestStep);
  onEvent('connections', (list) => { S.conns = list || []; if (S.active && !S.conns.find((c) => c.id === S.active)) S.active = S.conns.length ? S.conns[0].id : ''; updateTopbar(); rerenderIf('connections'); });
  onEvent('simulators', (list) => { S.sims = list || []; updateTopbar(); rerenderIf('simulator'); });
  onEvent('goose-streams', (list) => {
    S.goose.streams = list || [];
    updateTopbar();
    if (S.view === 'goose' && S.goose.tab === 'monitor') { const b = $('#gooseBox'); if (b) b.replaceChildren(gooseStreams()); }
  });
  S.logs = (await tryCall('GetLogs')) || [];
  S.profiles = (await tryCall('LoadProfiles')) || [];
  await loadIfaces();
  await refreshConns();
  await refreshSims();
  render();
  $('#logMini').replaceChildren(...S.logs.slice(-200).map(logLine));
  schedulePoll();
  setInterval(refreshSimValues, 1000);
  setInterval(async () => {
    if (!S.conns.length) return;
    S.conns = (await api().ListConnections()) || [];
    updateTopbar();
    // Refresh only the connection table so form inputs keep focus.
    const box = $('#connTable');
    if (box && S.view === 'connections') {
      const fresh = views.connections().querySelector('#connTable');
      if (fresh) box.replaceChildren(...fresh.childNodes);
    }
  }, 3000);
  setInterval(async () => { if (S.sims.length && S.view === 'simulator') { await refreshSims(); } }, 2000);
}

window.addEventListener('DOMContentLoaded', () => {
  // tauri-bridge.js installs window.go / window.runtime; wait for them.
  const wait = () => (window.go && window.go.main && window.runtime) ? boot() : setTimeout(wait, 30);
  wait();
});
