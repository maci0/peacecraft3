import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

test('intro module stays off the critical path to first paint', async () => {
  for (const entry of ['index.html', 'demo.html']) {
    const html = await readFile(new URL(`../../web/${entry}`, import.meta.url), 'utf8');
    assert.doesNotMatch(html, /<script[^>]+src="\.\/intro\.js"/, `${entry} must not load intro.js at parse`);
    assert.match(html, /src="\.\/loader\.js"/);
  }
  const loader = await readFile(new URL('../../web/loader.js', import.meta.url), 'utf8');
  assert.match(loader, /if \(!demoOnly\) \{\s*import\('\.\/intro\.js'\)\.catch\(error => fail\('intro module', error\)\);/);
  assert.match(loader, /if \(!localImportActive\) await loadGlueArt\(\);/);
});
