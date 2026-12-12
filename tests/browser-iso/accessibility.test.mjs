import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

// WCAG 2.2 AA guards for the two entry pages and the deferred intro.
// Pins the barriers fixed in the a11y pass so they cannot regress:
//  - 1.3.1 / 2.4.6 landmarks and headings on the launcher (was: no h1, no main,
//    stage reordered before the panel with CSS `order: -1`)
//  - 2.4.3 focus order: canvas is the tab stop, stage is programmatic only
//  - 2.4.7 visible focus on every element incl. canvas (was: canvas excluded)
//  - 1.4.11 control contrast (was: #655738 borders at ~2.6:1)
//  - 2.5.8 target size (was: 17.6px checkboxes, sub-44px file buttons)
//  - 2.3.3 / 2.2.2 reduced motion for the autoplay cinematic (was: autoplay)
//  - 4.1.3 status announcements without flooding (progress precedes live text)
//  - 3.3.1 / 3.3.3 form errors tied to fields with aria-invalid + focus move

async function page(name) {
  return readFile(new URL(`../../web/${name}`, import.meta.url), 'utf8');
}

// WCAG relative luminance / contrast ratio for the sRGB hex tokens below.
function luminance(hex) {
  const rgb = [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map(v => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
}
function ratio(a, b) {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

test('launcher exposes a main landmark, one h1, and DOM focus order matching visual order', async () => {
  const html = await page('index.html');
  assert.match(html, /<main id="layout">/, 'launcher must have a main landmark');
  assert.equal((html.match(/<h1[\s>]/g) ?? []).length, 1, 'launcher must have exactly one h1');
  assert.match(html, /<h1 class="visually-hidden">PeaceCraft III launcher<\/h1>/);
  assert.doesNotMatch(html, /#stage \{ order: -1/, 'stage must not be reordered before the panel: focus order would invert');
  const stageAt = html.indexOf('id="stage"');
  const panelAt = html.indexOf('Local game archives');
  assert.ok(stageAt !== -1 && panelAt !== -1 && stageAt < panelAt, 'stage precedes the panel in DOM and visually');
});

test('canvas is the single tab stop; stage is programmatic focus only', async () => {
  for (const entry of ['index.html', 'demo.html']) {
    const html = await page(entry);
    assert.match(html, /id="stage" tabindex="-1"/, `${entry}: stage must not be a second tab stop`);
    assert.match(html, /id="launcher-canvas"[^>]*tabindex="0"/, `${entry}: canvas must be tabbable (winit sets none)`);
    assert.match(html, /id="launcher-canvas"[^>]*aria-describedby="canvas-hint"/, `${entry}: canvas must describe its keyboard path`);
    assert.match(html, /id="canvas-hint" class="visually-hidden"/, `${entry}: canvas hint must exist`);
  }
});

test('every focusable element has a visible focus indicator, including the canvas', async () => {
  const index = await page('index.html');
  assert.doesNotMatch(index, /:focus-visible:not\(canvas\)/, 'canvas must not be excluded from the focus ring');
  assert.match(index, /#launcher-canvas:focus-visible/, 'canvas focus ring must be inset, not clipped');
  const demo = await page('demo.html');
  assert.match(demo, /#launcher-canvas:focus-visible/, 'demo canvas focus ring must be inset');
});

test('skip links land outside the canvas game surface', async () => {
  const index = await page('index.html');
  assert.match(index, /class="skip" href="#archives"/, 'launcher skip must target the archive panel');
  const demo = await page('demo.html');
  assert.match(demo, /class="skip" href="#import-title"/, 'demo skip must target the import heading, not a file input inside the canvas flow');
  assert.match(demo, /<h2 id="import-title" tabindex="-1">/, 'skip target heading must accept programmatic focus');
});

test('control borders and focus meet 3:1; text meets 4.5:1 on its background', async () => {
  // Launcher strong edge replaces --edge for borders: #9a865c on panel #111315
  // and field #101214 must clear 3:1 (WCAG 1.4.11); #655738 sat at ~2.6:1.
  assert.ok(ratio('#9a865c', '#111315') >= 3, `launcher edge on panel ${ratio('#9a865c', '#111315')}`);
  assert.ok(ratio('#9a865c', '#101214') >= 3, `launcher edge on field ${ratio('#9a865c', '#101214')}`);
  assert.ok(ratio('#fcd313', '#101214') >= 4.5, 'launcher button text on field');
  assert.ok(ratio('#e8dcbb', '#06090c') >= 4.5, 'launcher stage text');
  assert.ok(ratio('#b8a888', '#111315') >= 4.5, 'launcher hint text on panel');
  // Demo focus token darkened to the accent-hover ink: #5f4700 on paper #efe9d8.
  assert.ok(ratio('#5f4700', '#efe9d8') >= 4.5, `demo focus on paper ${ratio('#5f4700', '#efe9d8')}`);
  assert.ok(ratio('#7a5c00', '#efe9d8') >= 4.5, 'demo accent text on paper');
  assert.ok(ratio('#fff7dc', '#7a5c00') >= 4.5, 'demo primary button text');
  const demo = await page('demo.html');
  assert.doesNotMatch(demo, /--focus: #8a6d00/, 'demo focus token must stay the >=4.5:1 ink');
  const index = await page('index.html');
  assert.match(index, /--edge-strong: #9a865c/, 'launcher strong edge token must exist');
});

test('interactive targets meet the 24px minimum and headings scale with text', async () => {
  const demo = await page('demo.html');
  assert.match(demo, /input\[type=checkbox\] \{ width: 1\.5rem/, 'demo checkboxes must be >=24px');
  assert.match(demo, /#iso-candidates label \{[^}]*min-height: 44px/, 'demo candidate rows must be >=44px tall');
  const index = await page('index.html');
  assert.match(index, /#iso-candidates input\[type="checkbox"\][^}]*width: 24px/, 'launcher checkboxes must be >=24px');
  assert.doesNotMatch(index, /legend \{[^}]*font-size: 20px/, 'legend must scale in rem, not fixed px');
  assert.doesNotMatch(index, /#log \{[^}]*font: 13px/, 'log must scale in rem, not fixed px');
});

test('progress elements precede their live text and carry labels', async () => {
  const demo = await page('demo.html');
  const statusAt = demo.indexOf('id="wasm-status"');
  const progressAt = demo.indexOf('id="wasm-progress"');
  assert.ok(statusAt !== -1 && progressAt !== -1 && statusAt < progressAt,
    'demo wasm status must precede its progress so AT announces text before value');
  assert.match(demo, /<label for="wasm-progress">Demo loading<\/label>/);
  const index = await page('index.html');
  assert.match(index, /for="iso-byte-progress"/, 'launcher progress must have a label element');
  assert.match(index, /id="iso-byte-progress" aria-describedby="iso-progress"/);
});

test('both pages honour reduced motion and forced colours', async () => {
  for (const entry of ['index.html', 'demo.html']) {
    const html = await page(entry);
    assert.match(html, /@media \(prefers-reduced-motion: reduce\)/, `${entry} must handle prefers-reduced-motion`);
    assert.match(html, /@media \(forced-colors: active\)/, `${entry} must handle forced-colors mode`);
  }
});

test('intro cinematic respects reduced motion, pauses, and describes itself', async () => {
  const js = await page('intro.js');
  assert.match(js, /prefers-reduced-motion/, 'intro must check prefers-reduced-motion before autoplay');
  assert.match(js, /reason = 'reduced-motion'/, 'intro must report the reduced-motion skip, not swallow it');
  assert.match(js, /Pause cinematic/, 'intro must offer a pause control (WCAG 2.2.2)');
  assert.match(js, /aria-describedby/, 'intro video must be described for screen readers');
  assert.match(js, /no captions/, 'intro copy must state the absence of captions honestly');
  const css = await page('intro.css');
  assert.match(css, /\.intro-toggle/, 'intro pause control must be styled');
  assert.match(css, /@media \(forced-colors: active\)/, 'intro controls must survive forced-colors mode');
});

test('map configuration ties errors to fields with aria-invalid and focus movement', async () => {
  const js = await page('map-configuration.js');
  assert.match(js, /setAttribute\('aria-invalid', 'true'\)/, 'invalid fields must be marked');
  assert.match(js, /\.focus\(/, 'focus must move to the first invalid field');
  const demo = await page('demo.html');
  assert.match(demo, /id="map-config-limit"[^>]*aria-describedby="[^"]*map-config-status/, 'limit errors must be described by the status output');
  assert.match(demo, /id="map-config-file"[^>]*aria-describedby="[^"]*map-config-status/, 'file errors must be described by the status output');
  assert.match(demo, /id="map-config-ordinal"[^>]*aria-describedby="map-config-archive"/, 'ordinal errors must be described by the archive output');
});

test('demo logo image is decorative with a text heading equivalent', async () => {
  const demo = await page('demo.html');
  assert.match(demo, /<img class="brand-mark"[^>]*alt=""/, 'logo image inside h1 must be decorative');
  assert.match(demo, /<span class="visually-hidden">PeaceCraft III<\/span>/, 'h1 must carry the text name');
});

test('ISO candidate groups are labelled groups on both pages', async () => {
  for (const entry of ['index.html', 'demo.html']) {
    const html = await page(entry);
    assert.match(html, /id="iso-candidates"[^>]*role="group"[^>]*aria-label="Archives found in the ISO"/,
      `${entry}: candidate checkboxes need a group label`);
  }
});
