// Boots the wasm launcher, hands it the original glue-screen art the menu is
// drawn from, and hands it the archives the user picks. One optional client
// file selected with those archives is staged for source display choices.
//
// Plain static files, deliberately: no trunk, no wasm-pack, no bundler step.
// The only build that has to happen is
//
//     cargo build --target wasm32-unknown-unknown --release -p peacecraft3
//     wasm-bindgen --target web --out-dir web/pkg \
//         target/wasm32-unknown-unknown/release/peacecraft3.wasm
//
// which produces the `web/pkg/` this imports. See ../crates/peacecraft3/README.md.

import init, {
  add_archive,
  add_asset,
  drop_assets,
  selftest,
  stored_asset,
  stored_assets,
  begin_archive_import_bound, client_module_request, committed_client_module_identity,
  begin_archive_import, cancel_archive_import, stage_archive, stage_client_image,
  pending_archive_member, commit_archive_import, archive_member,
  asset_revision, menu_music_path, menu_font_files, menu_font_alias,
  inspect_map_archive, submit_map_configuration, poll_map_configuration_result,
  enable_local_demo, local_menu_editions, open_local_menu, active_local_menu_edition,
  menu_state,
} from './pkg/peacecraft3.js';
import { createLoadingProgress, monitorWasmDownload, fetchWasmModule, installDeferredAudio } from './loading.js';
// Menu audio defers off the critical path: it is only audible after a
// gesture, so neither entry page loads it at parse time. The stub keeps the
// `peacecraft3Audio` namespace callable for WASM catch-bindings before the
// real module arrives (first gesture, idle, or first queued audio call);
// a load failure is logged and the stub remains so controls stay callable.
let audioLoadPromise = null;
const loadMenuAudio = () => audioLoadPromise ??= import('./menu-audio.js');
installDeferredAudio({
  load: loadMenuAudio,
  onGesture: register => {
    document.addEventListener('pointerdown', register, { capture: true, once: true });
    document.addEventListener('keydown', register, { capture: true, once: true });
  },
  onIdle: register => {
    if (typeof requestIdleCallback === 'function') requestIdleCallback(register, { timeout: 2000 });
    else setTimeout(register, 1500);
  },
  onError: error => say(`menu audio unavailable: ${error.message}`, true),
});
// ISO, loose-archive and map-config modules load on first use: they are only
// needed after the user picks a file (or opens the advanced panel), so they
// stay off the critical path to first paint. Failures surface in the log and
// disable nothing that already works; controls depending on a failed chunk
// report the error when used instead of silently vanishing.
let isoModulePromise, installerModulePromise, localArchivesPromise, mapConfigPromise, clickDescriptorPromise;
const loadIsoModule = () => isoModulePromise ??= import('./iso/import.js');
const loadInstallerModule = () => installerModulePromise ??= import('./iso/installer-import.js');
const loadLocalArchives = () => localArchivesPromise ??= import('./local-archives.js');
const loadMapConfiguration = () => mapConfigPromise ??= import('./map-configuration.js');
const loadClickDescriptor = async () => (clickDescriptorPromise ??= import('./iso/audio.js')).then(m => m.clickDescriptor);
import './menu-settings.js';
import './game-cache.js';
let mapConfiguration;
const demoOnly = document.documentElement.dataset.localAssets === 'true';
const wasmLoading = createLoadingProgress({ progressId: 'wasm-progress', statusId: 'wasm-status' });
const isoLoading = createLoadingProgress({ progressId: 'iso-byte-progress', statusId: 'iso-progress' });
let localImportActive = demoOnly || new URLSearchParams(location.search).has('local');
function registerServedAsset(name, bytes) { return localImportActive ? 0 : add_asset(name, bytes); }

// The original glue-screen frames, extracted from the shipped archives into
// `assets/` next to this page. A browser cannot read an install directory, so
// serving the few files the menu needs is what lets it draw the real button art
// instead of a rectangle that resembles it.
//
// Each name here is the one `mainmenu::served_name` maps the game's own path to.
const GLUE = [
  ['menu/globalstrings.fdf', './assets/globalstrings.fdf'],
  ['menu/war3skins.txt', './assets/war3skins.txt'],
  ['menu/miscdata.txt', './assets/miscdata.txt'],
  ['menu/standardtemplates.fdf', './assets/standardtemplates.fdf'],
  ['menu/mainmenu.fdf', './assets/mainmenu.fdf'],
  ['menu/button.blp', './assets/button.blp'],
  ['menu/border.blp', './assets/border.blp'],
  ['menu/bg.blp', './assets/bg.blp'],
  // `Textures\WarcraftIII-logo-alpha.blp`, 512x256. Four-component JPEG whose
  // fourth component is alpha, so the artwork has a transparent field. It is
  // the *Reign of Chaos* logo and the expansion FDF comments its model out, so
  // a TFT menu should not draw it. See `mainmenu::LOGO_TEXTURE`.
  ['menu/logo.blp', './assets/logo.blp'],
];

