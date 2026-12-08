// Stunt in the browser. The file is read with the File API and handed to the
// WebAssembly module; nothing is sent anywhere (the page's CSP forbids it).
import init, { copy, version } from './pkg/stunt_wasm.js';

const $ = (id) => document.getElementById(id);
let source = null;
let last = null; // { outcome, file }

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

function setStatus(text, error = false) {
  $('status').textContent = text;
  $('status').classList.toggle('error', error);
}

function formatBytes(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

function ready() {
  $('run').disabled = !(source && $('key').value.length >= 16);
}

async function load(file) {
  source = { name: file.name, bytes: new Uint8Array(await file.arrayBuffer()) };
  $('name-source').textContent = `${file.name} · ${formatBytes(file.size)}`;
  $('drop-source').classList.add('ready');
  ready();
}

function newKey() {
  const bytes = crypto.getRandomValues(new Uint8Array(24));
  $('key').value = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
  $('key').type = 'text';
  ready();
}

function download(name, data, type) {
  const url = URL.createObjectURL(new Blob([data], { type }));
  const a = Object.assign(document.createElement('a'), { href: url, download: name });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function cell(text, cls) {
  const td = document.createElement('td');
  td.textContent = text;
  if (cls) td.className = cls;
  return td;
}

function show(outcome) {
  const summary = $('summary');
  summary.replaceChildren();
  const p = document.createElement('p');
  p.className = outcome.written ? 'same' : 'differs';
  const rows = outcome.tables.reduce((n, [, r]) => n + r, 0);
  p.textContent = outcome.written
    ? `${rows} rows in ${outcome.tables.length} tables, masked and certified.`
    : `No copy: ${outcome.note}.`;
  summary.append(p);

  const checks = $('checks');
  checks.replaceChildren();
  for (const c of outcome.certificate.checks) {
    const tr = document.createElement('tr');
    tr.append(cell(c.name), cell(c.status, `status-${c.status}`));
    const td = cell(c.summary);
    for (const f of c.findings || []) {
      const div = document.createElement('div');
      div.className = 'finding';
      div.textContent = `${f.table}${f.column ? '.' + f.column : ''}: ${f.detail} (${f.count})`;
      td.append(div);
    }
    tr.append(td);
    checks.append(tr);
  }
  const notes = {
    pseudonymised: 'Pseudonymised: whoever holds the key can link a known value to its mask. The copy is still personal data.',
    masked_without_key: 'Masked without a key; unmasked columns may still identify people. Treat the copy as personal data.',
    not_masked: 'Nothing was masked: the copy is as personal as the source.',
  };
  $('classification').textContent = notes[outcome.certificate.classification] || outcome.certificate.classification;

  const tables = $('tables');
  tables.replaceChildren();
  for (const [t, n] of outcome.tables) {
    const tr = document.createElement('tr');
    tr.append(cell(t), cell(String(n)));
    tables.append(tr);
  }
  $('dl-db').disabled = !last.file;
  $('result').hidden = false;
}

async function run() {
  setStatus('Copying…');
  $('run').disabled = true;
  try {
    const result = await copy(source.bytes, source.name, $('config').value, $('key').value, false);
    last = { outcome: JSON.parse(result.outcome), file: result.file };
    show(last.outcome);
    setStatus(last.outcome.written ? 'Done.' : 'The certificate failed; see below.', !last.outcome.written);
  } catch (e) {
    setStatus(String(e), true);
  } finally {
    ready();
  }
}

$('file-source').addEventListener('change', (e) => e.target.files[0] && load(e.target.files[0]));
const zone = $('drop-source');
zone.addEventListener('dragover', (e) => { e.preventDefault(); zone.classList.add('over'); });
zone.addEventListener('dragleave', () => zone.classList.remove('over'));
zone.addEventListener('drop', (e) => {
  e.preventDefault();
  zone.classList.remove('over');
  if (e.dataTransfer.files[0]) load(e.dataTransfer.files[0]);
});
$('key').addEventListener('input', ready);
$('new-key').addEventListener('click', newKey);
$('run').addEventListener('click', run);
$('example').addEventListener('click', async () => {
  const response = await fetch('example.db');
  const bytes = new Uint8Array(await response.arrayBuffer());
  source = { name: 'example.db', bytes };
  $('name-source').textContent = `example.db · ${formatBytes(bytes.length)} · synthetic`;
  $('drop-source').classList.add('ready');
  $('config').value = EXAMPLE;
  if ($('key').value.length < 16) newKey();
  ready();
  await run();
});
$('dl-db').addEventListener('click', () => last?.file && download('masked-copy.db', last.file, 'application/vnd.sqlite3'));
$('dl-cert').addEventListener('click', () => last && download('certificate.json', JSON.stringify(last.outcome.certificate, null, 2) + '\n', 'application/json'));

$('config').value = EXAMPLE;
await init();
$('version').textContent = `Stunt ${version()}.`;
