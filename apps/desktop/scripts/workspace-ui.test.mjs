import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import { test, before, after } from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';
import { benchmarkExtras, measure } from './workspace-bench.mjs';

const benchmark = process.argv.includes('--benchmark');
// Slowest acceptable p95 from key press to the frame after the result, in ms. Typing must feel
// instant; opening or switching something may take a little longer. DIAL_UI_P95_MS replaces them all.
const BUDGET_MS = { composer: 50, editorTyping: 50, palette: 100, sessionSwitch: 100, panelOpen: 100, commandLens: 100, workerUpdate: 100 };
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
  assert.deepEqual(Object.keys(extras).sort(), ['commandLens', 'editorTyping', 'panelOpen', 'sessionSwitch', 'workerUpdate']);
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
  const override = process.env.DIAL_UI_P95_MS;
  if (override !== undefined) assert.ok(Number(override) > 0 && Number.isFinite(Number(override)), 'Expected a positive DIAL_UI_P95_MS');
  const slow = Object.entries(report.ms).flatMap(([action, { p95 }]) => {
    const limit = override === undefined ? BUDGET_MS[action] : Number(override);
    assert.ok(limit, `${action} has no budget`);
    return p95 <= limit ? [] : [`${action} p95 ${p95.toFixed(1)} ms exceeds ${limit} ms`];
  });
  assert.deepEqual(slow, []);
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
  await focused(item('Work'));
  await page.keyboard.press('ArrowDown');
  await focused(item('Peers'));
  await page.keyboard.press('ArrowUp');
  await focused(item('Work'));
  await page.keyboard.press('Enter');
  await page.getByRole('menu').waitFor({ state: 'hidden' });
  await button('Workers').press('Enter');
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

test(`${name}: Activity folds completed coordination but retains failures and direct inspections`, async t => {
  const page = await scenario(t, 920);
  await page.evaluate(async () => {
    const call = (key, activity, state) => ({ kind: 'tool', key, activity, state, label: 'Update',
      target: key, check: false, changedPaths: [], images: [], facts: [] });
    window.__preview.patch({ plan: [{ status: 'blocked', text: 'Waiting for ' + 'x'.repeat(100) },
      { status: 'skipped', text: 'Optional migration' }], entriesFrom: 0, entriesTail: [
      { kind: 'user', text: 'Review', images: 0 }, call('record', 'plan', 'succeeded'),
      { kind: 'assistant', text: 'Ready', reasoning: '', streaming: false, abandoned: false },
      call('delegate', 'workers', 'failed'),
    ] });
    (await import('/src/workspace.ts')).showPanel('plan');
  });
  const tasks = page.locator('.inspector .tasks');
  await tasks.getByText(/Blocked/).waitFor();
  await tasks.getByText(/Skipped/).waitFor();
  assert.ok(await tasks.evaluate(el => el.scrollWidth <= el.clientWidth));
  await capture(page, 'plan-blocked');
  await page.evaluate(async () => (await import('/src/workspace.ts')).showPanel('activity'));
  const toggle = page.getByRole('button', { name: /Show completed plan and worker updates/ });
  await toggle.waitFor();
  const runs = page.locator('.activity [data-entry]');
  assert.equal(await runs.count(), 1);
  await page.locator('.inspector .stats').getByText('1 failed').waitFor();
  await page.evaluate(async () => (await import('/src/workspace.ts')).inspectActivity(1));
  await runs.nth(1).waitFor();
  assert.equal(await runs.count(), 2);
});