// Hands the launcher the glue-screen art, then both main-menu scenes.
//
// The scenes are registered unconditionally rather than chosen by the page: the
// page does not know which build the user is targeting, and the app does. Both
// namespaces are cheap to register and an absent one is reported.
// Bounded-parallel fetch: same bytes, same per-file reporting, without the
// one-at-a-time round-trip waterfall (~90 scene textures on the launcher path).
async function fetchAll(items, worker, concurrency = 6) {
  const results = new Array(items.length);
  let next = 0;
  const lanes = Array.from({ length: Math.min(concurrency, items.length) }, async () => {
    while (next < items.length) { const i = next++; results[i] = await worker(items[i], i); }
  });
  await Promise.all(lanes);
  return results;
}

// Static glue/scene bytes do not depend on the initialized WASM module:
// fetch them in parallel with its download/compile instead of after it, so
// the ~90 file waterfall overlaps the multi-megabyte module. Workers only
// hold bytes (or the HTTP/error outcome); loadGlueArt registers them and
// reports in the same order once `add_asset` is available.
let glueBytesPromise = null;
function startStaticPrefetch() {
  if (!localImportActive) glueBytesPromise ??= fetchAllBytes();
  return glueBytesPromise;
}
async function fetchAllBytes() {
  const byUrl = new Map();
  const take = async (items, urlOf, concurrency = 6) => fetchAll(items, async item => {
    const url = urlOf(item);
    try {
      const r = await fetch(url);
      byUrl.set(url, r.ok ? { bytes: new Uint8Array(await r.arrayBuffer()) } : { status: r.status });
    } catch (error) { byUrl.set(url, { error }); }
  }, concurrency);
  await Promise.all([
    take(GLUE, ([, url]) => url),
    take(SCENES.flatMap(scene => [scene.url, ...scene.textures.map(file => `./assets/${scene.dir}/${file}`)]), url => url, 12),
    take(MENU_PANEL, ([, url]) => url),
  ]);
  return byUrl;
}

async function loadGlueArt() {
  const prefetched = await (startStaticPrefetch()?.catch(() => null) ?? null);
  const entryOf = url => prefetched?.get(url) ?? null;
  for (const [name, url] of GLUE) {
    const entry = entryOf(url);
    if (entry?.bytes) {
      const n = registerServedAsset(name, entry.bytes);
      say(`glue art ${name}: ${n} bytes -> ${stored_asset(name) ? 'readable' : 'NOT readable'}`);
    } else if (entry && 'status' in entry) say(`glue art ${url}: HTTP ${entry.status}`, true);
    else fail(`glue art ${url}`, entry?.error ?? new Error('static prefetch unavailable'));
  }

  try {
    await fetchAll(menu_font_files(), async (path) => {
      const alias = menu_font_alias(path);
      if (!alias) throw Error(`invalid derived font path ${path}`);
      const response = await fetch(`./assets/fonts/${encodeURIComponent(alias.split('/').at(-1))}`);
      if (!response.ok) throw Error(`${path}: HTTP ${response.status}`);
      registerServedAsset(alias, new Uint8Array(await response.arrayBuffer()));
      say(`menu font ${path}: derived from FDF and skin table`);
    });
  } catch (error) { fail('menu font binding', error); }

  // The logo model and its texture, for the expansion menu's entrance.
  const panelResults = MENU_PANEL.map(([name, url]) => {
    const entry = entryOf(url);
    if (!entry?.bytes) return false;
    registerServedAsset(name, entry.bytes);
    return true;
  });
  let panelOk = 0; const panelMissing = [];
  MENU_PANEL.forEach(([name], i) => { if (panelResults[i]) panelOk++; else panelMissing.push(name); });
  say(
    `menu-exp logo: ${panelOk}/${MENU_PANEL.length}` +
      (panelMissing.length ? `, absent: ${panelMissing.join(', ')}` : ''),
    panelMissing.length > 0,
  );

  for (const scene of SCENES) await loadScene(scene, entryOf);
  glueBytesPromise = null; // Release prefetched copies; the store holds its own.
}

// The expansion menu's own entrance sprite: the Frozen Throne logo. A separate
// namespace from the scene because it is separate art with its own model and
// texture — see `docs/re-notes/menu-panel.md`. Served names match
// `menu_panel::LOGO_MODEL_SERVED` / `LOGO_TEXTURE_SERVED`.
const MENU_PANEL = [
  ['menu-exp/warcraftiiilogo_exp.mdx', './assets/menu-exp/warcraftiiilogo_exp.mdx'],
  ['menu-exp/warcraftiiiftlogo.blp', './assets/menu-exp/warcraftiiiftlogo.blp'],
];

