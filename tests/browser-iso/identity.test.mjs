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
  for (const stray of ['#796742', '#ffd273']) {
    assert.ok(!pages['index.html'].includes(stray), `launcher stray colour ${stray} must stay tokenised`);
  }
  assert.doesNotMatch(pages['index.html'], /#c9b58e|#ebd9ab/, 'launcher stage text must match the demo tokens');
  assert.doesNotMatch(pages['demo.html'], /#796225|#d9c9a0/, 'demo must not restate selection/hover colours');
  // The logo is the heading; a second text rendering is duplicate identity.
  assert.equal((pages['demo.html'].match(/alt="PeaceCraft III"/g) ?? []).length, 1);
  assert.doesNotMatch(pages['demo.html'], /<h1>PeaceCraft III<\/h1>/);
});

test('intro skin keeps the launcher gold treatment and no template motion', async () => {
  const css = await readFile(new URL('../../web/intro.css', import.meta.url), 'utf8');
  assert.match(css, /\.intro-skip \{[^}]*#fcd313/, 'skip button must carry the launcher gold');
  assert.match(css, /\.intro-skip \{[^}]*#655738/, 'skip button must carry the launcher edge');
  assert.doesNotMatch(css, /linear-gradient|radial-gradient|backdrop-filter|box-shadow|border-radius|@keyframes|animation\s*:|transition\s*:/);
});
