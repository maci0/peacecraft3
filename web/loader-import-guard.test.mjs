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

test('loose import guard is armed before the first await and released in finally', () => {
  assert.notEqual(start, -1);
  const arm = body.indexOf('looseImportActive = true');
  const firstAwait = body.indexOf('await importLooseFilesLocked');
  assert.notEqual(arm, -1);
  assert.ok(arm < firstAwait, 'guard must be set before any await in importLooseFiles');
  assert.match(body, /finally \{\s*looseImportActive = false;/);
  assert.match(body, /if \(looseImportActive\) return;/);
});