// The two shipped main-menu scenes. They are **different scenes in different
// archives** — see `docs/re-notes/main-menu-rendering.md` — so both are served
// and the app chooses by its target: the expansion ("The Frozen Throne") scene
// lives in `War3x.mpq` and is an iced scene, while the base ("Reign of Chaos")
// one is an Orc camp.
//
// The served name is the contract with the Rust side: the model is
// `<namespace>/<model file>` and each texture is `<namespace>/<lowercased
// basename>`.
const SCENES = [
  {
    label: 'menu3d (Reign of Chaos)',
    dir: 'menu3d',
    model: 'menu3d/mainmenu3d.mdx',
    url: './assets/menu3d/mainmenu3d.mdx',
    textures: [
    'anyhandleredwrapped.blp',
    'arrow_64.blp',
    'axebladebluesteel.blp',
    'banner_orc2.blp',
    'catails.blp',
    'clouds8x8.blp',
    'cloudstile2.blp',
    'critter_bird.blp',
    'dandilion.blp',
    'dirt1.blp',
    'dirt2c.blp',
    'dust3_thunder.blp',
    'dust3x.blp',
    'elwynnflower03a.blp',
    'elwynnflower03b.blp',
    'elwynnpoppy2skin.blp',
    'elwynnrock1skin.blp',
    'elwynnrock2skin.blp',
    'fishblue.blp',
    'fishgreen.blp',
    'grad1a.blp',
    'grasstuft.blp',
    'horn1.blp',
    'ladybug.blp',
    'metal2.blp',
    'pond_reflect2.blp',
    'shieldwood.blp',
    'shockwavewater1.blp',
    'swordbladegoldtrim.blp',
    'treebark.blp',
    'wetrock1.blp',
    'white32.blp',
    'wood.blp',
    ],
  },
  {
    label: 'menu3d-exp (The Frozen Throne)',
    dir: 'menu3d-exp',
    model: 'menu3d-exp/mainmenu3d_exp.mdx',
    url: './assets/menu3d-exp/mainmenu3d_exp.mdx',
    textures: [
    'albatross.blp',
    'blue_glow2.blp',
    'chains_silver.blp',
    'clouds8x8.blp',
    'clouds8x8fade.blp',
    'dust5a.blp',
    'frostwyrm.blp',
    'grad1.blp',
    'ice_ice.blp',
    'ice_icedull.blp',
    'ice_natural01.blp',
    'iceberg_new.blp',
    'lensflare1ax.blp',
    'ocean_h.01.blp',
    'ocean_h.02.blp',
    'ocean_h.03.blp',
    'ocean_h.04.blp',
    'ocean_h.05.blp',
    'ocean_h.06.blp',
    'ocean_h.07.blp',
    'ocean_h.08.blp',
    'ocean_h.09.blp',
    'ocean_h.10.blp',
    'ocean_h.11.blp',
    'ocean_h.12.blp',
    'ocean_h.13.blp',
    'ocean_h.14.blp',
    'ocean_h.15.blp',
    'ocean_h.16.blp',
    'ocean_h.17.blp',
    'ocean_h.18.blp',
    'ocean_h.19.blp',
    'ocean_h.20.blp',
    'ocean_h.21.blp',
    'ocean_h.22.blp',
    'ocean_h.23.blp',
    'ocean_h.24.blp',
    'ocean_h.25.blp',
    'ocean_h.26.blp',
    'ocean_h.27.blp',
    'ocean_h.28.blp',
    'ocean_h.29.blp',
    'ocean_h.30.blp',
    'shockwavewater1.blp',
    'sky2.blp',
    'snowflake.blp',
    'snowyrocksdull2.blp',
    'star32.blp',
    'white_64_foam1.blp',
    ],
  },
];

// Registers one scene's model and textures, and says plainly whether each was
// there. A surface that is absent is reported as absent rather than silently
// skipped: the app decides what to draw from what the store holds, so a missing
// texture has to be visible here or it becomes a flat-shaded geoset with no
// explanation.
async function loadScene(scene, entryOf) {
  let modelOk = false;
  const modelEntry = entryOf(scene.url);
  if (modelEntry?.bytes) {
    const n = registerServedAsset(scene.model, modelEntry.bytes);
    modelOk = stored_asset(scene.model) !== undefined;
    say(`${scene.model}: ${n} bytes -> ${modelOk ? 'readable' : 'NOT readable'}`);
  } else if (modelEntry && 'status' in modelEntry) {
    say(`${scene.model}: absent (HTTP ${modelEntry.status})`, true);
  } else {
    fail(scene.model, modelEntry?.error ?? new Error('static prefetch unavailable'));
  }

  const textureResults = scene.textures.map(file => {
    const entry = entryOf(`./assets/${scene.dir}/${file}`);
    if (!entry?.bytes) return false;
    registerServedAsset(`${scene.dir}/${file}`, entry.bytes);
    return true;
  });
  let got = 0; const missing = [];
  scene.textures.forEach((file, i) => { if (textureResults[i]) got++; else missing.push(file); });
  say(
    `${scene.label}: model ${modelOk ? 'ok' : 'MISSING'}, ` +
    `textures ${got}/${scene.textures.length}` +
    (missing.length ? `, absent: ${missing.slice(0, 5).join(', ')}${missing.length > 5 ? ' …' : ''}` : ''),
    !modelOk || missing.length > 0,
  );
}

const log = document.getElementById('log');

