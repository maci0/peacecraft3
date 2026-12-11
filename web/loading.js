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
