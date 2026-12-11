import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

// loader.js is DOM/wasm-bound and cannot be imported in node, so this pins the
// reentrancy guard's position instead: it must be set synchronously inside
// importLooseFiles before the first await that yields to a second picker
// change, and cleared in that function's finally.
const source = readFileSync(new URL('./loader.js', import.meta.url), 'utf8');
const start = source.indexOf('async function importLooseFiles(files)');
const body = source.slice(start, source.indexOf('async function importLooseFilesLocked', start));

test('ISO import stays disabled until a candidate is checked and guards an empty selection', () => {
  assert.match(source, /function refreshIsoImport\(\) \{[^}]*isoCandidates\.querySelector\('input:checked'\)/);
  assert.match(source, /isoCandidates\.addEventListener\('change', refreshIsoImport\)/);
  assert.match(source, /if \(!selected\.length\) \{\s*isoLoading\.error\('Select at least one archive above/);
});

test('clearing loaded assets asks first instead of wiping memory on one click', () => {
  const clear = source.slice(source.indexOf("el.id === 'self'"), source.indexOf('function localArchiveApi'));
  assert.match(clear, /window\.confirm\('Clear all loaded game assets\?/);
  assert.ok(clear.indexOf('window.confirm') < clear.indexOf('drop_assets()'), 'confirmation must precede drop_assets');
});

test('a wasm load failure leaves an actionable stage message, not a bare reload instruction', () => {
  const failure = source.slice(source.indexOf("catch (error) {\n  const message = `Demo loading failed"));
  const handler = failure.slice(0, failure.indexOf('throw error;'));
  assert.match(handler, /Loading failed — the menu did not start/);
  assert.match(handler, /No controls will respond/);
  assert.match(handler, /createElement\('button'\)/);
  assert.match(handler, /'Reload and try again'/);
  assert.match(handler, /location\.reload\(\)/);
  assert.ok(failure.indexOf('location.reload') < failure.indexOf('throw error;'), 'retry must be offered before the module aborts');
});

test('loose archive import on the launcher page reports success and failure in the status line', () => {
  const locked = source.slice(source.indexOf('async function importLooseFilesLocked'));
  const launcher = locked.slice(locked.indexOf('if (selection.client && isoBusy)'));
  assert.match(launcher, /isoLoading\.complete\('Local archives imported\./);
  assert.match(launcher, /isoLoading\.error\(/);
  assert.match(launcher, /setStagePlaceholder\('Archives imported\./);
});

test('loose import guard is armed before the first await and released in finally', () => {
  assert.notEqual(start, -1);
  const arm = body.indexOf('looseImportActive = true');
  const firstAwait = body.indexOf('await importLooseFilesLocked');
  assert.notEqual(arm, -1);
  assert.ok(arm < firstAwait, 'guard must be set before any await in importLooseFiles');
  assert.match(body, /finally \{\s*looseImportActive = false;/);
  assert.match(body, /if \(looseImportActive\) return;/);
});