function say(line, bad = false) {
  const li = document.createElement('li');
  li.textContent = line;
  if (bad) {
    li.className = 'bad';
  }
  log.prepend(li);
  // Keep the visible log bounded; the wasm module keeps its own.
  while (log.children.length > 50) {
    log.lastElementChild.remove();
  }
}

function fail(where, err) {
  say(`${where}: ${err instanceof Error ? err.message : String(err)}`, true);
}

function setStagePlaceholder(text, state) {
  const placeholder = document.getElementById('stage-placeholder') ?? document.getElementById('demo-placeholder');
  if (!placeholder) return;
  if (text !== undefined) placeholder.textContent = text;
  if (state) placeholder.dataset.state = state;
  else delete placeholder.dataset.state;
}

try {
  startStaticPrefetch();
  if (demoOnly) {
    wasmLoading.update({ phase: 'Connecting to demo download' });
    const response = await fetchWasmModule(new URL('./pkg/peacecraft3_bg.wasm', import.meta.url));
    await init({ module_or_path: monitorWasmDownload(response, wasmLoading) });
    wasmLoading.complete('Demo ready. Choose your local files.');
  } else {
    isoLoading.update({ phase: 'Downloading PeaceCraft III and menu art' });
    await init();
  }
  if (demoOnly) enable_local_demo();
} catch (error) {
  const message = `Demo loading failed: ${error.message}`;
  wasmLoading.error(message);
  isoLoading.error(message);
  // The stage placeholder is the only on-screen explanation on this path
  // (the log sits in the collapsed panel on the launcher page). Say what
  // failed, that nothing else will respond, and give the one way onward as
  // a control instead of prose the user must act on without a button.
  setStagePlaceholder(`Loading failed — the menu did not start (${error.message}). No controls will respond. Use Reload to try again; if it keeps failing, check your connection and reload.`, 'error');
  fail('wasm module', error);
  for (const id of ['archives', 'client-module', 'self', 'drop', 'iso', 'iso-import', 'iso-cancel']) document.getElementById(id).disabled = true;
  const placeholder = document.getElementById('stage-placeholder') ?? document.getElementById('demo-placeholder');
  if (placeholder) {
    const retry = document.createElement('button');
    retry.type = 'button';
    retry.textContent = 'Reload and try again';
    retry.addEventListener('click', () => location.reload());
    placeholder.replaceChildren(placeholder.textContent, document.createElement('br'), retry);
  }
  throw error;
}
if (!demoOnly) {
  isoLoading.complete('PeaceCraft III loaded. Choose your local archives or ISO below.');
  setStagePlaceholder('Choose your local archives or ISO in the panel below to open the menu.');
  startStaticPrefetch();
}
say('wasm module loaded');

// Every archive the user picks is read into memory and opened there. Nothing is
// written anywhere: `add_archive` reports what the archive's own tables say.
for (const el of [document.getElementById('self'), document.getElementById('drop')]) {
  el.addEventListener('click', () => {
    if (isoBusy) return;
    try {
      if (el.id === 'self') {
        say(selftest());
        say(`Loaded archives and staged files: ${stored_assets().join(', ') || '(none)'}`);
      } else {
        if (!window.confirm('Clear all loaded game assets? Imported archives and menu files will be removed from memory. Re-import your local files to use the menu again.')) return;
        retainedLooseFiles = [];
        document.getElementById("client-module").value = "";
        say(`Cleared ${drop_assets()} loaded asset(s) from memory`);
        globalThis.peacecraft3Audio?.resetLocalAssets();
        refreshDemoControls();
        mapConfiguration?.refreshArchives();
        isoLoading.reset('Loaded assets cleared. Choose local files.');
      }
    } catch (err) {
      fail(el.id, err);
    }
  });
}

function localArchiveApi() {
  return {
    begin_archive_import_bound, client_module_request,
    begin_archive_import, cancel_archive_import, stage_archive, stage_client_image, commit_archive_import,
  };
}

