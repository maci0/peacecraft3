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
  assert.match(loader, /if \(!demoOnly\) \{[\s\S]*?import\('\.\/intro\.js'\)\.catch\(error => fail\('intro module', error\)\);/);
  assert.match(loader, /if \(!localImportActive\) await loadGlueArt\(\);\nelse \{ glueBytesPromise = null;/);
});

test('static glue assets prefetch in parallel with WASM init, not after it', async () => {
  const loader = await readFile(new URL('../../web/loader.js', import.meta.url), 'utf8');
  const start = loader.indexOf('try {\n  startStaticPrefetch();');
  const initCall = loader.indexOf('await init(', start);
  assert.ok(start !== -1 && start < initCall, 'prefetch must start before WASM init');
  assert.match(loader, /glueBytesPromise \?\?= fetchAllBytes\(\)/);
  assert.match(loader, /const prefetched = await \(startStaticPrefetch\(\)\?\.catch\(\(\) => null\) \?\? null\)/);
  const loadScene = loader.slice(loader.indexOf('async function loadScene'), loader.indexOf('let glueBytesPromise'));
  assert.doesNotMatch(loadScene, /await fetch\(/);
});

test('intro css loads with the deferred intro module, not inline in entry heads', async () => {
  for (const entry of ['index.html', 'demo.html']) {
    const html = await readFile(new URL(`../../web/${entry}`, import.meta.url), 'utf8');
    assert.ok(!html.includes('.intro-video'), `${entry} must not inline intro.css`);
    assert.ok(!html.includes('href="./intro.css"'), `${entry} must not load intro.css at parse`);
  }
  const loader = await readFile(new URL('../../web/loader.js', import.meta.url), 'utf8');
  assert.match(loader, /introCss\.href = '\.\/intro\.css'/);
  const introCss = await readFile(new URL('../../web/intro.css', import.meta.url), 'utf8');
  assert.match(introCss, /\.intro-video/);
});

test('entry pages modulepreload the loader static dependency graph, not deferred chunks', async () => {
  for (const entry of ['index.html', 'demo.html']) {
    const html = await readFile(new URL(`../../web/${entry}`, import.meta.url), 'utf8');
    for (const dep of ['./loading.js', './menu-settings.js', './game-cache.js']) {
      assert.ok(html.includes(`<link rel="modulepreload" href="${dep}">`), `${entry} must modulepreload ${dep}`);
    }
    for (const deferred of ['./intro.js', './iso/import.js', './local-archives.js', './map-configuration.js', './menu-audio.js']) {
      assert.ok(!html.includes(`<link rel="modulepreload" href="${deferred}">`), `${entry} must not modulepreload deferred ${deferred}`);
    }
  }
  const loader = await readFile(new URL('../../web/loader.js', import.meta.url), 'utf8');
  assert.match(loader, /from '\.\/loading\.js'/);
  assert.match(loader, /import '\.\/menu-settings\.js'/);
  assert.match(loader, /import '\.\/game-cache\.js'/);
});

test('demo css rides in the HTML first response, not a render-blocking request', async () => {
  const html = await readFile(new URL('../../web/demo.html', import.meta.url), 'utf8');
  assert.ok(!html.includes('href="./demo.css"'));
  assert.match(html, /<style>[\s\S]*\.preview \{/, 'demo critical styles must inline for first paint');
  await assert.rejects(readFile(new URL('../../web/demo.css', import.meta.url), 'utf8'));
});

test('map configuration chunk loads only when its panel opens, and only on pages with the panel', async () => {
  const loader = await readFile(new URL('../../web/loader.js', import.meta.url), 'utf8');
  assert.match(loader, /querySelector\('\.configuration-panel'\)/);
  assert.match(loader, /addEventListener\('toggle'/);
  assert.match(loader, /if \(mapConfigPanel\.open\) loadMapConfigPanel\(\);/);
  assert.doesNotMatch(loader, /^loadMapConfiguration\(\)\.then/m);
  const index = await readFile(new URL('../../web/index.html', import.meta.url), 'utf8');
  assert.doesNotMatch(index, /configuration-panel|map-config/);
});

test('served menu audio is not fetched until the first playback gesture', async () => {
  const audio = await readFile(new URL('../../web/menu-audio.js', import.meta.url), 'utf8');
  assert.match(audio, /music\.preload = 'none'/);
  assert.match(audio, /clickSound\.preload = 'none'/);
  assert.doesNotMatch(audio, /new Audio\('\.\/assets\/menu-(?:music|click)/);
  assert.match(audio, /if \(!music\.src && servedMusicSrc\) music\.src = servedMusicSrc;/);
  assert.match(audio, /if \(!clickSound\.src && servedClickSrc\) clickSound\.src = servedClickSrc;/);
});
