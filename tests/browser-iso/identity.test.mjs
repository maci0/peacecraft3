import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

// The shipped pages carry a deliberate ink/gold-on-parchment identity derived
// from docs/branding/peacecraft3-logo.png (see tools/derive-brand-assets.py).
// This guard refuses re-entry of the generated-template cluster: framework
// gradients, blur, shadows, rounded corners, entrance animation, and stock
// type stacks. It also pins the two pages to one shared stage palette so the
// launcher and the demo cannot drift apart again.
test('entry pages keep the logo-derived identity with no template decoration', async () => {
  const cluster = /linear-gradient|radial-gradient|conic-gradient|backdrop-filter|box-shadow|border-radius|@keyframes|animation\s*:|transition\s*:|Inter|system-ui|ui-sans-serif|tailwind|shadcn/;
  const pages = {};
  for (const entry of ['index.html', 'demo.html']) {
    const html = await readFile(new URL(`../../web/${entry}`, import.meta.url), 'utf8');
    pages[entry] = html;
    assert.doesNotMatch(html, cluster, `${entry} picked up a template default`);
    assert.match(html, /href="\.\/brand\/favicon-32\.png"/, `${entry} must ship the derived favicon`);
    assert.match(html, /property="og:image" content="\.\/brand\/social\.png"/, `${entry} must ship the derived social image`);
    assert.match(html, /tools\/derive-brand-assets\.py/, `${entry} must cite the brand derivation`);
    assert.doesNotMatch(html, /Supercharge|Seamlessly|Effortlessly|Blazing fast|Oops|🚀|✨|⚡/, `${entry} carries generated microcopy`);
  }
  // One shared token set: stage colours and the focus/error/selection values
  // are defined once per page with identical values, never per-view strays.
  for (const [token, value] of [
    ['--bg', '#06090c'], ['--gold', '#fcd313'], ['--edge', '#655738'],
    ['--text', '#e8dcbb'], ['--dim', '#b8a888'],
  ]) {
    assert.ok(pages['index.html'].includes(`${token}: ${value}`), `launcher must define ${token}: ${value}`);
  }
  for (const value of ['#06090c', '#e8dcbb', '#b8a888']) {
    assert.ok(pages['demo.html'].includes(value), `demo must reuse launcher stage colour ${value}`);
  }
  for (const stray of ['#796742', '#ffd273', '#24231d']) {
    assert.ok(!pages['index.html'].includes(stray), `launcher stray colour ${stray} must stay tokenised`);
  }
  // #101214 is allowed exactly once, as the --field token definition;
  // every use must go through var(--field), never a raw background.
  assert.equal(pages['index.html'].match(/#101214/g)?.length ?? 0, 1, 'launcher field ink must be defined once as --field');
  assert.doesNotMatch(pages['index.html'], /background:\s*#(?:101214|24231d)/, 'launcher fields must use var(--field), not raw hex');
  assert.doesNotMatch(pages['index.html'], /#c9b58e|#ebd9ab/, 'launcher stage text must match the demo tokens');
  // WCAG 1.4.11: control borders at >=3:1 on their panel/field backgrounds.
  // --edge #655738 is 2.6:1 there; the strong edge token is the visible border.
  assert.match(pages['index.html'], /--edge-strong: #9a865c/, 'launcher strong edge must meet 3:1 control contrast');
  assert.doesNotMatch(pages['demo.html'], /#796225|#d9c9a0/, 'demo must not restate selection/hover colours');
  // The logo is the heading; a second text rendering is duplicate identity.
  assert.equal((pages['demo.html'].match(/alt=""/g) ?? []).length, 1, 'brand logo image is decorative; the h1 carries a text equivalent');
  assert.match(pages['demo.html'], /<span class="visually-hidden">PeaceCraft III<\/span>/, 'demo h1 must expose a text equivalent for the logo image');
  assert.doesNotMatch(pages['demo.html'], /<h1>PeaceCraft III<\/h1>/);
});

test('native launcher shares the web ink/gold tokens with square corners', async () => {
  // crates/peacecraft3/src/launch_gui.rs is the native settings surface.
  // It must carry the same logo-derived family as web/index.html — not its
  // own grey-blue palette — and square corners, not the rounded-card /
  // pill cluster. Values are the sRGB floats of the web hex tokens.
  const rs = await readFile(new URL('../../crates/peacecraft3/src/launch_gui.rs', import.meta.url), 'utf8');
  for (const [name, srgb] of [
    ['BG_APP', '0.0235, 0.0353, 0.0471'], ['BG_CARD', '0.0667, 0.0745, 0.0824'],
    ['BG_FIELD', '0.0627, 0.0706, 0.0784'], ['BORDER', '0.3961, 0.3412, 0.2196'],
    ['BORDER_STRONG', '0.9882, 0.8275, 0.0745'], ['TEXT', '0.9098, 0.8627, 0.7333'],
    ['TEXT_DIM', '0.7216, 0.6588, 0.5333'], ['WARN', '1.0, 0.6980, 0.4784'],
  ]) {
    assert.ok(rs.includes(`const ${name}`) && rs.includes(srgb), `native launcher ${name} must be ${srgb} (web token)`);
  }
  assert.doesNotMatch(rs, /BorderRadius::all\(Val::Rem\(0\.(?:75|375)\)\)/, 'native launcher must keep square corners, not rounded cards/pills');
  assert.doesNotMatch(rs, /tint\("Check for updates"/, 'disabled update control must not promise a check that does not exist');
});

test('intro skin keeps the launcher gold treatment and no template motion', async () => {
  const css = await readFile(new URL('../../web/intro.css', import.meta.url), 'utf8');
  assert.match(css, /\.intro-skip \{[^}]*#fcd313/, 'skip button must carry the launcher gold');
  assert.match(css, /prefers-reduced-motion/, 'intro must honour prefers-reduced-motion');
  assert.match(css, /\.intro-skip \{[^}]*#655738/, 'skip button must carry the launcher edge');
  assert.doesNotMatch(css, /linear-gradient|radial-gradient|backdrop-filter|box-shadow|border-radius|@keyframes|animation\s*:|transition\s*:/);
});