// One optional client file may share this picker. Its bytes are staged with
// stage_client_image inside the archive transaction. An archive-only selection
// keeps the page's existing import.
let retainedLooseFiles = [];
function moduleOptions() {
  return { clientModuleFile: document.getElementById('client-module').files[0] ?? null,
    onClientModuleRequest(request) {
      document.getElementById('client-module-request').textContent = request?.status === 'available'
        ? `Optional module requested by this client: ${request.module_name}` : 'This client has no qualified optional module request.';
    } };
}
document.getElementById('client-module').addEventListener('change', async () => {
  if (retainedLooseFiles.length && !isoBusy) await importLooseFiles(retainedLooseFiles);
});
document.getElementById('archives').addEventListener('change', async ev => {
  retainedLooseFiles = [...ev.target.files];
  await importLooseFiles(retainedLooseFiles);
  ev.target.value = '';
});
let looseImportActive = false;
async function importLooseFiles(files) {
  if (demoOnly) {
    if (isoBusy || !files.length) return;
  } else if (!files.length) return;
  // Set synchronously before the first await: isoBusy is only raised later
  // (demoOnly branch after the module load, prepareTransaction for checked
  // imports), so a second picker change in between could start a concurrent
  // import interleaving add_archive/stage calls into one committed set.
  if (looseImportActive) return;
  looseImportActive = true;
  try {
    return await importLooseFilesLocked(files);
  } finally {
    looseImportActive = false;
  }
}
async function importLooseFilesLocked(files) {
  let classifyLocalArchiveSelection, importLocalArchives, localClientInputError;
  try { ({ classifyLocalArchiveSelection, importLocalArchives, localClientInputError } = await loadLocalArchives()); }
  catch (error) { fail('local archives module', error); return; }
  const selection = classifyLocalArchiveSelection(files);
  if (!selection.ok) {
    fail('local archives', localClientInputError(selection.reason));
    return;
  }
  const api = localArchiveApi();
  if (demoOnly) {
    isoController = new AbortController();
    isoState(true);
    isoLoading.update({ phase: 'Reading local archives', loadedBytes: 0 });
    try {
      const result = await importLocalArchives(files, api, {
        ...moduleOptions(),
        signal: isoController.signal,
        onArchiveProgress(progress) {
          isoLoading.update({
            phase: 'Reading local archives',
            loadedBytes: progress.loadedBytes,
            totalBytes: progress.totalBytes,
            totalReliable: true,
          });
        },
        async beforeCommit() {
          isoLoading.update({ phase: 'Validating authored dependencies locally' });
          await new Promise(resolve => setTimeout(resolve, 0));
        },
      });
      for (const line of result.diagnostics) say(line, true);
      await applyLocalAudio({ sourceName: files.map(file => file.name).join(', '), edition: null, build: null });
      refreshDemoControls();
      say('Local archives committed; available menus come from validated content');
      isoLoading.complete('Local archives imported. Available menus follow supplied content.');
    } catch (error) {
      isoLoading.error(error.name === 'AbortError' ? 'Import cancelled; current assets retained' : String(error));
      fail('local archives', error);
    } finally {
      isoState(false);
      }
    return;
  }
  if (selection.client && isoBusy) {
    fail('local archives', new Error('An import is already running.'));
    return;
  }
  let heldBusy = false;
  try {
    const result = await importLocalArchives(files, api, {
        ...moduleOptions(),
      archiveOnly: selection.client ? undefined : async (archives) => {
        for (const file of archives) {
          try {
            const bytes = new Uint8Array(await file.arrayBuffer());
            const summary = add_archive(file.name, bytes);
            say(summary, summary.startsWith('✕'));
          } catch (err) {
            fail(file.name, err);
          }
        }
      },
      prepareTransaction() {
        isoController = new AbortController();
        isoState(true);
        heldBusy = true;
        return { signal: isoController.signal };
      },
    });
    if (result.usedTransaction) {
      for (const summary of result.summaries) say(summary, summary.startsWith('✕'));
      for (const line of result.diagnostics) say(line, true);
      if (!result.summaries.some(s => s.startsWith('✕')) && !result.diagnostics.length) {
        say('Local archives imported.');
        isoLoading.complete('Local archives imported. The menu updates from the supplied files.');
        setStagePlaceholder('Archives imported. The menu updates from the supplied files.');
      }
    }
    mapConfiguration?.refreshArchives();
  } catch (error) {
    const retained = error.name === 'AbortError' ? new Error('Import cancelled; current assets retained') : error;
    isoLoading.error(error.name === 'AbortError' ? 'Import cancelled; current assets retained' : String(error));
    fail('local archives', retained);
  } finally {
    if (heldBusy) isoState(false);
  }
}

// Exported for the console, so the module's API can be poked at by hand: the
// same calls a future asset loader would make.
window.peacecraft3 = {
  add_archive,
  add_asset,
  drop_assets,
  selftest,
  stored_asset,
  begin_archive_import_bound, client_module_request, committed_client_module_identity,
  stored_assets, begin_archive_import, cancel_archive_import, stage_archive, stage_client_image,
  pending_archive_member, commit_archive_import, archive_member,
  asset_revision, menu_music_path, menu_font_files, menu_font_alias,
  // Lazy: loads the ISO chunk on first call; identical signatures.
  discoverIso: async (...args) => (await loadIsoModule()).discoverIso(...args),
  importIsoCandidates: async (...args) => (await loadIsoModule()).importIsoCandidates(...args),
  local_menu_editions, open_local_menu, active_local_menu_edition,
  menu_state,
};

if (!demoOnly) {
  const hideStagePlaceholder = () => { document.getElementById('stage-placeholder')?.remove(); };
  document.addEventListener('peacecraft3-intro-finished', hideStagePlaceholder, { once: true });
  const pollMenu = () => {
    try {
      const raw = menu_state();
      const state = raw ? JSON.parse(raw) : null;
      if (state && typeof state.screen === 'string' && state.screen !== '') { hideStagePlaceholder(); return; }
    } catch { return; }
    setTimeout(pollMenu, 500);
  };
  setTimeout(pollMenu, 500);
}

