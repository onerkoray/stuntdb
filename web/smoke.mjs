// Node smoke test of the built module: node web/smoke.mjs (after wasm-bindgen
// and web/make-example.py).
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import init, { copy, version } from './pkg/stunt_wasm.js';

await init({ module_or_path: readFileSync(new URL('./pkg/stunt_wasm_bg.wasm', import.meta.url)) });
const example = readFileSync(new URL('./example.db', import.meta.url));
const config = readFileSync(new URL('./app.js', import.meta.url), 'utf8').split('const EXAMPLE = `')[1].split('`;')[0];
const key = 'smoke test key, synthetic data';

const done = await copy(example, 'example.db', config, key, false);
const outcome = JSON.parse(done.outcome);
assert.equal(outcome.certificate.passed, true, JSON.stringify(outcome.certificate, null, 2));
assert.equal(outcome.written, true);
assert.equal(outcome.certificate.classification, 'pseudonymised');
assert.ok(done.file instanceof Uint8Array && done.file.length > 1000);
assert.equal(new TextDecoder().decode(done.file.slice(0, 15)), 'SQLite format 3');
assert.ok(!done.outcome.includes(key), 'the key never comes back');

// Without masks the certificate fails and no file is made.
const bare = await copy(example, 'example.db', config.split('[mask.columns]')[0], key, false);
assert.equal(bare.file, null);
assert.equal(JSON.parse(bare.outcome).certificate.passed, false);

await assert.rejects(copy(new TextEncoder().encode('x'), 'x.db', config, key, false));
console.log(`Stunt ${version()} in WebAssembly: copy, certificate and refusal OK`);
