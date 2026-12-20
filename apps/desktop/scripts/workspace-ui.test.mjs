import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import { test, before, after } from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';
import { benchmarkExtras, measure } from './workspace-bench.mjs';

const benchmark = process.argv.includes('--benchmark');
const name = process.env.DIAL_UI_BROWSER ?? 'chromium';
const engine = { chromium, webkit }[name];
assert.ok(engine?.launch, `Unknown browser: ${name}`);
const out = `.tmp/workspace-ui/${name}`;
let browser, server, url;

before(async () => {
  server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
  await server.listen();
  url = `http://127.0.0.1:${server.httpServer.address().port}/dev/ui-preview.html?state=idle`;
  browser = await engine.launch();
  await mkdir(out, { recursive: true });
});
after(async () => {
  try { await browser?.close(); } finally { await server?.close(); }
});

async function scenario(t, width) {
  const page = await browser.newPage({ viewport: { width, height: 800 }, reducedMotion: 'reduce' });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => {
    try {
      assert.deepEqual(errors, []);
      assert.equal(await page.evaluate(() => window.__preview.calls.includes('send_prompt')), false);
    } finally { await page.close(); }
  });
  page.setDefaultTimeout(10000);
  assert.ok((await page.goto(url)).ok());
  await page.locator('textarea[data-prompt]').waitFor();
  return page;
}

async function capture(page, id) {
  const layout = await page.evaluate(() => Array.from(document.querySelectorAll('.main, .sidebar, .inspector, [role="dialog"], textarea[data-prompt]'), el => ({
    element: el.className || el.tagName, bounds: el.getBoundingClientRect().toJSON(), scrollWidth: el.scrollWidth,
  })));
  await page.screenshot({ path: `${out}/${id}.png`, animations: 'disabled' });
  await writeFile(`${out}/${id}.json`, JSON.stringify({ layout, accessibility: await page.locator('body').ariaSnapshot() }, null, 2));
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
}

test(`${name}: respond to keyboard input with a long conversation`, async t => {
  const page = await scenario(t, 1280);
  await page.evaluate(() => {
    const p = window.__preview;
    const entries = Array.from({ length: 1000 }, (_, i) => ({ ...p.snap.entries[i % 2], text: `Workspace message ${i}` }));
    p.patch({ entries });
  });
  await page.getByText('Workspace message 999', { exact: true }).waitFor();
  await page.evaluate(() => document.fonts.ready.then(() => true));
  const palette = page.getByRole('dialog', { name: 'Command palette' });
  const times = { composer: [], palette: [] };
  const count = benchmark ? 30 : 1;
  for (let i = 0; i <= count; i++) {
    const prompt = page.locator('textarea[data-prompt]');
    const input = await measure('composer', prompt, 'x');
    const open = await measure('palette', prompt, 'ControlOrMeta+k');
    assert.ok(await palette.getByRole('combobox').isVisible());
    if (i === 0) await capture(page, 'palette');
    else { times.composer.push(input); times.palette.push(open); }
    await page.keyboard.press('Escape');
    await palette.waitFor({ state: 'hidden' });
  }
  assert.equal(await page.locator('textarea[data-prompt]').inputValue(), 'x'.repeat(count + 1));
  if (!benchmark) return;
  const extras = await benchmarkExtras(await scenario(t, 1280), count);
  assert.deepEqual(Object.keys(extras).sort(), ['commandLens', 'editorTyping', 'sessionSwitch', 'workerUpdate']);
  const report = { browser: name, version: browser.version(), platform: process.platform, entries: 1000, samples: count, ms: {} };
  for (const [action, samples] of Object.entries({ ...times, ...extras })) {
    assert.equal(samples.length, count, `${action}: missing samples`);
    assert.ok(samples.every(ms => Number.isFinite(ms) && ms > 0), `${action}: invalid sample`);
    const sorted = [...samples].sort((a, b) => a - b);
    const percentile = p => sorted[Math.ceil(p * count) - 1];
    report.ms[action] = { p50: percentile(.5), p95: percentile(.95), max: sorted.at(-1), samples };
    t.diagnostic(`${action} p50 ${percentile(.5).toFixed(1)} ms, p95 ${percentile(.95).toFixed(1)} ms`);
  }
  await writeFile(`${out}/benchmark.json`, JSON.stringify(report, null, 2));
  if (process.env.DIAL_UI_P95_MS !== undefined) {
    const limit = Number(process.env.DIAL_UI_P95_MS);
    assert.ok(Number.isFinite(limit) && limit > 0, 'Expected a positive DIAL_UI_P95_MS');
    for (const [action, result] of Object.entries(report.ms)) assert.ok(result.p95 <= limit, `${action} p95 exceeds ${limit} ms`);
  }
});