test(`${name}: a console snapshot stays still while the board keeps sending`, async t => {
  const page = await scenario(t, 1000);
  await page.evaluate(async () => (await import('/src/workspace.ts')).showPanel('boards'));
  await page.getByRole('group', { name: 'Serial devices' }).getByRole('button', { name: /Demo sensor/ }).click();
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await page.getByRole('tab', { name: 'Console' }).click();
  const freeze = page.getByRole('button', { name: 'Freeze text' });
  await freeze.waitFor();
  await page.evaluate(() => window.__preview.boardSay('first reading\n'));
  await freeze.click();
  const snapshot = page.getByLabel('Frozen console text');
  const first = await snapshot.inputValue();
  assert.match(first, /first reading/);
  await page.evaluate(() => window.__preview.boardSay('second reading\n'));
  assert.equal(await snapshot.inputValue(), first);
  await capture(page, 'board-snapshot');
  await page.getByRole('button', { name: 'Resume live' }).press('Enter');
  await freeze.press('Enter');
  assert.match(await snapshot.inputValue(), /second reading/);
  await page.getByRole('group', { name: 'Serial devices' }).getByRole('button', { name: /usbmodem2101/ }).click();
  await page.getByRole('button', { name: 'Switch console here' }).click();
  await page.getByRole('group', { name: 'Serial devices' }).getByText(/^Live · .*usbmodem2101/).waitFor();
  await page.evaluate(() => window.__preview.boardSay('other device\n'));
  await freeze.click();
  assert.match(await snapshot.inputValue(), /other device/);
  assert.doesNotMatch(await snapshot.inputValue(), /first reading|second reading/);
});

test(`${name}: a rejected save shows the outside change alongside the unsaved draft`, async t => {
  const page = await scenario(t, 1000);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
    window.writes = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'read_file' && args.path === 'note.txt') return {
        path: args.path, text: window.writes.length ? 'outside edit' : 'base', size: 12,
        truncated: false, sha256: (window.writes.length ? 'b' : 'a').repeat(64),
      };
      if (cmd === 'write_file') {
        window.writes.push(args.expectedSha256);
        throw new Error('note.txt changed on disk since you opened it. Reload the file and try again.');
      }
      return original(cmd, args);
    };
    (await import('/src/workspace.ts')).showFile('note.txt');
  });
  await page.getByRole('button', { name: 'Click to edit note.txt' }).press('Enter');
  const editor = page.getByRole('textbox', { name: 'Edit note.txt' });
  await editor.fill('my draft');
  await editor.press('Control+s');
  const draft = page.getByLabel('Unsaved draft for note.txt');
  assert.equal(await draft.inputValue(), 'my draft');
  assert.equal(await draft.isEditable(), false);
  await page.getByText('outside edit', { exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(() => window.writes), ['a'.repeat(64)]);
  await capture(page, 'save-conflict');
});

