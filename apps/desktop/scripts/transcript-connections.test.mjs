// Uses the browser preview fixtures: node scripts/ui-preview.mjs --fixtures
import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';

const browserName = process.env.DIAL_UI_BROWSER ?? 'chromium';
const browserType = { chromium, webkit }[browserName];
assert.ok(browserType, `Unknown UI test browser: ${browserName}`);
let server, browser;
before(async () => {
  server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
  await server.listen();
  browser = await browserType.launch();
});
after(async () => { await browser?.close(); await server?.close(); });

async function demo(t, options = {}) {
  const page = await browser.newPage({ viewport: { width: 1200, height: 1000 }, ...options });
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/dev/ui-preview.html?state=demo&expand=0&settled&theme=dark`);
  await page.locator('.turn-summary .files .file').first().waitFor();
  return page;
}

test(`${browserName}: a changed file points to the work that changed it, by pointer and by keyboard`, async t => {
  const page = await demo(t);
  const chip = page.locator('.turn-summary .files .file').first();
  const run = page.locator('.work.linked');
  await chip.hover();
  await run.waitFor();
  assert.equal(await run.count(), 1, 'only the run that changed the file');
  await page.mouse.move(0, 0);
  await run.waitFor({ state: 'detached' });
  await chip.focus();
  await run.waitFor();
  await run.locator('.work-line').click();
  await chip.hover();
  await page.locator('.tool.linked, .routine.linked').first().waitFor();
  assert.equal(await run.count(), 0, 'an open run lets its calls answer');
});

test(`${browserName}: each check result keeps its own tone`, async t => {
  const page = await demo(t);
  const parts = page.locator('.turn-summary').first().locator('.part');
  assert.deepEqual(await parts.evaluateAll(els => els.map(el => [el.textContent, el.classList[1]])), [
    ['1 regression', 'failed'], ['1 failed', 'failed'], ['1 pre-existing failure', 'partial'],
    ['1 stale', 'partial'], ['1 not run', 'partial'], ['1 passed', 'passed'],
  ]);
});

test(`${browserName}: outages stand apart from routine notices, and task items draw their box`, async t => {
  const page = await demo(t);
  const loud = page.locator('.work-notice.attention');
  await loud.filter({ hasText: 'Omni · Offline' }).locator('code').getByText('dial omni install').waitFor();
  assert.equal(await loud.filter({ hasText: 'Switched to' }).count(), 1);
  assert.equal(await loud.filter({ hasText: 'Thinking effort' }).count(), 0);
  assert.deepEqual(await page.locator('.task-item .task-box').evaluateAll(els => els.map(el => el.getAttribute('aria-label'))), ['Done', 'Not done']);
});

test(`${browserName}: reduced motion opens calls and moves the tab highlight without animation`, async t => {
  const page = await demo(t, { reducedMotion: 'reduce' });
  await page.locator('.k-work .work-line').first().click();
  await page.locator('.k-work .routine[aria-expanded=false]').first().click();
  assert.deepEqual(await page.locator('.calls').filter({ has: page.locator('.call') }).first().evaluate(el =>
    [getComputedStyle(el, '::before').animationName, getComputedStyle(el.querySelector('.call')).animationName]), ['none', 'none']);
  const thumb = page.locator('.kind-compare .thumb').first();
  await thumb.waitFor();
  assert.equal(await thumb.evaluate(el => getComputedStyle(el).transitionProperty), 'none');
});

test(`${browserName}: the sidebar marker travels to the chat being opened`, async t => {
  const page = await demo(t);
  const rows = page.locator('.sidebar .session:not(.collab-session)');
  await rows.first().waitFor();
  const moved = await page.evaluate(async () => {
    const calls = [];
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (frames, options) {
      if (options?.pseudoElement === '::before') calls.push([this.classList.contains('selected'), frames[0].transform]);
      return animate.call(this, frames, options);
    };
    const { sessions } = window.__preview.snap;
    const from = sessions.findIndex(s => s.selected);
    const to = sessions.findIndex((s, i) => i > from && !s.pinned);
    window.__preview.patch({ sessions: sessions.map((s, i) => ({ ...s, selected: i === to })) });
    await new Promise(done => setTimeout(done, 200));
    return calls;
  });
  assert.equal(moved.length, 1);
  assert.equal(moved[0][0], true);
  assert.match(moved[0][1], /^translateY\(-\d/);
});