function refreshDemoControls() {
  if (!demoOnly) return;
  const select = document.getElementById('demo-edition');
  const start = document.getElementById('demo-start');
  const editions = local_menu_editions();
  const previous = select.value;
  select.replaceChildren();
  for (const edition of editions) {
    const option = document.createElement('option');
    option.value = edition;
    option.textContent = edition === 'roc' ? 'Reign of Chaos' : 'The Frozen Throne';
    select.append(option);
  }
  if (!editions.length) {
    select.append(new Option('Import local assets first', ''));
  } else {
    select.value = editions.includes(previous) ? previous : editions.at(-1);
  }
  select.disabled = start.disabled = isoBusy || editions.length === 0;
  const placeholder = document.getElementById('demo-placeholder');
  if (!editions.length) {
    document.getElementById('launcher-canvas').hidden = true;
    placeholder.hidden = false;
    setStagePlaceholder('Your menu appears here after importing local files.');
  } else if (document.getElementById('launcher-canvas').hidden) {
    placeholder.hidden = false;
    setStagePlaceholder(`Imported ${editions.map(e => e === 'roc' ? 'Reign of Chaos' : 'The Frozen Throne').join(' and ')}. Choose Open menu above to display it here.`);
  }
}
if (demoOnly) {
  document.getElementById('demo-start').addEventListener('click', () => {
    const edition = document.getElementById('demo-edition').value;
    try {
      open_local_menu(edition);
      document.getElementById('launcher-canvas').hidden = false;
      document.getElementById('demo-placeholder').hidden = true;
      document.getElementById('launcher-canvas').focus({ preventScroll: true });
      document.getElementById('stage').scrollIntoView({ block: 'start' });
    } catch (error) {
      fail('local menu', error);
      setStagePlaceholder(`Could not open the ${edition === 'roc' ? 'Reign of Chaos' : 'The Frozen Throne'} menu: ${error.message}. Import local files again, then choose Open menu.`, 'error');
      document.getElementById('demo-placeholder').hidden = false;
    }
  });
}

