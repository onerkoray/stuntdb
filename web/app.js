// Stunt in the browser. The file is read with the File API and handed to the
// WebAssembly module; nothing is sent anywhere (the page's CSP forbids it).
import init, { copy, version } from './pkg/stunt_wasm.js';

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const fmt = new Intl.NumberFormat('en-US');
let source = null;
let last = null; // { outcome, file, ms }
let table = null, tab = 'cert', view = 'after';

const EXAMPLE = `# Customers in Türkiye, their orders and order lines,
# everything those rows point to, with personal columns masked.
[[root]]
table = "customer"
where = "country = 'TR'"
limit = 20

[follow]
children = 2

[mask.columns]
"customer.email" = "email"
"customer.full_name" = "full_name"
"customer.phone" = "digits"

[certificate]
quasi_identifiers = ["customer.country"]
distribution = ["orders.placed"]
max_drift = 1.0
`;

// What each certificate check proves, in one line.
const CHECKS = {
  referential_integrity: ['Referential integrity', 'Every foreign key in the copy points at a row that is also in the copy.'],
  leak_scan: ['Leak scan', 'No source value of a masked column survives in any text cell of the copy.'],
  unmasked_pii: ['Unmasked personal data', 'Columns left as they are do not look personal by name or by value.'],
  k_anonymity: ['k-anonymity', 'Rows sharing their quasi-identifiers with fewer than k others stay under the threshold.'],
  format_validity: ['Format validity', 'Masked e-mails, card numbers and IBANs still pass their format and check digits.'],
  uniqueness: ['Uniqueness', 'Masks of a unique column do not collide.'],
  consistency: ['Consistency', 'Equal source values mask to equal values, in every table.'],
  distribution: ['Distribution', 'The slice keeps the shape of the columns you named.'],
};
const STATUS = { pass: ['✓', 'Pass'], warn: ['!', 'Warning'], fail: ['×', 'Fail'], skipped: ['–', 'Skipped'] };
const CLASS = {
  pseudonymised: ['Pseudonymised', 'Whoever holds the key can recompute the mask of a known value and link it. The copy is still personal data; keep it where personal data may be kept.'],
  masked_without_key: ['Masked without a key', 'Masked values carry nothing, but the unmasked columns may still identify people. Treat the copy as personal data.'],
  not_masked: ['Not masked', 'Nothing was masked: the copy is as personal as the source.'],
};

