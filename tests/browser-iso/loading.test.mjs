import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const source = await readFile(new URL('../../web/loading.js', import.meta.url), 'utf8');
const { createLoadingProgress, monitorWasmDownload, fetchWasmModule, installDeferredAudio } = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);

function fixture() {
  const progress = { dataset: {}, hidden: true, max: 1,
    set value(value) { this.currentValue = value; },
    removeAttribute(name) { if (name === 'value') delete this.currentValue; },
  };
  const status = { dataset: {}, textContent: '' };
  const root = { getElementById: id => ({ progress, status })[id] ?? null };
  return { progress, status, ui: createLoadingProgress({ progressId: 'progress', statusId: 'status', root }) };
}

test('only reliable bounded byte totals produce determinate percentage', () => {
  const { progress, status, ui } = fixture();
  ui.update({ phase: 'Downloading demo', loadedBytes: 25, totalBytes: 100, totalReliable: true });
  assert.equal(progress.currentValue, 25);
  assert.equal(progress.max, 100);
  assert.equal(progress.hidden, false);
  assert.match(status.textContent, /25%/);
  for (const work of [
    { loadedBytes: 25, totalBytes: 100 },
    { loadedBytes: 25, totalBytes: 0, totalReliable: true },
    { loadedBytes: 101, totalBytes: 100, totalReliable: true },
    { loadedBytes: -1, totalBytes: 100, totalReliable: true },
    { loadedBytes: 1.5, totalBytes: 100, totalReliable: true },
    { loadedBytes: 1, totalBytes: Infinity, totalReliable: true },
    { loadedBytes: 1, totalBytes: Number.MAX_SAFE_INTEGER + 1, totalReliable: true },
  ]) {
    ui.update({ phase: 'Inspecting locally', ...work });
    assert.equal(progress.currentValue, undefined);
    assert.doesNotMatch(status.textContent, /%/);
  }
});

test('initialization, completion, failure and reset clear prior phase state', () => {
  const { progress, status, ui } = fixture();
  ui.update({ phase: 'Initializing demo' });
  assert.equal(progress.currentValue, undefined);
  assert.equal(status.textContent, 'Initializing demo');
  ui.complete('Demo ready');
  assert.equal(progress.currentValue, 1);
  assert.equal(progress.max, 1);
  assert.equal(status.dataset.state, 'complete');
  ui.update({ phase: 'Extracting authored dependencies' });
  assert.equal(progress.currentValue, undefined);
  ui.error('Unsupported image; current assets retained');
  assert.equal(progress.hidden, true);
  assert.equal(status.dataset.state, 'error');
  assert.match(status.textContent, /current assets retained/);
  ui.reset('Select another ISO');
  assert.equal(progress.hidden, true);
  assert.equal(status.dataset.state, 'idle');
  assert.equal(status.textContent, 'Select another ISO');
});

test('default status copy names the local-file workflow, not a generic loader', () => {
  const { status, ui } = fixture();
  ui.update();
  assert.equal(status.textContent, 'Working locally');
  ui.complete();
  assert.equal(status.textContent, 'Done. Local files are unchanged.');
  ui.error();
  assert.equal(status.textContent, 'Local work failed; loaded assets are unchanged.');
  ui.reset();
  assert.equal(status.textContent, 'Waiting for a local ISO or archive.');
});

test('non-demo callers with absent DOM or missing progress controls are harmless', () => {
  for (const root of [undefined, { getElementById: () => null }]) {
    const ui = createLoadingProgress({ progressId: 'none', statusId: 'none', root });
    ui.update({ phase: 'Reading', loadedBytes: 0, totalBytes: 1, totalReliable: true });
    ui.complete(); ui.error(); ui.reset();
  }
});
test('download monitor preserves bytes and reports measured chunks before initialization', async () => {
  const updates = [], ui = { update: work => updates.push(work) };
  const response = new Response(new ReadableStream({ start(controller) {
    controller.enqueue(new Uint8Array([0, 1])); controller.enqueue(new Uint8Array([2, 3, 4])); controller.close();
  } }), { headers: { 'content-length': '5', 'content-type': 'application/wasm' } });
  const measured = monitorWasmDownload(response, ui);
  assert.equal(measured.headers.get('content-type'), 'application/wasm');
  assert.deepEqual(new Uint8Array(await measured.arrayBuffer()), new Uint8Array([0, 1, 2, 3, 4]));
  assert.deepEqual(updates.map(w => w.loadedBytes), [0, 2, 5, undefined]);
  assert.equal(updates[1].totalReliable, true);
  assert.equal(updates.at(-1).phase, 'Initializing demo');
});
test('download progress reports are throttled while streaming but always flushed at completion', async () => {
  const updates = [];
  const times = [0, 10, 300, 310];
  const ui = { update: work => updates.push(work.loadedBytes) };
  const response = new Response(new ReadableStream({ start(controller) {
    for (const byte of [1, 2, 3, 4]) controller.enqueue(new Uint8Array([byte]));
    controller.close();
  } }), { headers: { 'content-length': '4', 'content-type': 'application/wasm' } });
  const measured = monitorWasmDownload(response, ui, () => times.shift() ?? 9999);
  assert.deepEqual(new Uint8Array(await measured.arrayBuffer()), new Uint8Array([1, 2, 3, 4]));
  // Initial 0, leading-edge chunk at 0 ms, chunk at 300 ms; the 10 ms and
  // 310 ms chunks are suppressed, and the final total is flushed before init.
  assert.deepEqual(updates, [0, 1, 3, 4, undefined]);
});
test('encoded or missing content lengths stay indeterminate and download failures propagate', async () => {
  for (const headers of [{ 'content-length': '2', 'content-encoding': 'gzip' }, {}]) {
    const { ui, progress } = fixture();
    const measured = monitorWasmDownload(new Response(new Uint8Array([1, 2]), { headers }), ui);
    assert.equal(progress.currentValue, undefined);
    await measured.arrayBuffer();
  }
  assert.throws(() => monitorWasmDownload(new Response(null, { status: 404 }), { update() {} }), /HTTP 404/);
  const broken = new Response(new ReadableStream({ pull(controller) { controller.error(new Error('read failed')); } }));
  await assert.rejects(monitorWasmDownload(broken, { update() {} }).arrayBuffer(), /read failed/);
});

