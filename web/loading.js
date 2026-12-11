// Progress reflects caller-reported work. Unknown totals remain indeterminate.
// Download chunks arrive as fast as the network delivers them; writing the
// progress bar + status text (layout-affecting DOM) on every chunk is a long
// stream of main-thread work competing with WASM compile. Report at most
// ~1 update per 250 ms while streaming, leading-edge so the first chunk still
// paints immediately, and always flush the final chunk + initialization phase.
const DOWNLOAD_REPORT_INTERVAL_MS = 250;
export function monitorWasmDownload(response, ui, now = () => performance.now()) {
  if (!response.ok) throw new Error(`Demo download: HTTP ${response.status}`);
  const length = response.headers.get('content-length');
  const totalBytes = length && /^\d+$/.test(length) ? Number(length) : undefined;
  const encoding = response.headers.get('content-encoding');
  const totalReliable = !encoding || encoding === 'identity';
  ui.update({ phase: 'Downloading demo', loadedBytes: 0, totalBytes, totalReliable });
  if (!response.body) return response;
  const reader = response.body.getReader(); let loadedBytes = 0; let lastReportAt = -Infinity;
  const body = new ReadableStream({
    async pull(controller) {
      try {
        const { done, value } = await reader.read();
        if (done) {
          if (loadedBytes > 0) ui.update({ phase: 'Downloading demo', loadedBytes, totalBytes, totalReliable });
          ui.update({ phase: 'Initializing demo' }); controller.close(); return;
        }
        loadedBytes += value.byteLength;
        const at = now();
        if (at - lastReportAt >= DOWNLOAD_REPORT_INTERVAL_MS) {
          lastReportAt = at;
          ui.update({ phase: 'Downloading demo', loadedBytes, totalBytes, totalReliable });
        }
        controller.enqueue(value);
      } catch (error) { controller.error(error); }
    },
    cancel(reason) { return reader.cancel(reason); },
  });
  return new Response(body, { status: response.status, statusText: response.statusText, headers: response.headers });
}

// Menu audio (8.9 KB source, ~3 KB gz) is only audible after a user gesture:
// browsers block autoplay anyway, and both entry pages fetched it before any
// gesture existed. Install a forwarding stub synchronously so the WASM
// namespace `peacecraft3Audio` exists before init (catch-bindings fail
// otherwise); the real module loads on the first gesture, on idle, or when a
// queued call actually needs it, then replays queued calls in order. Sync
// void methods and the sync `status()` contract stay sync while queued:
// gains are recorded and replayed on load, clicks counted, and
// `setLocalAssets` (async) awaits the load. A load failure reports through
// `onError` and leaves the stub installed so later controls stay callable
// instead of silently vanishing.
export function installDeferredAudio({ load, onGesture, onIdle, onError, root = globalThis } = {}) {
  if (root.peacecraft3Audio?.installDeferredAudio) return root.peacecraft3Audio;
  const queue = [];
  let clicks = 0, loadPromise = null, failed = false;
  const stub = {
    installDeferredAudio: true,
    status() {
      return { enabled: !failed, unlocked: false, clicks, introActive: false,
        localMode: true, localSources: { music: null, click: null }, localUrlCount: 0,
        eventSoundCount: 0, loading: !failed, failed };
    },
    setUserGains(...args) { queue.push(['setUserGains', args]); },
    click() { clicks += 1; queue.push(['click', []]); ensure().catch(() => {}); },
    event(...args) { queue.push(['event', args]); ensure().catch(() => {}); },
    stopEvents() { queue.push(['stopEvents', []]); },
    pauseForIntro() { queue.push(['pauseForIntro', []]); },
    resumeAfterIntro() { queue.push(['resumeAfterIntro', []]); },
    resetLocalAssets() { queue.push(['resetLocalAssets', []]); },
    async setLocalAssets(...args) { await ensure(); return root.peacecraft3Audio.setLocalAssets(...args); },
  };
  function ensure() {
    if (loadPromise) return loadPromise;
    loadPromise = (async () => {
      try {
        await load();
        const real = root.peacecraft3Audio;
        if (!real || real === stub) throw new Error('menu audio module registered no peacecraft3Audio');
        const replay = queue.splice(0);
        for (const [name, args] of replay) {
          if (name === 'setLocalAssets') continue;
          try { real[name](...args); } catch { /* queued replay is best-effort; live calls use the real module */ }
        }
        return real;
      } catch (error) {
        failed = true; loadPromise = null;
        onError?.(error);
        throw error;
      }
    })();
    loadPromise.catch(() => {});
    return loadPromise;
  }
  root.peacecraft3Audio = stub;
  const gesture = () => { ensure().catch(() => {}); };
  onGesture?.(gesture);
  onIdle?.(gesture);
  return stub;
}