function toast(text, error = false) {
  const t = $('toast'); t.textContent = text; t.classList.toggle('error', error); t.hidden = false;
  clearTimeout(toast.t); toast.t = setTimeout(() => { t.hidden = true; }, 3200);
}
function setStatus(text, error = false) {
  for (const id of ['status', 'status2']) { $(id).textContent = text; $(id).classList.toggle('error', error); }
}
const size = (n) => n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1048576).toFixed(1)} MB`;
function ready() {
  const ok = !!(source && $('key').value.length >= 16);
  for (const id of ['run', 'run2', 'rerun']) $(id).disabled = !ok;
  $('run').title = ok ? '' : !source ? 'Choose a SQLite file first' : 'The key needs at least 16 characters';
}

async function load(file) {
  source = { name: file.name, bytes: new Uint8Array(await file.arrayBuffer()), label: size(file.size) };
  showSource(); ready();
}
function showSource() {
  $('drop-name').textContent = `${source.name} · ${source.label}`;
  $('drop').classList.add('ready');
  $('src-chip').hidden = false; $('src-name').textContent = source.name;
}
function newKey() {
  const bytes = crypto.getRandomValues(new Uint8Array(24));
  $('key').value = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
  ready();
}

async function run(configText) {
  if (!source) return;
  setStatus('Copying…');
  for (const id of ['run', 'run2', 'rerun']) $(id).disabled = true;
  try {
    const t0 = performance.now();
    const result = await copy(source.bytes, source.name, configText, $('key').value, false);
    last = { outcome: JSON.parse(result.outcome), file: result.file, ms: performance.now() - t0 };
    $('config').value = configText; $('config2').value = configText;
    const tables = last.outcome.preview.map((p) => p.table);
    if (!tables.includes(table)) table = last.outcome.preview.find((p) => p.masked.length)?.table || tables[0];
    $('start').hidden = true; $('work').hidden = false;
    render();
    setStatus('');
    toast(last.outcome.written ? 'Copy made and certified.' : 'The certificate failed, so no copy was made.', !last.outcome.written);
  } catch (e) {
    setStatus(String(e), true);
    if (!$('work').hidden) toast(String(e), true);
  } finally { ready(); }
}

// ------------------------------------------------------------------ render
function render() { renderKpis(); renderTables(); renderTab(); renderSide(); }

function renderKpis() {
  const o = last.outcome, c = o.certificate;
  const kept = o.tables.reduce((a, [, n]) => a + n, 0);
  const total = o.tables.reduce((a, [t]) => a + (o.sourceRows[t] ?? 0), 0);
  const passed = c.checks.filter((x) => x.status === 'pass').length;
  const values = o.masked.reduce((a, m) => a + (m.values || 0), 0);
  const fails = c.checks.filter((x) => x.status === 'fail').length;
  $('kpis').innerHTML = `
    <div class="kpi verdict ${c.passed ? 'pass' : 'fail'}"><span class="l">Certificate</span><b>${c.passed ? '✓ Passed' : `× Failed · ${fails} check${fails === 1 ? '' : 's'}`}</b>
      <div class="segs">${c.checks.map((x) => `<i class="${x.status}" title="${esc(CHECKS[x.name]?.[0] || x.name)}: ${x.status}"></i>`).join('')}</div></div>
    <div class="kpi"><span class="l">Rows kept</span><b>${fmt.format(kept)}</b><small>${total ? `${(100 * kept / total).toFixed(1)}% of ${fmt.format(total)} in the source` : 'source size unknown'}</small></div>
    <div class="kpi"><span class="l">Tables</span><b>${o.tables.length}</b><small>${o.tables.filter(([, n]) => n).length} with rows · ${Math.round(last.ms)} ms</small></div>
    <div class="kpi"><span class="l">Masked</span><b>${o.masked.length} <span style="font-size:13px;font-weight:500;color:var(--muted)">column${o.masked.length === 1 ? '' : 's'}</span></b><small>${fmt.format(values)} value${values === 1 ? '' : 's'} replaced</small></div>
    <div class="kpi"><span class="l">Checks</span><b>${passed} / ${c.checks.length}</b><small>${c.checks.filter((x) => x.status === 'warn').length} warning(s) · ${c.checks.filter((x) => x.status === 'skipped').length} skipped</small></div>`;
}

function renderTables() {
  const o = last.outcome;
  $('tables-nav').innerHTML = `<h4><span>Tables</span><span>kept / source</span></h4>${o.tables.map(([t, n]) => {
    const all = o.sourceRows[t], p = o.preview.find((x) => x.table === t);
    const share = all ? Math.max(n ? 2 : 0, 100 * n / all) : 0;
    return `<button data-table="${esc(t)}" aria-current="${t === table}"><span class="tn">${esc(t)}${p?.masked.length ? `<span class="mk" title="${p.masked.length} masked column(s)">◆${p.masked.length}</span>` : ''}</span>
      <span class="tc">${fmt.format(n)}${all != null ? ` / ${fmt.format(all)}` : ''}</span><span class="bar"><i style="width:${share}%"></i></span></button>`;
  }).join('')}`;
}
$('tables-nav').addEventListener('click', (e) => { const b = e.target.closest('[data-table]'); if (!b) return; table = b.dataset.table; renderTables(); if (tab === 'cert' || tab === 'masks') tab = 'preview'; selectTab(); });

function selectTab() {
  for (const b of document.querySelectorAll('#tabs [role=tab]')) b.setAttribute('aria-selected', String(b.dataset.tab === tab));
  for (const id of ['cert', 'preview', 'masks', 'config']) $(`tab-${id}`).hidden = id !== tab;
  renderTab();
}
$('tabs').addEventListener('click', (e) => { const b = e.target.closest('[role=tab]'); if (b) { tab = b.dataset.tab; selectTab(); } });

function renderTab() {
  if (tab === 'cert') renderCert();
  else if (tab === 'preview') renderPreview();
  else if (tab === 'masks') renderMasks();
}

function renderCert() {
  const c = last.outcome.certificate;
  const order = { fail: 0, warn: 1, pass: 2, skipped: 3 };
  const checks = [...c.checks].sort((a, b) => order[a.status] - order[b.status]);
  $('tab-cert').innerHTML = `<p class="lead">${c.passed
    ? 'Every check passed, so the copy was written. The certificate is the evidence: download it with the copy and keep them together.'
    : 'A check failed, so <b>no copy was written</b>. Fix the configuration (usually a column to mask or a threshold) and run again.'}</p>
    <div class="card">${checks.map((x) => {
      const [g, w] = STATUS[x.status] || ['?', x.status];
      const [name, why] = CHECKS[x.name] || [x.name, ''];
      return `<div class="check"><span class="status s-${x.status}"><i>${g}</i>${w}</span><div><h3>${esc(name)}</h3><p>${esc(x.summary)}</p>${why ? `<div class="why">${esc(why)}</div>` : ''}
        ${(x.findings || []).map((f) => `<div class="finding${x.status === 'warn' ? ' warn' : ''}">${esc(f.table)}${f.column ? `.${esc(f.column)}` : ''}: ${esc(f.detail)} (${fmt.format(f.count)})</div>`).join('')}</div></div>`;
    }).join('')}</div>
    <p class="note">Format <span class="mono">${esc(c.format)}</span>. The masking key is not in the certificate; only its public id is.</p>`;
}

function renderPreview() {
  const p = last.outcome.preview.find((x) => x.table === table);
  if (!p) { $('tab-preview').innerHTML = '<p class="lead">Choose a table on the left.</p>'; return; }
  const masked = new Set(p.masked), hasSource = p.source?.length > 0;
  if (!hasSource) view = 'after';
  const val = (v) => v == null ? '<span class="null">NULL</span>' : esc(v);
  const rows = p.rows.map((r, i) => `<tr>${r.map((v, c) => {
    if (!masked.has(c)) return `<td>${val(v)}</td>`;
    const was = p.source?.[i]?.[c];
    if (view === 'before') return `<td class="m">${val(was)}</td>`;
    if (view === 'both') return `<td class="m">${val(v)}<span class="was">${was == null ? 'NULL' : esc(was)}</span></td>`;
    return `<td class="m">${val(v)}</td>`;
  }).join('')}</tr>`).join('');
  const kept = last.outcome.tables.find(([t]) => t === table)?.[1] ?? 0;
  $('tab-preview').innerHTML = `<div class="preview-head"><h3>${esc(p.table)}</h3><span class="hint">first ${p.rows.length} of ${fmt.format(kept)} row(s) in the copy${masked.size ? ` · ${masked.size} masked column(s)` : ''}</span>
      ${hasSource ? `<div class="seg" role="group" aria-label="Values shown"><button data-view="after" aria-pressed="${view === 'after'}">Masked</button><button data-view="both" aria-pressed="${view === 'both'}">Side by side</button><button data-view="before" aria-pressed="${view === 'before'}">Source</button></div>` : ''}</div>
    ${p.rows.length ? `<div class="tbl-wrap"><table class="tbl"><thead><tr>${p.columns.map((c, i) => `<th class="${masked.has(i) ? 'm' : ''}">${masked.has(i) ? '◆ ' : ''}${esc(c)}</th>`).join('')}</tr></thead><tbody>${rows}</tbody></table></div>` : '<p class="lead">No rows of this table are in the slice.</p>'}
    <p class="note">${masked.size ? '◆ marks masked columns. The source values are shown only here, on this device, so you can check the masks; they are not in the copy.' : 'No column of this table is masked.'}</p>`;
  $('tab-preview').querySelector('.seg')?.addEventListener('click', (e) => { const b = e.target.closest('[data-view]'); if (b) { view = b.dataset.view; renderPreview(); } });
}

function renderMasks() {
  const m = last.outcome.masked;
  $('tab-masks').innerHTML = m.length ? `<p class="lead">Each masked column, its rule and how many values were replaced. A rule set on a key is carried to the columns that reference it, so joins still match.</p>
    <div class="tbl-wrap masks"><table class="tbl"><thead><tr><th>column</th><th>rule</th><th>values</th><th>carried from</th></tr></thead><tbody>
    ${m.map((x) => `<tr><td>${esc(x.table)}.${esc(x.column)}</td><td class="rule">${esc(x.rule)}</td><td>${fmt.format(x.values ?? 0)}</td><td>${x.carried_from ? esc(x.carried_from) : '<span class="null">configured</span>'}</td></tr>`).join('')}
    </tbody></table></div>` : '<p class="lead">No column is masked. Add rules under <code>[mask.columns]</code> in the configuration.</p>';
}

function renderSide() {
  const o = last.outcome, [cls, text] = CLASS[o.certificate.classification] || [o.certificate.classification, ''];
  $('side').innerHTML = `
    <div class="sec"><h4>Download</h4><div class="dl">
      <button class="btn primary" id="dl-db" ${last.file ? '' : 'disabled'}>Masked copy <span>${last.file ? size(last.file.length) : 'not made'}</span></button>
      <button class="btn" id="dl-cert">certificate.json <span>${o.certificate.passed ? 'passed' : 'failed'}</span></button>
      <button class="btn" id="dl-toml">stunt.toml <span>config</span></button></div></div>
    <div class="sec class"><h4>What the copy is</h4><b>${esc(cls)}</b>${esc(text)}</div>
    ${o.keyId ? `<div class="sec"><h4>Key id</h4><div class="keyid">${esc(o.keyId)}</div><p class="class" style="margin:6px 0 0">The same key masks the same value the same way every time. Keep it to refresh this copy; lose it and the copy can never be linked back.</p></div>` : ''}
    <div class="sec class"><h4>Same run on the command line</h4><code style="font-size:11.5px;line-height:1.6;display:block;color:var(--muted)">STUNT_KEY=… stunt run -c stunt.toml \\<br>&nbsp;&nbsp;--certificate certificate.json</code><p class="class" style="margin:6px 0 0">With <span class="mono">source</span> and <span class="mono">target</span> URLs and <span class="mono">[mask] key_env = "STUNT_KEY"</span> added to the configuration.</p></div>`;
  $('dl-db').onclick = () => last.file && download('masked-copy.db', last.file, 'application/vnd.sqlite3');
  $('dl-cert').onclick = () => download('certificate.json', `${JSON.stringify(o.certificate, null, 2)}\n`, 'application/json');
  $('dl-toml').onclick = () => download('stunt.toml', $('config2').value, 'text/plain');
}

function download(name, data, type) {
  const url = URL.createObjectURL(new Blob([data], { type }));
  const a = Object.assign(document.createElement('a'), { href: url, download: name });
  document.body.append(a); a.click(); a.remove(); setTimeout(() => URL.revokeObjectURL(url), 1000);
}

// ------------------------------------------------------------------ wiring
$('file').addEventListener('change', (e) => e.target.files[0] && load(e.target.files[0]));
const zone = $('drop');
zone.addEventListener('dragover', (e) => { e.preventDefault(); zone.classList.add('over'); });
zone.addEventListener('dragleave', () => zone.classList.remove('over'));
zone.addEventListener('drop', (e) => { e.preventDefault(); zone.classList.remove('over'); if (e.dataTransfer.files[0]) load(e.dataTransfer.files[0]); });
$('key').addEventListener('input', ready);
$('new-key').addEventListener('click', newKey);
$('show-key').addEventListener('click', () => { const k = $('key'); k.type = k.type === 'password' ? 'text' : 'password'; $('show-key').textContent = k.type === 'password' ? 'show' : 'hide'; });
$('run').addEventListener('click', () => run($('work').hidden ? $('config').value : $('config2').value));
$('run2').addEventListener('click', () => run($('config').value));
$('rerun').addEventListener('click', () => run($('config2').value));
$('example').addEventListener('click', async () => {
  try {
    const response = await fetch('example.db');
    if (!response.ok) throw new Error(`example.db: HTTP ${response.status}`);
    const bytes = new Uint8Array(await response.arrayBuffer());
    source = { name: 'example.db', bytes, label: `${size(bytes.length)} · synthetic` };
    showSource();
    if ($('key').value.length < 16) newKey();
    ready();
    await run(EXAMPLE);
  } catch (e) { setStatus(String(e), true); }
});
$('theme').addEventListener('click', () => {
  const t = document.documentElement.dataset.theme === 'light' ? 'dark' : 'light';
  document.documentElement.dataset.theme = t;
  try { localStorage.setItem('stunt-theme', t); } catch { /* storage unavailable */ }
});

$('config').value = EXAMPLE; $('config2').value = EXAMPLE;
try { await init(); $('version').textContent = `Stunt ${version()} in WebAssembly`; }
catch (e) { setStatus(`Could not load the WebAssembly module: ${e}`, true); }