test(`${name}: docked worker activity stays interactive across panel switches and narrow layouts`, async t => {
  const page = await scenario(t, 1300);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
    ipc.invoke = (cmd, args) => cmd === 'watch_workers' ? Promise.resolve([
      { id: 'task-1', watchToken: 'a', name: 'Test writer', task: 'Cover rate limits', status: 'running', phase: 'editing' },
      { id: 'task-2', watchToken: 'b', name: 'Docs', status: 'done' },
    ]) : original(cmd, args);
  });
  const button = name => page.getByRole('button', { name, exact: true });
  const toggle = button('Plan and changes');
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.click();
  // Use the keyboard's actual focus chain. Locator.press on a menu item can
  // move focus independently of the popup's initial focus and hide a race.
  const more = button('More panels');
  const item = label => page.getByRole('menuitem', { name: label, exact: true });
  const focused = locator => locator.and(page.locator(':focus')).waitFor();
  await more.click({ trial: true });
  await more.press('Enter');
  await focused(item('Activity'));
  await page.keyboard.press('ArrowDown');
  await focused(item('Workers'));
  await page.keyboard.press('Enter');
  await page.getByRole('menu').waitFor({ state: 'hidden' });
  await button('Dock Workers').waitFor();
  const search = page.getByRole('searchbox', { name: 'Search workers' });
  await search.fill('writer');
  await button('Dock Workers').press('Enter');
  const dock = page.locator('.block.dock');
  await dock.getByText('Test writer', { exact: true }).waitFor();
  assert.equal(await dock.getByText('Docs', { exact: true }).count(), 0);
  await page.locator('textarea[data-prompt]').press('ControlOrMeta+Shift+e');
  await button('Dock Files').waitFor();
  assert.equal(await search.inputValue(), 'writer');
  await search.clear();
  await dock.getByText('Docs', { exact: true }).waitFor();
  await capture(page, 'workers-files');
  await page.setViewportSize({ width: 920, height: 660 });
  await button('Undock Workers').focus();
  await capture(page, 'workers-narrow');
  const files = await button('Dock Files').boundingBox(), workers = await button('Undock Workers').boundingBox();
  assert.ok(files && workers && files.y + files.height <= workers.y && workers.y + workers.height <= 660);
  await page.keyboard.press('Enter');
  await button('Dock Workers').waitFor();
  assert.equal(await dock.count(), 0);
});

test(`${name}: persistent shell requires explicit opening and confirmed closure`, async t => {
  const page = await scenario(t, 1100);
  if (!await page.evaluate(() => /Mac|Linux/.test(navigator.platform))) return t.skip('Unix shell host only');
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
    window.shellEvents = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'terminal_open') {
        window.shellEvents.push(['open', args.persistent]);
        return window.shellEvents.length;
      }
      if (cmd === 'terminal_close') return void window.shellEvents.push(['close', args.id, args.detach]);
      if (cmd === 'terminal_resize') return;
      return original(cmd, args);
    };
  });
  const button = name => page.getByRole('button', { name, exact: true });
  const toggle = button('Plan and changes');
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.click();
  await button('Terminal').click();
  await page.waitForFunction(() => window.shellEvents.length === 1);
  assert.deepEqual(await page.evaluate(() => window.shellEvents), [['open', false]]);
  await button('Persistent shell').press('Enter');
  await page.getByText(/Stays running after quitting Dial/).waitFor();
  await capture(page, 'persistent');
  const tab = page.getByRole('tab', { name: 'Persistent', exact: true });
  await tab.press('Delete');
  await button('Cancel').click();
  assert.deepEqual(await page.evaluate(() => window.shellEvents), [['open', false], ['open', true]]);
  await tab.press('Delete');
  await button('Close shell').click();
  await page.waitForFunction(() => window.shellEvents.length === 3);
  assert.deepEqual(await page.evaluate(() => window.shellEvents[2]), ['close', 2, false]);
});

test(`${name}: minimum panel keeps file, Git and browser controls reachable`, async t => {
  const page = await scenario(t, 800);
  const button = name => page.getByRole('button', { name, exact: true });
  const toggle = button('Plan and changes');
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.click();
  const panel = page.locator('aside.inspector');
  const fits = async () => assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth));
  await button('Changes').press('Enter');
  const sync = button('Sync & stash');
  await sync.waitFor();
  assert.equal(await sync.getAttribute('aria-expanded'), 'false');
  await sync.press('Enter');
  await button('Fetch').waitFor();
  await fits();
  await sync.press('Space');
  await capture(page, 'changes-minimum');
  await button('Files').press('Enter');
  const entry = panel.getByRole('button', { name: 'README.md', exact: true });
  await entry.press('Enter');
  const close = button('Close the file');
  await close.and(page.locator(':focus')).waitFor();
  await fits();
  await capture(page, 'file-minimum');
  await close.press('Enter');
  await entry.and(page.locator(':focus')).waitFor();
  await button('Browser').press('Enter');
  const address = panel.getByRole('textbox', { name: 'Address' });
  await address.focus();
  assert.ok((await address.boundingBox()).width >= 150);
  await fits();
  await capture(page, 'browser-minimum');
});