// Fetch the WASM module bytes, preferring a precompressed sidecar when it is
// present. GitHub Pages (the demo host) does not negotiate Content-Encoding
// for the raw URL, so `tools/package-pages.py` ships
// `peacecraft3_bg.wasm.gz` (gzip level 9, mtime 0) beside the raw module; a
// host that does compress answers the raw URL with Content-Encoding and that
// path is used unchanged. The sidecar is only accepted when it decompresses
// to a valid module header; any failure falls back to the raw fetch so a
// stale or truncated sidecar can never break loading. The returned Response
// carries already-decoded bytes and no Content-Encoding.
const WASM_MAGIC = [0x00, 0x61, 0x73, 0x6d];
export async function fetchWasmModule(url, { fetchFn = globalThis.fetch.bind(globalThis) } = {}) {
  try {
    const sidecar = new URL(`${url.pathname}.gz`, url);
    const gz = await fetchFn(sidecar);
    if (gz.ok && !gz.headers.get('content-encoding')) {
      const bytes = new Uint8Array(await gz.arrayBuffer());
      if (bytes.length > 18 && bytes[0] === 0x1f && bytes[1] === 0x8b) {
        const decoded = new Uint8Array(await new Response(
          new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'))).arrayBuffer());
        if (decoded.length > 8 && WASM_MAGIC.every((b, i) => decoded[i] === b)) {
          return new Response(decoded, { headers: { 'content-type': 'application/wasm', 'content-length': String(decoded.length) } });
        }
      }
    }
  } catch { /* sidecar absent/undecodable: raw module below remains authoritative */ }
  return fetchFn(url);
}

export function createLoadingProgress({ progressId, statusId, root = globalThis.document } = {}) {
  const progress = root?.getElementById(progressId);
  const status = root?.getElementById(statusId);
  function describe(message, state) {
    if (status) {
      status.textContent = message;
      status.dataset.state = state;
    }
    if (progress) progress.dataset.state = state;
  }
  function indeterminate() {
    if (progress) progress.removeAttribute('value');
  }
  return {
    update({ phase, loadedBytes, totalBytes, totalReliable = false } = {}) {
      if (progress) progress.hidden = false;
      const validLoaded = Number.isSafeInteger(loadedBytes) && loadedBytes >= 0;
      const knownTotal = totalReliable && validLoaded && Number.isSafeInteger(totalBytes) && totalBytes > 0 && loadedBytes <= totalBytes;
      let message = phase ?? 'Working locally';
      if (knownTotal) {
        if (progress) { progress.max = totalBytes; progress.value = loadedBytes; }
        message += `: ${Math.floor(loadedBytes / totalBytes * 100)}% (${loadedBytes.toLocaleString()} / ${totalBytes.toLocaleString()} bytes)`;
      } else {
        indeterminate();
        if (validLoaded) message += `: ${loadedBytes.toLocaleString()} bytes processed`;
      }
      describe(message, 'loading');
    },
    complete(message = 'Done. Local files are unchanged.') {
      if (progress) { progress.hidden = false; progress.max = 1; progress.value = 1; }
      describe(message, 'complete');
    },
    error(message = 'Local work failed; loaded assets are unchanged.') {
      indeterminate();
      if (progress) progress.hidden = true;
      describe(message, 'error');
    },
    reset(message = 'Waiting for a local ISO or archive.') {
      indeterminate();
      if (progress) progress.hidden = true;
      describe(message, 'idle');
    },
  };
}