const isoInput = document.getElementById('iso');
const isoImport = document.getElementById('iso-import');
const isoCancel = document.getElementById('iso-cancel');
const isoProgress = document.getElementById('iso-progress');
const isoCandidates = document.getElementById('iso-candidates');
const isoProvenance = document.getElementById('iso-provenance');
let isoFile, isoDiscovery, isoController, isoBusy = false, installerDecoder, installerNeedsRestart = false;
function refreshIsoImport() {
  const hasSelection = isoCandidates.querySelector('input:checked') !== null;
  isoImport.disabled = isoBusy || !isoDiscovery?.candidates.length || !hasSelection;
}
isoCandidates.addEventListener('change', refreshIsoImport);
if (demoOnly) refreshDemoControls();
function isoState(busy) {
  isoBusy = busy; isoInput.disabled = busy;
  mapConfiguration?.setImportBusy(busy);
  document.getElementById('archives').disabled = busy;
  document.getElementById('client-module').disabled = busy;
  document.getElementById('drop').disabled = busy;
  isoCancel.disabled = !busy;
  refreshIsoImport();
  for (const input of isoCandidates.querySelectorAll('input')) input.disabled = busy;
  if (demoOnly) refreshDemoControls();
}
isoCancel.addEventListener('click', () => isoController?.abort());
function installerProgress(work) {
  isoLoading.update(work.phase === 'decode'
    ? { phase: 'Unpacking installer files locally', loadedBytes: work.decodedBytes, totalBytes: work.decodedTotal, totalReliable: true }
    : { phase: work.phase });
}
isoInput.addEventListener('change', async () => {
  const file = isoInput.files[0];
  if (!file || isoBusy) return;
  retainedLooseFiles = [];
  document.getElementById('client-module').value = '';
  isoFile = file; isoDiscovery = null; isoCandidates.replaceChildren();
  installerDecoder?.close(); installerDecoder = undefined; installerNeedsRestart = false;
  isoController = new AbortController(); isoState(true);
  isoLoading.update({ phase: 'Inspecting ISO locally' });
  let lastProgress = 0;
  try {
    const { discoverIso, defaultIsoCandidates } = await loadIsoModule();
    isoDiscovery = await discoverIso(file, { signal: isoController.signal, onProgress(work) {
      if (performance.now() - lastProgress > 100) {
        isoLoading.update({ phase: `Inspecting ISO locally (${work.reads} bounded reads)`, loadedBytes: work.bytesRead });
        lastProgress = performance.now();
      }
    } });
    if (!isoDiscovery.candidates.length && isoDiscovery.diagnostics.some(d => d.code === 'UNSUPPORTED_FREEARC')) {
      const { createInstallerDecoder } = await loadInstallerModule();
      installerDecoder = createInstallerDecoder({ onProgress: installerProgress });
      const inspected = await installerDecoder.inspect(file, isoDiscovery, isoController.signal);
      isoDiscovery = { ...isoDiscovery, candidates: inspected.candidates, installer: inspected.diagnostic };
    }
    isoProvenance.textContent = JSON.stringify({ provenance: isoDiscovery.provenance, diagnostics: isoDiscovery.diagnostics, installer: isoDiscovery.installer }, null, 2);
    const defaultCandidates = defaultIsoCandidates(isoDiscovery.candidates);
    isoDiscovery.candidates.forEach((candidate, index) => {
      const label = document.createElement('label'), input = document.createElement('input');
      input.type = 'checkbox'; input.value = String(index); input.checked = defaultCandidates.includes(candidate);
      label.append(input, document.createTextNode(` ${candidate.path} — ${candidate.archiveSize.toLocaleString()} bytes${candidate.validation === 'directory-only' ? ' (installer file; header checked during extraction)' : ` at ${candidate.offset}`}`));
      isoCandidates.append(label);
    });
    isoLoading.complete(isoDiscovery.installer
      ? `${isoDiscovery.candidates.length} MPQ-named installer files found. Imports use stored base files; language patches are not applied. ${defaultCandidates.length ? `${defaultCandidates.length} relevant archives selected by default.` : 'Choose archives; no unambiguous eligible set was found.'}`
      : `${isoDiscovery.candidates.length} readable MPQ archives found; ${defaultCandidates.length ? `${defaultCandidates.length} relevant archives selected by default` : 'choose archives'}; edition/build not established`);
    if (!isoDiscovery.candidates.length) {
      const codes = [...new Set(isoDiscovery.diagnostics.filter(d => d.code.startsWith('UNSUPPORTED_')).map(d => d.code))];
      isoLoading.error(`No readable MPQ archives found. ${codes.join(', ') || 'No supported payload signature'}. Import details show the local decoder blocker.`);
    }
    if (!isoDiscovery.candidates.length) say('No directly supported MPQ payload. See source diagnostics for the local decoder blocker.', true);
  } catch (error) {
    installerDecoder?.close(); installerDecoder = undefined;
    isoLoading.error(error.name === 'AbortError' ? 'Inspection cancelled; current assets retained' : String(error));
    fail('local ISO discovery', error);
  } finally { isoState(false); }
});
async function applyLocalAudio(provenance) {
  const sources = {};
  try {
    const metadataPath = 'UI\\SoundInfo\\UISounds.slk';
    const clickDescriptor = await loadClickDescriptor();
    const descriptor = clickDescriptor(archive_member(metadataPath), metadataPath);
    sources.click = { ...descriptor, blob: new Blob([archive_member(descriptor.path)]), provenance: { ...descriptor.provenance, source: provenance } };
  } catch (error) { fail('local click audio', error); }
  try {
    const path = menu_music_path();
    sources.music = { path, blob: new Blob([archive_member(path)]), provenance: { source: provenance, binding: 'existing native menu music contract', volume: 'original user setting unverified' } };
  } catch (error) { fail('local music', error); }
  if (!globalThis.peacecraft3Audio?.setLocalAssets) throw new Error('Local audio setter unavailable');
  globalThis.peacecraft3Audio.resetLocalAssets();
  try { await globalThis.peacecraft3Audio.setLocalAssets(sources); }
  catch (error) { fail('local audio format/codec', error); }
  say('Local music retains browser loop/volume policy; original user music-volume setting is unverified');
}
isoImport.addEventListener('click', async () => {
  if (isoBusy || !isoDiscovery) return;
  const selected = [...isoCandidates.querySelectorAll('input:checked')].map(input => isoDiscovery.candidates[Number(input.value)]);
  if (!selected.length) {
    isoLoading.error('Select at least one archive above, then choose Import selected archives again.');
    return;
  }
  isoController = new AbortController();
  const importSignal = isoController.signal;
  isoState(true);
  isoLoading.update({ phase: 'Reading selected MPQs locally', loadedBytes: 0 });
  const priorLocalMode = localImportActive; localImportActive = true;
  try {
    let result;
    if (isoDiscovery.installer) {
      if (!selected.length) throw new Error('Select at least one installer archive file');
      if (selected.some(c => c.archiveSize > 512 * 1024 * 1024) || selected.reduce((sum, c) => sum + c.archiveSize, 0) > 5 * 256 * 1024 * 1024)
        throw new Error('Selected installer archives exceed the local memory budget');
      if (installerNeedsRestart) {
        const { createInstallerDecoder } = await loadInstallerModule();
        installerDecoder?.close(); installerDecoder = createInstallerDecoder({ onProgress: installerProgress });
        await installerDecoder.inspect(isoFile, isoDiscovery, importSignal); installerNeedsRestart = false;
      }
      const extracted = await installerDecoder.extract(selected.map(c => c.id), importSignal);
      let clientModule = null;
      if (extracted.clientImage) {
        const bytes = new Uint8Array(await extracted.clientImage.file.arrayBuffer());
        importSignal.throwIfAborted();
        const demand = JSON.parse(client_module_request(bytes));
        if (demand.status === 'available') {
          const auxiliary = await installerDecoder.extractClientModule(extracted.extractionId, demand, importSignal);
          importSignal.throwIfAborted(); clientModule = auxiliary.module;
        }
        extracted.clientImage.bytes = bytes;
      }
      const { stageStoredInstallerFiles } = await loadInstallerModule();
      const staged = await stageStoredInstallerFiles(extracted.files, isoDiscovery.provenance.sourceName, {
        begin_archive_import_bound, client_module_request,
        begin_archive_import, cancel_archive_import, stage_archive, stage_client_image, commit_archive_import, stored_assets, asset_revision,
      }, {
        signal: importSignal,
        clientImage: extracted.clientImage ?? null,
        clientModule,
        onProgress(work) {
          isoLoading.update({ phase: work.phase === 'hydrate'
            ? 'Validating authored model dependencies locally'
            : `Validating extracted archive ${work.path}` });
        },
      });
      result = { provenance: { ...isoDiscovery.provenance, variant: extracted.variant, languagePatchesApplied: false,
        clientImageStatus: extracted.clientImageStatus, clientImageSource: extracted.clientImage?.source ?? null,
        clientImageRole: extracted.clientImage?.role ?? null },
        canonicalPaths: staged.canonicalPaths, revision: staged.revision, diagnostics: staged.diagnostics };
    } else { const { importIsoCandidates } = await loadIsoModule(); result = await importIsoCandidates(isoFile, isoDiscovery, selected, window.peacecraft3, { signal: importSignal, onProgress(work) {
      isoLoading.update(work.phase === 'hydrate' ? { phase: 'Validating authored model dependencies locally' } : { phase: 'Reading MPQs locally', loadedBytes: work.imported, totalBytes: work.total, totalReliable: true });
    } }); }
    localImportActive = true;
    isoProvenance.textContent = JSON.stringify(result, null, 2);
    for (const line of result.diagnostics) say(line, true);
    await applyLocalAudio(result.provenance);
    refreshDemoControls();
    isoLoading.complete(`Committed local assets at revision ${result.revision}; ${result.canonicalPaths.length} runtime paths. Edition/build unverified.`);
    window.dispatchEvent(new CustomEvent('peacecraft3-local-import', { detail: result }));
  } catch (error) {
    if (isoDiscovery.installer) installerNeedsRestart = true;
    isoLoading.error(error.name === 'AbortError' ? 'Import cancelled; current assets retained' : String(error));
    localImportActive = priorLocalMode;
    fail('local ISO import', error);
  } finally {
    if (isoDiscovery.installer) await installerDecoder?.cleanup().catch(error => fail('temporary local files', error));
    isoState(false);
  }
});