test('deferred audio stub replays queued calls once the real module registers', async () => {
  const root = {};
  const calls = [];
  let gesture, idle;
  const stub = installDeferredAudio({
    root,
    load: async () => {
      root.peacecraft3Audio = {
        setLocalAssets: async (...args) => { calls.push(['setLocalAssets', args]); return 'bound'; },
        setUserGains: (...args) => calls.push(['setUserGains', args]),
        click: () => calls.push(['click']),
        status: () => ({ clicks: 99 }),
      };
    },
    onGesture: register => { gesture = register; },
    onIdle: register => { idle = register; },
    onError: error => { throw error; },
  });
  assert.equal(stub.status().loading, true);
  assert.equal(typeof gesture, 'function');
  assert.equal(typeof idle, 'function');
  stub.setUserGains(1, 0.5, true, false);
  stub.click();
  assert.equal(await stub.setLocalAssets({ music: 1 }), 'bound');
  assert.deepEqual(calls.map(([name]) => name), ['setUserGains', 'click', 'setLocalAssets']);
  assert.equal(root.peacecraft3Audio.status().clicks, 99);
  assert.equal(installDeferredAudio({ root, load: async () => {} }), root.peacecraft3Audio);
});

test('deferred audio load failure reports once and keeps the stub callable', async () => {
  const root = {};
  let errors = 0;
  const stub = installDeferredAudio({
    root,
    load: async () => { throw new Error('chunk failed'); },
    onError: () => { errors += 1; },
  });
  await assert.rejects(stub.setLocalAssets({}), /chunk failed/);
  assert.equal(errors, 1);
  assert.equal(stub.status().failed, true);
  stub.click();
  stub.setUserGains(1, 1, true, true);
});

test('wasm fetch prefers a valid gzip sidecar and falls back to the raw module', async () => {
  const { gzipSync } = await import('node:zlib');
  const raw = Buffer.concat([Buffer.from([0x00, 0x61, 0x73, 0x6d, 1, 0, 0, 0]), Buffer.alloc(100, 7)]);
  const sidecar = gzipSync(raw, { level: 9 });
  const url = new URL('http://127.0.0.1/pkg/peacecraft3_bg.wasm');
  const fetchFn = async target => String(target).endsWith('.gz')
    ? new Response(sidecar, { headers: { 'content-type': 'application/gzip' } })
    : new Response(raw, { headers: { 'content-type': 'application/wasm' } });
  const decoded = await fetchWasmModule(url, { fetchFn });
  assert.deepEqual(new Uint8Array(await decoded.arrayBuffer()), new Uint8Array(raw));
  assert.equal(decoded.headers.get('content-length'), String(raw.length));
  assert.equal(decoded.headers.get('content-encoding'), null);

  for (const missing of [
    async target => String(target).endsWith('.gz') ? new Response('no', { status: 404 }) : new Response(raw),
    async target => String(target).endsWith('.gz')
      ? new Response(sidecar, { headers: { 'content-encoding': 'gzip' } }) : new Response(raw),
    async target => String(target).endsWith('.gz')
      ? new Response(gzipSync(Buffer.from('not a module........'))) : new Response(raw),
  ]) {
    const fallback = await fetchWasmModule(url, { fetchFn: missing });
    assert.deepEqual(new Uint8Array(await fallback.arrayBuffer()), new Uint8Array(raw));
  }
});