test(`${name}: panels link up and keep their place for each project`, async t => {
  const page = await scenario(t, 1280);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
    window.typed = [];
    const server = (port, program, stop) => ({ url: `http://localhost:${port}/`, port, program, command: `${program} --port ${port}`, stop });
    window.__localServers = [
      server(4321, 'node vite.js', { pid: 42, start: '7' }),
      server(8080, 'llama-server', { pid: 43, start: '8' }),
      server(9000, 'com.docker.backend', null),
    ];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'terminal_write') window.typed.push(args.data);
      return original(cmd, args);
    };
  });
  const button = name => page.getByRole('button', { name, exact: true });
  const panel = page.locator('aside.inspector');
  const toggle = button('Plan and changes');
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.click();

  // A file's path lands at the prompt; nothing presses Enter for the person.
  await button('Files').click();
  await panel.getByRole('button', { name: 'README.md', exact: true }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Insert path in terminal' }).click();
  await page.waitForFunction(() => window.typed.join('').includes('README.md'));
  assert.doesNotMatch(await page.evaluate(() => window.typed.join('')), /[\r\n]/);

  // The empty browser page offers servers that are already running.
  await button('Browser').click();
  await panel.getByText('Running on this computer', { exact: true }).waitFor();
  await panel.getByRole('button', { name: 'http://localhost:4321/' }).waitFor();
  await capture(page, 'local-servers');

  // Only servers Dial started can be stopped, after a confirmation, and a failure is shown.
  await panel.getByRole('button', { name: 'http://localhost:9000/' }).waitFor();
  assert.equal(await panel.getByRole('button', { name: 'Stop localhost:9000' }).count(), 0);
  const stop = panel.getByRole('button', { name: 'Stop localhost:4321' });
  const confirm = page.getByRole('alertdialog').or(page.getByRole('dialog')).filter({ hasText: 'Stop localhost:4321?' });
  await stop.click();
  await capture(page, 'stop-server');
  await confirm.getByRole('button', { name: 'Cancel', exact: true }).click();
  assert.equal(await page.evaluate(() => window.__localServers.length), 3);
  await page.evaluate(() => { window.__stopServerError = 'The server on port 4321 is still running.'; });
  await stop.click();
  await confirm.getByRole('button', { name: 'Stop localhost:4321' }).click();
  await panel.getByRole('alert').getByText('The server on port 4321 is still running.').waitFor();
  await page.evaluate(() => { window.__stopServerError = undefined; });
  await stop.click();
  await confirm.getByRole('button', { name: 'Stop localhost:4321' }).click();
  await panel.getByRole('button', { name: 'http://localhost:4321/' }).waitFor({ state: 'detached' });
  assert.equal(await panel.getByRole('alert').count(), 0);
  await panel.getByRole('button', { name: 'Stop localhost:8080' }).waitFor();

  // Each project keeps its own panel width.
  const setRoot = root => page.evaluate(root => {
    const p = window.__preview;
    p.patch({ workspace: { ...p.snap.workspace, root } });
  }, root);
  const first = await page.evaluate(() => window.__preview.snap.workspace.root);
  const handle = panel.getByRole('separator', { name: 'Resize the panel' });
  const width = async () => Number(await handle.getAttribute('aria-valuenow'));
  const narrow = async () => {
    const before = await width();
    await handle.press('Shift+ArrowRight');
    await page.waitForFunction(w => Number(document.querySelector('aside.inspector .resize').getAttribute('aria-valuenow')) < w, before);
    return width();
  };
  const wide = await narrow();
  await setRoot('/tmp/second-project');
  assert.ok(await narrow() < wide);
  await setRoot(first);
  await page.waitForFunction(w => Number(document.querySelector('aside.inspector .resize').getAttribute('aria-valuenow')) === w, wide);

  // Escape closes Settings even while one of its controls has focus.
  await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('dialog', { name: 'Settings' });
  await settings.getByRole('button', { name: 'Appearance', exact: true }).focus();
  await page.keyboard.press('Escape');
  await settings.waitFor({ state: 'detached' });
});

test(`${name}: a long file list returns to where it was left`, async t => {
  const page = await scenario(t, 1280);
  const result = await page.evaluate(async () => {
    const { createApp, h, ref, withDirectives, nextTick } = await import('/node_modules/.vite/deps/vue.js').catch(() => import('vue'));
    const { vKeepScroll } = await import('/src/keepScroll.ts');
    const show = ref(true), rows = ref(100), host = document.body.appendChild(document.createElement('div'));
    const app = createApp({ render: () => show.value ? withDirectives(h('div', { id: 'kept', style: 'height:100px;overflow:auto' },
      Array.from({ length: rows.value }, (_, i) => h('p', { style: 'height:20px;margin:0' }, String(i)))), [[vKeepScroll, 'test-list']]) : null });
    app.mount(host);
    const list = () => document.getElementById('kept');
    list().scrollTop = 640;
    await new Promise(done => setTimeout(done, 300));
    show.value = false; await nextTick();
    // Comes back empty, then fills in, as a list loaded from the engine does.
    rows.value = 0; show.value = true; await nextTick();
    const empty = list().scrollTop;
    rows.value = 100; await nextTick(); await new Promise(done => setTimeout(done, 50));
    const filled = list().scrollTop;
    app.unmount(); host.remove();
    return { empty, filled };
  });
  assert.deepEqual(result, { empty: 0, filled: 640 });
});