// Intro cinematic module registers peacecraft3Intro on first use only.
// The menu cannot be opened until glue art finishes below, so deferring this
// 3.3 KB module off the parse path costs nothing; a load failure is logged
// and the WASM intro guard treats the missing namespace as finished.
// intro.css (381 B) rides with the JS as a <link> injected here instead of
// inline <style> in <head>: demo.html never shows the intro (demoOnly) and
// index.html shows it only after glue art, so neither entry pays those bytes
// or the parse work before first paint.
if (!demoOnly) {
  const introCss = document.createElement('link');
  introCss.rel = 'stylesheet';
  introCss.href = './intro.css';
  document.head.append(introCss);
  import('./intro.js').catch(error => fail('intro module', error));
}

// Expose initialized APIs and attach controls before the larger scene assets
// arrive. Each renderer waits for its own required bytes in the memory store.
if (demoOnly) { isoState(false); document.getElementById('self').disabled = false; }
if (!localImportActive) await loadGlueArt();
else { glueBytesPromise = null; say('Local-only asset mode: waiting for an ISO or archive selection'); }

// Advanced panel is collapsed and disabled until this chunk arrives; a failed
// chunk leaves its controls disabled with a visible error instead of silently
// dropping the panel. Do not block first paint on it. The panel only exists on
// the demo page (index.html has no map-config controls), and only after the
// user opens it: gate the 7.5 KB (gz 2.4 KB) chunk on first toggle there, and
// never fetch it on pages without the panel. Native <details> toggling fires
// before the panel content becomes visible, so opening still installs before
// interaction; a load failure reports visibly and disables nothing else.
const mapConfigPanel = document.querySelector('.configuration-panel');
if (mapConfigPanel) {
  let mapConfigLoad = null;
  const loadMapConfigPanel = () => mapConfigLoad ??= loadMapConfiguration().then(({ installMapConfiguration }) => {
    mapConfiguration = installMapConfiguration({ api: {
      asset_revision, inspect_map_archive, submit_map_configuration, poll_map_configuration_result,
    } });
    mapConfiguration?.setImportBusy(isoBusy);
    window.addEventListener('pagehide', event => { if (!event.persisted) mapConfiguration?.dispose(); });
  }).catch(error => {
    fail('map configuration module', error);
    const status = document.getElementById('map-config-status');
    if (status) status.textContent = `Advanced map configuration unavailable: ${error.message}`;
  });
  if (mapConfigPanel.open) loadMapConfigPanel();
  else mapConfigPanel.addEventListener('toggle', () => { if (mapConfigPanel.open) loadMapConfigPanel(); }, { once: false });
}
