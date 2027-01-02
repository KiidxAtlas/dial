import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { after, before, test } from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';

const browserName = process.env.DIAL_UI_BROWSER ?? 'chromium';
const browserType = { chromium, webkit }[browserName];
assert.ok(browserType, `Unknown UI test browser: ${browserName}`);
let browser, server, origin;
const piperModels = Object.entries({ 'jarvis': 'Jarvis', 'hfc-male': 'Hfc Male', 'ryan': 'Ryan', 'cori': 'Cori', 'mei': 'Mei' })
  .map(([id, label]) => ({ id: `piper:${id}`, label }));
/** Open a Settings page that is a tab of a menu entry (Model tuning → Compaction). */
async function openSettingsTab(settings, entry, tab) {
  await openSettingsPage(settings, entry);
  await settings.getByRole('navigation', { name: `${entry} pages` }).getByRole('button', { name: tab, exact: true }).click();
}

/** Open a menu entry, unfolding Advanced first: a folded entry has no accessible name to find it by. */
async function openSettingsPage(settings, name) {
  const nav = settings.getByRole('navigation', { name: 'Settings pages' });
  const advanced = nav.getByRole('button', { name: 'Advanced group' });
  if (await advanced.getAttribute('aria-expanded') === 'false') await advanced.click();
  await nav.getByRole('button', { name, exact: true }).click();
}

before(async () => {
  server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
  await server.listen();
  origin = `http://127.0.0.1:${server.httpServer.address().port}`;
  browser = await browserType.launch();
});
after(async () => {
  try { await browser?.close(); }
  finally { await server?.close(); }
});

/** Serve a host page from a real address: some Chromium builds abort on a sandboxed srcdoc frame inside about:blank. */
async function openHost(page, body) {
  const url = origin + '/dev/type-host.html';
  await page.route(url, route => route.fulfill({ contentType: 'text/html', body: `<!doctype html>${body}` }));
  await page.goto(url);
}

/** A replaced frame can be laid out before the browser routes the pointer to it; until then clicks reach the host. */
async function pointerReaches(page, target) {
  await target.evaluate(el => el.addEventListener('pointermove', () => { el.dataset.reached = ''; }));
  const { x, y } = await target.boundingBox();
  for (let i = 0; i < 100 && await target.getAttribute('data-reached') === null; i++) {
    await page.mouse.move(x + 5 + i % 2, y + 5);
    await page.waitForTimeout(50);
  }
  assert.equal(await target.getAttribute('data-reached'), '', 'The frame never received the pointer');
}

/** Identities and Types open from the sidebar's foot. */
const openTray = (page, name) => page.locator('.rail-foot').getByRole('button', { name, exact: true }).click();
/** Controls beyond the prompt, model, approval mode and Send live in the composer's + menu. */
async function composerMenu(page, label) {
  await page.getByRole('button', { name: 'Add files and more', exact: true }).press('Enter');
  await page.getByRole('menuitem', { name: label, exact: true }).press('Enter');
}

test(`${browserName}: long notes leave room for a question, its transcript and Stop`, async t => {
  const page = await browser.newPage({ viewport: { width: 840, height: 580 }, reducedMotion: 'reduce' });
  t.after(() => page.close());
  await page.goto(origin + '/dev/ui-preview.html?state=question');
  await page.locator('.card.question').waitFor();
  await page.locator('textarea[data-prompt]').fill('More context\n'.repeat(30));
  await page.evaluate(() => document.fonts.ready.then(() => true));
  assert.ok(await page.locator('.scroller').evaluate(el => el.clientHeight > 48));
  for (const button of [page.locator('.card.question .btn-primary'), page.locator('.send-group').getByRole('button', { name: /Stop/ })]) {
    const rect = await button.boundingBox();
    assert.ok(rect && rect.y > 0 && rect.y + rect.height <= 580);
  }
});

test(`${browserName}: failed turns offer Retry, never Regenerate or Stats on discarded output`, async t => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  t.after(() => page.close());
  page.setDefaultTimeout(8000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.locator('.scroller .row').first().waitFor();
  await page.evaluate(() => {
    const assistant = { kind: 'assistant', reasoning: '', streaming: false };
    window.__preview.patch({ turnFiles: {}, entries: [
      { kind: 'user', text: 'Explain', images: 0 },
      { ...assistant, text: 'Looking into it.' },
      { ...assistant, text: 'Partial answer', abandoned: true },
      { kind: 'error', message: 'Example failure' },
    ] });
  });
  const transcript = page.locator('.scroller');
  await transcript.getByText('Discarded attempt').waitFor();
  assert.equal(await transcript.getByRole('button', { name: 'Regenerate answer' }).count(), 0);
  assert.equal(await transcript.locator('.inference').count(), 0);
  await transcript.getByRole('button', { name: 'Try again', exact: true }).waitFor();
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ entries: [...p.snap.entries, { kind: 'assistant', streaming: false, reasoning: '', text: 'Complete answer' }] });
  });
  const final = transcript.locator('.k-assistant').filter({ hasText: 'Complete answer' });
  await final.getByRole('button', { name: 'Regenerate answer' }).waitFor();
  assert.equal(await transcript.getByRole('button', { name: 'Try again', exact: true }).count(), 0);
  await page.evaluate(() => window.__preview.patch({ turnOutputTokens: 1840,
    lastInference: { phase: 'generating', tokensPerSecond: 42, rateSource: 'request' } }));
  await final.getByText('42 tok/s · 1,840 output tokens', { exact: true }).waitFor();
  assert.equal(await transcript.locator('.inference').count(), 1);
  const guards = await page.evaluate(async () => {
    const { snapshot, engine } = await import('/src/bridge.ts');
    const { regenerateBlocker, regenerateLast } = await import('/src/sessionActions.ts');
    const completed = snapshot.value;
    const before = regenerateBlocker(completed);
    const entries = window.__preview.snap.entries.slice();
    entries[entries.length - 1] = { ...entries.at(-1), abandoned: true };
    window.__preview.patch({ entries });
    await new Promise(resolve => requestAnimationFrame(resolve));
    const after = regenerateBlocker(snapshot.value);
    let undoCalls = 0;
    const undo = engine.undoTurn;
    engine.undoTurn = async () => { undoCalls++; };
    try { await regenerateLast(completed); }
    finally { engine.undoTurn = undo; }
    return { before, after, undoCalls };
  });
  assert.deepEqual(guards, { before: '', after: 'There is no completed answer to regenerate', undoCalls: 0 });
  assert.equal(await transcript.getByRole('button', { name: 'Regenerate answer' }).count(), 0);
});

test(`${browserName}: Edit and Regenerate wait once for a loading draft and recheck the chat`, async t => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  t.after(() => page.close());
  page.setDefaultTimeout(8000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.locator('textarea[data-prompt]').waitFor();
  const result = await page.evaluate(async () => {
    const { snapshot, engine, toasts } = await import('/src/bridge.ts');
    const { editLastPrompt, regenerateLast } = await import('/src/sessionActions.ts');
    const { draftFor } = await import('/src/drafts.ts');
    const frame = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const p = window.__preview;
    const prompt = { kind: 'user', text: 'Explain the limiter', images: 0 };
    p.patch({ turnRunning: false, turnFiles: {}, entries: [prompt, { kind: 'assistant', streaming: false, reasoning: '', text: 'Answer' }] });
    await frame();
    const draft = draftFor(snapshot.value);
    let undos = 0;
    const undo = engine.undoTurn;
    engine.undoTurn = async () => { undos++; return null; };
    const toastsNow = () => toasts.value.map(t => t.message);
    const clearToasts = () => { toasts.value = []; };
    const out = {};
    try {
      // Loads in time: two clicks during the wait run the action once.
      draft.text = ''; draft.attachments = []; draft.loading = true; clearToasts();
      const first = editLastPrompt(snapshot.value);
      const second = editLastPrompt(snapshot.value);
      draft.loading = false;
      await Promise.all([first, second]);
      out.loaded = { undos, toasts: toastsNow() };
      // Loads with unsent text: refused with the draft's reason, nothing undone.
      undos = 0; draft.loading = true; clearToasts();
      const withText = editLastPrompt(snapshot.value);
      draft.text = 'unsent'; draft.loading = false;
      await withText;
      out.unsent = { undos, toasts: toastsNow() };
      draft.text = '';
      // The last turn changes during the wait: silent, nothing undone.
      undos = 0; draft.loading = true; clearToasts();
      const changed = regenerateLast(snapshot.value);
      p.patch({ entries: [...p.snap.entries, { kind: 'user', text: 'Newer prompt', images: 0 }, { kind: 'assistant', streaming: false, reasoning: '', text: 'Newer answer' }] });
      await frame();
      draft.loading = false;
      await changed;
      out.changed = { undos, toasts: toastsNow() };
      // Never loads: after the bounded wait, ask to wait, nothing undone.
      undos = 0; draft.loading = true; clearToasts();
      await editLastPrompt(snapshot.value);
      out.timeout = { undos, toasts: toastsNow() };
    } finally {
      engine.undoTurn = undo;
      draft.loading = false;
    }
    return out;
  });
  assert.deepEqual(result, {
    loaded: { undos: 1, toasts: [] },
    unsent: { undos: 0, toasts: ['Send or clear your current draft before editing the last prompt'] },
    changed: { undos: 0, toasts: [] },
    timeout: { undos: 0, toasts: ['Wait for your draft and attachments to finish preparing or sending'] },
  });
});

test(`${browserName}: a short window says how many question options are cut off and keeps the offline banner slim`, async t => {
  const page = await browser.newPage({ viewport: { width: 640, height: 400 }, reducedMotion: 'reduce' });
  t.after(() => page.close());
  page.setDefaultTimeout(8000);
  await page.goto(origin + '/dev/ui-preview.html?state=question');
  const card = page.locator('.card.question');
  await card.waitFor();
  const more = card.getByRole('button', { name: /more options?$/ });
  const hidden = () => card.locator('.items').evaluate(box => {
    const bottom = box.getBoundingClientRect().bottom;
    return [...box.querySelectorAll('.option')].filter(o => o.getBoundingClientRect().bottom > bottom + 1).length;
  });
  const before = await hidden();
  assert.ok(before > 0, 'the 640×400 question card cuts off options');
  assert.equal(await more.innerText(), `${before} more ${before === 1 ? 'option' : 'options'}`);
  await more.click();
  await page.waitForFunction(n => {
    const box = document.querySelector('.card.question .items'), bottom = box.getBoundingClientRect().bottom;
    return [...box.querySelectorAll('.option')].filter(o => o.getBoundingClientRect().bottom > bottom + 1).length < n;
  }, before);
  const after = await hidden();
  // The label follows the scroll event that comes after the jump.
  if (after) await card.getByRole('button', { name: `${after} more ${after === 1 ? 'option' : 'options'}` }).waitFor();
  else await more.waitFor({ state: 'detached' });
  // Every option fits in a tall window, so there is no cue.
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForFunction(() => !document.querySelector('.card.question .more'));

  await page.setViewportSize({ width: 640, height: 400 });
  await page.evaluate(() => window.__preview.patch({ turnRunning: false, connection: { state: 'failed', problem: 'other', error: 'dial rpc exited with status 1' } }));
  const banner = page.locator('.disconnect');
  await banner.getByRole('button', { name: /Reconnect/ }).waitFor();
  const height = await banner.evaluate(el => el.getBoundingClientRect().height);
  assert.ok(height <= 72, `offline banner is ${height}px tall at 640×400`);
  assert.match(await banner.innerText(), /dial rpc exited with status 1/);
});

test(`${browserName}: session branches compare historical results without navigating and preserve search focus`, async () => {
  const page = await browser.newPage({ viewport: { width: 960, height: 760 } });
  try {
    page.setDefaultTimeout(10000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('button', { name: 'Browse chat paths' }).first().press('Enter');
    const query = page.getByRole('searchbox', { name: 'Search prompts and labels' });
    await query.fill('DIAGNOSIS');
    await page.getByText('1–1 of 1').waitFor();
    await query.fill('fake clock');
    const compare = page.getByRole('button', { name: 'Compare', exact: true });
    await compare.press('Enter');
    await page.getByText('Injected a fake clock into the limiter tests.').waitFor();
    assert.equal(await page.getByText('Historical checks · not rerun').count(), 2);
    assert.equal(await page.getByText('No check evidence available.').count(), 1);
    await page.getByText('Already stale when this turn ended.').waitFor();
    await page.getByText('Limiter tests · passed · reused earlier result', { exact: true }).waitFor();
    await page.getByText('Lint · passed', { exact: true }).waitFor();
    assert.match(await page.locator('.comparison').innerText(), /limiter.test.ts · differs/);
    await page.setViewportSize({ width: 400, height: 720 });
    assert.ok(await page.locator('.sheet .details').evaluate(el => el.scrollWidth <= el.clientWidth));
    await page.getByRole('button', { name: '‹ All paths' }).press('Enter');
    assert.equal(await query.inputValue(), 'fake clock');
    assert.ok(await compare.evaluate(el => el === document.activeElement));
    await query.fill('nonexistent');
    await page.getByText('No matches', { exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: session branches navigate to the answer or restore a prompt ahead of unsent work`, async () => {
  const page = await browser.newPage();
  try {
    page.setDefaultTimeout(8000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const input = page.locator('.composer textarea').first();
    await input.fill('Keep my draft');
    const owner = await page.evaluate(() => {
      const p = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      const { sessionId, engineId, workspace } = p.snap;
      p.moves = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'engine_call' && args.method === 'tree_navigate') {
          p.moves.push([args.workspaceRoot, args.expectSession, args.params]);
          return { session_id: sessionId, moved: true, prefill: args.params.entry_id === 'c' ? 'Full original prompt' : null };
        }
        if (cmd === 'reload_session') { p.moves.push(args); return; }
        return invoke(cmd, args);
      };
      return { sessionId, engineId, root: workspace.root };
    });
    const expected = [];
    for (const entry of ['d', 'c']) {
      await page.getByRole('button', { name: 'Browse chat paths' }).first().press('Enter');
      const row = page.locator('.sheet li').filter({ hasText: 'Try a fake clock instead' });
      if (entry === 'd') {
        await row.getByRole('button', { name: 'Compare' }).click();
        await page.getByRole('button', { name: 'Continue after answer' }).click();
      } else await row.getByRole('button', { name: 'Edit from here' }).click();
      await page.locator('.sheet').waitFor({ state: 'hidden' });
      const { root, sessionId, engineId } = owner;
      expected.push([root, { sessionId, engineId }, { entry_id: entry }], { workspaceRoot: root, sessionId });
      assert.deepEqual(await page.evaluate(() => window.__preview.moves), expected);
      assert.equal(await input.inputValue(), entry === 'd' ? 'Keep my draft' : 'Full original prompt\n\nKeep my draft');
      assert.ok(!await page.evaluate(() => window.__preview.calls.includes('send_prompt')));
    }
  } finally { await page.close(); }
});

test(`${browserName}: session branches require separate consent to create and open a worktree`, async () => {
  const page = await browser.newPage();
  try {
    page.setDefaultTimeout(8000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const browse = page.getByRole('button', { name: 'Browse chat paths' }).first();
    await browse.waitFor();
    const owner = await page.evaluate(() => {
      const p = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      const { sessionId, engineId, workspace } = p.snap;
      p.forks = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'engine_call' && args.method === 'fork_worktree') {
          p.forks.push([args.workspaceRoot, args.expectSession, args.params]);
          return { forked_from: sessionId, session_id: 'copy', branch: 'experiment', workspace_root: '/experiment' };
        }
        if (cmd === 'project_window') { p.forks.push(args); return; }
        return invoke(cmd, args);
      };
      return { sessionId, engineId, root: workspace.root };
    });
    const { root, sessionId, engineId } = owner;
    const expected = [];
    for (const choice of ['Cancel', 'Stay here', 'Open project']) {
      await browse.press('Enter');
      await page.getByRole('button', { name: /Explore current path/ }).click();
      const create = page.getByRole('button', { name: 'Create worktree', exact: true });
      await create.waitFor();
      assert.deepEqual(await page.evaluate(() => window.__preview.forks), expected);
      if (choice !== 'Cancel') {
        await create.click();
        expected.push([root, { sessionId, engineId }, { workspace_root: root, session_id: sessionId, confirm: true }]);
      }
      const decision = page.getByRole('button', { name: choice, exact: true });
      await decision.click();
      await decision.waitFor({ state: 'hidden' });
      if (choice === 'Open project') expected.push({ path: '/experiment' });
      assert.deepEqual(await page.evaluate(() => window.__preview.forks), expected);
    }
  } finally { await page.close(); }
});

test(`${browserName}: session branches page and search 10000 prompts at phone width`, async () => {
  const page = await browser.newPage({ viewport: { width: 400, height: 720 }, reducedMotion: 'reduce' });
  try {
    page.setDefaultTimeout(8000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const browse = page.getByRole('button', { name: 'Browse chat paths' }).first();
    await browse.waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      ipc.invoke = async (cmd, args) => {
        const result = await invoke(cmd, args);
        if (cmd === 'engine_call' && args.method === 'session_tree') {
          const prompt = result.nodes[0];
          result.nodes = Array.from({ length: 10000 }, (_, i) => ({ ...prompt, id: String(i), text: `Prompt ${i}`, current: i === 9999 }));
        }
        return result;
      };
    });
    await browse.click();
    await page.getByText('9961–10000 of 10000').waitFor();
    assert.equal(await page.locator('.sheet li').count(), 40);
    await page.getByRole('button', { name: 'Previous', exact: true }).click();
    await page.getByText('9921–9960 of 10000').waitFor();
    const query = page.getByRole('searchbox', { name: 'Search prompts and labels' });
    await query.fill('Prompt 9999');
    await page.getByText('1–1 of 1').waitFor();
    assert.match(await page.locator('.sheet li').innerText(), /Prompt 9999/);
    await query.clear();
    await page.getByText('1–40 of 10000').waitFor();
    assert.match(await page.locator('.sheet li').first().innerText(), /Prompt 0/);
    assert.ok(await page.locator('.sheet').evaluate(el => el.scrollWidth <= el.clientWidth));
  } finally { await page.close(); }
});

test(`${browserName}: combo disclosures and options activate the focused button`, async () => {
  const page = await browser.newPage();
  try {
    page.setDefaultTimeout(5000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(async () => {
      const { createApp } = await import(performance.getEntriesByType('resource').find(r => r.name.includes('/vue.js?')).name);
      const { default: Combo } = await import('/src/components/settings/SCombo.vue');
      const root = document.body.appendChild(document.createElement('div'));
      root.id = 'picker';
      root.style.cssText = 'position:fixed;top:20px;left:20px;width:300px;z-index:99999';
      createApp(Combo, { label: 'Test picker', modelValue: '', emptyLabel: 'Default', collapsible: true,
        options: [{ value: 'a', label: 'First', group: 'Models' }, { value: 'b', label: 'Second', group: 'Models' }],
        'onUpdate:modelValue': value => root.dataset.picked = value }).mount(root);
    });
    const picker = page.locator('#picker');
    await picker.locator('.face').click();
    const fold = picker.locator('.fold');
    await fold.press('Enter');
    assert.equal(await fold.getAttribute('aria-expanded'), 'true');
    const input = picker.getByRole('combobox');
    await input.press('ArrowDown');
    assert.equal(await input.getAttribute('aria-activedescendant'), await picker.getByText('Second').locator('..').getAttribute('id'));
    await picker.getByText('First').locator('..').press('Enter');
    assert.equal(await picker.getAttribute('data-picked'), 'a');
    assert.equal(await picker.locator('.face:focus').count(), 1);
  } finally { await page.close(); }
});
async function boards(page, empty = false) {
  page.setDefaultTimeout(6000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.locator('.topbar').waitFor();
  await page.evaluate(async blank => {
    if (blank) window.__preview.boardFiles = {};
    (await import('/src/workspace.ts')).showPanel('boards');
  }, empty);
  await page.getByRole('group', { name: 'Serial devices' }).getByRole('button', { name: /Demo sensor/ }).click();
  await page.getByRole('tab', { name: 'Code' }).click();
  return page.getByRole('region', { name: 'Firmware project' });
}

test(`${browserName}: boards starter saves edits and requires explicit upload`, async () => {
  const page = await browser.newPage();
  try {
    const project = await boards(page, true);
    await project.locator('select').selectOption({ label: 'Raspberry Pi Pico · PlatformIO' });
    await project.getByText('Create project').click();
    const editor = project.getByLabel('Edit src/main.cpp');
    assert.match(await editor.inputValue(), /Serial.begin\(115200\)/);
    assert.match(await page.evaluate(() => window.__preview.boardFiles['platformio.ini']), /board = pico\n/);
    await editor.fill('void setup() {}\nvoid loop() {}');
    await project.getByText('Upload to board').click();
    await project.locator('.review').getByText(/usbmodem-demo/).first().waitFor();
    await project.getByText('Cancel', { exact: true }).click();
    assert.equal(await page.evaluate(() => window.__preview.jobId), undefined);
    await project.getByText('Upload to board').click();
    await project.getByText('Confirm upload').click();
    await project.getByText(/Upload succeeded/).waitFor();
    assert.equal(await page.evaluate(() => window.__preview.boardFiles['src/main.cpp']), 'void setup() {}\nvoid loop() {}');
    await project.getByText('Open console').click();
    await page.getByRole('tabpanel', { name: 'Console' }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: boards diagnostic selects the failing line and rebuilds`, async () => {
  const page = await browser.newPage();
  try {
    const project = await boards(page);
    await project.getByRole('button', { name: 'Build', exact: true }).click();
    await project.getByText('Go to src/main.cpp:10').click();
    const editor = project.getByLabel('Edit src/main.cpp');
    assert.match(await editor.evaluate(e => e.value.slice(e.selectionStart, e.selectionEnd)), /readTemp/);
    await editor.fill((await editor.inputValue()).replace('readTemp()', '21.0'));
    await project.getByRole('button', { name: 'Build', exact: true }).click();
    await project.getByText(/Build succeeded/).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: boards keep the console in view and return to it after an upload`, async () => {
  const page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
  try {
    const project = await boards(page);
    const devices = page.getByRole('group', { name: 'Serial devices' });
    assert.equal(await devices.getByRole('button', { name: /Flipper Zero/ }).isVisible(), true, 'other boards stay one click away');
    await page.getByRole('button', { name: 'Connect', exact: true }).click();
    await page.getByRole('tab', { name: 'Console' }).click();
    const line = page.getByRole('textbox', { name: 'Line to send' });
    await line.waitFor();
    const inside = await page.locator('.boards').evaluate(e => {
      const box = e.getBoundingClientRect(), input = e.querySelector('.line').getBoundingClientRect();
      return e.scrollHeight <= e.clientHeight && input.bottom <= box.bottom;
    });
    assert.equal(inside, true, 'the console and its input fit without scrolling');
    await page.getByRole('tab', { name: 'Code' }).click();
    const editor = project.getByLabel('Edit src/main.cpp');
    await editor.fill((await editor.inputValue()).replace('readTemp()', '21.0'));
    await project.getByText('Upload to board').click();
    await project.getByText('Confirm upload').click();
    await page.getByRole('tabpanel', { name: 'Console' }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: a board shows its pins when plugged in, and one click switches or names it`, async () => {
  const page = await browser.newPage({ viewport: { width: 1000, height: 900 } });
  page.setDefaultTimeout(6000);
  const shot = name => process.env.BOARD_SHOTS && page.waitForTimeout(400).then(() => page.screenshot({ path: `${process.env.BOARD_SHOTS}/${name}.png` }));
  const open = async () => {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      window.plugged = [];
      ipc.invoke = async (cmd, args) => {
        const result = await invoke(cmd, args);
        return cmd === 'board_ports' ? result.filter(p => window.plugged.some(name => p.path.includes(name))) : result;
      };
      (await import('/src/workspace.ts')).showPanel('boards');
    });
  };
  const plug = (...names) => page.evaluate(names => { window.plugged = names; }, names);
  try {
    await open();
    await page.getByText('Plug in a board').waitFor();
    await shot('layout-empty');
    const devices = page.getByRole('group', { name: 'Serial devices' }), pins = page.getByRole('region', { name: 'Pins and wiring' });
    const row = name => devices.getByRole('button', { name });
    const selected = () => devices.locator('[aria-pressed="true"] strong').innerText();
    await plug('flip');
    await row(/Flipper Zero/).waitFor();
    assert.equal(await selected(), 'Flipper Zero');
    await pins.getByRole('button', { name: /A7$/ }).first().waitFor();
    await plug('flip', 'demo');
    await row(/Demo sensor/).waitFor();
    assert.equal(await selected(), 'Flipper Zero', 'a second board never takes over from one that is plugged in');
    await row(/Demo sensor/).click();
    await shot('layout-unknown');
    await page.getByRole('group', { name: 'Likely boards' }).getByRole('button', { name: 'Raspberry Pi Pico' }).click();
    await pins.getByRole('button', { name: 'GP15', exact: true }).waitFor();
    assert.equal(await selected(), 'Raspberry Pi Pico');
    await pins.getByRole('button', { name: 'GP0', exact: true }).click();
    const detail = pins.getByRole('article');
    assert.equal(await detail.evaluate(e => e.getBoundingClientRect().bottom <= e.closest('.pane').getBoundingClientRect().bottom + 1), true, 'a pin explains itself without scrolling');
    await shot('layout-board');
    await plug('flip');
    await devices.getByText(/Unplugged ·/).waitFor();
    assert.equal(await pins.getByRole('button', { name: 'GP15', exact: true }).isVisible(), true, 'pins stay up while wiring an unplugged board');
    assert.equal(await page.getByRole('button', { name: 'Connect', exact: true }).count(), 0);
    await open();
    // Opening the page starts with nothing plugged in.
    await plug('flip', 'demo');
    await row(/Raspberry Pi Pico/).waitFor();
    assert.equal(await selected(), 'Raspberry Pi Pico', 'the board used last is selected again');
    await page.setViewportSize({ width: 760, height: 700 });
    await page.emulateMedia({ colorScheme: 'dark' });
    await shot('layout-narrow-dark');
  } finally { await page.close(); }
});

test(`${browserName}: a sensor or display is drawn wired to the chosen board`, async () => {
  const page = await browser.newPage({ viewport: { width: 1000, height: 1000 } });
  page.setDefaultTimeout(6000);
  const shot = name => process.env.BOARD_SHOTS && page.waitForTimeout(400).then(() => page.screenshot({ path: `${process.env.BOARD_SHOTS}/${name}.png` }));
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      ipc.invoke = async (cmd, args) => cmd === 'board_ports' ? [] : invoke(cmd, args);
      (await import('/src/workspace.ts')).showPanel('boards');
    });
    const pins = page.getByRole('region', { name: 'Pins and wiring' }), type = page.getByLabel('Look up a board');
    const show = pins.getByLabel('Wiring to show'), wires = pins.getByRole('list', { name: 'Wires' });
    await type.selectOption({ label: 'ESP32' });
    await page.getByRole('button', { name: 'ESP32-DevKitC V4' }).click();
    await pins.getByRole('button', { name: 'GPIO21', exact: true }).waitFor();
    await shot('devkitc');
    await show.selectOption({ label: 'OLED 0.96″ (SSD1306)' });
    await wires.getByText('GPIO21 → SDA').waitFor();
    await wires.getByText('GPIO22 → SCL').waitFor();
    await shot('part-oled');
    await pins.getByRole('button', { name: 'SDA', exact: true }).click();
    await pins.getByRole('article').getByText('I²C data').waitFor();
    await show.selectOption({ label: 'Ultrasonic distance (HC-SR04)' });
    await wires.getByText('1 kΩ and 2 kΩ divider').waitFor();
    await shot('part-divider');
    await pins.getByRole('button', { name: /^Ask Dial to write/ }).click();
    assert.match(await page.getByRole('textbox', { name: 'Prompt' }).inputValue(), /ESP32-DevKitC V4[^]*HC-SR04[^]*ECHO → GPIO\d+ through 1 kΩ and 2 kΩ divider/);
    await type.selectOption({ label: 'Arduino Uno' });
    await show.selectOption({ label: 'microSD card (3.3 V module)' });
    await wires.getByText('D13 → CLK').waitFor();
    await page.setViewportSize({ width: 760, height: 1000 });
    await page.emulateMedia({ colorScheme: 'dark' });
    await shot('part-uno-narrow-dark');
    await type.selectOption({ label: 'NodeMCU (ESP8266)' });
    await show.selectOption({ label: 'Colour TFT (ST7789)' });
    await shot('part-nodemcu-tft');
  } finally { await page.close(); }
});

test(`${browserName}: a board wired through another is drawn with it, and one menu holds the rest`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 960 } });
  page.setDefaultTimeout(6000);
  const shot = name => process.env.BOARD_SHOTS && page.waitForTimeout(400).then(() => page.screenshot({ path: `${process.env.BOARD_SHOTS}/${name}.png` }));
  const open = async () => {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc), p = window.__preview;
      const pico = { path: '/dev/cu.usbmodem2101', transport: 'usb', product: 'Pico', manufacturer: 'Raspberry Pi', serial_number: 'DF61', usb_id: '2e8a:000a', kind: 'Raspberry Pi RP2040/RP2350', hint: null };
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'board_ports') return [pico];
        if (cmd !== 'board_connect') return invoke(cmd, args);
        p.emit('board-serial', { kind: 'opened', id: 7, path: args.path, baud: args.baud });
        p.emit('board-serial', { kind: 'data', id: 7, bytes: [...new TextEncoder().encode('temp=21.5\r\ntemp=21.7\r\n')] });
        return 7;
      };
      (await import('/src/workspace.ts')).showPanel('boards');
    });
  };
  const devices = page.getByRole('group', { name: 'Serial devices' }), pins = page.getByRole('region', { name: 'Pins and wiring' });
  const menu = async (...names) => {
    await devices.getByRole('button', { name: 'More for this board' }).click();
    for (const name of names) await page.locator('.context-menu').getByText(name, { exact: true }).click();
  };
  try {
    await open();
    await page.getByRole('button', { name: 'It’s a Pimoroni Tiny 2040' }).click();
    assert.equal(await devices.locator('[aria-pressed="true"] strong').innerText(), 'Pimoroni Tiny 2040');
    assert.equal(await pins.getByRole('button', { name: 'GP15', exact: true }).count(), 0);
    await shot('tiny');
    await pins.getByLabel('Wiring to show').selectOption({ label: 'ESP32-CAM' });
    const wires = pins.getByRole('list', { name: 'Wires between the boards' });
    assert.deepEqual(await wires.locator('code').allInnerTexts(), ['VBUS → 5V', 'GND → GND', 'GP0 → U0R', 'GP1 → U0T', 'IO0 – GND']);
    await pins.getByRole('group', { name: 'ESP32-CAM', exact: true }).getByRole('button', { name: 'U0R' }).press('Enter');
    await pins.getByRole('article').getByText('ESP32-CAM: U0R · GPIO3').waitFor();
    await shot('linked');
    await open();
    await devices.getByRole('button', { name: /ESP32-CAM/ }).click();
    await wires.waitFor();
    await pins.getByRole('button', { name: 'Ask Dial to program the ESP32-CAM' }).click();
    assert.match(await page.getByRole('textbox', { name: 'Prompt' }).inputValue(), /GP0 → GPIO3 \(U0R\)[^]*GPIO0 \(IO0\) joined to GND/);
    await devices.getByRole('button', { name: 'Connect', exact: true }).click();
    await page.getByRole('region', { name: 'Live from the board' }).getByText('21.7', { exact: true }).waitFor();
    await devices.getByRole('button', { name: 'Disconnect', exact: true }).waitFor();
    assert.equal(await devices.getByRole('button', { name: 'Upload', exact: true }).count(), 0, 'uploading would replace the program linking the two boards');
    await shot('linked-live');
    await menu('Show output as hex');
    await devices.getByRole('button', { name: 'More for this board' }).click();
    await page.locator('.context-menu').getByText('Show output as text').waitFor();
    await shot('menu');
    await page.keyboard.press('Escape');
    await menu('Upload to the Pimoroni Tiny 2040…');
    await page.getByText('Confirm upload').waitFor();
    assert.equal(await page.evaluate(() => window.__preview.calls.includes('board_upload')), false, 'the button only opens the review');
    await page.evaluate(() => window.__preview.emit('board-serial', { kind: 'data', id: 7, bytes: [...new TextEncoder().encode("Guru Meditation Error: Core 0 panic'ed (LoadProhibited)\r\n")] }));
    await devices.getByRole('button', { name: 'Fix this crash' }).waitFor();
    await menu('Disconnect');
    await devices.getByRole('button', { name: 'Connect', exact: true }).waitFor();
    await page.getByRole('tab', { name: 'Board' }).click();
    await page.setViewportSize({ width: 760, height: 900 });
    await page.emulateMedia({ colorScheme: 'dark' });
    await shot('linked-narrow-dark');
    await menu('Board type', 'Raspberry Pi Pico');
    assert.equal(await devices.locator('[aria-pressed="true"] strong').innerText(), 'Raspberry Pi Pico');
    await pins.getByRole('button', { name: 'Not wired to it' }).click();
    assert.equal(await devices.getByRole('button', { name: /ESP32-CAM/ }).count(), 0);
    await pins.getByRole('button', { name: 'GP15', exact: true }).waitFor();
    await devices.getByRole('button', { name: 'Connect', exact: true }).click();
    await devices.getByRole('button', { name: 'Upload', exact: true }).click();
    await page.getByText('Confirm upload').waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: a silent or garbled board explains itself beside the console`, async () => {
  const page = await browser.newPage({ viewport: { width: 1000, height: 760 } });
  try {
    await boards(page);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc), p = window.__preview;
      let id = 100;
      window.sent = []; window.rates = [];
      window.say = bytes => p.emit('board-serial', { kind: 'data', id, bytes });
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'board_write') { window.sent.push(...args.data); return null; }
        if (cmd !== 'board_connect') return invoke(cmd, args);
        window.rates.push(args.baud);
        p.emit('board-serial', { kind: 'opened', id: ++id, path: args.path, baud: args.baud });
        return id;
      };
    });
    await page.getByRole('button', { name: 'Connect', exact: true }).click();
    await page.getByRole('tab', { name: 'Console' }).click();
    const panel = page.getByRole('tabpanel', { name: 'Console' });
    await panel.getByText('Connected, but nothing has arrived').waitFor({ timeout: 10000 });
    if (process.env.BOARD_SHOTS) await page.screenshot({ path: `${process.env.BOARD_SHOTS}/silent.png` });
    await panel.getByRole('button', { name: 'Send Enter' }).click();
    assert.deepEqual(await page.evaluate(() => window.sent), [13]);
    await page.evaluate(() => window.say(Array(60).fill(0xff)));
    await panel.getByText('This does not look like text').waitFor();
    assert.equal(await panel.getByText('Connected, but nothing has arrived').count(), 0);
    await panel.getByRole('button', { name: 'Try 9600' }).click();
    await page.waitForFunction(() => window.rates.length === 2);
    assert.equal(await page.evaluate(() => window.rates[1]), 9600);
    assert.equal(await panel.getByLabel('Baud rate').inputValue(), '9600');
    await panel.getByText('This does not look like text').waitFor({ state: 'detached' });
    await page.evaluate(() => window.say([...new TextEncoder().encode('sensor ready\r\n')]));
    await panel.getByRole('button', { name: 'Find', exact: true }).click();
    const find = panel.getByLabel('Find in console');
    await find.fill('absent');
    await find.press('Enter');
    await panel.getByText('No matches').waitFor();
    await find.fill('sensor');
    await find.press('Enter');
    assert.equal(await panel.getByText('No matches').count(), 0);
    if (process.env.BOARD_SHOTS) await page.screenshot({ path: `${process.env.BOARD_SHOTS}/console.png` });
    if (process.env.BOARD_SHOTS) {
      await page.setViewportSize({ width: 760, height: 640 });
      await page.emulateMedia({ colorScheme: 'dark' });
      await page.waitForTimeout(400);
      await page.screenshot({ path: `${process.env.BOARD_SHOTS}/console-narrow-dark.png` });
    }
    await find.press('Escape');
    assert.equal(await find.count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: boards keep Dial's results without opening the panel, and draft a goal`, async () => {
  const page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
  page.setDefaultTimeout(6000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    const send = event => page.evaluate(event => window.__preview.emit('agent-board', { root: window.__preview.snap.workspace.root, ...event }), event);
    const shown = () => page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); return ui.inspectorOpen && ui.inspectorTab; });
    const go = to => page.evaluate(async to => (await import('/src/workspace.ts')).showPanel(to), to);
    await go('files');
    await send({ kind: 'started', id: 1, root: '/another/project', tool: 'board_build', text: 'Building elsewhere' });
    await send({ kind: 'started', id: 2, tool: 'board_build', text: 'Building the firmware' });
    await send({ kind: 'finished', id: 2, ok: true, text: null });
    await send({ kind: 'started', id: 3, tool: 'board_flash', text: 'Uploading, then checking that it works' });
    assert.equal(await shown(), 'files', 'work on a board never takes over the panel');
    await go('boards');
    await page.getByText('Dial: Uploading, then checking that it works').waitFor();
    await send({ kind: 'finished', id: 3, ok: false, text: 'Uploaded, but the board never printed “ready”' });
    const work = page.getByRole('region', { name: 'Dial’s work on the board' });
    await work.getByRole('button', { name: '2 steps' }).click();
    await work.getByRole('listitem').filter({ hasText: 'never printed “ready”' }).getByText('Failed').waitFor();
    await work.getByRole('button', { name: 'Clear Dial’s steps' }).click();
    assert.equal(await work.count(), 0);
    await page.getByRole('group', { name: 'Serial devices' }).getByRole('button', { name: /Demo sensor/ }).click();
    await page.getByLabel('What do you want to make?').fill('A plant monitor');
    if (process.env.BOARD_SHOTS) await page.screenshot({ path: `${process.env.BOARD_SHOTS}/goal.png` });
    await page.getByRole('button', { name: 'Plan it with Dial' }).click();
    const draft = await page.locator('.composer textarea, .composer [contenteditable]').first().evaluate(e => e.value ?? e.textContent);
    assert.match(draft, /A plant monitor[\s\S]*cu\.usbmodem-demo[\s\S]*wait until I say it is connected/);
  } finally { await page.close(); }
});

test(`${browserName}: a board crash opens its source line and stays dismissed while it repeats`, async () => {
  const page = await browser.newPage({ viewport: { width: 1400, height: 1000 } });
  try {
    await boards(page);
    await page.getByRole('button', { name: 'Connect', exact: true }).click();
    await page.getByRole('tab', { name: 'Console' }).click();
    const crash = page.getByRole('article', { name: 'Board crash' });
    const panic = () => page.evaluate(() => window.__preview.boardSay("Guru Meditation Error: Core  0 panic'ed (Load access fault).\r\nMEPC : 0x42000010\r\n"));
    await page.waitForFunction(() => window.__preview.boardSay);
    await panic();
    await crash.getByText(/Load access fault/).waitFor();
    if (process.env.BOARD_SHOTS) await page.screenshot({ path: `${process.env.BOARD_SHOTS}/crash.png` });
    await page.getByRole('button', { name: 'Fix this crash' }).click();
    assert.match(await page.locator('.composer textarea, .composer [contenteditable]').first().evaluate(e => e.value ?? e.textContent), /read_sensor at src\/main\.cpp:10/);
    await crash.getByRole('button', { name: 'Dismiss crash' }).click();
    const calls = () => page.evaluate(() => window.__preview.calls.filter(c => c === 'board_crash').length);
    const before = await calls();
    await panic();
    await page.waitForFunction(n => window.__preview.calls.filter(c => c === 'board_crash').length > n, before);
    await page.waitForTimeout(100);
    assert.equal(await crash.count(), 0);
    await page.getByRole('tab', { name: 'Console' }).click();
    await page.getByRole('button', { name: 'Clear', exact: true }).click();
    await panic();
    await crash.getByRole('button', { name: /src\/main\.cpp:10/ }).click();
    assert.deepEqual(await page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); return [ui.inspectorTab, ui.filePath, ui.fileLines.start]; }), ['files', 'src/main.cpp', 10]);
  } finally { await page.close(); }
});

test(`${browserName}: a board project runs in the chat, from the first wire to a live reading`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 960 } });
  page.setDefaultTimeout(6000);
  const shot = name => process.env.BOARD_SHOTS && page.waitForTimeout(500).then(() => page.screenshot({ path: `${process.env.BOARD_SHOTS}/${name}.png` }));
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    const add = entry => page.evaluate(entry => { const s = window.__preview.snap; window.__preview.patch({ entriesFrom: s.entries.length, entriesTail: [entry] }); }, entry);
    const tool = (key, board) => ({ kind: 'tool', key, label: key, activity: 'other', target: '', tone: null, check: false, state: 'succeeded', progress: null, input: null, output: null, changedPaths: [], images: [], facts: [], board });
    const opened = () => page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); return ui.inspectorOpen && ui.inspectorTab === 'boards'; });
    await add({ kind: 'user', text: 'Show me the room temperature', images: 0 });
    await add(tool('wire', { kind: 'wiring', plan: { board: 'pico', title: 'BME280 sensor', steps: ['Use the 3.3 V version of the sensor.'], warnings: ['GP4: shared by two parts.'],
      wires: [{ part: 'BME280 VCC', pin: '3V3', via: null }, { part: 'BME280 GND', pin: 'GND38', via: null }, { part: 'BME280 SDA', pin: 'GP4', via: '1 kΩ resistor' }] } }));
    const wiring = page.getByRole('article', { name: 'Wiring: BME280 sensor' });
    await wiring.getByText('Wire 1 of 3').waitFor();
    assert.equal(await opened(), false, 'the chat has the wiring, so no panel opens');
    await wiring.getByRole('img', { name: 'BME280 VCC connects to 3V3' }).waitFor();
    await shot('chat-wire');
    await wiring.getByRole('button', { name: 'Connected, next wire' }).click();
    await wiring.getByRole('button', { name: 'Back' }).click();
    await wiring.getByText('Wire 1 of 3').waitFor();
    for (let i = 0; i < 2; i++) await wiring.getByRole('button', { name: 'Connected, next wire' }).click();
    await wiring.getByRole('img', { name: 'BME280 SDA connects to GP4 through 1 kΩ resistor' }).waitFor();

    // The panel shows the same project at the same wire.
    await page.evaluate(async () => (await import('/src/workspace.ts')).showPanel('boards'));
    const panel = page.getByRole('region', { name: 'Board project' });
    await panel.getByText('Wire 3 of 3').waitFor();
    assert.equal(await panel.locator('[aria-current="step"]').textContent(), 'Wire');
    await shot('panel-wire');
    await panel.getByRole('button', { name: 'Connected', exact: true }).click();
    const sent = () => page.evaluate(() => window.__preview.calls.filter(c => c === 'send_prompt').length);
    const before = await sent();
    await wiring.first().getByRole('button', { name: 'It’s plugged in, carry on' }).click();
    await page.waitForFunction(n => window.__preview.calls.filter(c => c === 'send_prompt').length === n + 1, before);
    await panel.getByText('Connected', { exact: true }).waitFor();
    assert.equal(await panel.locator('[aria-current="step"]').textContent(), 'Upload');

    await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
    await add(tool('flash', { kind: 'firmware', state: 'verified', text: 'Upload verified: the board printed “temp=”' }));
    const result = page.getByRole('article', { name: 'Board firmware' });
    await result.first().getByText('It works').waitFor();
    await page.waitForFunction(() => { const e = document.querySelector('.scroller'); return e.scrollHeight - e.clientHeight - e.scrollTop <= 2; });
    await page.evaluate(() => window.__dialDevInternals.invoke('board_connect', { path: '/dev/cu.demo', baud: 115200 }));
    await result.first().getByRole('region', { name: 'Live from the board' }).getByText('temp', { exact: true }).waitFor();
    assert.equal(await panel.locator('[aria-current="step"]').textContent(), 'Running');
    assert.equal(await page.getByText('Wiring: BME280 sensor').count() > 0, true, 'finished wiring folds to one line');
    await shot('live');
    await page.evaluate(() => window.__preview.boardSay("\r\nGuru Meditation Error: Core 0 panic'ed (LoadProhibited)\r\n"));
    await result.first().getByRole('button', { name: 'Ask Dial to fix it' }).waitFor();
    await result.first().getByText('It crashed after the upload').waitFor();
    assert.equal(await page.getByText('It works').count(), 0, 'a crash replaces the earlier success');
    await shot('crash');
  } finally { await page.close(); }
});

test(`${browserName}: release highlights match the installed version and remember dismissal`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    const version = value => page.evaluate(async v => {
      (await import('/src/updates.ts')).updates.appVersion = v;
    }, value);
    const notes = page.getByRole('region', { name: 'What’s new' });
    await version('0.4.10');
    assert.equal(await notes.count(), 0);
    await version('0.4.9');
    await notes.getByText('What’s new in Dial 0.4.9').waitFor();
    await notes.getByRole('button', { name: 'Dismiss what’s new' }).click();
    await page.reload();
    await page.locator('.topbar').waitFor();
    await version('0.4.9');
    assert.equal(await notes.count(), 0);
    await page.locator('.sidebar button[aria-label="Settings"]').click();
    await openSettingsPage(page, 'Updates');
    await version('0.4.10');
    assert.equal(await notes.count(), 0);
    await version('0.4.9');
    for (const [feature, destination] of [['Wake word', 'Companion'], ['Hearing', 'Roles & presets'], ['Local decisions', 'Local models'], ['Background work', 'Notifications']]) {
      await openSettingsPage(page, 'Updates');
      await notes.getByRole('button', { name: new RegExp(feature) }).click();
      // The destination is current as a menu entry or as a tab of one.
      await page.locator('.settings .item, .settings .subtab').and(page.getByRole('button', { name: destination, exact: true })).and(page.locator('[aria-current="page"]')).first().waitFor();
      if (feature === 'Local decisions') await page.getByText('separate model for its own quick choices', { exact: false }).waitFor();
    }
  } finally { await page.close(); }
});

test(`${browserName}: pending file mentions consume Tab and Enter without submitting`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.focus();
    // Dispatch in the same task as input so the debounce cannot expire on slow CI.
    const consumed = await prompt.evaluate(async el => {
      el.value = '@src';
      el.dispatchEvent(new Event('input', { bubbles: true }));
      await Promise.resolve();
      return ['Tab', 'Enter'].map(key => !el.dispatchEvent(new KeyboardEvent('keydown', {
        key, bubbles: true, cancelable: true,
      })));
    });
    assert.deepEqual(consumed, [true, true]);
    assert.equal(await prompt.inputValue(), '@src');
  } finally { await page.close(); }
});

test(`${browserName}: sidebar counts only active routines and matches the Companion outline`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    // No active routines shows no badge at all.
    const waitCount = n => page.waitForFunction(value => (document.querySelector('.routine-count')?.textContent ?? '') === (value ? String(value) : ''), n);
    await waitCount(1);
    const outline = selector => page.locator(selector).evaluate(el => {
      const style = getComputedStyle(el);
      return [style.border, style.borderRadius, el.offsetWidth];
    });
    assert.deepEqual(await outline('.collab-row'), await outline('.sidebar .routines-row'));
    await page.locator('.sidebar .routines-row').click();
    const routine = page.getByRole('switch', { name: /^Run Read my email/ });
    await routine.click();
    await waitCount(0);
    await routine.click();
    await waitCount(1);
    await page.getByRole('switch', { name: 'Run routines', exact: true }).click();
    await waitCount(0);
  } finally { await page.close(); }
});

test(`${browserName}: compact routine settings keep actions visible and share a page with timers`, async t => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=session');
  await page.locator('.sidebar .routines-row').click();
  await page.getByRole('button', { name: 'Routine settings' }).press('Enter');
  const settings = page.getByRole('dialog', { name: 'Settings' });
  await page.setViewportSize({ width: 600, height: 590 });
  const saved = settings.getByRole('region', { name: 'Saved routines' });
  await saved.getByRole('switch', { name: /^Run Read my email/ }).waitFor();
  assert.ok(await saved.evaluate(el => el.scrollWidth <= el.clientWidth));
  // Timers, file watches and the after-quit switch are on the same page; each task is listed once.
  await settings.getByRole('combobox', { name: 'Trigger' }).waitFor();
  await settings.getByRole('heading', { name: 'Running in the background' }).waitFor();
  assert.equal(await settings.getByRole('heading', { name: 'Saved schedules' }).count(), 0);
  assert.equal(await settings.getByRole('switch', { name: /^Run Read my email/ }).count(), 1);
});

test(`${browserName}: routine chats open from View without entering sidebar history`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    const row = page.locator('.session').filter({ hasText: 'Morning briefing' });
    await page.locator('.routines-row[aria-haspopup="dialog"]').click();
    const dialog = page.getByRole('dialog', { name: 'Routines' });
    const view = dialog.getByRole('button', { name: 'View', exact: true });
    await view.focus();
    assert.equal(await row.count(), 0);
    await view.press('Enter');
    await dialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => window.__preview.snap.sessionId === 'briefing-run');
    assert.equal(await row.count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: rename the running chat and a saved chat without switching or stopping`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    const title = page.locator('.topbar .title');
    await title.waitFor();
    const initial = await page.evaluate(() => {
      const { sessionId, turnRunning, approvals } = window.__preview.snap;
      return { sessionId, turnRunning, approvals: approvals.length };
    });
    assert.equal(initial.turnRunning, true);

    await title.click();
    await page.getByText('Rename', { exact: true }).click();
    const name = page.getByRole('textbox', { name: 'Chat name' });
    const editDuringUpdate = async text => {
      await name.fill(text);
      await page.evaluate(() => {
        const { snap, patch } = window.__preview;
        patch({ sessions: snap.sessions.map(row => ({ ...row, title: row.title + ' (updated)' })) });
      });
      assert.equal(await name.inputValue(), text);
    };
    await editDuringUpdate('Working chat renamed');
    await name.press('Enter');
    await title.getByText('Working chat renamed', { exact: true }).waitFor();

    const saved = page.locator('.sidebar .session:not(.selected)').first();
    await saved.press('F2');
    await editDuringUpdate('Saved chat renamed');
    await name.press('Enter');
    await page.locator('.sidebar').getByText('Saved chat renamed', { exact: true }).waitFor();

    const result = await page.evaluate(() => {
      const { snap, calls } = window.__preview;
      return {
        sessionId: snap.sessionId, turnRunning: snap.turnRunning, approvals: snap.approvals.length,
        calls: calls.filter(cmd => ['rename_session', 'resume', 'abort'].includes(cmd)),
      };
    });
    assert.deepEqual(result, { ...initial, calls: ['rename_session', 'rename_session'] });
  } finally { await page.close(); }
});

for (const [surface, path] of [['main', '/dev/ui-preview.html?state=companion'], ['widget', '/companion.html?preview']]) {
  test(`${browserName}: Companion chat picker creates, renames and restores chats (${surface})`, async () => {
    const page = await browser.newPage(surface === 'widget' ? { viewport: { width: 396, height: 340 } } : {});
    page.setDefaultTimeout(5000);
    try {
      await page.goto(origin + path);
      const controls = surface === 'main' ? page.locator('.topbar') : page;
      const picker = title => controls.getByRole('button', { name: `Switch Companion chats: ${title}`, exact: true });
      const menu = page.getByRole('menu', { name: 'Companion chats' });
      const first = picker('Companion chat');
      const transcript = surface === 'main' ? 'This message belongs to the first Companion chat.' : 'Hey! What are we working on?';
      const saved = page.getByText(transcript, { exact: true });
      await first.waitFor();
      if (surface === 'main') {
        await page.evaluate(text => window.__preview.patch({ entriesFrom: 0, entriesTail: [{ kind: 'user', text, images: 0 }] }), transcript);
      } else {
        await page.getByRole('button', { name: 'Collapse', exact: true }).click();
        await page.getByRole('button', { name: 'Expand', exact: true }).press('Enter');
      }
      await first.press('ArrowDown');
      await menu.getByRole('menuitemradio', { name: 'Companion chat', exact: true, checked: true }).waitFor();
      assert.equal(await first.getAttribute('aria-expanded'), 'true');
      await page.keyboard.press('Escape');
      await menu.waitFor({ state: 'hidden' });
      assert.ok(await first.evaluate(el => el === document.activeElement));
      await saved.waitFor();

      const create = controls.getByRole('button', { name: 'New Companion chat', exact: true });
      // WebKit on macOS can skip buttons in the normal Tab order.
      await first.press('Tab');
      const nextTabStop = await page.evaluateHandle(() => document.activeElement);
      await first.press('Enter');
      await menu.waitFor();
      await page.keyboard.press('Tab');
      await menu.waitFor({ state: 'hidden' });
      assert.ok(await nextTabStop.evaluate(el => el === document.activeElement));
      await nextTabStop.dispose();
      await create.press('Enter');
      const created = picker('Companion chat 2');
      await created.waitFor();
      await saved.waitFor({ state: 'hidden' });
      await created.click({ button: 'right' });
      const manage = page.getByRole('menu', { name: 'Companion chat 2', exact: true });
      await manage.getByRole('menuitem', { name: 'Rename…' }).click();
      const name = page.getByRole('textbox', { name: 'Companion chat name' });
      assert.equal(await name.inputValue(), 'Companion chat 2');
      await page.keyboard.insertText('Trip plans');
      await name.press('Enter');
      const renamed = picker('Trip plans');
      await renamed.waitFor();
      if (surface === 'main') {
        await page.locator('.sidebar .collab-session').getByText('Trip plans', { exact: true }).waitFor();
        assert.equal(await page.locator('.sidebar').getByText('Project notes', { exact: true }).count(), 0);
      }

      if (surface === 'widget') await page.getByRole('button', { name: 'Collapse', exact: true }).click();
      await page.reload();
      if (surface === 'widget') await page.getByRole('button', { name: 'Expand', exact: true }).press('Enter');
      await renamed.press('Enter');
      await menu.getByRole('menuitemradio', { name: 'Trip plans', exact: true, checked: true }).waitFor();
      await menu.getByRole('menuitemradio', { name: 'Companion chat', exact: true, checked: false }).press('Enter');
      await first.waitFor();
      await saved.waitFor();

      // Manage a different chat without switching, then confirm deletion in this surface.
      await first.press('Enter');
      await menu.getByRole('menuitemradio', { name: 'Trip plans' }).click({ button: 'right' });
      await menu.getByRole('menuitem', { name: 'Rename…' }).click();
      await name.fill('Dave');
      await name.press('Enter');
      await first.press('Enter');
      await menu.getByRole('menuitemradio', { name: 'Dave', checked: false }).click({ button: 'right' });
      await menu.getByRole('menuitem', { name: 'Delete…' }).click();
      const confirm = page.getByRole('dialog', { name: 'Delete Companion chat?' });
      await confirm.getByRole('button', { name: 'Cancel' }).click();
      await first.press('Enter');
      await menu.getByRole('menuitemradio', { name: 'Dave', checked: false }).click({ button: 'right' });
      await menu.getByRole('menuitem', { name: 'Delete…' }).click();
      await confirm.getByRole('button', { name: 'Delete', exact: true }).click();
      await first.press('Enter');
      await menu.getByRole('menuitemradio', { name: 'Companion chat', checked: true }).waitFor();
      assert.equal(await menu.getByRole('menuitemradio', { name: 'Dave' }).count(), 0);
      await page.keyboard.press('Escape');
      await saved.waitFor();

      await first.click({ button: 'right' });
      await page.getByRole('menuitem', { name: 'Delete…' }).click();
      await confirm.getByRole('button', { name: 'Delete', exact: true }).click();
      await picker('Project notes').waitFor();
      await page.reload();
      await picker('Project notes').waitFor();
      await picker('Project notes').press('Enter');
      assert.deepEqual(await menu.getByRole('menuitemradio').allTextContents(), ['Project notes']);
    } finally { await page.close(); }
  });
}

test(`${browserName}: the wake word is opt-in, on the Voice page, and the setting survives reload`, async () => {
  const page = await browser.newPage();
  try {
    const open = async () => {
      await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
      const settings = page.getByRole('dialog', { name: 'Settings' });
      await openSettingsPage(settings, 'Voice');
      return settings;
    };
    const wake = (settings, checked) => settings.getByRole('switch', { name: 'Wake word', exact: true, checked });
    await page.goto(origin + '/dev/ui-preview.html?state=companion');
    const settings = await open();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.wakeCalls = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'voice_setup') {
          window.wakeCalls.push([args.kind, args.choice ?? null]);
          return args.choice === 'enable' ? { ready: true, options: [] }
            : { ready: false, options: [{ id: 'enable', label: 'Enable dictation' }] };
        }
        if (cmd === 'set_companion_wake_word') window.wakeCalls.push(['wake', args.enabled]);
        return invoke(cmd, args);
      };
    });
    await wake(settings, false).click();
    await wake(settings, true).waitFor();
    assert.deepEqual(await page.evaluate(() => window.wakeCalls), [['wake', null], ['wake', 'enable'], ['wake', true]]);
    await settings.getByText(/Microphone not listening/).waitFor();
    await page.evaluate(() => window.__preview.patch({ voice: { ...window.__preview.snap.voice, companionWake: 'standby' } }));
    await settings.getByText(/Microphone on · Listening for/).waitFor();
    await page.reload();
    const reloaded = await open();
    await wake(reloaded, true).click();
    await wake(reloaded, false).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Replay microphone is independent and reports capture status`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    const toggle = (name, checked) => settings.getByRole('switch', { name, exact: true, checked });
    const mic = checked => toggle('Replay microphone', checked);
    // Turning capture on asks for consent first; turning it off never does.
    const allow = () => page.getByRole('button', { name: 'Allow recording', exact: true }).click();
    await openSettingsPage(settings, 'Privacy');
    await toggle('Screen replay', false).click();
    await allow();
    await settings.getByText(/Screen replay is recording/).waitFor();
    await mic(false).click();
    await allow();
    await mic(true).waitFor();
    await settings.getByText('Replay microphone is recording (10s in history).', { exact: true }).waitFor();
    await toggle('Replay sound', false).waitFor();

    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      ipc.invoke = async (command, args) => {
        const answer = await invoke(command, args);
        return command === 'engine_call' && args.method === 'replay_status' && answer.microphone
          ? { ...answer, microphone_secs: 0, microphone_error: 'Microphone permission denied' } : answer;
      };
    });
    const error = settings.getByText('Replay microphone: Microphone permission denied', { exact: true });
    await error.waitFor();
    await mic(true).click();
    await mic(false).waitFor();
    await error.waitFor({ state: 'hidden' });
    await toggle('Screen replay', true).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Screen replay icon lists what Dial can access`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const settingsButton = page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true });
    const settings = page.getByRole('dialog', { name: 'Settings' });
    const toggle = (name, checked) => settings.getByRole('switch', { name, exact: true, checked });
    const closeSettings = () => settings.getByRole('button', { name: 'Close settings' }).click();
    const replay = page.getByRole('button', { name: 'Attach screen replay', exact: true });
    const hint = page.getByRole('tooltip').filter({ hasText: 'Screen replay is on' });
    const expectItems = async (items) => {
      await hint.waitFor();
      assert.deepEqual(await hint.getByRole('listitem').allTextContents(), items);
    };

    await settingsButton.click();
    await openSettingsPage(settings, 'Privacy');
    await toggle('Screen replay', false).waitFor();
    assert.equal(await replay.count(), 0);
    await toggle('Screen replay', false).click();
    await page.getByRole('button', { name: 'Allow recording', exact: true }).click();
    await settings.getByText(/Screen replay is recording/).waitFor();
    await closeSettings();
    await replay.waitFor();
    // Recording shows as a live dot on the icon.
    assert.notEqual(await replay.evaluate(el => getComputedStyle(el, '::after').content), 'none');
    await replay.hover();
    await expectItems(['Screen history: Available', 'System audio: Off', 'Microphone: Off']);
    await page.getByRole('textbox', { name: 'Prompt' }).hover();
    await hint.waitFor({ state: 'hidden' });

    await settingsButton.click();
    await openSettingsPage(settings, 'Privacy');
    await toggle('Replay sound', false).click();
    await page.getByRole('button', { name: 'Allow recording', exact: true }).click();
    await toggle('Replay microphone', false).click();
    await page.getByRole('button', { name: 'Allow recording', exact: true }).click();
    await settings.getByText(/Replay microphone is recording/).waitFor();
    await closeSettings();
    await replay.focus();
    await expectItems(['Screen history: Available', 'System audio: Available', 'Microphone: Available']);
    await replay.press('Escape');
    await hint.waitFor({ state: 'hidden' });

    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.fill('Context');
    await page.getByRole('button', { name: 'Capture privacy' }).click();
    const hearing = page.getByRole('region', { name: 'Hearing' });
    await hearing.getByRole('button').first().waitFor();
    assert.equal(await hearing.getByRole('button').count(), 3);
    await hearing.getByRole('button', { name: 'What was that sound?' }).click();
    await hearing.waitFor({ state: 'hidden' });
    assert.equal(await prompt.inputValue(), 'Context\n\nWhat was that sound?');

    const privacy = page.getByRole('button', { name: 'Capture privacy' });
    await privacy.click();
    await page.getByRole('button', { name: 'Pause all capture' }).click();
    await replay.waitFor({ state: 'detached' });
    await hearing.getByRole('button').first().waitFor({ state: 'detached' });
    await privacy.press('Escape');
    await privacy.click();
    await page.getByRole('button', { name: 'Resume capture' }).click();
    await replay.waitFor();
    await hearing.getByRole('button', { name: 'What was that sound?' }).waitFor();
    await privacy.press('Escape');

    await settingsButton.click();
    await openSettingsPage(settings, 'Privacy');
    await toggle('Screen replay', true).click();
    await replay.waitFor({ state: 'detached' });
  } finally { await page.close(); }
});

test(`${browserName}: MCP installation shows progress, blocks competing actions and retries failed checks`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      const row = { id: 'docs', title: 'Docs', origin: 'curated', state: 'available', details: ['runs: docs'] };
      let installed = false;
      window.installs = 0;
      ipc.invoke = async (command, args) => {
        if (command === 'engine_call') {
          if (args.method === 'list_extensions') return { mcp: installed ? [
            { ...row, origin: 'installed', state: 'enabled', deny_selector: 'mcp__docs__*' },
            { id: 'docs-private', origin: 'installed', state: 'enabled', deny_selector: 'mcp__docs-private__*' },
          ] : [row] };
          if (args.method === 'list_permission_rules') return { session_id: args.params.review_session, rules: [
            { index: 0, tool: 'mcp__docs-private__*', effect: 'deny', paths: [], command_prefix: [], saved: true },
          ] };
          if (args.method === 'extension_action') {
            if (args.params.intent.op === 'catalog_browse') return { catalog: { rows: [row] } };
            window.installs++;
            installed = await new Promise(resolve => { window.finishInstall = resolve; });
            return { ok: installed, apply_settings: installed, message: installed ? 'Installed Docs' : 'Health check failed: unavailable' };
          }
        }
        return invoke(command, args);
      };
    });
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await settings.getByRole('navigation', { name: 'Settings pages' }).getByRole('button', { name: 'Connectors', exact: true }).click();
    const search = settings.getByRole('button', { name: 'Search online', exact: true });
    await search.click();
    const install = async () => {
      await settings.getByRole('button', { name: 'Install', exact: true }).last().click();
      await page.getByRole('dialog', { name: 'Install connector' }).getByRole('button', { name: 'Install', exact: true }).click();
      await page.waitForFunction(() => !!window.finishInstall);
    };
    await install();
    await page.evaluate(() => window.__preview.patch({ extensionProgress: { revision: 1, phase: 'Downloading: 50% (8.5 MiB of 17.0 MiB)' } }));
    await settings.locator('progress[value="50"]').waitFor();
    if (process.env.DIAL_MCP_SCREENSHOT) await settings.screenshot({ path: process.env.DIAL_MCP_SCREENSHOT, animations: 'disabled' });
    assert.equal(await search.isDisabled(), true);
    const pages = settings.getByRole('navigation', { name: 'Settings pages' });
    await pages.getByRole('button', { name: 'Home', exact: true }).click();
    await page.evaluate(() => window.__preview.patch({ extensionProgress: { revision: 2, phase: 'Downloading: 75% (12.0 MiB of 16.0 MiB)' } }));
    await pages.getByRole('button', { name: 'Connectors', exact: true }).click();
    await settings.locator('progress[value="75"]').waitFor();
    assert.equal(await search.isDisabled(), true);
    await page.evaluate(() => window.__preview.patch({ extensionProgress: { revision: 3, phase: 'Checking server…' } }));
    await settings.getByText(/Checking server…/).waitFor();
    assert.equal(await settings.getByRole('progressbar').count(), 0);
    assert.equal(await settings.getByRole('button', { name: /^Manage / }).count(), 0);
    await page.evaluate(() => { window.finishInstall(false); delete window.finishInstall; });
    await settings.getByRole('alert').filter({ hasText: 'Health check failed' }).waitFor();
    await search.click();
    await install();
    assert.equal(await settings.getByText(/Checking server…/).count(), 0);
    await page.evaluate(() => window.finishInstall(true));
    await settings.getByRole('button', { name: 'Installed', exact: true, disabled: true }).waitFor();
    await settings.getByRole('button', { name: /^Manage / }).first().waitFor();
    assert.equal(await settings.getByRole('button', { name: /^Manage / }).count(), 2);
    assert.equal(await page.evaluate(() => window.installs), 2);
    await settings.getByText(/Blocked by project rule/).waitFor();
    const blocked = settings.locator('.connector-row', { hasText: 'Blocked by project rule' });
    await blocked.getByRole('button', { name: /^Manage / }).click();
    await page.getByRole('menuitem', { name: 'Remove' }).waitFor();
    assert.equal(await page.getByRole('menuitem', { name: 'Unblock in chat' }).count(), 0, 'a saved project rule is not lifted from here');
    await page.keyboard.press('Escape');
    await settings.getByRole('button', { name: 'Use in chat' }).click();
    const prompt = page.locator('textarea[data-prompt]');
    await prompt.waitFor();
    assert.equal(await prompt.inputValue(), 'Use the `docs` MCP connector: ');
    await prompt.fill('Compare @doc');
    await page.getByRole('button', { name: /docs\s*Connector/, disabled: false }).waitFor();
    assert.equal(await page.getByRole('button', { name: /docs-private\s*Connector/ }).count(), 0);
    await prompt.press('Tab');
    assert.equal(await prompt.inputValue(), 'Compare the `docs` MCP connector ');
  } finally { await page.close(); }
});

test(`${browserName}: connector catalog filters locally, reviews setup and confirms disabling`, async () => {
  const page = await browser.newPage({ viewport: { width: 780, height: 900 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      const rows = [
        { id: 'work', title: 'Work', state: 'enabled', origin: 'installed', deny_selector: 'mcp__work__*', details: ['command: remote MCP endpoint (URL hidden)'] },
        { id: 'github', title: 'GitHub', state: 'available', origin: 'curated', summary: 'Issues, pull requests and code search', tags: ['curated', 'API key/token required'], details: ['runs: docker run -i --rm ghcr.io/github/github-mcp-server', 'needs: docker on PATH'] },
        { id: 'slack', title: 'Slack', state: 'available', origin: 'curated', summary: 'Read channels and post messages (archived upstream)', tags: ['curated', 'API key/token required', 'configuration required'] },
        { id: 'canva', title: 'Canva', state: 'available', origin: 'curated', summary: 'Search, create and export designs', tags: ['curated', 'OAuth sign-in'], details: ['connects to: https://mcp.canva.com/mcp'] },
      ];
      window.connectorActions = [];
      const rules = [];
      window.ruleChanges = [];
      window.logins = [];
      ipc.invoke = async (command, args) => {
        if (command === 'provider_setup_open') return 7;
        if (command === 'provider_setup_call') {
          if (args.method === 'mcp_login') window.logins.push([args.id, args.params.server]);
          return { server: args.params?.server, message: 'Signed in' };
        }
        if (command === 'engine_call' && args.method === 'list_extensions') return { mcp: rows };
        if (command === 'engine_call' && args.method === 'list_permission_rules') {
          return { session_id: args.params.review_session, rules: [...rules] };
        }
        if (command === 'engine_call' && ['add_permission_rule', 'remove_permission_rule'].includes(args.method)) {
          window.ruleChanges.push([args.expectSession.sessionId, args.params]);
          if (args.method === 'add_permission_rule') {
            rules.push({ index: 0, tool: args.params.tool, effect: args.params.effect, paths: [], command_prefix: [], saved: false });
          } else rules.pop();
          return {};
        }
        if (command === 'engine_call' && args.method === 'extension_action') {
          const { intent, confirm } = args.params;
          window.connectorActions.push([intent.op, intent.id, confirm]);
          if (intent.op === 'catalog_browse') {
            const remote = { id: 'external', title: 'External', origin: 'remote', state: 'available', tags: ['registry', 'auth unknown', 'manual setup'] };
            return { catalog: { page: intent.page, more: intent.page === 1, rows: intent.page === 1 ? [rows[1]] : [rows[1], remote] } };
          }
          if (intent.op === 'install_curated_mcp' && intent.id === 'canva') return { ok: true, message: 'Saved `canva`; run /mcp login canva', apply_settings: false, sign_in: 'canva' };
          if (intent.op === 'install_curated_mcp') return { form: { submit: 'install_mcp', target: intent.id, title: 'Configure GitHub', fields: [
            { key: 'GITHUB_PERSONAL_ACCESS_TOKEN', label: 'GitHub personal access token', required: true, secret: true },
          ] } };
          if (intent.op === 'toggle_mcp') rows[0].state = intent.enable ? 'enabled' : 'disabled';
          return { ok: true };
        }
        return invoke(command, args);
      };
    });
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await settings.getByRole('button', { name: 'Connectors', exact: true }).click();
    const category = settings.getByLabel('Connector category');
    await category.waitFor();
    const manage = settings.getByRole('button', { name: 'Manage Work', exact: true });
    await manage.click();
    await page.getByRole('menuitem', { name: 'Block in chat', exact: true }).click();
    await page.getByRole('dialog', { name: 'Block connector calls' }).getByRole('button', { name: 'Block' }).click();
    await settings.getByText(/Blocked in this chat/).waitFor();
    assert.equal(await settings.getByRole('button', { name: 'Use in chat' }).count(), 0);
    const session = await page.evaluate(() => window.__preview.snap.sessionId);
    assert.ok(session);
    assert.deepEqual(await page.evaluate(() => window.ruleChanges), [[session, { effect: 'deny', tool: 'mcp__work__*', persist: false }]]);
    await manage.click();
    await page.getByRole('menuitem', { name: 'Unblock in chat' }).click();
    await page.getByRole('dialog', { name: 'Unblock connector calls' }).getByRole('button', { name: 'Unblock' }).click();
    await settings.getByRole('button', { name: 'Use in chat' }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.ruleChanges[1]), [session, { index: 0, persist: false, expected: {
      session_id: session, saved: false, rule: { effect: 'deny', tool: 'mcp__work__*', paths: [], command_prefix: [] },
    } }]);
    if (process.env.DIAL_CATALOG_SCREENSHOT) await settings.screenshot({ path: process.env.DIAL_CATALOG_SCREENSHOT, animations: 'disabled' });
    const cards = settings.getByRole('article');
    await category.selectOption('Workspace');
    assert.equal(await cards.count(), 1);
    assert.match(await cards.innerText(), /archived upstream/);
    await category.selectOption('');
    const filter = settings.getByLabel('Filter connectors');
    await filter.fill('PULL REQUESTS');
    assert.equal(await cards.count(), 1);
    assert.match(await cards.innerText(), /Needs an API key/);
    await cards.locator('summary').press('Enter');
    await cards.getByText('needs: docker on PATH').waitFor();
    assert.deepEqual(await page.evaluate(() => window.connectorActions), []);
    await cards.getByRole('button', { name: 'Install' }).click();
    await page.getByRole('dialog', { name: 'Install connector' }).getByRole('button', { name: 'Install' }).click();
    const secret = settings.getByLabel(/GitHub personal access token/);
    assert.equal(await secret.getAttribute('type'), 'password');
    await secret.fill('fixture-only');
    await settings.getByRole('button', { name: 'Cancel', exact: true }).click();
    await filter.fill('');
    const toggle = settings.getByRole('switch', { name: 'Work' });
    await toggle.click();
    const dialog = page.getByRole('dialog', { name: 'Turn off connector' });
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    assert.deepEqual(await page.evaluate(() => window.connectorActions), [['install_curated_mcp', 'github', true]]);
    await toggle.click();
    await dialog.getByRole('button', { name: 'Turn off' }).click();
    await settings.getByText('Off', { exact: true }).waitFor();
    assert.equal(await settings.getByRole('button', { name: 'Use in chat' }).count(), 0);
    assert.deepEqual(await page.evaluate(() => window.connectorActions.at(-1)), ['toggle_mcp', 'work', true]);
    await settings.getByRole('button', { name: 'Search online', exact: true }).click();
    await settings.getByRole('button', { name: 'Load more connectors' }).click();
    await settings.getByRole('button', { name: 'Manual setup', disabled: true }).waitFor();
    assert.equal(await cards.count(), 2);
    assert.equal(await settings.getByRole('button', { name: 'Load more connectors' }).count(), 0);
    await settings.getByRole('button', { name: 'Back to popular' }).click();
    await category.waitFor();
    assert.equal(await cards.getByText('External').count(), 0);
    await category.selectOption('Design');
    assert.equal(await cards.count(), 1);
    await cards.getByRole('button', { name: 'Connect', exact: true }).click();
    const connect = page.getByRole('dialog', { name: 'Connect app' });
    await connect.getByText(/No API key is needed/).waitFor();
    await connect.getByRole('button', { name: 'Connect' }).click();
    await page.waitForFunction(() => window.logins.length === 1);
    assert.deepEqual(await page.evaluate(() => window.logins), [[7, 'canva']]);
    assert.deepEqual(await page.evaluate(() => window.connectorActions.at(-1)), ['install_curated_mcp', 'canva', true]);
    assert.equal(await page.getByText(/run \/mcp login/).count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: Settings browses and installs catalog skills only after confirmation`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      const source = 'https://github.com/anthropics/skills.git#skills/pdf';
      const rows = [
        { id: source, title: 'pdf', summary: 'Read and assemble PDFs', tags: ['Anthropic', 'skill'] },
        { id: 'https://github.com/openai/skills.git#skills/.curated/playwright', title: 'playwright', summary: 'Test browser interactions', tags: ['OpenAI', 'skill'] },
        { id: 'https://github.com/vercel-labs/agent-skills.git#skills/react-best-practices', title: 'react-best-practices', summary: 'Review React and Next.js performance', tags: ['Vercel', 'skill'] },
      ];
      const installs = window.skillInstalls = [];
      let failOnce = true;
      ipc.invoke = async (command, args) => {
        if (command === 'engine_call') {
          const { method, params } = args;
          if (method === 'extension_action') {
            if (JSON.stringify(params.intent) !== JSON.stringify({ op: 'catalog_browse', tab: 'Skills', query: '', page: 1 }) || params.confirm) throw new Error('Expected a read-only catalog request');
            if (failOnce) { failOnce = false; throw new Error('Catalog unavailable'); }
            return { catalog: { rows: installs.length ? rows.slice(1) : rows } };
          }
          if (method === 'list_skills') return { text: installs.length && params.action === 'installed' ? `pdf [project scope] ${source} at abcdef — skills: pdf` : '' };
          if (method === 'skill_action' && params.action === 'update') return new Promise((_, reject) => { window.failUpdate = reject; });
          if (method === 'skill_action') { installs.push(args); return { text: 'Installed pdf' }; }
        }
        return invoke(command, args);
      };
    });
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await settings.getByRole('navigation', { name: 'Settings pages' }).getByRole('button', { name: 'Skills', exact: true }).click();
    await settings.getByRole('button', { name: 'Browse catalog' }).click();
    await settings.getByText('Catalog unavailable', { exact: true }).waitFor();
    assert.equal(await settings.getByText('No matching skills.', { exact: true }).count(), 0, 'a failed load is not an empty result');
    await settings.getByRole('button', { name: 'Try again', exact: true }).click();
    const pdf = settings.getByRole('button', { name: 'Install pdf', exact: true });
    await pdf.waitFor();
    await settings.getByText('Read and assemble PDFs', { exact: true }).waitFor();
    if (process.env.DIAL_SKILL_CATALOG_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_SKILL_CATALOG_SCREENSHOT, animations: 'disabled' });
    const search = settings.getByRole('textbox', { name: 'Search the skill catalog' });
    await search.fill('no match');
    await settings.getByText('No matching skills.', { exact: true }).waitFor();
    await settings.getByRole('button', { name: 'Clear search' }).click();
    assert.equal(await search.inputValue(), '');
    await search.fill('ANTHROPIC');
    await pdf.waitFor();
    assert.equal(await settings.getByRole('button', { name: 'Install playwright', exact: true }).count(), 0);
    await pdf.click();
    const confirm = page.getByRole('dialog', { name: 'Install skills' });
    const root = await page.evaluate(() => window.__preview.snap.workspace.root);
    assert.ok((await confirm.innerText()).includes(`Project: ${root}`));
    assert.ok((await confirm.innerText()).includes('https://github.com/anthropics/skills.git#skills/pdf'));
    assert.deepEqual(await page.evaluate(() => window.skillInstalls), []);
    await confirm.getByRole('button', { name: 'Cancel' }).click();
    assert.deepEqual(await page.evaluate(() => window.skillInstalls), []);
    await pdf.click();
    await confirm.getByRole('button', { name: 'Install', exact: true }).click();
    await settings.getByText('No matching skills.', { exact: true }).waitFor();
    await settings.getByRole('button', { name: 'Remove', exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.skillInstalls), [{ workspaceRoot: root, method: 'skill_action', params: {
      action: 'install', confirm: true, scope: 'project', spec: 'https://github.com/anthropics/skills.git#skills/pdf',
    } }]);
    const update = settings.getByRole('button', { name: 'Update', exact: true });
    await update.click();
    await page.getByRole('dialog', { name: 'Update skills' }).getByRole('button', { name: 'Update', exact: true }).click();
    await settings.getByRole('status').filter({ hasText: 'Updating pdf…' }).waitFor();
    assert.equal(await settings.getByRole('button', { name: 'Remove', exact: true }).isDisabled(), true);
    await page.evaluate(() => window.failUpdate(new Error('Registry offline')));
    await settings.getByRole('alert').filter({ hasText: 'Registry offline' }).waitFor();
    assert.equal(await update.isEnabled(), true);
  } finally { await page.close(); }
});

test(`${browserName}: updating old transcript rows preserves the rest of the chat`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      const answer = text => ({ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false });
      p.patch({ entriesFrom: 0, entriesTail: [answer('First reply'), answer('Middle reply'), answer('Latest reply')] });
      p.patch({ entriesUpdates: [[0, answer('Updated first reply')], [2, answer('Updated latest reply')]] });
    });
    const middle = page.getByText('Middle reply', { exact: true });
    await middle.waitFor();
    await page.getByText('Updated first reply', { exact: true }).waitFor({ timeout: 5000 });
    await page.getByText('Updated latest reply', { exact: true }).waitFor();
    assert.equal(await middle.count(), 1);
    assert.equal(await page.getByText('First reply', { exact: true }).count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: speech queued by Dial marks only the matching chat rows`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const answer = (text, speechQueued) => ({ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false, speechQueued });
      const notice = (message, noticeKind, speechQueued) => ({ kind: 'notice', message, noticeKind, lane: 'assistant', speechQueued });
      const call = {
        kind: 'tool', key: 'speech-check', label: 'Speak', target: '', state: 'succeeded',
        activity: 'other', spoken: 'A TTS tool message.',
      };
      window.__preview.patch({ entriesFrom: 0, entriesTail: [
        answer('A silent answer.', false),
        notice('I’ll check that.', 'companion_ack', true),
        notice('A silent aside.', 'side_reply', false),
        call,
        answer('The work is done.', true),
      ] });
    });
    const ttsMark = page.locator('.row').filter({ hasText: 'A TTS tool message.' }).getByRole('img', { name: 'Spoken', exact: true });
    const ttsText = page.getByText('A TTS tool message.', { exact: true });
    await ttsMark.waitFor();
    const ttsBounds = await ttsMark.boundingBox();
    const ttsTextBounds = await ttsText.boundingBox();
    const marks = page.getByRole('img', { name: 'Queued for speech', exact: true });
    await marks.first().waitFor({ timeout: 5000 });
    assert.equal(await marks.count(), 2);
    for (const text of ['I’ll check that.', 'The work is done.']) {
      const row = page.locator('.row').filter({ hasText: text });
      const mark = await row.getByRole('img', { name: 'Queued for speech', exact: true }).boundingBox();
      const message = await row.getByText(text, { exact: true }).boundingBox();
      assert.ok(mark && message && mark.x + mark.width <= message.x, `speaker sits to the left of ${text}`);
      assert.equal(mark.x, ttsBounds?.x, `speaker uses the TTS gutter for ${text}`);
      assert.equal(message.x, ttsTextBounds?.x, `message uses the TTS text indent for ${text}`);
    }
    if (process.env.DIAL_SPEECH_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_SPEECH_SCREENSHOT });
  } finally { await page.close(); }
});

test(`${browserName}: a spoken Companion acknowledgment appears once alongside distinct speech`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=companion');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor({ timeout: 5000 });
    await page.evaluate(() => {
      const speech = (key, spoken) => ({ kind: 'tool', key, label: 'Speak', target: '', state: 'succeeded', activity: 'other', changedPaths: [], images: [], spoken });
      window.__preview.patch({ entriesFrom: 0, entriesTail: [
        { kind: 'user', text: 'Check the build.', images: 0 },
        { kind: 'notice', message: 'I’ll check the build.', noticeKind: 'companion_ack', lane: 'assistant', speechQueued: true },
        speech('ack-speech', 'I’ll check the build.'),
        speech('progress-speech', 'The build is still running.'),
      ] });
    });
    const acknowledgment = page.getByText('I’ll check the build.', { exact: true });
    await acknowledgment.first().waitFor({ timeout: 5000 });
    assert.equal(await acknowledgment.count(), 1);
    assert.equal(await page.getByText('The build is still running.', { exact: true }).count(), 1);
  } finally { await page.close(); }
});

test(`${browserName}: another tool row does not duplicate the spoken Companion acknowledgment`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=companion');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor({ timeout: 5000 });
    await page.evaluate(() => {
      const call = (key, label, spoken) => ({ kind: 'tool', key, label, target: '', state: 'succeeded', activity: 'other', changedPaths: [], images: [], spoken });
      window.__preview.patch({ entriesFrom: 0, entriesTail: [
        { kind: 'user', text: 'Check the build.', images: 0 },
        { kind: 'notice', message: 'Checking the build now.', noticeKind: 'companion_ack', lane: null, speechQueued: true },
        call('workspace', 'Check workspace', null),
        call('ack-speech', 'Speak', 'Checking the build now.'),
        call('progress-speech', 'Speak', 'The build is still running.'),
        { kind: 'assistant', text: 'The build passed.', reasoning: '', streaming: false, abandoned: false },
      ] });
    });
    const spokenRows = page.locator('.k-assistant:has(.voice-state)');
    await spokenRows.nth(1).waitFor();
    assert.deepEqual((await spokenRows.locator('.message-body').allTextContents()).map(text => text.trim()), ['Checking the build now.', 'The build is still running.']);
    assert.deepEqual((await spokenRows.locator('.voice-state').allTextContents()).map(text => text.trim()), ['Spoken', 'Spoken']);
    assert.equal(await page.locator('.scroller .answer-mark').count(), 1);
    assert.equal(await page.locator('.k-work').count(), 1, 'only the workspace check is activity');
  } finally { await page.close(); }
});

test(`${browserName}: Companion transcript uses each turn's Identity name`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const user = (identityName) => ({ kind: 'user', text: 'Introduce yourself', images: 0, identityName });
      const answer = (text) => ({ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false });
      window.__preview.patch({ entriesFrom: 0, entriesTail: [
        user('Companion'), answer('Original reply.'),
        user('Atlas'), answer('Reply from the selected Identity.'),
        user('Orion'), answer('Reply after switching.'),
        user(null), answer('Default chat reply.'),
      ] });
    });
    const names = page.locator('.speaker.answer-mark, .id-mark');
    await names.first().waitFor();
    assert.deepEqual(await names.allTextContents(), ['Companion', 'Atlas', 'Orion', 'Dial']);
  } finally { await page.close(); }
});

test(`${browserName}: pack and bookmark a chat without interrupting the turn`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    const title = page.locator('.topbar .title');
    await title.waitFor();
    const expected = await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const { workspace, sessionId, engineId } = window.__preview.snap;
      window.bookmarkEntry = 'first-target';
      window.transcriptCalls = [];
      ipc.invoke = async (command, args) => {
        if (command !== 'engine_call' || !['pack_session', 'label_session'].includes(args.method)) return invoke(command, args);
        window.transcriptCalls.push(args);
        if (args.method === 'pack_session') return { path: 'chat.dialpack' };
        if (args.params.action === 'target') return { entry_id: window.bookmarkEntry };
        return { label: args.params.label };
      };
      return { workspaceRoot: workspace.root, expectSession: { sessionId, engineId } };
    });
    await title.click();
    await page.getByRole('menuitem', { name: 'Pack to a file' }).click();
    await page.getByText('Packed to chat.dialpack', { exact: true }).waitFor();
    await title.click();
    await page.getByRole('menuitem', { name: 'Label the latest message…' }).click();
    const field = page.getByPlaceholder('For example: before the refactor');
    await field.fill('Previously recorded');
    await page.evaluate(() => { window.bookmarkEntry = 'later-target'; });
    await field.press('Enter');
    await page.getByText('Labeled “Previously recorded”', { exact: true }).waitFor();
    const actual = await page.evaluate(() => ({ calls: window.transcriptCalls, running: window.__preview.snap.turnRunning }));
    assert.equal(actual.running, true);
    const session_id = expected.expectSession.sessionId;
    assert.deepEqual(actual.calls, [
      { ...expected, method: 'pack_session', params: { session_id } },
      { ...expected, method: 'label_session', params: { action: 'target', session_id } },
      { ...expected, method: 'label_session', params: { session_id, entry_id: 'first-target', label: 'Previously recorded' } },
    ]);
  } finally { await page.close(); }
});

test(`${browserName}: duplicate an idle saved chat while the viewed chat is working`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.picker .trigger').waitFor();
    const expected = await page.evaluate(() => {
      const preview = window.__preview;
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const active = preview.snap.sessions.find(s => s.selected);
      const saved = { ...active, id: 'saved-to-duplicate', title: 'Saved chat to duplicate', selected: false, empty: false, running: false, waiting: false };
      window.duplicateCalls = [];
      ipc.invoke = async (command, args) => {
        if (command !== 'fork_session') return invoke(command, args);
        window.duplicateCalls.push(args);
      };
      preview.patch({ turnRunning: true, sessions: [{ ...active, running: true }, saved] });
      return { workspaceRoot: preview.snap.workspace.root, sessionId: saved.id };
    });
    const duplicate = page.getByRole('menuitem', { name: 'Duplicate', exact: true });
    await page.locator('.sidebar .session.selected').click({ button: 'right' });
    assert.equal(await duplicate.isDisabled(), true);
    await page.keyboard.press('Escape');
    await page.getByRole('button', { name: 'Saved chat to duplicate' }).click({ button: 'right' });
    await duplicate.click();
    assert.deepEqual(await page.evaluate(() => window.duplicateCalls), [expected]);
  } finally { await page.close(); }
});

test(`${browserName}: New chat leads the sidebar and chat header icons stay visible`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.mouse.move(900, 300);
    const header = page.locator('.chats-head');
    const search = header.getByRole('button', { name: 'Search chats', exact: true });
    const folder = header.getByRole('button', { name: 'New chat folder', exact: true });
    const newChat = page.locator('.sidebar').getByRole('button', { name: 'New chat', exact: true }).first();
    for (const button of [search, folder]) {
      assert.equal(await button.evaluate(el => getComputedStyle(el).opacity), '1');
    }
    const [searchBox, folderBox, newChatBox] = await Promise.all(
      [search, folder, newChat].map(button => button.boundingBox()),
    );
    assert.equal(searchBox.y, folderBox.y);
    assert.ok(newChatBox.y + newChatBox.height <= searchBox.y, 'New chat sits above the list');
    const searchGap = folderBox.x - (searchBox.x + searchBox.width);
    assert.ok(searchGap >= 0 && searchGap <= 8, `Search-to-folder gap: ${searchGap}px`);
    const plus = header.getByRole('button', { name: 'New chat', exact: true });
    assert.equal(await plus.count(), 1);
    assert.equal(await plus.evaluate(el => getComputedStyle(el).opacity), '1');
    const plusBox = await plus.boundingBox();
    assert.equal(plusBox.y, folderBox.y);
    assert.ok(plusBox.x >= folderBox.x + folderBox.width);
    const current = await page.evaluate(() => window.__preview.snap.sessionId);
    await plus.click();
    await page.waitForFunction(id => window.__preview.snap.sessionId !== id, current, { timeout: 3000 });
  } finally { await page.close(); }
});

test(`${browserName}: Lantern Watch is removed and defaults to no background`, async () => {
  for (const saved of [null, 'lantern-watch', 'warp']) {
    const page = await browser.newPage();
    try {
      if (saved) await page.addInitScript(id => {
        localStorage.setItem('dial.background', JSON.stringify({ id, placement: 'always' }));
      }, saved);
      await page.goto(origin + '/dev/ui-preview.html?state=empty');
      await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
      assert.equal(await page.locator('main .backdrop').count(), saved === 'warp' ? 1 : 0);

      await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
      const settings = page.getByRole('dialog', { name: 'Settings' });
      await settings.getByRole('button', { name: 'Appearance', exact: true }).click();
      const backgrounds = settings.getByRole('radiogroup', { name: 'Background', exact: true });
      const selected = backgrounds.getByRole('radio', { name: saved === 'warp' ? 'Warp' : 'None', exact: true });
      assert.equal(await selected.getAttribute('aria-checked'), 'true');
      assert.equal(await backgrounds.getByRole('radio', { name: /Lantern Watch/ }).count(), 0);
    } finally { await page.close(); }
  }
});

test(`${browserName}: Rainy Day Café persists behind regular conversations`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    await page.locator('.sidebar [aria-label="Settings"]').click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await settings.getByRole('button', { name: 'Appearance', exact: true }).click();
    const grid = settings.getByRole('radiogroup', { name: 'Background', exact: true });
    const cafe = grid.getByRole('radio', { name: /Rainy Day Café/ });
    await cafe.click();
    assert.equal(await cafe.getAttribute('aria-checked'), 'true');
    const art = page.locator('main .backdrop .cafe-art');
    assert.equal(await art.count(), 0); // New chats only by default.
    await settings.getByText('Every chat', { exact: true }).click();
    await art.locator('img').waitFor();
    await page.reload();
    await art.locator('img').evaluate(img => img.decode());
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await art.locator('video').waitFor({ state: 'attached' });
  } finally { await page.close(); }
});

test(`${browserName}: Flowline Library animates only the active shelf and honors reduced motion`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=empty');
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await settings.getByRole('button', { name: 'Appearance', exact: true }).click();
    const choice = settings.getByRole('radio', { name: /Flowline Library/ });
    await choice.click();
    assert.equal(await choice.getAttribute('aria-checked'), 'true');
    const canvas = page.locator('main .backdrop canvas');
    await canvas.waitFor({ state: 'attached' });

    const { frames, stillFirst, stillLater, staticFrame, reduced, visibleMotion } = await canvas.evaluate(async el => {
      const { PRESETS, paintCanvas, motionAllowed } = await import('/src/backgrounds.ts');
      const preset = PRESETS.find(p => p.id === 'flowline-library');
      const reduced = !motionAllowed();
      const stillFirst = el.toDataURL();
      // Detached canvases have no layout size; invoke the real painter at exact times.
      const sample = document.createElement('canvas');
      sample.width = 600; sample.height = 360;
      const ctx = sample.getContext('2d');
      // Page (bay 2, row 8), vase (bay 1, row 4), globe (window bay, row 6), and the quiet center.
      const regions = [[176, 326, 30, 16], [22, 132, 46, 42], [528, 214, 42, 46], [230, 100, 140, 120]];
      const image = (t) => {
        preset.paint(ctx, sample.width, sample.height, t);
        return regions.map(rect => ctx.getImageData(...rect).data);
      };
      const rest = image(0);
      // GPU rasterization can shift identical drawing by a few levels; real motion changes pixels by about 100.
      const frames = [4, 13, 28, 40].map(t => image(t).map((data, i) => data.some((v, j) => Math.abs(v - rest[i][j]) > 8)));
      // Two actual animation frames must not change the mounted canvas when reduced.
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const stillLater = el.toDataURL();
      paintCanvas(el, preset, 40);
      return { frames, stillFirst, stillLater, staticFrame: el.toDataURL(), reduced, visibleMotion: preset.moving };
    });
    assert.equal(visibleMotion, true);
    assert.equal(reduced, true);
    assert.equal(stillFirst, stillLater);
    assert.equal(stillLater, staticFrame);
    assert.deepEqual(frames, [
      [true, false, false, false], // turning page
      [false, true, false, false], // vase
      [false, false, true, false], // globe
      [false, false, false, false], // return to the resting composition
    ]);
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.waitForFunction(expected => document.querySelector('main .backdrop canvas').toDataURL() !== expected,
      staticFrame, { timeout: 8000 });
  } finally { await page.close(); }
});

test(`${browserName}: saved Koi Pond keeps moving on battery unless motion is disabled`, async () => {
  const page = await browser.newPage({ reducedMotion: 'no-preference', viewport: { width: 760, height: 520 } });
  try {
    await page.addInitScript(() => localStorage.setItem('dial.background', JSON.stringify({
      id: 'koi-pond', motion: true, placement: 'always', blur: 3, dim: 0.4,
    })));
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const canvas = page.locator('main .backdrop canvas');
    await canvas.waitFor();
    await page.evaluate(async () => { (await import('/src/power.ts')).onBattery.value = true; });
    const changes = () => canvas.evaluate(async el => {
      const before = el.toDataURL();
      await new Promise(resolve => setTimeout(resolve, 500));
      return before !== el.toDataURL();
    });
    assert.equal(await changes(), true, 'unplugged');
    await page.evaluate(async () => { (await import('/src/backgrounds.ts')).background.motion = false; });
    assert.equal(await changes(), false, 'Motion off');
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await page.evaluate(async () => { (await import('/src/backgrounds.ts')).background.motion = true; });
    assert.equal(await changes(), false, 'Reduce Motion');
  } finally { await page.close(); }
});

test(`${browserName}: Light and Dark theme the sidebar across color palettes`, async () => {
  const page = await browser.newPage({ colorScheme: 'light' });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const sidebar = page.locator('.sidebar');
    await sidebar.getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await settings.getByRole('button', { name: 'Appearance', exact: true }).click();
    const theme = settings.getByRole('radiogroup', { name: 'Theme', exact: true });
    const palettes = settings.getByRole('radiogroup', { name: 'Color theme' }).getByRole('radio');
    const colors = () => sidebar.evaluate(el => {
      const rail = getComputedStyle(el);
      const root = getComputedStyle(document.documentElement);
      return [rail.backgroundColor, rail.color, rail.colorScheme, root.getPropertyValue('--sidebar'), root.getPropertyValue('--text')];
    });
    const check = async (mode) => {
      const [background, text, scheme, sidebarToken, textToken] = await colors();
      const rgb = hex => `rgb(${hex.trim().slice(1).match(/../g).map(pair => parseInt(pair, 16)).join(', ')})`;
      assert.equal(background, rgb(sidebarToken));
      assert.equal(text, rgb(textToken));
      assert.equal(scheme, mode);
      return background;
    };
    for (const palette of await palettes.all()) {
      await palette.click();
      await theme.getByRole('radio', { name: 'Dark', exact: true }).click();
      const dark = await check('dark');
      await theme.getByRole('radio', { name: 'Light', exact: true }).click();
      assert.notEqual(await check('light'), dark);
    }
    await theme.getByRole('radio', { name: 'Match system' }).click();
    await check('light');
    await page.emulateMedia({ colorScheme: 'dark' });
    await page.locator('html[data-theme="dark"]').waitFor({ state: 'attached' });
    await check('dark');
  } finally { await page.close(); }
});

test(`${browserName}: /clear moves only the current chat to Recently Deleted`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.waitFor();
    const current = await page.evaluate(() => {
      const preview = window.__preview;
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const { workspace, sessionId, title } = preview.snap;
      const key = `dial.recentlyDeleted.${JSON.stringify(workspace.root)}`;
      window.sessionStarts = [];
      ipc.invoke = (command, args) => {
        if (command !== 'new_session') return invoke(command, args);
        window.sessionStarts.push(args);
        if (window.refuseNewSession) return Promise.reject('Could not open a fresh chat');
        return invoke(command, args);
      };
      return { id: sessionId, root: workspace.root, title, key };
    });

    const clear = async () => {
      await prompt.fill('/clear');
      await prompt.press('Enter');
    };
    const oldChat = page.getByRole('navigation', { name: 'Chats' }).getByRole('button', { name: new RegExp(current.title) });
    await oldChat.waitFor();
    await page.evaluate(() => { window.refuseNewSession = true; });
    await clear();
    await page.getByText('Could not open a fresh chat', { exact: true }).waitFor({ timeout: 3000 });
    await oldChat.waitFor({ timeout: 3000 });
    assert.equal(await page.evaluate(key => localStorage.getItem(key), current.key), null);

    await page.evaluate(() => { window.refuseNewSession = false; });
    await clear();
    await page.getByText('Moved chat to Recently Deleted', { exact: true }).waitFor({ timeout: 3000 });
    await oldChat.waitFor({ state: 'hidden' });
    assert.deepEqual(await page.evaluate(key => JSON.parse(localStorage.getItem(key)), current.key), [current.id]);
    assert.deepEqual(await page.evaluate(() => window.sessionStarts.at(-1)), { workspaceRoot: current.root, sessionId: current.id, confirmCreated: true, onlyIfIdle: true, sameWork: true, planMode: false });
    const fresh = await page.evaluate(() => window.__preview.snap.sessionId);
    assert.notEqual(fresh, current.id);
    await page.getByRole('button', { name: 'Undo', exact: true }).click();
    await oldChat.waitFor({ timeout: 3000 });

    await page.waitForFunction(id => window.__preview.snap.sessionId === id, current.id);
    await page.getByRole('button', { name: 'New chat', exact: true }).first().click();
    await page.waitForFunction(id => window.__preview.snap.sessionId !== id, current.id);
    await oldChat.waitFor({ timeout: 3000 });
    // Undo restores the old chat; the blank chat it leaves behind is tidied away like any other.
    assert.deepEqual(await page.evaluate(key => JSON.parse(localStorage.getItem(key)), current.key), [fresh]);
  } finally { await page.close(); }
});

test(`${browserName}: Companion /clear preserves its board and Start fresh erases it in place`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=companion');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    const companion = page.getByRole('button', { name: /^Companion chat/ });
    const transcriptSize = () => page.evaluate(() => window.__preview.snap.entries.length);
    const mind = () => page.evaluate(() => window.__preview.snap.collabMind);
    const assertSelected = async () => {
      await page.waitForFunction(() => document.querySelector('.collab-session[aria-current="true"]'));
      assert.equal(await transcriptSize(), 0);
    };
    await prompt.waitFor();
    assert.ok(await transcriptSize());
    const saved = await mind();
    assert.ok(saved.notes.length && saved.findings.length && saved.delegations.length);

    await prompt.fill('/clear');
    await prompt.press('Enter');
    await page.waitForFunction(() => window.__preview.snap.entries.length === 0);
    await assertSelected();
    assert.deepEqual(await mind(), saved);

    await companion.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Start fresh…', exact: true }).click();
    await page.getByRole('button', { name: 'Cancel', exact: true }).click();
    assert.deepEqual(await mind(), saved);
    await companion.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Start fresh…', exact: true }).click();
    await page.getByRole('button', { name: 'Start fresh', exact: true }).click();
    await page.waitForFunction(() => window.__preview.snap.collabMind?.notes.length === 0);
    await assertSelected();
    const fresh = await mind();
    for (const field of ['notes', 'episodes', 'tasks', 'findings', 'leads', 'proposals', 'delegations']) {
      assert.deepEqual(fresh[field], [], field);
    }
    assert.equal(fresh.checkInAt, null);
    await prompt.waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: deleting a chat opens a remaining sidebar chat before starting fresh`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    const other = await page.evaluate(async () => {
      const p = window.__preview;
      const current = p.snap.sessionId;
      const other = p.snap.sessions.find(s => s.id !== current);
      p.snap = { ...p.snap, sessions: p.snap.sessions.filter(s => s.id === current || s.id === other.id) };
      const { chatFolders, nameChatFolder, toggleChatFolder } = await import('/src/chatFolders.ts');
      const root = p.snap.workspace.root;
      nameChatFolder(root, 'Archive', undefined, [other.id]);
      toggleChatFolder(root, chatFolders(root)[0].id);
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      window.chatSwitches = [];
      ipc.invoke = (command, args) => {
        if (command === 'new_session' || command === 'resume') window.chatSwitches.push([command, args.sessionId]);
        return invoke(command, args);
      };
      return other.id;
    });
    const remove = async () => {
      await page.locator('.topbar .title').click();
      const item = page.getByRole('menuitem', { name: 'Move to Recently Deleted', exact: true });
      await item.evaluate(el => el.focus({ preventScroll: true }));
      await page.keyboard.press('Enter');
    };
    await remove();
    await page.getByText('Moved chat to Recently Deleted', { exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.chatSwitches), [['resume', other]]);
    await page.waitForFunction(id => window.__preview.snap.sessionId === id, other);
    await remove();
    await page.waitForFunction(id => window.__preview.snap.sessionId !== id, other);
    assert.deepEqual(await page.evaluate(() => window.chatSwitches), [['resume', other], ['new_session', other]]);
  } finally { await page.close(); }
});

test(`${browserName}: a chat folder created by right-click is visible and survives reload`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    const url = origin + '/dev/ui-preview.html?state=idle';
    await page.goto(url);
    const sidebar = page.locator('.sidebar');
    await sidebar.getByRole('button', { name: /^Search chats/ }).click();
    const search = sidebar.getByRole('textbox', { name: 'Search chats' });
    await search.fill('unmatched search');
    // With the engine live, the title filter reports no matching titles and offers message search.
    await sidebar.getByText('No matching titles.', { exact: true }).waitFor();
    await sidebar.locator('.chats-head .rail-head').click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'New chat folder…' }).click();
    await page.getByRole('textbox', { name: 'Folder name' }).fill('Research notes');
    await page.getByRole('button', { name: 'Create', exact: true }).click();
    const folder = sidebar.getByRole('button', { name: 'Research notes', exact: true });
    await page.getByRole('dialog', { name: 'Chats' }).waitFor({ state: 'hidden' });
    await folder.waitFor();
    assert.equal(await search.inputValue(), '');
    await page.reload();
    await folder.waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: collapsed chat folders show working and attention counts`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const p = window.__preview;
      const { nameChatFolder } = await import('/src/chatFolders.ts');
      nameChatFolder(p.snap.workspace.root, 'Review', undefined, ['preview-2', 'preview-4']);
      p.snap = { ...p.snap, sessions: p.snap.sessions.map(s => s.id === 'preview-2' ? { ...s, running: true }
        : s.id === 'preview-4' ? { ...s, running: true, waiting: true } : s) };
    });
    const folder = page.locator('.session-group[data-chat-folder]').filter({ hasText: 'Review' });
    await folder.getByRole('button', { name: /^Review/ }).click();
    assert.equal(await folder.locator('.session').count(), 0);
    assert.match(await folder.locator('.folder-toggle').innerText(), /Needs you · 1/);
    assert.match(await folder.locator('.folder-toggle').innerText(), /Running · 1/);
    await page.evaluate(() => {
      const p = window.__preview;
      p.snap = { ...p.snap, sessions: p.snap.sessions.map(s => ['preview-2', 'preview-4'].includes(s.id) ? { ...s, running: false, waiting: false } : s) };
    });
    await folder.locator('.folder-activity').waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: a chat folder toggles even when the click wobbles past the drag threshold`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const { nameChatFolder } = await import('/src/chatFolders.ts');
      nameChatFolder(window.__preview.snap.workspace.root, 'Review', undefined, ['preview-2']);
    });
    const folder = page.locator('.session-group[data-chat-folder]').filter({ hasText: 'Review' });
    const toggle = folder.locator('.folder-toggle');
    const wobble = async (expanded) => {
      const box = await toggle.boundingBox();
      await page.mouse.move(box.x + 40, box.y + box.height / 2);
      await page.mouse.down();
      await page.mouse.move(box.x + 48, box.y + box.height / 2 + 2, { steps: 3 });
      await page.mouse.up();
      await page.waitForFunction(([el, want]) => el.getAttribute('aria-expanded') === want, [await toggle.elementHandle(), expanded]);
    };
    await wobble('false');
    assert.equal(await folder.locator('.session').count(), 0);
    await wobble('true');
    await folder.locator('.session').first().waitFor();
    await toggle.click();
    assert.equal(await toggle.getAttribute('aria-expanded'), 'false', 'the next plain click is not swallowed');
  } finally { await page.close(); }
});

test(`${browserName}: a chat folder opens on one click after the layout shifts, another window changes it, or it is empty`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const { chatFolders, nameChatFolder, toggleChatFolder } = await import('/src/chatFolders.ts');
      const root = window.__preview.snap.workspace.root;
      nameChatFolder(root, 'Review', undefined, ['preview-2']);
      nameChatFolder(root, 'Nothing here');
      for (const folder of chatFolders(root)) toggleChatFolder(root, folder.id);
    });
    const folder = page.locator('.session-group[data-chat-folder]').filter({ hasText: 'Review' });
    const toggle = folder.locator('.folder-toggle');
    const press = async () => {
      const box = await toggle.boundingBox();
      await page.mouse.move(box.x + 40, box.y + box.height / 2);
      await page.mouse.down();
      // Let the list settle under the held pointer, as it does during a real click.
      await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
      await page.mouse.up();
    };

    // Pressing the folder blurs the idle search field, which folds away and moves the list up.
    await page.locator('.sidebar').getByRole('button', { name: /^Search chats/ }).click();
    await page.locator('.sidebar .item.search input').waitFor();
    await press();
    await page.locator('.sidebar .item.search input').waitFor({ state: 'detached' });
    assert.equal(await toggle.getAttribute('aria-expanded'), 'true', 'layout shift');
    await press();
    assert.equal(await toggle.getAttribute('aria-expanded'), 'false', 'exactly one toggle per click');

    // Another window expanded it and this one has not heard: the click follows what is on screen.
    await page.evaluate(() => {
      const key = `dial.chat-folders:${window.__preview.snap.workspace.root}`;
      localStorage.setItem(key, JSON.stringify(JSON.parse(localStorage.getItem(key)).map(f => ({ ...f, collapsed: false }))));
    });
    await press();
    assert.equal(await toggle.getAttribute('aria-expanded'), 'true', 'stale window');

    const empty = page.locator('.session-group[data-chat-folder]').filter({ hasText: 'Nothing here' });
    if (await empty.locator('.folder-toggle').getAttribute('aria-expanded') === 'false') await empty.locator('.folder-toggle').click();
    await empty.getByText('No chats in this folder.', { exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: the open chat can be deleted when every other chat is open elsewhere`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    const result = await page.evaluate(async () => {
      const p = window.__preview, current = p.snap.sessionId;
      p.snap = { ...p.snap, sessions: p.snap.sessions.map(s => s.id === current ? s : { ...s, openElsewhere: true, running: false, waiting: false }) };
      await new Promise(done => setTimeout(done, 100));
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc), switches = [];
      ipc.invoke = (command, args) => {
        if (command === 'new_session' || command === 'resume') switches.push(command);
        return command === 'resume' ? Promise.resolve('external') : invoke(command, args);
      };
      const { engine, hiddenSessions } = await import('/src/bridge.ts');
      const deleted = await engine.deleteSessions([{ id: current, title: 'Open chat' }]);
      return { deleted, hidden: hiddenSessions.has(current), switches };
    });
    assert.deepEqual(result, { deleted: true, hidden: true, switches: ['new_session'] });
  } finally { await page.close(); }
});

test(`${browserName}: the agent's browser loads out of sight and lights up the panel buttons`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => { (await import('/src/ui.ts')).ui.inspectorOpen = false; });
    const toggle = page.locator('.topbar').getByRole('button', { name: /^Plan and changes/ });
    await page.waitForFunction(() => window.__preview.calls.includes('plugin:event|listen'));
    await page.evaluate(() => {
      window.__preview.calls.length = 0;
      window.__preview.emit('agent-browser', { kind: 'activity', busy: true, text: 'Opening example.com' });
      window.__preview.emit('agent-browser', { kind: 'open', url: 'https://example.com/' });
    });
    await page.waitForFunction(() => window.__preview.calls.includes('browser_load'));
    assert.equal(await toggle.getAttribute('aria-pressed'), 'false', 'the panel stays closed');
    assert.equal(await toggle.getAttribute('aria-label'), 'Plan and changes, Dial used the browser');
    assert.match(await toggle.getAttribute('class'), /agent-used/);
    assert.ok(!(await page.evaluate(() => window.__preview.calls)).includes('browser_show'), 'the browser is not shown');

    await toggle.click();
    const tab = page.getByRole('button', { name: 'Browser, Dial used it' });
    await tab.waitFor();
    assert.match(await tab.getAttribute('class'), /agent-used/);
    assert.match(await toggle.getAttribute('class'), /agent-used/, 'still lit until the browser itself is opened');
    await tab.click();
    await page.getByRole('button', { name: 'Browser', exact: true }).waitFor();
    assert.doesNotMatch(await toggle.getAttribute('class'), /agent-used/);

    // With the browser already on screen, the agent's page opens there and nothing lights up.
    await page.evaluate(() => window.__preview.emit('agent-browser', { kind: 'open', url: 'https://example.org/' }));
    await page.waitForFunction(() => window.__preview.calls.filter(c => c === 'browser_show').length > 0);
    assert.doesNotMatch(await toggle.getAttribute('class'), /agent-used/);
  } finally { await page.close(); }
});

test(`${browserName}: select and delete chat folders alongside chats`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const { snap } = window.__preview;
      const { chatFolders, nameChatFolder, toggleChatFolder } = await import('/src/chatFolders.ts');
      const root = snap.workspace.root;
      const [keep, remove] = snap.sessions.filter(s => !s.selected && !s.running && !s.waiting && !s.empty);
      window.__preview.snap = { ...snap, sessions: [
        { ...keep, title: 'Chat to keep', pinned: false },
        { ...remove, title: 'Chat to delete', pinned: false },
      ] };
      nameChatFolder(root, 'Folder with chat', undefined, [keep.id]);
      toggleChatFolder(root, chatFolders(root)[0].id);
      nameChatFolder(root, 'Empty folder');
    });
    const sidebar = page.locator('.sidebar');
    const folder = sidebar.getByRole('button', { name: 'Folder with chat', exact: true });
    const empty = sidebar.getByRole('button', { name: 'Empty folder', exact: true });
    const chatRow = title => sidebar.locator('.session').filter({ has: page.getByText(title, { exact: true }) });
    const chat = chatRow('Chat to delete');
    await folder.click({ modifiers: ['Control'] });
    assert.equal(await folder.getAttribute('aria-pressed'), 'true');
    assert.equal(await folder.getAttribute('aria-expanded'), 'false');
    await chat.click({ modifiers: ['Shift'] });
    await sidebar.getByText('3 selected', { exact: true }).waitFor();
    assert.equal(await empty.getAttribute('aria-pressed'), 'true');
    assert.equal(await chat.getAttribute('aria-pressed'), 'true');
    await empty.click({ modifiers: ['Control'] });
    await sidebar.getByText('2 selected', { exact: true }).waitFor();
    assert.equal(await empty.getAttribute('aria-pressed'), 'false');
    await chat.click({ modifiers: ['Control'] });
    assert.equal(await chat.getAttribute('aria-pressed'), 'false');
    await chat.click({ modifiers: ['Control'] });
    await sidebar.getByText('2 selected', { exact: true }).waitFor();
    await folder.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Delete selected (keep unselected chats)' }).waitFor();
    await page.keyboard.press('Escape');
    await folder.press('Delete');
    await folder.waitFor({ state: 'hidden' });
    await chat.waitFor({ state: 'hidden' });
    await chatRow('Chat to keep').waitFor();
    await sidebar.getByText('2 selected', { exact: true }).waitFor({ state: 'hidden' });
    await page.getByText('Moved chat to Recently Deleted', { exact: true }).waitFor();
    await empty.click({ modifiers: ['ControlOrMeta'] });
    await sidebar.locator('.picking').getByRole('button', { name: 'Delete' }).click();
    await empty.waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: mixed outcomes fit beside the run disclosure in narrow chat and Activity`, async () => {
  const page = await browser.newPage({ viewport: { width: 640, height: 840 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.scroller .row').first().waitFor();
    await page.evaluate(() => {
      const check = (key, state, outcome = null) => ({
        kind: 'tool', key, label: 'Verify', activity: 'verify', check: true, state, outcome,
        target: 'pnpm test', progress: state === 'running' ? '8 of 12 tests passed' : null,
        images: [], changedPaths: [], facts: [],
      });
      window.__preview.patch({ turnRunning: true, entriesFrom: 0, entriesTail: [
        { kind: 'user', text: 'Check startup', images: 0 },
        check('a', 'failed', 'checkFailed'), check('b', 'failed', 'timedOut'), check('c', 'succeeded', 'checkPassed'),
        { kind: 'assistant', text: 'Retrying', reasoning: '', streaming: false, abandoned: false },
        check('d', 'failed', 'commandFailed'), check('e', 'unknown'), check('f', 'running'),
      ] });
    });
    await page.locator('.turn-state [role=status]', { hasText: 'Running' }).waitFor();
    assert.ok(await page.locator('.turn-state .stop').isEnabled());
    await page.setViewportSize({ width: 980, height: 840 });
    await page.locator('.inspect').last().click();
    const lines = page.locator('.activity .run > .line');
    await lines.nth(1).locator('.outcomes').waitFor();
    for (const line of await lines.all()) {
      const fits = await line.evaluate(el => {
        const summary = el.querySelector('.summary').getBoundingClientRect();
        const arrow = el.querySelector('.chevron').getBoundingClientRect();
        const outcomes = el.querySelector('.outcomes');
        return arrow.top < summary.bottom && arrow.bottom > summary.top &&
          outcomes.scrollWidth <= outcomes.clientWidth + 1 && outcomes.getBoundingClientRect().right <= arrow.left;
      });
      assert.ok(fits, 'Activity: disclosure stays beside the headline, clear of badges');
    }
    // The chat names every failure on the one work line once the turn ends.
    await page.evaluate(async () => {
      (await import('/src/ui.ts')).ui.inspectorOpen = false;
      const p = window.__preview;
      p.patch({ turnRunning: false, entriesFrom: 0, entriesTail: [...p.snap.entries.map(entry => entry.key === 'f' ? { ...entry, state: 'succeeded', outcome: 'checkPassed' } : entry),
        { kind: 'assistant', text: 'Two checks failed.', reasoning: '', streaming: false, abandoned: false }] });
    });
    for (const width of [640, 390]) {
      await page.setViewportSize({ width, height: 840 });
      const line = page.locator('.k-work .work-line');
      await line.locator('.badge.failed').first().waitFor();
      const boxes = await line.evaluate(el => ({ over: el.scrollWidth - el.clientWidth, right: el.getBoundingClientRect().right, page: el.closest('.column').getBoundingClientRect().right,
        parts: [...el.querySelectorAll('.status, .badge, .chev')].map(part => { const { left, right } = part.getBoundingClientRect(); return [left, right]; }) }));
      assert.ok(boxes.over <= 1 && boxes.right <= boxes.page + 1, `${width}: ${JSON.stringify(boxes)}`);
      assert.ok(boxes.parts.every(([left, right], n) => right > left), `${width}: ${JSON.stringify(boxes)}`);
    }
  } finally { await page.close(); }
});

test(`${browserName}: partial search and read receipts keep limits visible without changing outcomes`, async () => {
  const page = await browser.newPage({ viewport: { width: 360, height: 760 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    for (const [activity, text, hint] of [
      ['search', 'no matches\n[coverage: results=0; scanned_files=3; bytes=19; unreadable_files=1; partial_files=0; binary_files=0; context_rows_capped=0; walk complete; coverage incomplete]', 'Partial search · 1 unreadable'],
      ['search', '[coverage: results=0; walk complete; excluded_by_ignore_or_policy=5]', '5 excluded by ignore rules or policy'],
      ['read', '3:text\n[lines 3-4 of 10; continue with `f.txt:5-`]\n', 'Partial read · lines 3–4 of 10'],
    ]) {
      await page.evaluate(({ activity, text }) => {
        const p = window.__preview;
        p.snap = { ...p.snap, entries: [{ kind: 'user', text: 'Check files', images: [] },
          { kind: 'tool', key: activity, label: activity, toolId: activity, activity, target: 'f.txt', state: 'succeeded', check: false,
            changedPaths: [], images: [], facts: [], output: { caption: 'result', text } },
          { kind: 'assistant', text: 'Done.', reasoning: '', streaming: false }], turnFiles: {}, turnRunning: false };
      }, { activity, text });
      const work = page.locator('.k-work .work-line');
      if (await work.getAttribute('aria-expanded') === 'false') await work.press('Enter');
      const row = page.locator(`[data-tool="${activity}"]`);
      await row.getByText(hint, { exact: true }).waitFor();
      assert.equal(await row.locator('.head .label').textContent(), activity === 'search' ? 'Searched the code' : 'Read f.txt');
      assert.ok(await row.evaluate(el => el.scrollWidth <= el.clientWidth && el.classList.contains('succeeded')));
    }
  } finally { await page.close(); }
});

test(`${browserName}: command lens filters evidence, preserves raw output and drafts a question`, async () => {
  const page = await browser.newPage({ viewport: { width: 400, height: 760 } });
  page.setDefaultTimeout(8000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      p.snap = { ...p.snap, entries: [{ kind: 'user', text: 'Run tests', images: [] },
        { kind: 'tool', key: 'lens', label: 'Run', activity: 'verify', target: 'cargo test', state: 'failed', check: true,
          changedPaths: [], images: [], facts: [], output: { caption: 'result',
            text: 'raw receipt marker\nsrc/main.rs:12:3: warning: unused\ntest suite::broken ... FAILED\ntest result: FAILED. 1 failed' } },
        { kind: 'assistant', text: 'One failure.', reasoning: '', streaming: false }], turnFiles: {}, turnRunning: false };
    });
    await page.locator('.k-work .work-line').press('Enter');
    const tool = page.locator('.k-run [data-tool="lens"]');
    await tool.locator('.head').press('Enter');
    const lens = tool.getByRole('region', { name: 'Command highlights' });
    const open = lens.getByRole('button', { name: 'Open src/main.rs:12' });
    await open.waitFor();
    assert.ok(await lens.evaluate(el => el.scrollWidth <= el.clientWidth));
    const failures = lens.getByRole('button', { name: /Failed tests/ });
    await failures.press('Enter');
    await open.waitFor({ state: 'hidden' });
    await lens.getByRole('button', { name: 'Raw output' }).press('Enter');
    await tool.getByText(/raw receipt marker/).first().waitFor();
    await lens.getByRole('button', { name: 'Highlights' }).press('Enter');
    assert.equal(await failures.getAttribute('aria-pressed'), 'true');
    await lens.getByRole('button', { name: /Ask about test suite::broken/ }).press('Enter');
    assert.match(await prompt.inputValue(), /test suite::broken/);
    assert.doesNotMatch(await prompt.inputValue(), /raw receipt marker/);
    await failures.press('Enter');
    await open.press('Enter');
    const reader = page.locator('.reader-head');
    await reader.getByText('line 12', { exact: true }).waitFor();
    assert.match(await reader.innerText(), /src\/main\.rs/);
  } finally { await page.close(); }
});

test(`${browserName}: standalone work notices keep paths and verification details behind summaries`, async () => {
  const page = await browser.newPage({ viewport: { width: 420, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.k-assistant').first().waitFor();
    const paths = `Changed files this turn: 48\n${'src/components/Example.vue\n'.repeat(20)}... and 28 more`;
    const deferred = `Completion deferred: Current edits have no passing applicable check: cargo check (unverified). Files changed in this turn: ${paths}`;
    await page.evaluate(messages => {
      const preview = window.__preview;
      preview.snap = { ...preview.snap, entries: messages.map(message => ({ kind: 'notice', lane: 'divider', message })) };
    }, [paths, 'Verification cargo check not run: Unverified', deferred, 'Steering received; continuing with the new instruction.']);
    await page.getByText('Instruction received', { exact: true }).waitFor();
    const rows = page.locator('.k-notice details');
    assert.deepEqual(await rows.locator('summary').allTextContents(), [
      '48 files changed this turn', 'Check not run · cargo check', 'Completion deferred · No passing check: cargo check (unverified)',
    ]);
    for (const [index, text] of [[0, paths], [2, deferred]]) {
      const row = rows.nth(index);
      assert.ok(await row.locator('div').isHidden());
      assert.ok(await row.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
      await row.locator('summary').press('Enter');
      assert.equal(await row.locator('div').innerText(), text);
      await row.locator('summary').press('Enter');
    }
  } finally { await page.close(); }
});

test(`${browserName}: turn summary opens the turn's work timeline with actions on the same row`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      const call = (key, label, target, extra = {}) => ({ kind: 'tool', key, label, target, state: 'succeeded', check: false,
        changedPaths: [], images: [], facts: [], output: { caption: 'result', text: `${target} output` }, ...extra });
      const files = Array.from({ length: 15 }, (_, i) => `src/file-${i}.ts`);
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      ipc.invoke = async (cmd, args) => cmd === 'file_diff'
        ? { path: args.path, base: 'head', diff: '@@ -0,0 +1,100 @@\n' + '+added\n'.repeat(100) }
        : invoke(cmd, args);
      p.snap = { ...p.snap, entries: [{ kind: 'user', text: 'Update the files', images: 0 },
        call('summary-read', 'Read', 'src/inputs.ts'),
        call('summary-edit', 'Edit', 'Update files', { activity: 'edit', changedPaths: files, lineCounts: [{ path: files[0], added: 80, removed: 0 }] }),
        call('summary-check', 'Run', 'pnpm test', { check: true }),
        { kind: 'assistant', text: 'Finished.', reasoning: '', streaming: false }],
        turnFiles: { 0: { paths: files, incomplete: null, lineCounts: [
          ...files.slice(0, 13).map((path, i) => ({ path, added: i, removed: 1 })),
          { path: files[13], binary: true }, { path: files[14], overlap: 'Another writer' },
        ] } }, turnRunning: false };
    });
    const card = page.getByRole('region', { name: 'Turn summary' });
    const toggle = card.getByRole('button', { name: /^Details: 15 files changed/ });
    await toggle.waitFor();
    const chips = card.locator('.file-pill');
    assert.equal(await chips.count(), 3);
    assert.equal(await page.locator('.k-run .file-pill').count(), 0, 'files are listed once');
    const more = card.getByRole('button', { name: /Show 12 more files.*1 overlapping/ });
    await more.press('Enter');
    assert.equal(await card.locator('.files button[aria-expanded=true]').count(), 1);
    assert.equal(await chips.count(), 15);
    assert.ok(await chips.last().isVisible());
    assert.match(await chips.first().textContent(), /file-0\.ts.*\+0−1/);
    assert.match(await chips.nth(13).textContent(), /Binary/);
    assert.match(await chips.last().textContent(), /—/);
    assert.match(await chips.last().getAttribute('title'), /Another writer/);
    const header = await card.locator('.head').evaluate(el => [...el.querySelectorAll('button')].map(button => {
      const rect = button.getBoundingClientRect();
      return rect.y + rect.height / 2;
    }));
    assert.equal(header.length, 3, 'checks, review and details');
    assert.ok(Math.max(...header) - Math.min(...header) < 2, 'summary and its actions share one row');
    assert.equal(await page.getByRole('button', { name: 'Undo this turn', exact: true }).count(), 1, 'one Undo, beside the prompt');
    await toggle.press('Enter');
    assert.equal(await toggle.getAttribute('aria-expanded'), 'true');
    assert.equal(await card.getByRole('region', { name: 'Tool calls' }).count(), 0, 'no separate flat call list');
    const worked = page.locator('.k-work .work-line').last();
    assert.equal(await worked.getAttribute('aria-expanded'), 'true');
    // The opened summary groups the files instead; the chips leave once they have closed.
    await card.locator('.changed').waitFor({ state: 'detached' });
    const run = page.locator('.k-work');
    // Results first; the routine calls share one line.
    await run.getByText('Ran a check', { exact: true }).waitFor();
    await run.locator('.routine').press('Enter');
    await run.getByText('src/inputs.ts', { exact: true }).waitFor();
    await toggle.click();
    assert.equal(await worked.getAttribute('aria-expanded'), 'false');
    await run.getByText('src/inputs.ts', { exact: true }).waitFor({ state: 'detached' });
    await run.last().getByRole('button', { name: 'Open in Activity' }).click();
    await page.locator('.activity .run.open').getByText('src/inputs.ts', { exact: true }).waitFor();
    assert.equal(await worked.getAttribute('aria-expanded'), 'false', 'inspection does not reopen the inline list');
    await card.getByRole('button', { name: 'Review changes' }).click();
    assert.equal(await toggle.getAttribute('aria-expanded'), 'false');
    const diff = page.locator('.diff');
    await diff.locator('.filename', { hasText: 'file-0.ts' }).waitFor();
    await diff.getByRole('button', { name: 'Next file' }).press('Enter');
    await diff.locator('.filename', { hasText: 'file-1.ts' }).waitFor();
    const lines = diff.locator('.lines');
    await lines.locator('.hunk').waitFor();
    // The inspector's width transition can unwrap the sticky hunk header and
    // trigger browser scroll anchoring before we leave the diff.
    await lines.evaluate(async el => {
      for (let node = el; node; node = node.parentElement) {
        await Promise.allSettled(node.getAnimations().filter(a => a instanceof CSSTransition).map(a => a.finished));
      }
      el.scrollTop = 180;
    });
    assert.equal(await lines.evaluate(el => el.scrollTop), 180);
    await diff.getByRole('button', { name: 'All changed files' }).click();
    await card.getByRole('button', { name: 'Review changes' }).click();
    await diff.locator('.filename', { hasText: 'file-1.ts' }).waitFor();
    await lines.locator('.hunk').waitFor();
    assert.equal(await lines.evaluate(el => el.scrollTop), 180);
    await card.getByRole('button', { name: /Check details: Tool results only/ }).click();
    await card.getByRole('button', { name: /Show output · pnpm test/ }).press('Enter');
    await run.getByText('pnpm test output', { exact: true }).waitFor();
    assert.equal(await worked.getAttribute('aria-expanded'), 'true');
  } finally { await page.close(); }
});

test(`${browserName}: notifications stay in the top middle whichever panels are open`, async () => {
  const page = await browser.newPage({ viewport: { width: 1200, height: 800 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(async () => {
      const { showToast } = await import('/src/bridge.ts');
      showToast('Follow-ups stay with their conversation.', { ms: 30000 });
    });
    const toast = page.locator('.toast');
    await toast.waitFor();
    for (const [inspectorOpen, settingsOpen] of [[false, false], [true, false], [false, true], [true, true]]) {
      for (const width of [1200, 480]) {
        await page.setViewportSize({ width, height: 800 });
        const box = await page.evaluate(async open => {
          const { ui } = await import('/src/ui.ts');
          Object.assign(ui, open);
          await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
          const { left, right, top } = document.querySelector('.toast').getBoundingClientRect();
          return { left, right, top };
        }, { inspectorOpen, settingsOpen });
        const where = JSON.stringify({ inspectorOpen, settingsOpen, width, ...box });
        assert.ok(Math.abs((box.left + box.right) / 2 - width / 2) <= 1, where);
        assert.ok(box.top >= 48 && box.top < 80 && box.left >= 0, where);
      }
    }
  } finally { await page.close(); }
});

test(`${browserName}: compact notifications preserve actions and confirmation defaults to cancellation`, async () => {
  const page = await browser.newPage({ viewport: { width: 720, height: 540 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(async () => {
      const { showToast } = await import('/src/bridge.ts');
      showToast('Removed', { ms: 30000, action: { label: 'Undo removal', run: () => { window.undone = true; } } });
      showToast('Path copied', { ms: 30000 });
      showToast('Changes saved', { ms: 30000 });
    });
    const stack = page.locator('.toasts');
    assert.equal(await stack.locator('.toast').count(), 2);
    await stack.locator('[aria-expanded=false]').press('Enter');
    await stack.getByText('Path copied').waitFor();
    await stack.getByRole('button', { name: 'Undo removal' }).click();
    assert.equal(await page.evaluate(() => window.undone), true);
    await page.evaluate(async () => {
      const { ask } = await import('/src/confirmation.ts');
      window.answer = ask('Long detail '.repeat(300), { title: 'Remove file?', kind: 'warning', okLabel: 'Remove' });
    });
    const dialog = page.getByRole('dialog', { name: 'Remove file?' });
    await dialog.waitFor();
    assert.equal(await dialog.locator('button:focus').innerText(), 'Cancel');
    assert.ok(await dialog.evaluate(el => el.scrollHeight <= el.clientHeight));
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'hidden' });
    assert.equal(await page.evaluate(() => window.answer), false);
  } finally { await page.close(); }
});

test(`${browserName}: Quick Open keeps pending matches visible but inactive`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(async () => {
      const { ui } = await import('/src/ui.ts');
      ui.filePalette = ui.paletteOpen = true;
    });
    const input = page.getByRole('combobox', { name: 'Find a project file' });
    await input.fill('main.cpp');
    const match = page.getByRole('option', { name: 'src/main.cpp' });
    await match.waitFor({ timeout: 3000 });
    await page.clock.install();
    await page.clock.pauseAt(new Date(Date.now() + 1000));
    await input.fill('platformio');
    assert.ok(await match.isVisible() && await match.isDisabled());
    await input.press('Enter');
    assert.ok(await input.isVisible());
    await page.clock.runFor(150);
    await page.getByRole('option', { name: 'platformio.ini' }).waitFor({ timeout: 3000 });
    assert.equal(await match.count(), 0);
    await page.clock.resume();
    await page.evaluate(async () => {
      const { workspaceFiles } = await import('/src/bridge.ts');
      const original = workspaceFiles.search;
      workspaceFiles.search = async () => { workspaceFiles.search = original; throw new Error('Offline'); };
    });
    await input.fill('main.cpp');
    await page.getByText(/Could not search project files.*Offline/).waitFor({ timeout: 3000 });
    await input.press('Tab');
    assert.equal(await page.locator('.recover button:focus').innerText(), 'Try again');
    await page.keyboard.press('Enter');
    await match.waitFor({ timeout: 3000 });
    await input.fill('zzzz-no-such-path');
    await page.getByRole('button', { name: 'Clear search' }).click({ timeout: 3000 });
    assert.equal(await input.inputValue(), '');
  } finally { await page.close(); }
});

test(`${browserName}: sidebar Identity row toggles selection and pencil only edits`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const item = { id: 'reviewer', name: 'Reviewer', icon: '◈', fileCount: 0, linkCount: 0, docCount: 0 };
      ipc.invoke = (command, args) => command === 'identities_get' && args.id === item.id
        ? Promise.resolve({ def: { ...item, files: [], links: [], docs: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' })
        : invoke(command, args);
      const { identities } = await import('/src/identities.ts');
      identities.list = [item];
    });

    await openTray(page, 'Identities');
    const sidebar = page.getByRole('region', { name: 'Identities' });
    const row = sidebar.getByRole('button', { name: /^◈ Reviewer( On)?$/ });
    const pencil = sidebar.getByRole('button', { name: 'Edit Identity' });
    const close = page.getByRole('button', { name: 'Close Identity editor' });
    for (const pressed of [true, false]) {
      await row.click();
      await row.and(page.getByRole('button', { pressed })).waitFor({ timeout: 3000 });
      assert.equal(await close.count(), 0, 'row click must not open the editor');
      await pencil.click();
      await close.waitFor({ timeout: 3000 });
      assert.equal(await row.getAttribute('aria-pressed'), String(pressed));
      await close.click();
      await close.waitFor({ state: 'hidden' });
    }
  } finally { await page.close(); }
});

test(`${browserName}: Identity pencil saves separate title and name without switching Identity`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=companion');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const item = { id: 'reviewer', name: 'Reviewer', icon: '◈', fileCount: 0, linkCount: 0, docCount: 0 };
      const full = () => ({ def: { ...item, files: [], links: [], docs: [], actions: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' });
      window.identityUpdates = [];
      ipc.invoke = async (command, args) => {
        if (command === 'identities_get') return full();
        if (command === 'identities_list') return [{ ...item }];
        if (command === 'identities_update') {
          window.identityUpdates.push(args);
          Object.assign(item, args.patch);
          return full();
        }
        return invoke(command, args);
      };
      const { identities } = await import('/src/identities.ts');
      identities.list = [{ ...item }];
    });

    await openTray(page, 'Identities');
    const sidebar = page.getByRole('region', { name: 'Identities' });
    const row = sidebar.getByRole('button', { name: '◈ Reviewer', exact: true, pressed: false });
    const pencil = (title) => page.getByRole('button', { name: `Customize Companion Identity: ${title}`, exact: true });
    const title = page.getByRole('textbox', { name: 'Identity title', exact: true });
    const name = page.getByRole('textbox', { name: 'Identity name', exact: true });
    await row.waitFor();
    await row.click();
    await pencil('Reviewer').click();
    assert.equal(await title.inputValue(), 'Reviewer');
    assert.equal(await name.inputValue(), '');
    await title.fill('  Staff Reviewer  ');
    await title.press('Enter');
    await page.waitForFunction(() => window.identityUpdates.length === 1);
    await name.fill('  Dave  ');
    await name.press('Enter');
    await page.waitForFunction(() => window.identityUpdates.length === 2);
    await page.getByRole('button', { name: 'Close Identity editor' }).click();
    await name.waitFor({ state: 'hidden' });
    await sidebar.getByRole('button', { name: /Staff Reviewer/, pressed: true }).waitFor();
    await pencil('Staff Reviewer').click();
    assert.equal(await title.inputValue(), 'Staff Reviewer');
    assert.equal(await name.inputValue(), 'Dave');
    await name.fill('');
    await name.press('Enter');
    await page.waitForFunction(() => window.identityUpdates.length === 3);
    assert.deepEqual(await page.evaluate(() => window.identityUpdates), [
      { id: 'reviewer', patch: { name: 'Staff Reviewer' } },
      { id: 'reviewer', patch: { addressName: 'Dave' } },
      { id: 'reviewer', patch: { addressName: '' } },
    ]);
  } finally { await page.close(); }
});

test(`${browserName}: Identity context menu shows it only in this project and back`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('textarea[data-prompt]').waitFor();
    const root = await page.evaluate(async () => {
      window.isTauri = true; // The list is read again after an import.
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const here = window.__preview.snap.workspace.root;
      const base = { icon: '◈', fileCount: 0, linkCount: 0, docCount: 0, project: '' };
      const items = [
        { ...base, id: 'reviewer', name: 'Reviewer' },
        { ...base, id: 'elsewhere', name: 'Elsewhere', project: '/somewhere/else' },
      ];
      window.identityUpdates = [];
      window.identityExports = [];
      window.identityImports = 0;
      ipc.invoke = async (command, args) => {
        if (command === 'identities_list') return items.map(item => ({ ...item }));
        if (command === 'identities_export') {
          window.identityExports.push(args);
          return window.identityExports.length > 1;
        }
        if (command === 'identities_import') {
          window.identityImports += 1;
          if (window.identityImports === 1) return null;
          const imported = { ...base, id: 'shared-guide', name: 'Shared Guide' };
          items.push(imported);
          return { def: { ...imported, files: [], links: [], docs: [], actions: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' };
        }
        if (command === 'identities_update') {
          window.identityUpdates.push(args);
          const item = items.find(entry => entry.id === args.id);
          item.project = args.patch.project;
          return { def: { ...item, files: [], links: [], docs: [], actions: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' };
        }
        return invoke(command, args);
      };
      const { identities } = await import('/src/identities.ts');
      identities.list = items.map(item => ({ ...item }));
      identities.loaded = true;
      return here;
    });

    await openTray(page, 'Identities');
    const sidebar = page.getByRole('region', { name: 'Identities' });
    const row = sidebar.getByRole('button', { name: '◈ Reviewer', exact: true });
    await row.waitFor();
    const more = sidebar.getByRole('button', { name: 'More actions for Reviewer' });
    await more.press('Enter');
    const exportAction = page.getByRole('menuitem', { name: 'Export Identity…' });
    await exportAction.waitFor();
    await page.getByRole('menuitem', { name: 'Show only in this project' }).waitFor();
    await page.keyboard.press('Escape');
    assert.ok(await more.evaluate(el => el === document.activeElement));
    assert.equal(await sidebar.getByRole('button', { name: /Elsewhere/ }).count(), 0, 'another project’s Identity stays hidden');
    await row.click({ button: 'right' });
    await exportAction.click();
    await page.waitForFunction(() => window.identityExports.length === 1);
    assert.equal(await page.getByText('Exported Reviewer').count(), 0, 'cancel is silent');
    await more.press('Enter');
    await exportAction.press('Enter');
    await page.getByText('Exported Reviewer').waitFor();
    assert.deepEqual(await page.evaluate(() => window.identityExports), [{ id: 'reviewer' }, { id: 'reviewer' }]);
    await row.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Show only in this project' }).click();
    await page.waitForFunction(() => window.identityUpdates.length === 1);
    await row.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Show in all projects' }).click();
    await page.waitForFunction(() => window.identityUpdates.length === 2);
    assert.deepEqual(await page.evaluate(() => window.identityUpdates), [
      { id: 'reviewer', patch: { project: root } },
      { id: 'reviewer', patch: { project: '' } },
    ]);
    const importBtn = sidebar.getByRole('button', { name: 'Import Identity', exact: true });
    await importBtn.click();
    await page.waitForFunction(() => window.identityImports === 1);
    assert.equal(await page.getByText('Imported Shared Guide').count(), 0, 'cancelled import is silent');
    await importBtn.click();
    await page.getByText('Imported Shared Guide').waitFor();
    await sidebar.getByRole('button', { name: '◈ Shared Guide', exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Identity settings list every Identity, including other projects`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(async () => {
      window.isTauri = true; // The list is read again after an import.
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const base = { icon: '◈', fileCount: 0, linkCount: 0, docCount: 0, project: '' };
      const items = [
        { ...base, id: 'reviewer', name: 'Reviewer' },
        { ...base, id: 'elsewhere', name: 'Elsewhere', project: '/somewhere/else' },
      ];
      window.identityUpdates = [];
      window.identityExports = [];
      window.identityImports = 0;
      ipc.invoke = async (command, args) => {
        if (command === 'identities_list') return items.map(item => ({ ...item }));
        if (command === 'identities_export') {
          window.identityExports.push(args);
          return true;
        }
        if (command === 'identities_import') {
          window.identityImports += 1;
          const imported = { ...base, id: 'team-lead', name: 'Team Lead' };
          items.push(imported);
          return { def: { ...imported, files: [], links: [], docs: [], actions: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' };
        }
        if (command === 'identities_update') {
          window.identityUpdates.push(args);
          const item = items.find(entry => entry.id === args.id);
          item.project = args.patch.project;
          return { def: { ...item, files: [], links: [], docs: [], actions: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' };
        }
        return invoke(command, args);
      };
      const { identities } = await import('/src/identities.ts');
      identities.list = items.map(item => ({ ...item }));
      identities.loaded = true;
    });
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await openSettingsPage(settings, 'Identities');
    const all = settings.locator('section', { has: page.getByRole('heading', { name: 'All Identities' }) });
    await all.getByText('Only in else · /somewhere/else', { exact: true }).waitFor();
    await all.getByText('Shown in all projects', { exact: true }).waitFor();
    if (process.env.DIAL_IDENTITY_SETTINGS_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_IDENTITY_SETTINGS_SCREENSHOT, animations: 'disabled' });
    await all.getByRole('button', { name: 'Show in all projects' }).click();
    await page.waitForFunction(() => window.identityUpdates.length === 1);
    assert.deepEqual(await page.evaluate(() => window.identityUpdates), [{ id: 'elsewhere', patch: { project: '' } }]);
    await all.getByRole('button', { name: 'Only this project' }).nth(1).waitFor();
    await all.getByRole('button', { name: 'Export…' }).first().click();
    await page.waitForFunction(() => window.identityExports.length === 1);
    assert.deepEqual(await page.evaluate(() => window.identityExports), [{ id: 'elsewhere' }]);
    await all.getByRole('button', { name: 'Import Identity…' }).click();
    await page.waitForFunction(() => window.identityImports === 1);
    await all.getByText('◈ Team Lead', { exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Identity actions are edited in a modal and move between manual and scheduled lists`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const item = { id: 'reviewer', name: 'Reviewer', icon: '◈', fileCount: 0, linkCount: 0, docCount: 0 };
      const full = { def: { ...item, files: [], links: [], docs: [], actions: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' };
      let revision = 0;
      ipc.invoke = async (command, args) => {
        if (command === 'identities_get') return structuredClone(full);
        if (command === 'identities_save_action') {
          const index = full.def.actions.findIndex(action => action.id === args.actionId);
          const previous = full.def.actions[index];
          const action = { ...args.draft, id: previous?.id ?? `action-${full.def.actions.length + 1}`, revision: `revision-${++revision}` };
          if (previous) full.def.actions[index] = action;
          else full.def.actions.push(action);
          return action;
        }
        if (command === 'identities_remove_action') {
          full.def.actions = full.def.actions.filter(action => action.id !== args.actionId);
          return;
        }
        if (command === 'send_prompt') { window.actionSend = args; return null; }
        return invoke(command, args);
      };
      const { identities } = await import('/src/identities.ts');
      identities.list = [item];
    });
    await openTray(page, 'Identities');
    const sidebar = page.getByRole('region', { name: 'Identities' });
    await sidebar.getByRole('button', { name: '◈ Reviewer', exact: true }).click();
    await sidebar.getByRole('button', { name: 'Edit Identity' }).click();
    const card = page.getByRole('region', { name: 'Actions', exact: true, includeHidden: true });
    const manual = card.getByRole('region', { name: 'Manual actions', includeHidden: true });
    const scheduled = card.getByRole('region', { name: 'Scheduled actions', includeHidden: true });
    const add = manual.getByRole('button', { name: 'Add action', exact: true });
    const editor = page.getByRole('dialog', { name: 'Action editor' });
    await add.click({ timeout: 4000 });
    await editor.waitFor();
    assert.ok(await card.isVisible(), 'Identity overview stays rendered behind the modal');
    assert.equal(await editor.evaluate(el => el.matches(':modal')), true);
    await editor.getByLabel('Name', { exact: true }).fill('Unsaved');
    await page.keyboard.press('Escape');
    await editor.waitFor({ state: 'hidden' });
    assert.equal(await add.evaluate(el => el === document.activeElement), true);
    assert.equal(await manual.getByText('Unsaved', { exact: true }).count(), 0);

    await add.click();
    await editor.getByLabel('Name', { exact: true }).fill('Daily notes');
    await editor.getByLabel('Instruction', { exact: true }).fill('Summarize project notes.');
    await editor.getByRole('button', { name: 'Save action' }).click();
    const manualNotes = manual.getByRole('button', { name: /Daily notes/ });
    await manualNotes.waitFor();
    await manualNotes.dragTo(scheduled);
    await editor.waitFor();
    const save = editor.getByRole('button', { name: 'Save action' });
    assert.equal(await save.isEnabled(), false, 'Dropping does not silently enable an automatic trigger');
    assert.equal(await editor.getByLabel('Instruction', { exact: true }).inputValue(), 'Summarize project notes.');
    await editor.getByLabel('Run on start').check();
    await editor.getByLabel('Schedule', { exact: true }).selectOption('repeat');
    await editor.getByLabel('Repeat every (minutes)').fill('30');
    await save.click();
    await scheduled.getByText('On start · Every 30 min', { exact: true }).waitFor();
    assert.equal(await manualNotes.count(), 0);
    await scheduled.getByRole('button', { name: 'Run now' }).click();
    await page.waitForFunction(() => !!window.actionSend);
    const sent = await page.evaluate(() => window.actionSend);
    assert.equal(sent.text, 'Summarize project notes.');
    assert.equal(sent.identityId, 'reviewer');
    assert.deepEqual(sent.identityAction, { identityId: 'reviewer', actionId: 'action-1', revision: 'revision-2' });

    await scheduled.getByRole('button', { name: 'Add scheduled action' }).click();
    await editor.getByLabel('Name', { exact: true }).fill('One-off review');
    await editor.getByLabel('Instruction', { exact: true }).fill('Review these notes once.');
    await editor.getByLabel('Schedule', { exact: true }).selectOption('once');
    await editor.getByLabel('Run once at').fill('2099-05-10T14:30');
    await save.click();
    await scheduled.getByRole('button', { name: /One-off review/ }).waitFor();

    await scheduled.getByRole('button', { name: /Daily notes/ }).click();
    await editor.getByLabel('Trigger type', { exact: true }).selectOption('manual');
    await save.click();
    await manualNotes.click();
    await editor.getByRole('button', { name: 'Remove action' }).click();
    const removal = page.getByRole('dialog', { name: 'Remove action?' });
    await removal.getByText(/Daily notes/).waitFor();
    await removal.getByRole('button', { name: 'Cancel' }).click();
    await editor.getByRole('button', { name: 'Remove action' }).click();
    await removal.getByRole('button', { name: 'Remove' }).click();
    await manual.getByText('No manual actions yet.', { exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: automatic Identity actions wait for a user activation and repeat`, async () => {
  const page = await browser.newPage();
  try {
    await page.addInitScript(() => { window.isTauri = true; });
    await page.clock.install();
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(async () => {
      const { identities } = await import('/src/identities.ts');
      const { workspace, sessionId } = window.__preview.snap;
      const key = `${workspace.root}\0${sessionId}`;
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const item = { id: 'reviewer', name: 'Reviewer', fileCount: 0, linkCount: 0, docCount: 0 };
      const actions = [
        { id: 'a', revision: 'r', name: 'Summary', prompt: 'Summarize notes.', onLoad: true, everyMinutes: 1 },
        { id: 'b', revision: 's', name: 'Review', prompt: 'Review once.', onLoad: false, everyMinutes: null, scheduledAt: Date.now() + 150_000 },
      ];
      let choice = { id: item.id, changedByAgent: true };
      window.actionSends = [];
      ipc.invoke = async (command, args) => {
        if (command === 'identities_preferences') return { agentLocked: false, selections: { [key]: choice } };
        if (command === 'identities_select') { choice = { id: args.id, changedByAgent: false }; return; }
        if (command === 'identities_list') return [item];
        if (command === 'identities_get') return { def: { ...item, actions } };
        if (command === 'send_prompt') { window.actionSends.push(args); return null; }
        return invoke(command, args);
      };
      identities.list = [item];
      window.__preview.emit('identity-preferences-changed', null);
    });
    await openTray(page, 'Identities');
    const row = page.getByRole('region', { name: 'Identities' }).getByRole('button', { name: /Reviewer/ }).and(page.locator('[aria-pressed]'));
    await row.and(page.getByRole('button', { pressed: true })).waitFor();
    await page.clock.fastForward(61_000);
    assert.deepEqual(await page.evaluate(() => window.actionSends), []);
    await row.click();
    await row.and(page.getByRole('button', { pressed: false })).waitFor();
    await row.click();
    await page.waitForFunction(() => window.actionSends.length === 1);
    await page.clock.fastForward(61_000);
    assert.deepEqual(await page.evaluate(() => window.actionSends.map(args => args.text)), ['Summarize notes.', 'Summarize notes.']);
    await page.clock.fastForward(31_000);
    assert.deepEqual(await page.evaluate(() => window.actionSends.at(-1).identityAction), {
      identityId: 'reviewer', actionId: 'b', revision: 's', scheduled: true,
    });
    await page.clock.fastForward(61_000);
    assert.deepEqual(await page.evaluate(() => window.actionSends.map(args => args.text)), ['Summarize notes.', 'Summarize notes.', 'Review once.', 'Summarize notes.']);
  } finally { await page.close(); }
});

test(`${browserName}: agent Identity deletion requires a decision inside Dial`, async () => {
  const page = await browser.newPage();
  try {
    await page.addInitScript(() => { window.isTauri = true; });
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
      window.decisions = [];
      ipc.invoke = (command, args) => {
        if (command === 'plugin:event|emit' && args.event === 'identity-delete-reply-test') {
          window.decisions.push(args.payload);
          return Promise.resolve();
        }
        return original(command, args);
      };
    });
    const dialog = page.getByRole('dialog', { name: 'Delete Identity?' });
    for (const confirm of [false, true]) {
      await page.evaluate(() => window.__preview.emit('identity-delete-request', { name: 'Reviewer', id: 'reviewer', reply: 'identity-delete-reply-test' }));
      await dialog.getByText(/Reviewer.*reviewer/).waitFor();
      assert.equal(await dialog.getByRole('button', { name: 'Cancel' }).evaluate(el => el === document.activeElement), true);
      if (confirm) await dialog.getByRole('button', { name: 'Delete Identity' }).click();
      else await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
    }
    assert.deepEqual(await page.evaluate(() => window.decisions), [false, true]);
  } finally { await page.close(); }
});

test(`${browserName}: goal and mode hubs work without standalone shortcuts`, async () => {
  const page = await browser.newPage();
  const manual = ['loop', 'cleanse', 'advisor', 'external-thinking'];
  const retired = ['review-file', 'rollback', 'plan-yolo', 'graphify', 'prewalk', 'guided-goal', 'contract', 'vibe', 'skillful', 'ratchet', 'tan', 'outcome'];
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.waitFor();
    await page.evaluate(async ({ manual, retired }) => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const builtin = name => ({ name, kind: 'builtin', usage: '', description: name, rpc: { surface: 'method', method: name === 'goal' ? 'goal' : 'get_modes' } });
      window.modeCalls = [];
      const modeState = { vibe: false, skillful: false };
      ipc.invoke = (command, args) => {
        if (command === 'engine_call' && args.method === 'get_available_commands') return Promise.resolve({ commands: [
          ...[...manual, ...(window.advertiseRetired ? retired : []), 'goal', 'review', 'plan', 'mode', 'workers', 'checks'].map(builtin),
          { name: 'advisor-notes', kind: 'custom', usage: '', description: 'Project notes' },
        ] });
        if (command === 'engine_call' && args.method === 'get_modes') return Promise.resolve({
          plan: false, external_thinking: true, advisor: { enabled: true, model: 'preview/coach' },
          modes: modeState, settings: { fast_mode: true, slow_mode: false },
          tier_support: { provider: window.__preview.snap.model.provider, fast: false, slow: false, ultra: false },
        });
        if (command === 'engine_call' && args.method === 'set_mode') {
          const { mode, enabled } = args.params;
          window.modeCalls.push(args.params);
          modeState[mode] = enabled;
          return Promise.resolve({});
        }
        return invoke(command, args);
      };
      const { loadEngineCommands } = await import('/src/engineTools.ts');
      await loadEngineCommands(true);
    }, { manual, retired });

    await prompt.fill('/');
    const command = name => page.locator('.slash-row .mono').filter({ hasText: new RegExp(`^/${name}(?: [<\\[].*)?$`) });
    for (const name of ['goal', 'review files', 'undo files', 'plan', 'workers', 'checks', 'advisor-notes']) await command(name).waitFor();
    for (const name of ['goal guided', 'goal contract']) await command(name).waitFor();
    await page.evaluate(async () => {
      window.advertiseRetired = true;
      const { loadEngineCommands } = await import('/src/engineTools.ts');
      await loadEngineCommands(true);
    });
    for (const name of ['goal guided', 'goal contract']) await command(name).waitFor();
    for (const name of [...manual, ...retired]) assert.equal(await command(name).count(), 0, `/${name} appeared in suggestions`);

    await prompt.fill('/goal');
    assert.equal(await page.locator('.slash-row.active .mono').textContent(), '/goal');
    for (const [prefix, form] of [['gu', 'guided'], ['co', 'contract']]) {
      await prompt.fill(`/goal ${prefix}`);
      await command(`goal ${form}`).click();
      assert.equal(await prompt.inputValue(), `/goal ${form} `);
    }

    await prompt.fill('/review files');
    await command('review files').click();
    await page.getByRole('group', { name: 'Workspace panels' }).getByRole('button', { name: 'Changes', exact: true, pressed: true }).waitFor();
    await prompt.fill('/undo fi');
    await command('undo files').click();
    const undoFiles = page.getByRole('dialog', { name: 'Undo files only' });
    await undoFiles.getByText(/Details.*Recorded results & checkpoints.*Checkpoint review.*Restore file/).waitFor();
    await undoFiles.getByRole('button', { name: 'Close', exact: true }).click();

    await prompt.fill('/mode');
    await command('mode').click();
    const modes = page.getByRole('dialog', { name: 'Chat modes' });
    await modes.getByRole('switch', { name: /^Plan mode/ }).waitFor();
    assert.equal(await modes.getByRole('switch', { name: /^Fast mode.*Unavailable on/ }).isEnabled(), true);
    assert.equal(await modes.getByRole('switch', { name: /^Slow mode.*Unavailable on/ }).isDisabled(), true);
    for (const label of [/^Read-only tools/, /^Offer skills/]) {
      const control = modes.getByRole('switch', { name: label });
      await control.click();
      await control.and(modes.getByRole('switch', { checked: true })).waitFor();
    }
    assert.deepEqual(await page.evaluate(() => window.modeCalls), [
      { mode: 'vibe', enabled: true },
      { mode: 'skillful', enabled: true },
    ]);
    assert.equal(await modes.getByRole('switch', { name: /Advisor|Private thinking|Plan.Yolo/ }).count(), 0);
    await page.keyboard.press('Escape');
    await modes.waitFor({ state: 'hidden' });

    const mod = await page.evaluate(() => window.__preview.snap.platform === 'macos' ? 'Meta' : 'Control');
    await page.keyboard.press(`${mod}+k`);
    const palette = page.getByRole('dialog', { name: 'Command palette' });
    const search = palette.getByRole('combobox');
    for (const name of ['contract', 'loop']) {
      await search.fill(name);
      assert.equal(await palette.getByRole('option', { name: /Start a task as a contract|Repeat a prompt in a loop/ }).count(), 0);
    }
    await search.fill('plan-review');
    await palette.getByRole('option', { name: /Re-open the submitted plan/ }).waitFor();
    await search.press('Escape');

    // A longer custom suggestion must not intercept an exact typed compatibility command.
    await prompt.fill('/advisor');
    await prompt.press('Enter');
    await page.getByText(/preview\/coach/).waitFor();
    assert.equal(await prompt.inputValue(), '');
  } finally { await page.close(); }
});

test(`${browserName}: Select All never selects the whole chat window but still selects a draft`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle&turns=12');
    await page.locator('.scroller .row').last().waitFor();
    await page.locator('.scroller').focus();
    await page.keyboard.press('ControlOrMeta+a');
    assert.equal(await page.evaluate(() => getSelection().isCollapsed), true);

    const prompt = page.locator('textarea[data-prompt]');
    await prompt.fill('keep this draft');
    await prompt.press('ControlOrMeta+a');
    assert.deepEqual(await prompt.evaluate(el => [el.selectionStart, el.selectionEnd]), [0, 15]);
  } finally { await page.close(); }
});

test(`${browserName}: older chat stays outside the scroll range until drawn`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle&turns=12');
    const scroller = page.locator('.scroller');
    await scroller.locator('.row').last().waitFor();
    const first = await scroller.evaluate(el => {
      const row = el.querySelector('.row:is([data-entry],[data-run])');
      return Number(row.dataset.entry ?? row.dataset.run);
    });
    assert.ok(first > 0, 'unprepared rows must not make up part of the scrollbar');
    const anchor = await scroller.evaluateHandle(el => {
      const row = el.querySelector('.row:is([data-entry],[data-run])');
      const column = row.parentElement;
      const result = { row, el, first: row.dataset.entry ?? row.dataset.run, loading: false };
      const observer = new MutationObserver(() => {
        if (column.querySelector('[role=status].older-history')?.textContent.includes('Loading older messages')) {
          result.loading = el.scrollTop === 0 && row === el.querySelector('.row:is([data-entry],[data-run])');
        }
      });
      observer.observe(column, { childList: true, subtree: true, attributes: true });
      el.scrollTop = 0;
      result.offset = row.getBoundingClientRect().top - el.getBoundingClientRect().top;
      return result;
    });
    await page.waitForFunction(({ el, first }) => {
      const row = el.querySelector('.row:is([data-entry],[data-run])');
      return Number(row.dataset.entry ?? row.dataset.run) < Number(first);
    }, anchor);
    const result = await anchor.evaluate(({ row, el, offset, loading }) => ({
      loading, delta: row.getBoundingClientRect().top - el.getBoundingClientRect().top - offset,
    }));
    assert.equal(result.loading, true, 'show loading at the upper edge before drawing');
    assert.ok(Math.abs(result.delta) <= 1, `prepending history moved the reader by ${result.delta}px`);

    // Keep moving through batches until the actual beginning, where there is no loading edge.
    for (let batch = 0; batch < 5 && await scroller.locator('.older-history').count(); batch++) {
      const previous = await scroller.evaluate(el => {
        const row = el.querySelector('.row:is([data-entry],[data-run])');
        el.scrollTop = 0;
        return Number(row.dataset.entry ?? row.dataset.run);
      });
      await page.waitForFunction(previous => {
        const row = document.querySelector('.scroller .row:is([data-entry],[data-run])');
        return Number(row.dataset.entry ?? row.dataset.run) < previous;
      }, previous);
    }
    assert.equal(await scroller.locator('.row').first().getAttribute('data-entry'), '0');
    assert.equal(await scroller.locator('.older-history').count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: a chat preview stays readable without mounting full history on handoff`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => window.__preview?.snap?.workspace);
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ sessionId: 'fast-preview', historyLoading: true, canSend: false, entriesFrom: 0,
        entriesTail: [{ kind: 'user', text: 'Newest saved prompt', images: 0 }] });
    });
    const scroller = page.locator('.scroller');
    await scroller.getByText('Newest saved prompt').waitFor();
    await page.getByRole('status').filter({ hasText: 'Connecting to chat…' }).waitFor();
    assert.equal(await scroller.getByText('Loading older messages…').count(), 0);
    await page.evaluate(() => {
      window.__preview.patch({ historyLoading: false, canSend: true, entriesFrom: 0, entriesTail: [
        ...Array.from({ length: 160 }, (_, i) => ({ kind: 'user', text: `Archived prompt ${i}`, images: 0 })),
        { kind: 'user', text: 'Newest saved prompt', images: 0 },
      ] });
    });
    const latest = scroller.getByText('Newest saved prompt');
    await page.waitForFunction(() => {
      const el = document.querySelector('.scroller');
      return el.querySelector('[data-entry="160"]') && el.scrollHeight - el.scrollTop - el.clientHeight <= 2;
    });
    assert.equal(await latest.isVisible(), true);
    assert.equal(await scroller.locator('[data-entry="0"]').count(), 0);
    assert.equal(await scroller.locator('[data-entry]').count(), 40);
  } finally { await page.close(); }
});

test(`${browserName}: restart resumes a saved reading position without overriding an explicit reopen`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
  try {
    page.setDefaultTimeout(8000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle&turns=50');
    const view = page.locator('.scroller');
    await view.locator('.row[data-entry]').first().waitFor();
    const anchor = await view.evaluate(el => {
      const rows = el.querySelectorAll('.row[data-entry]');
      const row = rows[Math.floor(rows.length / 2)];
      el.scrollTop += row.getBoundingClientRect().top - el.getBoundingClientRect().top + 6;
      el.dispatchEvent(new Event('scroll'));
      return row.dataset.entry;
    });
    await page.reload();
    await page.waitForFunction(index => {
      const el = document.querySelector('.scroller:not(.following)');
      const row = el?.querySelector(`.row[data-entry="${index}"]`);
      return row && Math.abs(row.getBoundingClientRect().top - el.getBoundingClientRect().top + 6) < 3;
    }, anchor);
    await page.locator('.sidebar .session[aria-current="true"]').first().click();
    await page.locator('.scroller.following').waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: clicking the open chat goes to its newest message without resuming`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => window.__preview?.snap?.workspace);
    await page.evaluate(() => {
      window.__preview.patch({ sessionId: 'reading-chat', title: 'Reading chat', sessions: [
        { id: 'reading-chat', title: 'Reading chat', selected: true, messageCount: 100 },
        { id: 'other-chat', title: 'Other chat', selected: false, messageCount: 100 },
      ], entriesFrom: 0, entriesTail: Array.from({ length: 100 }, (_, i) => ({ kind: 'user', text: `Message ${i}`, images: 0 })) });
    });
    const scroller = page.locator('.scroller');
    const chat = title => page.locator('.sidebar .session').filter({ hasText: title });
    const scrollUp = async () => {
      await scroller.locator('[data-entry="72"]').evaluate(el => {
        const view = el.closest('.scroller');
        view.scrollTop += el.getBoundingClientRect().top - view.getBoundingClientRect().top;
        view.dispatchEvent(new Event('scroll'));
      });
      assert.equal(await scroller.evaluate(el => el.classList.contains('following')), false);
    };
    await scrollUp();
    const resumeCalls = () => page.evaluate(() => window.__preview.calls.filter(cmd => cmd === 'resume').length);
    const before = await resumeCalls();
    await chat('Reading chat').click();
    const reselected = await scroller.evaluate(el => ({
      following: el.classList.contains('following'),
      gap: el.scrollHeight - el.scrollTop - el.clientHeight,
    }));
    assert.ok(reselected.gap <= 2, `reselected ${reselected.gap}px from the bottom`);
    assert.equal(reselected.following, true);
    assert.equal(await resumeCalls(), before, 'reselecting must not resume the engine');
  } finally { await page.close(); }
});

test(`${browserName}: clicking the open Companion chat in the sidebar goes to the newest message`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=companion');
    const chat = page.locator('.sidebar .collab-session[aria-current="true"]');
    await chat.waitFor();
    await page.evaluate(() => window.__preview.patch({ entriesFrom: 0,
      entriesTail: Array.from({ length: 40 }, (_, i) => ({ kind: 'user', text: `Companion message ${i}`, images: 0 })) }));
    const scroller = page.locator('.scroller');
    await page.waitForFunction(() => {
      const el = document.querySelector('.scroller');
      return el?.textContent.includes('Companion message 39') && el.scrollHeight - el.scrollTop - el.clientHeight <= 2;
    });
    await scroller.evaluate(el => {
      el.scrollTop = Math.floor((el.scrollHeight - el.clientHeight) / 2);
      el.dispatchEvent(new Event('scroll'));
    });
    assert.equal(await scroller.evaluate(el => el.classList.contains('following')), false);
    await chat.click();
    const gap = await scroller.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
    assert.ok(gap <= 2, `reselected Companion ${gap}px from the bottom`);
  } finally { await page.close(); }
});

test(`${browserName}: reported answers keep the warning, earlier source and only active progress`, async () => {
  const page = await browser.newPage({ viewport: { width: 720, height: 800 } });
  page.setDefaultTimeout(6000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    const platform = await page.evaluate(() => {
      const a = { kind: 'assistant', text: 'Sample answer.', reasoning: '', streaming: false };
      window.__preview.patch({ entriesFrom: 0, entriesTail: [{ kind: 'user', text: 'Help', images: 0 }, a,
        { ...a, text: 'Incomplete: Current edits still lack passing evidence for: test.\n\n' + a.text }],
        turnRunning: true, plan: [{ text: 'Old', status: 'completed' }] });
      return window.__preview.snap.platform;
    });
    await page.locator('.k-assistant').nth(1).waitFor();
    assert.equal(await page.locator('.k-assistant .message-body:visible').count(), 1);
    assert.equal(await page.locator('.plan-chip').count(), 0);
    assert.match(await page.locator('.report-warning').innerText(), /^Incomplete: .*test\.$/);
    await page.locator('.message-body').getByText('Sample answer.', { exact: true }).waitFor();
    await page.locator('.earlier-copy summary').press('Enter');
    await page.locator('.earlier-copy .search-source:visible').waitFor();
    await page.keyboard.press(platform === 'macos' ? 'Meta+f' : 'Control+f');
    await page.getByRole('textbox', { name: 'Find in chat' }).fill('Sample answer');
    await page.locator('.k-assistant .find-current').waitFor();
    await page.getByRole('button', { name: 'Close chat search' }).click();
    await page.evaluate(() => window.__preview.patch({ plan: [{ text: 'New', status: 'in_progress' }] }));
    await page.locator('.plan-chip').waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: paged history trashes abandoned blanks and searches beyond the page`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(6000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(() => {
      const p = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      ipc.invoke = (cmd, args) => cmd === 'search_transcripts' ? Promise.resolve({ has_more: false,
        hits: [{ session_id: 'old1', entry_id: 'hit', title: 'Another', snippet: 'Found ' + args.query }] }) : invoke(cmd, args);
      p.snap = { ...p.snap, sessions: Array.from({ length: 64 }, (_, i) => ({ id: `old${i}`, title: `Archive ${i}`,
        running: false, waiting: false, selected: i === 0, empty: i === 63, meta: '3h ago' })) };
    });
    const list = page.getByRole('navigation', { name: 'Chats' });
    await list.getByRole('button', { name: /Show older chats/ }).waitFor();
    assert.equal(await list.locator('.session').count(), 30);
    await list.getByRole('button', { name: /Show older chats/ }).press('Enter');
    assert.equal(await list.locator('.session').count(), 60);
    assert.equal(await list.getByRole('button', { name: /Empty chats/ }).count(), 0);
    assert.equal(await list.getByText('Archive 63').count(), 0);
    await page.locator('details.trash summary').click();
    await page.locator('details.trash').getByText('Archive 63').waitFor();
    await page.locator('details.trash summary').click();
    await page.getByRole('button', { name: 'Search chats', exact: true }).click();
    await page.getByRole('textbox', { name: 'Search chats' }).fill('Archive 62');
    await list.getByText('Archive 62', { exact: true }).waitFor();
    await list.getByText('Found Archive 62').waitFor();
    await page.getByRole('button', { name: 'Find files', exact: true }).click();
    assert.equal(await page.getByRole('combobox', { name: 'Find a project file' }).inputValue(), 'Archive 62');
    await page.keyboard.press('Escape');
    await page.getByRole('textbox', { name: 'Search chats' }).fill('');
    await page.keyboard.press('Tab');
    const filter = page.getByLabel('Filter chat titles');
    await filter.selectOption('Pinned');
    assert.equal(await list.locator('.session').count(), 0);
    await filter.selectOption('Today');
    await list.getByText('Archive 0', { exact: true }).waitFor();
    assert.equal(await page.evaluate(async () => (await import('/src/sessionActions.ts')).sessionOrder(window.__preview.snap).length), await list.locator('.session').count());
  } finally { await page.close(); }
});

test(`${browserName}: Find reaches messages outside the rendered history`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => window.__preview?.snap?.workspace);
    await page.evaluate(() => window.__preview.patch({ sessionId: 'find-history', entriesFrom: 0,
      entriesTail: Array.from({ length: 600 }, (_, i) => ({ kind: 'user', text: `Archived prompt ${i}`, images: 0 })) }));
    const oldest = page.locator('.scroller [data-entry="0"]');
    await page.locator('.scroller .row').last().waitFor();
    assert.equal(await oldest.count(), 0);
    const { platform, text } = await page.evaluate(() => ({
      platform: window.__preview.snap.platform, text: window.__preview.snap.entries[0].text,
    }));
    await page.keyboard.press(platform === 'macos' ? 'Meta+f' : 'Control+f');
    await page.getByRole('textbox', { name: 'Find in chat' }).fill(text);
    await oldest.locator('.find-current').waitFor();
    await page.waitForFunction(() => {
      const match = document.querySelector('.scroller [data-entry="0"] .find-current');
      const view = match?.closest('.scroller')?.getBoundingClientRect();
      const rect = match?.getBoundingClientRect();
      return rect && view && rect.bottom > view.top && rect.top < view.bottom;
    });
    const view = page.locator('.scroller');
    assert.ok(await view.locator('.row').count() <= 80, 'a distant match must not mount the intervening history');
    await page.getByRole('button', { name: 'Close chat search' }).click();
    await view.evaluate(el => { el.scrollTop = el.scrollHeight; });
    await view.locator('[data-entry="81"]').waitFor();
    assert.ok(await view.locator('.row').count() <= 80, 'paging toward newer messages must evict older rows');
    await view.getByRole('button', { name: 'Jump to the latest message' }).click();
    await view.locator('[data-entry="599"]').waitFor();
    assert.ok(await view.locator('.row').count() <= 80);
    await page.keyboard.press(platform === 'macos' ? 'Meta+f' : 'Control+f');
    await page.getByLabel('Jump to a request').selectOption('0');
    await oldest.waitFor();
    assert.ok(await view.locator('.row').count() <= 80);
  } finally { await page.close(); }
});

test(`${browserName}: Context stays open across chat updates`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    const trigger = page.getByRole('button', { name: /Open context controls/ });
    const panel = page.getByRole('region', { name: 'Context window' });
    assert.equal(await trigger.count(), 0, 'plenty of room shows no meter');
    await composerMenu(page, 'Context window…');
    await trigger.waitFor();
    await panel.waitFor({ state: 'visible' });
    await panel.getByText('Model context', { exact: true }).waitFor();
    await panel.getByRole('radiogroup', { name: 'Compaction trigger mode' }).waitFor();
    assert.equal(await panel.getByText(/Local context default|Cloud context default/).count(), 0,
      'Context shows one model context control, not separate local and hosted defaults');
    await page.evaluate(async () => {
      window.__preview.snap = structuredClone(window.__preview.snap);
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    assert.ok(await panel.isVisible(), 'refreshing the same chat must not dismiss Context');
    await page.evaluate(() => { window.__preview.snap = { ...window.__preview.snap, sessionId: 'another-chat' }; });
    await panel.waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: dragging the sidebar resizes the conversation and preserves the chosen width`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const handle = page.getByRole('separator', { name: 'Resize sidebar' });
    await handle.waitFor();
    const rail = page.locator('.sidebar');
    const main = page.locator('.main');
    const initial = await rail.boundingBox();
    const initialMain = await main.boundingBox();
    const edge = await handle.boundingBox();
    const x = edge.x + edge.width / 2;
    const y = edge.y + edge.height / 2;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 96, y, { steps: 6 });
    await page.waitForFunction(w => document.querySelector('.sidebar').getBoundingClientRect().width === w, initial.width + 96);
    await page.mouse.up();
    assert.equal((await main.boundingBox()).width, initialMain.width - 96);
    await handle.press('ArrowLeft');
    const saved = initial.width + 80;
    await page.waitForFunction(w => document.querySelector('.sidebar-resize').getAttribute('aria-valuenow') === String(w), saved);
    await page.reload();
    await handle.waitFor();
    assert.equal((await rail.boundingBox()).width, saved);
    await page.setViewportSize({ width: 600, height: 800 });
    await rail.waitFor({ state: 'detached' });
    await page.getByRole('button', { name: 'Show sidebar' }).click();
    await rail.waitFor();
    await page.waitForFunction(() => document.querySelector('.sidebar').getBoundingClientRect().width === 280);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.waitForFunction(w => document.querySelector('.sidebar').getBoundingClientRect().width === w, saved);

    const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
    await toggle.click();
    const inspector = page.locator('.inspector');
    await inspector.waitFor();
    await page.setViewportSize({ width: 1080, height: 800 });
    await page.waitForFunction(() => {
      const width = selector => document.querySelector(selector)?.getBoundingClientRect().width;
      return width('.sidebar') === 260 && width('.inspector') === 260 && width('.main') === 560;
    });
    await page.setViewportSize({ width: 1000, height: 800 });
    await handle.waitFor({ state: 'hidden' });
    await toggle.click();
    await handle.waitFor();
    assert.equal((await rail.boundingBox()).width, saved);
  } finally { await page.close(); }
});

test(`${browserName}: keyboard docking swaps Files and Browser in a narrow inspector`, async () => {
  const page = await browser.newPage({ viewport: { width: 1080, height: 620 } });
  try {
    page.setDefaultTimeout(10000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
    await toggle.waitFor();
    if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.press('Enter');
    const inspector = page.locator('aside.inspector');
    const button = name => inspector.getByRole('button', { name, exact: true });
    const files = inspector.getByRole('region', { name: 'Files panel' });
    const preview = inspector.getByRole('region', { name: 'Browser panel' });
    await button('Files').press('Enter');
    await button('Dock Files').press('Space');
    await button('Browser').press('Enter');
    await button('Dock Browser').waitFor();
    async function stacked(top, bottom) {
      const a = await top.boundingBox(), b = await bottom.boundingBox();
      assert.ok(a.height > 120 && b.height > 120 && a.y + a.height <= b.y && b.y + b.height <= 620);
      assert.ok(await inspector.evaluate(el => el.scrollWidth <= el.clientWidth));
    }
    await stacked(preview, files);
    await button('Dock Browser').press('Enter');
    await button('Undock Browser').waitFor();
    assert.ok(await button('Undock Browser').evaluate(el => el === document.activeElement));
    await stacked(files, preview);
    await button('Dock Files').press('Enter');
    await button('Undock Files').waitFor();
    assert.ok(await button('Undock Files').evaluate(el => el === document.activeElement));
    await stacked(preview, files);
    await button('Dock Browser').press('Enter');
    await button('Undock Browser').waitFor();
    await page.reload();
    await button('Undock Browser').waitFor();
    await stacked(files, preview);
    await button('Undock Browser').press('Space');
    await button('Dock Browser').waitFor();
    assert.equal(await files.isVisible(), false);
  } finally { await page.close(); }
});

test(`${browserName}: floating wake preview keeps the newest words visible`, async () => {
  const page = await browser.newPage({ viewport: { width: 300, height: 60 } });
  try {
    const text = 'summarize all the recent changes in this project since last Thursday';
    await page.goto(origin + '/island.html?preview=' + encodeURIComponent(text));
    const words = await page.getByText(text, { exact: true }).boundingBox();
    const dismiss = await page.getByRole('button', { name: 'Dismiss voice indicator' }).boundingBox();
    assert.ok(words.x < 0 && words.x + words.width <= dismiss.x && words.x + words.width > 180);
  } finally { await page.close(); }
});

test(`${browserName}: composer mic shows confirmed Companion wake capture across chats`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const mic = page.locator('button.mic');
    await page.getByRole('button', { name: 'Add files and more', exact: true }).waitFor();
    assert.equal(await mic.isVisible(), true);
    // Confirmed wake capture shows as a live dot on the mic.
    const glow = () => mic.evaluate(el => getComputedStyle(el, '::after').content !== 'none');
    const update = fields => page.evaluate(fields => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, ...fields } });
    }, fields);
    await update({ companionWake: 'standby' });
    assert.match(await mic.getAttribute('title'), /Hey Dial/);
    assert.equal(await glow(), true);
    assert.equal(await mic.getAttribute('aria-pressed'), 'false');
    const panel = page.getByRole('region', { name: 'Voice mode' });
    assert.match(await panel.innerText({ timeout: 2500 }), /Wake word standby/);
    assert.equal(await panel.locator('button:enabled').count(), 0);
    await update({ companionWake: 'active' });
    assert.match(await mic.getAttribute('title'), /Listening for your request/);
    assert.match(await panel.innerText(), /Wake word heard/);
    await update({ wakePreview: 'check the bill' });
    await panel.getByText('check the bill').waitFor({ timeout: 2500 });
    await update({ wakePreview: 'check the build' });
    await panel.getByText('check the build').waitFor({ timeout: 2500 });
    assert.doesNotMatch(await panel.innerText(), /check the bill/);
    await update({ companionWake: 'standby' });
    assert.doesNotMatch(await panel.innerText(), /check the build/);
    assert.equal(await panel.locator('button:enabled').count(), 0);
    await update({ companionWake: null, wakeEnabled: true, wakePreview: null });
    assert.match(await panel.innerText(), /Not listening/);
    assert.equal(await glow(), false, 'no capture, no listening dot');
    await update({ wakeEnabled: false });
    assert.equal(await mic.getAttribute('aria-pressed'), 'false');
    await panel.waitFor({ state: 'hidden' });
    await update({ phase: 'listening', listening: true, wakeWord: true, wakeActive: true, wakePreview: 'first words' });
    await panel.getByText('first words').waitFor();
    await update({ wakePreview: 'corrected words' });
    await panel.getByText('corrected words').waitFor();
    assert.doesNotMatch(await panel.innerText(), /first words/);
    await update({ wakeActive: false, wakePreview: null });
    assert.doesNotMatch(await panel.innerText(), /corrected words/);
  } finally { await page.close(); }
});

test(`${browserName}: Send Now targets active and held local voice revisions by keyboard`, async () => {
  const page = await browser.newPage({ viewport: { width: 360, height: 760 } });
  try {
    page.setDefaultTimeout(5000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.composer textarea').first().fill('Keep this');
    await page.evaluate(() => {
      const api = window.__dialDevInternals;
      const invoke = api.invoke.bind(api);
      window.taps = [];
      api.invoke = (cmd, args) => {
        if (cmd === 'voice_tap') window.taps.push(args);
        return invoke(cmd, args);
      };
    });
    const update = fields => page.evaluate(fields => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'listening', listening: true, hearingId: 7,
        hearing: false, speechPreview: 'Open the window.', ...fields } });
    }, fields);
    const panel = page.getByRole('region', { name: 'Voice mode' });
    const send = panel.getByRole('button', { name: 'Send Now' });
    await update({ heldToken: null });
    await panel.getByText('Listening for more…').waitFor();
    assert.ok(await send.isDisabled());
    await update({ hearing: true, heldToken: 'active', speechPreview: 'I rebuild. I don’t see the send button.' });
    await panel.getByText('Hearing you…').waitFor();
    // macOS WebKit uses Option-Tab to include buttons in keyboard navigation.
    const nextButton = browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
    await panel.getByRole('button', { name: 'End voice mode' }).press(nextButton);
    assert.ok(await send.evaluate(el => el === document.activeElement));
    assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth));
    await page.keyboard.press('Enter');
    await update({ heldToken: 'current' });
    await panel.getByText('Listening for more…').waitFor();
    await send.press('Space');
    const taps = await page.evaluate(() => window.taps);
    assert.deepEqual(taps.map(t => t.heldToken), ['active', 'current']);
    assert.ok(taps.every(t => !('text' in t) && !('microphone' in t)));
    assert.equal(await page.locator('.composer textarea').first().inputValue(), 'Keep this');
    for (const fields of [{ speechPreview: '  ' }, { pushToTalk: true }, { pushToTalk: false, wakeWord: true }, { wakeWord: false, hearingId: null }]) {
      await update({ heldToken: 'current', ...fields });
      assert.equal(await send.count(), 0);
    }
  } finally { await page.close(); }
});

test(`${browserName}: voice capture, playback and draft correction are independent`, async () => {
  const page = await browser.newPage({ viewport: { width: 420, height: 800 } });
  try {
    page.setDefaultTimeout(5000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const input = page.locator('.composer textarea').first();
    await input.fill('Keep this');
    await page.evaluate(() => {
      const api = window.__dialDevInternals;
      const invoke = api.invoke.bind(api);
      window.taps = [];
      api.invoke = (cmd, args) => {
        if (cmd === 'voice_tap') window.taps.push([args.microphone, args.stopPlayback]);
        return invoke(cmd, args);
      };
    });
    const update = fields => page.evaluate(fields => {
      const p = window.__preview;
      p.patch({ turnRunning: true, voice: { ...p.snap.voice, ...fields } });
    }, fields);
    const panel = page.getByRole('region', { name: 'Voice mode' });
    await update({ phase: 'speaking', listening: true, hearingId: 7, speechPreview: 'find the tab' });
    await panel.getByText('find the tab').waitFor();
    await panel.getByRole('button', { name: 'Mute microphone' }).press('Enter');
    await panel.getByText('Stop reading aloud').click();
    await update({ phase: 'thinking', hearingId: null, listening: false, heard: 'find the file' });
    assert.doesNotMatch(await panel.innerText(), /find the tab/);
    await panel.getByRole('button', { name: 'Unmute microphone' }).click();
    assert.deepEqual(await page.evaluate(() => window.taps), [[false, undefined], [undefined, true], [true, undefined]]);
    assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth));
    await panel.getByText('Edit', { exact: true }).click();
    assert.equal(await input.inputValue(), 'Keep this\nfind the file');
    await update({ phase: 'paused', pushToTalk: true });
    assert.ok(await panel.locator('.capture').isDisabled());
  } finally { await page.close(); }
});

test(`${browserName}: the composer microphone toggles voice mode during a turn`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const mic = page.locator('button.mic');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
    await mic.click();
    await page.waitForFunction(() => window.__preview.calls.includes('voice_start'));
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'starting' } });
    });
    await mic.and(page.locator('[aria-pressed="true"]')).waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'thinking' } });
    });
    await mic.click();
    await page.waitForFunction(() => window.__preview.calls.includes('voice_stop'));
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'off' } });
    });
    await mic.and(page.locator('[aria-pressed="false"]')).waitFor();
    assert.deepEqual(await page.evaluate(() => window.__preview.calls.filter(cmd => /^voice_/.test(cmd))), ['voice_setup', 'voice_start', 'voice_stop']);
  } finally { await page.close(); }
});

test(`${browserName}: spoken replies are an independent chat toggle next to the mic`, async () => {
  const page = await browser.newPage({ viewport: { width: 360, height: 760 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const mic = page.getByRole('button', { name: 'Voice mode', exact: true });
    const speaker = page.getByRole('button', { name: 'Read replies aloud in this chat' });
    await page.locator('textarea[data-prompt]').waitFor();
    assert.ok(await mic.isVisible() && await speaker.isVisible());
    assert.equal(await speaker.getAttribute('aria-pressed'), 'false');
    await mic.focus();
    await page.keyboard.press('Tab');
    assert.ok(await speaker.evaluate(el => el === document.activeElement));
    await page.keyboard.press('Space');
    await speaker.and(page.locator('[aria-pressed="true"]')).waitFor();
    assert.equal(await mic.getAttribute('aria-pressed'), 'false', 'reading aloud does not open the mic');
    assert.deepEqual(await page.evaluate(() => window.__preview.calls.filter(cmd => /^voice_/.test(cmd))), ['voice_setup', 'voice_mute']);
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'listening', listening: true } });
    });
    await mic.and(page.locator('[aria-pressed="true"]')).waitFor();
    assert.ok((await speaker.boundingBox()).x >= (await mic.boundingBox()).x + (await mic.boundingBox()).width);
    await speaker.click();
    await speaker.and(page.locator('[aria-pressed="false"]')).waitFor();
    assert.equal(await mic.getAttribute('aria-pressed'), 'true');
  } finally { await page.close(); }
});

test(`${browserName}: a sent prompt image stays visible and opens after a follow-up`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.fill('Look at this image');
    await prompt.evaluate(el => {
      const clipboardData = new DataTransfer();
      const png = atob('iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAIAAAD8GO2jAAAAKklEQVR4nO3NMQ0AAAgDsB34N4BYUMFB0qR/Uz2nIhAIBAKBQCAQCL4EC+w7eFstPuLuAAAAAElFTkSuQmCC');
      clipboardData.items.add(new File([Uint8Array.from(png, c => c.charCodeAt(0))], 'sample.png', { type: 'image/png' }));
      el.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
    });
    await page.getByRole('button', { name: 'Preview sample.png' }).waitFor();
    await prompt.press('Enter');
    const thumbnail = page.getByRole('button', { name: 'Enlarge sample.png' });
    await thumbnail.waitFor();
    await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
    await prompt.fill('A follow-up without an image');
    await prompt.press('Enter');
    await page.getByText('A follow-up without an image', { exact: true }).waitFor();
    await thumbnail.click();
    const image = page.getByRole('dialog', { name: 'sample.png' }).getByRole('img');
    await image.waitFor();
    await page.waitForFunction(() => document.querySelector('[role="dialog"] img')?.naturalWidth === 32);
  } finally { await page.close(); }
});

test(`${browserName}: pasted videos play inline in new and reopened messages`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  page.setDefaultTimeout(5000);
  const mp4 = await readFile(new URL('./fixtures/transcript.mp4', import.meta.url), 'base64');
  const path = '.dial-attachments-Test12/1-demo.mp4';
  async function play(player) {
    // Loading replaces a small button with a full player. Use the controls only
    // once they're in view, since hidden transcript media is deliberately paused.
    await player.scrollIntoViewIfNeeded();
    await player.evaluate(el => el.play());
  }
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.waitFor();
    await page.evaluate(({ mp4, path }) => {
      const backend = window.__dialDevInternals;
      const invoke = backend.invoke.bind(backend);
      window.videoSends = [];
      window.videoReads = [];
      backend.invoke = async (command, args) => {
        if (command === 'read_transcript_video' && args.path === path) {
          window.videoReads.push(args.path);
          return `data:video/mp4;base64,${mp4}`;
        }
        if (command !== 'send_prompt') return invoke(command, args);
        window.videoSends.push(args);
        const text = (args.text ? `${args.text}\n\n` : '') +
          `Attached files (read these workspace copies as needed):\n- \`${path}\`\n  - no transcript: whisper.cpp is not installed`;
        const p = window.__preview;
        p.patch({ entriesFrom: p.snap.entries.length, entriesTail: [{ kind: 'user', text, images: 0 }] });
        return { displayed: text, identityId: null };
      };
    }, { mp4, path });
    for (const caption of ['', 'Look at the transition']) {
      if (caption) await prompt.fill(caption);
      await prompt.evaluate((el, mp4) => {
        const clipboardData = new DataTransfer();
        clipboardData.items.add(new File([Uint8Array.from(atob(mp4), c => c.charCodeAt(0))], 'demo.mp4', { type: 'video/mp4' }));
        el.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
      }, mp4);
      await page.getByRole('button', { name: 'Remove demo.mp4' }).waitFor();
      await prompt.press('Enter');
      const row = page.locator('.k-user').last();
      await row.getByRole('button', { name: 'Load video' }).click();
      const player = row.locator('video');
      await play(player);
      assert.equal(await player.evaluate(el => el.videoWidth), 32);
      assert.equal((await row.locator('.user-text').allTextContents()).join(''), caption);
      assert.equal(await row.getByText('Attached files (read these workspace copies as needed):').count(), 0);
      await row.getByText('Prepared model input: file reference', { exact: true }).click();
      await row.getByText('no transcript: whisper.cpp is not installed', { exact: true }).waitFor();
    }
    const sends = await page.evaluate(() => window.videoSends.map(({ text, documents }) => [text, documents[0].name, documents[0].data]));
    assert.deepEqual(sends, [['', 'demo.mp4', mp4], ['Look at the transition', 'demo.mp4', mp4]]);
    await page.evaluate(() => {
      const p = window.__preview;
      p.snap = { ...p.snap, sessionId: 'reopened', entries: structuredClone(p.snap.entries) };
    });
    const reopened = page.locator('.k-user').last();
    await reopened.getByRole('button', { name: 'Load video' }).click();
    await play(reopened.locator('video'));
    assert.deepEqual(await page.evaluate(() => window.videoReads), [path, path, path]);
    if (process.env.DIAL_VIDEO_SCREENSHOT) await reopened.screenshot({ path: process.env.DIAL_VIDEO_SCREENSHOT });
    const platform = await page.evaluate(() => window.__preview.snap.platform);
    await page.keyboard.press(platform === 'macos' ? 'Meta+f' : 'Control+f');
    const find = page.getByRole('textbox', { name: 'Find in chat' });
    await find.fill('Look at the transition');
    await reopened.locator('.user-text mark').getByText('Look at the transition', { exact: true }).waitFor();
    await find.fill('whisper.cpp');
    const match = page.locator('.k-user').getByText('Attachment search match', { exact: true });
    await match.waitFor();
    await match.locator('..').locator('mark').getByText('whisper.cpp', { exact: true }).waitFor();
    assert.equal(await page.locator('.k-user .user-text mark').count(), 0);
    await find.press('Escape');
    await page.evaluate(() => {
      const backend = window.__dialDevInternals;
      const invoke = backend.invoke.bind(backend);
      backend.invoke = (command, args) => command === 'read_transcript_video'
        ? Promise.reject(new Error('File not found')) : invoke(command, args);
      const p = window.__preview;
      p.snap = { ...p.snap, sessionId: 'recording-missing', entries: structuredClone(p.snap.entries) };
    });
    await reopened.getByRole('button', { name: 'Load video' }).click();
    await reopened.getByText('Video unavailable or unsupported by this player.', { exact: true }).waitFor();
    assert.equal(await reopened.locator('video').count(), 0);
    assert.equal(await reopened.locator('.user-text').textContent(), 'Look at the transition');
  } finally { await page.close(); }
});

test(`${browserName}: the composer keeps voice images until the engine accepts them`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => !!window.__dialDevInternals);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      ipc.invoke = (cmd, args) => {
        if (cmd === 'voice_start') window.voiceArgs = args;
        return invoke(cmd, args);
      };
    });
    const field = page.locator('.composer textarea');
    await field.evaluate(el => {
      const files = new DataTransfer();
      const png = atob('iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAIAAAD8GO2jAAAAKklEQVR4nO3NMQ0AAAgDsB34N4BYUMFB0qR/Uz2nIhAIBAKBQCAQCL4EC+w7eFstPuLuAAAAAElFTkSuQmCC');
      files.items.add(new File([Uint8Array.from(png, c => c.charCodeAt(0))], 'voice.png', { type: 'image/png' }));
      el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: files, bubbles: true, cancelable: true }));
    });
    const tray = page.getByRole('button', { name: 'Preview voice.png' });
    await tray.waitFor();
    await composerMenu(page, 'Talk to Dial');
    await page.waitForFunction(() => window.voiceArgs?.images?.length === 1);
    const { id, data } = await page.evaluate(() => window.voiceArgs.images[0]);
    assert.ok(id && data.startsWith('iVBORw0'));
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'listening' } });
    });
    await tray.waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'paused' } });
    });
    await tray.waitFor();
    await page.evaluate(id => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'thinking', acceptedImages: [id] } });
    }, id);
    await tray.waitFor({ state: 'detached' });
  } finally { await page.close(); }
});

test(`${browserName}: reading above live output stays put until jumping to the latest`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce', viewport: { width: 1100, height: 640 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    const view = page.locator('.transcript .scroller');
    await view.waitFor();
    const row = await page.evaluate(() => window.__preview.snap.entries.length);
    const append = lines => page.evaluate(({ row, lines }) => window.__preview.patch({
      entriesFrom: row, entriesTail: [{ kind: 'assistant', text: 'Reading position.\n\n'.repeat(lines),
        reasoning: '', streaming: true, abandoned: false }],
    }), { row, lines });
    await append(60);
    const atEnd = () => page.waitForFunction(() => {
      const el = document.querySelector('.transcript .scroller');
      return el.scrollTop > 500 && el.scrollHeight - el.scrollTop - el.clientHeight <= 2;
    });
    await atEnd();
    await page.evaluate(() => document.fonts.ready);
    await view.evaluate(el => { el.scrollTop -= 400; });
    const jump = view.getByRole('button', { name: 'Jump to the latest message' });
    await jump.waitFor();
    assert.equal(await jump.innerText(), 'Latest');
    // WebKit compensates for row resizes above the reader by changing scrollTop.
    // Measure the line being read, not the scrollbar's absolute offset.
    const line = page.locator(`[data-entry="${row}"] .prose p`).nth(48);
    const position = () => line.evaluate(el => el.getBoundingClientRect().top);
    const top = await position();
    await append(90);
    await page.waitForFunction(row => document.querySelectorAll(`[data-entry="${row}"] .prose p`).length === 90, row);
    assert.equal(await jump.innerText(), 'New text');
    // scrollTop is integer-rounded in WebKit, but layout coordinates are fractional.
    assert.ok(Math.abs(await position() - top) < 1, 'the reading line moved by a pixel or more');
    await jump.click();
    await atEnd();
    await jump.waitFor({ state: 'detached' });
  } finally { await page.close(); }
});

test(`${browserName}: only incoming assistant text fades in`, async () => {
  const page = await browser.newPage({ reducedMotion: 'no-preference' });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prior = page.locator('.k-assistant .prose').first();
    await prior.waitFor();
    const row = await page.evaluate(() => window.__preview.snap.entries.length);
    const answer = page.locator(`[data-entry="${row}"] .prose`);
    const reveal = answer.locator('.stream-reveal');
    async function write(text, streaming = true) {
      await page.evaluate(({ row, text, streaming }) => window.__preview.patch({
        turnRunning: streaming, entriesFrom: row,
        entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming, abandoned: false }],
      }), { row, text, streaming });
      await answer.getByText(text.replaceAll('**', ''), { exact: true }).waitFor();
    }
    await write('Settled text');
    // Each incoming word fades in on its own.
    assert.deepEqual(await reveal.allTextContents(), ['Settled', 'text']);
    await reveal.evaluateAll(els => Promise.all(els.flatMap(el => el.getAnimations().map(animation => animation.finished))));
    await write('Settled text **new**');
    assert.deepEqual(await reveal.allTextContents(), ['new']);
    assert.equal(await reveal.evaluate(el => el.closest('strong')?.textContent), 'new');
    assert.match(await reveal.evaluate(el => getComputedStyle(el).animationName), /^stream-reveal(?:-|$)/);
    assert.equal(await prior.locator('.stream-reveal').count(), 0);
    await write('Settled text **new** and finished.', false);
    // The last words finish fading, then the reply settles without reveal spans.
    await page.waitForFunction((row) => !document.querySelector(`[data-entry="${row}"] .prose .stream-reveal`), row, { timeout: 3000 });
    assert.equal(await answer.locator('strong').innerText(), 'new');

    await page.emulateMedia({ reducedMotion: 'reduce' });
    await write('No motion');
    await write('No motion **here**');
    assert.equal(await reveal.count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: transcript glides on growth and holds position through late Turn results`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, reducedMotion: 'no-preference' });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle&turns=12');
    const scroller = page.locator('.scroller');
    await scroller.locator('.row').last().waitFor();
    const motion = await scroller.evaluate(async el => {
      const tick = () => new Promise(requestAnimationFrame);
      const p = window.__preview;
      el.scrollTop = el.scrollHeight;
      await tick(); await tick();
      const start = el.scrollTop;
      const first = el.querySelector('.row');
      const at = p.snap.entries.length;
      const reply = { kind: 'assistant', reasoning: '', text: 'A new line of the streaming response. '.repeat(75), streaming: true };
      p.patch({ turnRunning: true, entriesFrom: at, entriesTail: [reply] });
      const samples = [];
      for (let i = 0; i < 100; i++) { await tick(); samples.push(el.scrollTop); }
      const end = el.scrollHeight - el.clientHeight;
      el.dispatchEvent(new WheelEvent('wheel', { deltaY: -120 }));
      el.scrollTop -= 160;
      await tick(); await tick();
      const reading = el.scrollTop;
      p.patch({ entriesFrom: at, entriesTail: [{ ...reply, text: reply.text + '\n\nMore output. '.repeat(24) }] });
      for (let i = 0; i < 25; i++) await tick();
      return { start, end, samples, sameFirst: first === el.querySelector('.row'), reading, after: el.scrollTop };
    });
    assert.ok(motion.end > motion.start + 100);
    assert.ok(motion.samples.some(top => top > motion.start + 2 && top < motion.end - 2), 'scroll traverses intermediate positions');
    assert.ok(motion.samples.every((top, i) => !i || top >= motion.samples[i - 1] - 1), 'adding a row does not snap the viewport backwards');
    assert.ok(Math.abs(motion.samples.at(-1) - motion.end) <= 1, 'follow settles at the live edge');
    assert.ok(motion.sameFirst, 'appending does not evict an already visible history row');
    assert.ok(Math.abs(motion.reading - motion.after) <= 1, 'new output does not pull the reader down');

    await page.emulateMedia({ reducedMotion: 'reduce' });
    const reopen = await scroller.evaluate(async el => {
      const p = window.__preview, tick = () => new Promise(requestAnimationFrame);
      const entries = p.snap.entries;
      const reply = { ...entries.at(-1), streaming: false };
      const ipc = window.__dialDevInternals;
      const original = ipc.invoke;
      let finish;
      ipc.invoke = (command, args) => command === 'engine_call' && args.method === 'evidence' && args.params.action === 'turns'
        ? new Promise(resolve => { finish = resolve; }) : original(command, args);
      try {
        p.patch({ historyLoading: true, turnRunning: false, entriesFrom: 0, entriesTail: [entries[0], reply], connection: { ...p.snap.connection, state: 'live' } });
        await tick(); await tick();
        el.scrollTop = el.scrollHeight;
        await tick();
        const sample = () => ({ top: el.scrollTop, y: el.querySelector('.k-assistant').getBoundingClientRect().top });
        const before = sample();
        p.patch({ historyLoading: false });
        for (let i = 0; i < 12 && !finish; i++) await tick();
        finish({ session_id: p.snap.sessionId, turns: [{ id: 'done', outcome: 'stopped' }] });
        await tick(); await tick();
        return { before, after: sample(), recorded: el.querySelectorAll('.recorded').length };
      } finally { ipc.invoke = original; }
    });
    assert.equal(reopen.recorded, 0, 'recorded results wait to be asked for');
    assert.ok(Math.abs(reopen.after.y - reopen.before.y) <= 1, 'late results do not move the reply');
    assert.ok(Math.abs(reopen.after.top - reopen.before.top) <= 1, 'late results do not change the scroll position');
  } finally { await page.close(); }
});

test(`${browserName}: streaming edit drafts replace in place without becoming tool results`, async () => {
  const page = await browser.newPage({ viewport: { width: 760, height: 800 }, reducedMotion: 'reduce' });
  try {
    page.setDefaultTimeout(6000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.scroller .row').last().waitFor();
    const at = await page.evaluate(() => window.__preview.snap.entries.length);
    const update = editPreview => page.evaluate(({ at, editPreview }) => window.__preview.patch({
      turnRunning: true, entriesFrom: at, entriesTail: [
        { kind: 'user', text: 'Update the heading.', images: 0 },
        { kind: 'tool', key: 'draft', label: 'edit', activity: 'edit', target: '', state: 'running',
          changedPaths: [], images: [], facts: [], editPreview },
      ],
    }), { at, editPreview });
    await update('+<b>first</b>');
    const drafts = page.getByRole('region', { name: 'Draft changes, not applied' });
    assert.equal(await drafts.locator('pre').textContent(), '+<b>first</b>');
    await drafts.focus();
    const next = `+${'long'.repeat(150)}`;
    await update(next);
    await drafts.getByText(next, { exact: true }).waitFor();
    assert.equal(await drafts.locator('pre').textContent(), next);
    assert.ok(await drafts.evaluate(el => document.activeElement === el && el.scrollWidth <= el.clientWidth));
    await update(null);
    await drafts.waitFor({ state: 'detached' });
  } finally { await page.close(); }
});

test(`${browserName}: updates stay between activities during and after work, with live plan milestones`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.scroller .row').last().waitFor();
    const tool = (key, label, target, state = 'succeeded') => ({ kind: 'tool', key, label, activity: 'read', target, tone: null, check: false, state, progress: null, input: null, output: { caption: 'result', text: 'ok' }, changedPaths: [], images: [], facts: [] });
    const tail = (running) => [
      { kind: 'user', text: 'Put the batch back.', images: 0 },
      tool('fold-r1', 'Read', 'src/a.ts'),
      { kind: 'assistant', text: 'Restoring the batch now.', reasoning: '', streaming: false, abandoned: false },
      tool('fold-c1', 'Run', 'pnpm test', running ? 'running' : 'succeeded'),
      ...(running ? [] : [{ kind: 'assistant', text: 'Done, all tests pass.', reasoning: '', streaming: false, abandoned: false }]),
    ];
    const at = await page.evaluate(() => window.__preview.snap.entries.length);
    // Steps already finished when a turn starts belong to earlier requests, so this one finishes during the turn.
    await page.evaluate(({ at, entries }) => window.__preview.patch({ turnRunning: true, turnStartedAtMs: Date.now() - 14000, entriesFrom: at, entriesTail: entries,
      plan: [{ text: 'Write the batch', status: 'completed' }, { text: 'Restore the batch', status: 'in_progress' }] }), { at, entries: tail(true) });
    await page.getByRole('region', { name: 'Work' }).last().getByText('Restore the batch', { exact: true }).waitFor();
    await page.evaluate(() => window.__preview.patch({
      plan: [{ text: 'Write the batch', status: 'completed' }, { text: 'Restore the batch', status: 'completed' }, { text: 'Run the tests', status: 'in_progress' }, { text: 'Open a PR', status: 'pending' }] }));
    const plan = page.getByRole('region', { name: 'Work' }).last();
    await plan.locator('li').nth(2).waitFor();
    assert.equal(await plan.locator('li').count(), 3);
    assert.equal(await plan.getByText(/steps done/).count(), 0, 'the steps already show how far it is');
    assert.equal(await plan.getByText('Write the batch').count(), 0, 'a step from an earlier request is left out');
    const current = plan.locator('[aria-current="step"]');
    assert.equal(await current.locator('.text').textContent(), 'Run the tests');
    assert.match(await current.ariaSnapshot(), /in progress: Run the tests/);
    await page.getByText('Restoring the batch now.').waitFor();
    await plan.locator('.act', { hasText: 'pnpm test' }).waitFor();

    await page.evaluate(({ at, entries }) => window.__preview.patch({ turnRunning: false, entriesFrom: at, entriesTail: entries }), { at, entries: tail(false) });
    await page.getByText('Done, all tests pass.').waitFor();
    assert.equal(await plan.locator('li').count(), 0, 'the plan folds away with the finished turn');
    const sequence = await page.locator('.scroller .column > .row').evaluateAll(rows => rows.slice(-3).map(row => row.classList[1]));
    assert.deepEqual(sequence, ['k-user', 'k-work', 'k-assistant']);
    assert.equal(await page.getByText('Restoring the batch now.').count(), 0);
    await plan.locator('.work-line').press('Enter');
    await plan.getByText('Restoring the batch now.').waitFor();
    await plan.locator('[data-tool="fold-c1"]').waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: monitor popup offers session and project Always allow`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  try {
    await page.goto(`${origin}/dev/ui-preview.html?state=idle`);
    await page.locator('.scroller .row').first().waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      window.decisions = [];
      ipc.invoke = (cmd, args) => {
        if (cmd !== 'approve') return invoke(cmd, args);
        window.decisions.push([args.approvalId, args.decision]);
        window.__preview.patch({ approvals: [] });
        return Promise.resolve();
      };
    });
    const card = page.locator('.approval');
    for (const [scope, decision] of [['session', 'always'], ['project', 'project']]) {
      await page.evaluate(approvalId => {
        const matcher = 'Every monitor call, with any arguments and paths.';
        window.__preview.patch({ turnRunning: true, approvals: [{ approvalId, tool: 'monitor',
          summary: 'Watch site.log for runtime errors.', preview: { session: matcher, project: matcher } }] });
      }, scope);
      await card.getByRole('button', { name: 'Always allow…' }).click();
      await card.getByRole('button', { name: `For this ${scope === 'session' ? 'chat' : scope}` }).click();
      await card.waitFor({ state: 'hidden' });
      assert.deepEqual(await page.evaluate(() => window.decisions.at(-1)), [scope, decision]);
    }
  } finally { await page.close(); }
});

test(`${browserName}: background wait and turn age survive reopening a running chat`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  try {
    await page.goto(`${origin}/dev/ui-preview.html?state=idle`);
    await page.locator('.scroller .row').first().waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      window.runningChat = { sessionId: p.snap.sessionId, turnRunning: true,
        waitingForBackground: true, turnStartedAtMs: Date.now() - 90_000,
        approvals: [], question: null, modelProgress: null, stats: { ...p.snap.stats, running: 0 } };
      p.patch(window.runningChat);
    });
    const indicator = page.locator('.working');
    const work = page.locator('.scroller .work').last();
    await work.getByText('Waiting for background work…', { exact: true }).waitFor();
    const elapsed = () => indicator.locator('.meta').textContent().then(text => {
      const match = /^(?:(\d+)m )?(\d+)s elapsed$/.exec(text.trim());
      assert.ok(match, text);
      return Number(match[1] ?? 0) * 60 + Number(match[2]);
    });
    const before = await elapsed();
    assert.ok(before >= 90);
    await page.evaluate(() => window.__preview.patch({ sessionId: 'other-session', turnRunning: false, waitingForBackground: false, turnStartedAtMs: null }));
    await indicator.waitFor({ state: 'detached' });
    await page.evaluate(() => window.__preview.patch(window.runningChat));
    await work.getByText('Waiting for background work…', { exact: true }).waitFor();
    assert.ok(await elapsed() >= before);
    await page.evaluate(() => window.__preview.patch({ waitingForBackground: false }));
    await work.getByText('Waiting for the model…', { exact: true }).waitFor();
    assert.ok(await elapsed() >= before);
  } finally { await page.close(); }
});

test(`${browserName}: sidebar drags chats into and out of folders and persists folder order`, { timeout: 30_000 }, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => window.__preview?.snap?.workspace);
    const key = await page.evaluate(() => {
      const key = 'dial.chat-folders:' + window.__preview.snap.workspace.root;
      localStorage.setItem(key, JSON.stringify([
        { id: 'alpha', name: 'Alpha', sessions: [], collapsed: false },
        { id: 'beta', name: 'Beta', sessions: ['preview-2'], collapsed: false },
        { id: 'gamma', name: 'Gamma', sessions: [], collapsed: true },
      ]));
      return key;
    });
    await page.reload();
    const folders = () => page.evaluate(key => JSON.parse(localStorage.getItem(key)), key);
    const title = 'Migrate settings to the new schema';
    const chat = page.locator('.session').filter({ hasText: title });
    const existing = page.locator('.session').filter({ hasText: 'Fix flaky websocket reconnect test' });
    const ghost = page.locator('.drag-ghost');
    const group = id => page.locator(`[data-chat-folder="${id}"]`);
    async function point(row, y = 0.5, x = 0.5) {
      await row.scrollIntoViewIfNeeded();
      const box = await row.boundingBox();
      return [box.x + box.width * x, box.y + box.height * y];
    }
    async function drag(from, to) {
      await page.mouse.move(...from);
      await page.mouse.down();
      await page.mouse.move(...to, { steps: 8 });
    }
    await drag(await point(chat, 0.5, 0.25), await point(existing, 0.5, 0.02));
    assert.equal(await group('beta').evaluate(el => el.classList.contains('drop-folder')), true, 'a chat row inside a folder is a drop target');
    assert.match(await ghost.innerText(), new RegExp(title));
    assert.equal(await ghost.evaluate(el => getComputedStyle(el).pointerEvents), 'none');
    await page.mouse.up();
    await ghost.waitFor({ state: 'hidden' });
    assert.deepEqual((await folders())[1].sessions, ['preview-2', 'preview-4']);
    assert.ok(await group('beta').getByText(title).isVisible());

    const alpha = page.getByRole('button', { name: 'Alpha', exact: true });
    const gamma = page.getByRole('button', { name: 'Gamma', exact: true });
    await drag(await point(alpha, 0.5, 0.3), await point(group('beta'), 0.9, 0.35));
    assert.match(await ghost.innerText(), /Alpha/);
    assert.equal(await group('beta').evaluate(el => el.classList.contains('drop-after')), true);
    await page.mouse.up();
    assert.deepEqual((await folders()).map(folder => folder.id), ['beta', 'alpha', 'gamma']);
    assert.equal(await alpha.getAttribute('aria-expanded'), 'true', 'dragging must not toggle the source folder');

    await drag(await point(gamma, 0.5, 0.3), await point(group('beta'), 0.08, 0.35));
    assert.equal(await group('beta').evaluate(el => el.classList.contains('drop-before')), true);
    await page.mouse.up();
    await page.reload();
    await group('gamma').waitFor();
    assert.deepEqual(await page.locator('[data-chat-folder]').evaluateAll(els => els.map(el => el.dataset.chatFolder)), ['gamma', 'beta', 'alpha']);
    assert.equal(await gamma.getAttribute('aria-expanded'), 'false');
    assert.ok(await group('beta').getByText(title).isVisible());
    await gamma.click();
    assert.equal(await gamma.getAttribute('aria-expanded'), 'true', 'ordinary folder clicks still toggle');
    await gamma.click();
    await existing.press('Space');
    await chat.press('Space');
    const before = await folders();
    await drag(await point(chat), [500, 300]);
    assert.match(await ghost.innerText(), /2 chats/);
    await page.mouse.up();
    await ghost.waitFor({ state: 'hidden' });
    assert.deepEqual(await folders(), before, 'dropping outside the sidebar does not change membership');
    await drag(await point(chat), await point(gamma));
    await page.mouse.up();
    await group('gamma').getByText(title).waitFor();
    const [first, second] = await folders();
    assert.deepEqual([...first.sessions].sort(), ['preview-2', 'preview-4']);
    assert.deepEqual(second.sessions, []);
    assert.equal(await gamma.getAttribute('aria-expanded'), 'true', 'dropping into a collapsed folder reveals the chats');

    const unfiled = page.locator('.session:not(.filed)').filter({ hasText: 'Explain the billing reconciliation job' });
    await drag(await point(chat), await point(unfiled));
    assert.equal(await page.locator('.unfile-drop.over').innerText(), 'Drop to remove from folder');
    await page.mouse.up();
    assert.deepEqual((await folders())[0].sessions, [], 'dropping on an unfiled row removes both picked chats from the folder');
    await page.locator('.session:not(.filed)').filter({ hasText: title }).waitFor();
    await drag(await point(chat), await point(gamma));
    await page.mouse.up();
    await group('gamma').getByText(title).waitFor();
    await drag(await point(chat), await point(page.locator('.rail-spacer')));
    await page.mouse.up();
    assert.deepEqual((await folders())[0].sessions, [], 'dropping on the blank sidebar also unfiles chats');
    await page.reload();
    await page.locator('.session:not(.filed)').filter({ hasText: title }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: sidebar context actions and folder Identity defaults`, { timeout: 30_000 }, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  page.setDefaultTimeout(4000);
  try {
    // Transcript scrolling dismisses menus; keep only the sidebar data in this fixture.
    await page.route('**/.tmp/ui-preview/session.json', async route => {
      const response = await route.fetch();
      await route.fulfill({ response, json: { ...await response.json(), entries: [] } });
    });
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const header = page.locator('.chats-head');
    const folder = page.locator('[data-chat-folder]').filter({ has: page.getByRole('button', { name: 'Research', exact: true }) });
    const menu = page.getByRole('menu');
    const item = name => menu.getByRole('menuitem').filter({ has: page.getByText(name, { exact: true }) });
    const identity = (name, pressed) => page.getByRole('region', { name: 'Identities' }).getByRole('button', { name, pressed }).and(page.locator('[aria-pressed]'));
    const oldTitle = 'Fix flaky websocket reconnect test';
    const oldChat = page.getByRole('navigation', { name: 'Chats' }).getByRole('button', { name: oldTitle });

    async function installFixture(batch) {
      await header.waitFor();
      await page.evaluate(async batch => {
        const { identities } = await import('/src/identities.ts');
        identities.list = [
          { id: 'reviewer', name: 'Reviewer', fileCount: 0, linkCount: 0, docCount: 0 },
          { id: 'writer', name: 'Writer', fileCount: 0, linkCount: 0, docCount: 0 },
        ];
        const ipc = window.__dialDevInternals;
        const invoke = ipc.invoke.bind(ipc);
        window.createdChats = [];
        ipc.invoke = async (command, args) => {
          if (command !== 'new_session') return invoke(command, args);
          const id = `fixture-${batch}-${window.createdChats.length + 1}`;
          window.createdChats.push({ confirmCreated: args.confirmCreated ?? false, id });
          return args.confirmCreated ? id : true;
        };
      }, batch);
    }
    async function openFolderMenu() {
      await folder.getByRole('button', { name: 'Research', exact: true }).click({ button: 'right' });
    }
    async function openDefaults(selected) {
      await openFolderMenu();
      await item('Default Identity').click();
      await item(selected).locator('kbd').waitFor();
      assert.equal(await menu.locator('kbd').count(), 1, 'only the current folder default has a checkmark');
    }
    async function createInFolder(title, expectedId) {
      await openFolderMenu();
      await item('New chat in folder').click();
      const call = await page.evaluate(() => window.createdChats.at(-1));
      assert.equal(call?.confirmCreated, true);
      // The command can resolve before the snapshot; apply the Identity to the returned ID,
      // not the chat still on screen or one already listed in the sidebar.
      if (expectedId) await page.waitForFunction(async ({ id, expectedId }) => {
        const { activeIdentityId } = await import('/src/identities.ts');
        return activeIdentityId(window.__preview.snap.workspace.root, id) === expectedId;
      }, { id: call.id, expectedId });
      await page.evaluate(({ id, title }) => {
        const preview = window.__preview;
        const { sessions } = preview.snap;
        preview.patch({ sessionId: id, title, entriesFrom: 0, entriesTail: [], sessions: [
          { ...sessions[0], id, title, selected: true, running: false, waiting: false },
          ...sessions.map(session => ({ ...session, selected: false })),
        ] });
      }, { id: call.id, title });
      await folder.getByText(title, { exact: true }).waitFor();
      await identity(/Reviewer/, expectedId === 'reviewer').waitFor();
      await identity(/Writer/, expectedId === 'writer').waitFor();
    }

    await installFixture('before-reload');
    await header.getByText('Chats', { exact: true }).click({ button: 'right' });
    await item('New chat').waitFor();
    await item('New chat folder…').click();
    await page.getByRole('dialog').getByRole('textbox', { name: 'Folder name' }).fill('Research');
    await page.getByRole('dialog').getByRole('button', { name: 'Create', exact: true }).click();
    await folder.waitFor();

    await oldChat.click({ button: 'right' });
    await item('Move to chat folder…').click();
    await item('Research').click();
    await folder.getByText(oldTitle, { exact: true }).waitFor();
    await oldChat.click();
    await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-2');
    await openTray(page, 'Identities');
    await identity(/Writer/, false).click();
    await identity(/Writer/, true).waitFor();

    await openDefaults('Default Dial');
    await item('Reviewer').click();
    await openDefaults('Reviewer');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    await header.getByText('Chats', { exact: true }).click({ button: 'right' });
    await item('New chat').click();
    assert.deepEqual(await page.evaluate(() => window.createdChats.map(chat => chat.confirmCreated)), [false]);
    await createInFolder('First research chat', 'reviewer');
    await oldChat.click();
    await identity(/Writer/, true).waitFor();

    await openDefaults('Reviewer');
    await item('Writer').click();
    await folder.getByRole('button', { name: 'First research chat' }).click();
    await identity(/Reviewer/, true).waitFor();
    await page.reload();
    await installFixture('after-reload');
    await openTray(page, 'Identities');
    await openDefaults('Writer');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    await createInFolder('Writer research chat', 'writer');
    await openDefaults('Writer');
    await item('Default Dial').click();
    await openDefaults('Default Dial');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    await createInFolder('Default Dial research chat', null);
  } finally { await page.close(); }
});

test(`${browserName}: sidebar keeps local chats visible across a session switch`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const chat = title => page.locator('.session').filter({ hasText: title });
    const local = chat('Migrate settings to the new schema');
    const external = chat('External fixture chat');
    await local.waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      const row = p.snap.sessions.find(s => s.id === 'preview-4');
      p.patch({ sessions: [...p.snap.sessions, {
        ...row, id: 'external-fixture', title: 'External fixture chat', openElsewhere: true,
      }] });
    });

    await local.click();
    await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-4');
    await chat('Fix flaky websocket reconnect test').click();
    await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-2');
    // Preview snapshots stand in for native output; the Rust regression exercises lock release.
    assert.ok(await local.isVisible());
    assert.equal(await external.count(), 0);
    await local.click();
    await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-4');
  } finally { await page.close(); }
});

test(`${browserName}: normal resume clears a stale sidebar row on external handoff or refusal`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const chat = page.locator('.session').filter({ hasText: 'Migrate settings to the new schema' });
    await chat.waitFor();
    const initial = await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      ipc.invoke = (command, args) => command !== 'resume' ? invoke(command, args) : new Promise((resolve, reject) => {
        window.resumeFixture = { args, resolve, reject };
      });
      return { root: window.__preview.snap.workspace.root, session: window.__preview.snap.sessionId };
    });
    for (const refuse of [false, true]) {
      await chat.click();
      const opening = page.locator('.session[aria-busy="true"]').filter({ hasText: 'Migrate settings to the new schema' });
      await opening.waitFor();
      await page.waitForFunction(() => !!window.resumeFixture);
      const sent = await page.evaluate(refused => {
        const { args, resolve, reject } = window.resumeFixture;
        delete window.resumeFixture;
        if (refused) reject('The shared service owns a different chat');
        else resolve('external');
        return args;
      }, refuse);
      assert.deepEqual(sent, { sessionId: 'preview-4', workspaceRoot: initial.root, waitForClose: false });
      await opening.waitFor({ state: 'hidden', timeout: 2000 });
      assert.equal(await page.evaluate(() => window.__preview.snap.sessionId), initial.session);
      if (refuse) await page.getByText('The shared service owns a different chat', { exact: true }).waitFor();
    }
  } finally { await page.close(); }
});

test(`${browserName}: Companion mic keeps its live colour when Spoken replies changes`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html');
    const mic = page.getByRole('button', { name: 'Microphone' });
    const speak = page.getByRole('button', { name: 'Spoken replies' });
    await mic.click();
    for (const enabled of [false, true, false]) {
      if (await speak.getAttribute('aria-pressed') !== String(enabled)) await speak.click();
      await page.getByRole('button', { name: 'Spoken replies', pressed: enabled }).waitFor();
      assert.equal(await mic.getAttribute('aria-pressed'), 'true');
      await page.waitForFunction(([mic, speak]) => {
        const probe = document.body.appendChild(document.createElement('i'));
        probe.style.color = 'var(--accent)';
        const accent = getComputedStyle(probe).color;
        probe.remove();
        return getComputedStyle(mic).backgroundColor === accent && getComputedStyle(speak).backgroundColor !== accent;
      }, [await mic.elementHandle(), await speak.elementHandle()], { timeout: 2000 });
    }
    await mic.click();
    await page.getByRole('button', { name: 'Microphone', pressed: false }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Companion sets up local voice at the point of use`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html?voice-setup');
    const mic = page.getByRole('button', { name: 'Microphone', exact: true });
    const speaker = page.getByRole('button', { name: 'Spoken replies', exact: true });
    const setup = page.getByRole('region', { name: 'Voice setup' });
    await speaker.click();
    await setup.getByRole('button', { name: 'Set up Kokoro (English)' }).waitFor();
    assert.deepEqual(await setup.getByRole('group', { name: 'Piper voices' }).getByRole('button').allTextContents(), piperModels.map(model => model.label));
    assert.equal(await speaker.getAttribute('aria-pressed'), 'false');
    await setup.getByRole('button', { name: 'Not now' }).click();
    await setup.waitFor({ state: 'hidden' });
    await speaker.click();
    await setup.getByRole('button', { name: 'Cori', exact: true }).click();
    await page.getByRole('button', { name: 'Spoken replies', pressed: true }).waitFor();
    assert.equal(await mic.getAttribute('aria-pressed'), 'false');
    await speaker.click();
    await mic.click();
    assert.equal(await mic.getAttribute('aria-pressed'), 'false');
    await setup.getByRole('button', { name: 'Set up Whisper.cpp' }).click();
    await page.getByRole('button', { name: 'Microphone', pressed: true }).waitFor();
    assert.equal(await speaker.getAttribute('aria-pressed'), 'false');
    await setup.waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: Companion shows what it heard before replying`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html');
    const mic = page.getByRole('button', { name: 'Microphone' });
    const transcript = page.getByRole('log', { name: 'Voice transcript' });
    await mic.click();
    await transcript.getByText('What did we decide?', { exact: false }).waitFor();
    assert.equal(await page.getByText('Preview reply: let’s keep that plan.').count(), 0);
    await page.getByText('Preview reply: let’s keep that plan.').waitFor();
    assert.match(await transcript.innerText(), /You said:.*What did we decide\?/s);
    await mic.click();
    await transcript.waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: Companion lets you correct a voice message without losing your draft`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html');
    const draft = page.getByRole('textbox', { name: 'Message Companion' });
    const mic = page.getByRole('button', { name: 'Microphone' });
    const transcript = page.getByRole('log', { name: 'Voice transcript' });
    await draft.fill('One more detail.');
    await mic.click();
    await page.getByRole('button', { name: 'Edit in composer' }).click({ timeout: 5000 });
    assert.equal(await draft.inputValue(), 'One more detail.\n\nWhat did we decide?');
    await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Message Companion');
    await page.getByRole('button', { name: 'Microphone', pressed: false }).waitFor();
    await transcript.waitFor({ state: 'hidden' });
    await draft.fill('One more detail. What did we decide yesterday?');
    await draft.press('Enter');
    await page.getByLabel('Companion reply').getByText(/Preview reply to “One more detail\. What did we decide yesterday\?”/).waitFor();
    assert.equal(await page.getByText('Preview reply: let’s keep that plan.').count(), 0);

    await draft.fill('Keep this draft');
    await mic.click();
    await page.getByRole('button', { name: 'Stop voice' }).click();
    await page.getByRole('button', { name: 'Microphone', pressed: false }).waitFor();
    assert.equal(await draft.inputValue(), 'Keep this draft');
  } finally { await page.close(); }
});

test(`${browserName}: a Companion research follow-up arrives without replacing the draft`, async () => {
  const page = await browser.newPage({ viewport: { width: 400, height: 360 } });
  try {
    await page.goto(origin + '/companion.html');
    const reply = page.locator('[aria-label="Companion reply"]');
    await reply.getByText('Hey! What are we working on?').waitFor();
    const draft = page.getByRole('textbox', { name: 'Message Companion' });
    await draft.fill('Keep this draft');
    await page.getByRole('button', { name: 'Research project or topic' }).click();
    await page.getByRole('textbox', { name: 'Research topic (optional)' }).fill('session recovery');
    await page.getByRole('button', { name: 'Go', exact: true }).click();
    const reports = page.locator('[aria-label="Research results"]');
    await reports.getByText('Research results (1)', { exact: true }).click();
    await reports.getByText('Finished: Research topic: session recovery', { exact: true }).click();
    await reports.getByText('Preview only: report for Research topic: session recovery. No live research ran.', { exact: true }).waitFor();
    assert.equal(await draft.inputValue(), 'Keep this draft');
    await reports.getByRole('button', { name: 'Add to draft' }).click();
    assert.equal(await draft.inputValue(), 'Keep this draft\n\nResearch result: Research topic: session recovery\nPreview only: report for Research topic: session recovery. No live research ran.');
    assert.ok(await draft.evaluate(el => el === document.activeElement));
    assert.equal(await reports.evaluate(el => el.open), false);
    assert.ok(await reply.evaluate(el => el.parentElement.clientHeight >= el.clientHeight));
    assert.equal(await reply.innerText(), 'I left a preview note on session recovery in Research results.');
    assert.equal(await page.getByText('researching:', { exact: false }).count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: an old Companion notice gives way to the next turn`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html');
    const draft = page.getByRole('textbox', { name: 'Message Companion' });
    const status = page.locator('[role="status"]');
    await draft.fill('first');
    await draft.press('Enter');
    await page.getByRole('button', { name: 'Stop', exact: true }).click();
    await status.getByText('Stopped.', { exact: true }).waitFor();
    await draft.fill('second');
    await draft.press('Enter');
    await status.getByText(/Thinking…|Read README\.md|Writing…/).waitFor({ timeout: 3000 });
    assert.equal(await status.getByText('Stopped.').count(), 0);
    await draft.fill('marketing plan');
    await page.getByRole('button', { name: 'Send', exact: true }).waitFor({ timeout: 10000 });
    await draft.press('Enter');
    await page.getByRole('button', { name: 'Indie developers' }).click({ timeout: 8000 });
    const pause = status.getByRole('button', { name: /^(Pause|Resume)$/ });
    await pause.waitFor({ timeout: 6000 });
    const before = await pause.innerText();
    await pause.click();
    await status.getByRole('button', { name: before === 'Pause' ? 'Resume' : 'Pause', exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: a folded Companion widget stays folded and the model chip follows the pick`, async () => {
  const context = await browser.newContext({ viewport: { width: 396, height: 448 } });
  const page = await context.newPage();
  try {
    await page.goto(origin + '/companion.html');
    const trigger = page.locator('.model-chip');
    const chip = trigger.locator('.model-chip-label');
    const picker = page.getByRole('dialog', { name: 'Choose a model' });
    const search = picker.getByRole('textbox', { name: 'Search models' });
    await trigger.click();
    await picker.getByRole('group', { name: 'Show models from' }).getByRole('button', { name: /^OpenAI/ }).click();
    assert.equal(await picker.getByRole('button', { name: /Claude Sonnet/ }).count(), 0);
    await search.fill('not-a-model');
    await picker.getByText('No model matches “not-a-model”.').waitFor();
    await search.fill('gpt-5');
    await search.press('Enter');
    await chip.getByText('GPT-5', { exact: true }).waitFor();

    await trigger.click();
    await picker.locator('button[aria-current="true"]').getByText('GPT-5', { exact: true }).waitFor();
    await search.press('Escape');
    await picker.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => document.activeElement?.matches('.model-chip'));
    await trigger.click();
    await picker.getByRole('group', { name: 'Show models from' }).getByRole('button', { name: /^Local/ }).click();
    assert.equal(await picker.getByRole('button', { name: /GPT-5/ }).count(), 0);
    const local = picker.getByRole('button', { name: /Qwen3-8B-4bit/ });
    assert.equal((await local.innerText()).includes('/Users/'), false, 'local models show a name, not a path');
    const bounds = await picker.boundingBox();
    assert.ok(bounds && bounds.x >= 0 && bounds.y >= 0 && bounds.x + bounds.width <= 396 && bounds.y + bounds.height <= 448);
    await page.screenshot({ path: '.tmp/collab/model-picker.png' });
    await local.click();
    await chip.getByText('mlx-community/Qwen3-8B-4bit', { exact: true }).waitFor();
    await picker.waitFor({ state: 'hidden' });

    await page.getByRole('button', { name: 'Collapse', exact: true }).click();
    await page.reload();
    await page.setViewportSize({ width: 124, height: 40 });
    const expand = page.getByRole('button', { name: /^Expand/ });
    await expand.waitFor();
    assert.equal(await page.locator('[aria-label="Companion reply"]').count(), 0, 'the fold survives a reload');
    const draft = page.getByRole('textbox', { name: 'Message Companion' });
    assert.equal(await draft.count(), 0, 'the pill has no hidden editor');
    await expand.press('Space');
    await page.setViewportSize({ width: 420, height: 448 });
    await draft.fill('hello');
    await draft.press('Enter');
    await page.getByRole('button', { name: 'Collapse', exact: true }).click();
    await page.setViewportSize({ width: 124, height: 40 });
    await page.getByRole('button', { name: 'Stop', exact: true }).waitFor();
    const labelFits = () => page.locator('#pill-state').evaluate(el => el.scrollWidth <= el.clientWidth);
    assert.ok(await labelFits(), 'working label fits beside Stop');
    await page.getByText('New reply', { exact: true }).waitFor({ timeout: 15000 });
    assert.ok(await labelFits(), 'new reply label is not truncated');
    assert.equal(await page.getByRole('button', { name: 'Expand · new reply' }).count(), 1);
    assert.equal(await page.locator('[aria-label="Companion reply"]').count(), 0, 'a reply does not unfold it');
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth || document.querySelector('.widget').scrollHeight > innerHeight + 1);
    assert.equal(overflow, false, 'the folded widget fits its compact window');
    await page.screenshot({ path: '.tmp/collab/folded-new-reply.png' });
    await page.getByRole('button', { name: /^Expand/ }).click();
    await page.setViewportSize({ width: 420, height: 448 });
    await page.locator('[aria-label="Companion reply"]').getByText(/Preview reply to “hello”/).waitFor({ timeout: 15000 });
    await page.screenshot({ path: '.tmp/collab/unfolded-after.png' });
    await draft.fill('keep this draft');
    await page.getByRole('button', { name: 'Microphone', exact: true }).click();
    await page.getByRole('button', { name: 'Microphone', pressed: true }).waitFor();
    await page.getByRole('button', { name: 'Collapse', exact: true }).press('Enter');
    await page.setViewportSize({ width: 124, height: 40 });
    await page.getByRole('button', { name: 'Turn microphone off' }).click();
    await page.locator('.pill-open').getByText('Draft').waitFor();
    await expand.press('Enter');
    await page.setViewportSize({ width: 420, height: 448 });
    assert.equal(await draft.inputValue(), 'keep this draft');
    await page.getByRole('button', { name: 'Microphone', pressed: false }).waitFor();
  } finally { await context.close(); }
});

test(`${browserName}: rich transcript playback and demo isolation`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce', viewport: { width: 1024, height: 900 } });
  const gif = await readFile(new URL('./fixtures/transcript.gif', import.meta.url), 'base64');
  const mp4 = await readFile(new URL('./fixtures/transcript.mp4', import.meta.url), 'base64');
  const probe = `${origin}/demo-network-probe`;
  let requests = 0;
  await page.route(probe, route => { requests++; return route.fulfill({ body: 'network reachable' }); });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle&theme=dark');
    await page.locator('.k-assistant .prose').first().waitFor();
    const row = await page.evaluate(({ gif, mp4, probe }) => {
      const backend = window.__dialDevInternals;
      const invoke = backend.invoke.bind(backend);
      backend.invoke = (command, args) => {
        if (command === 'read_transcript_image' && args.path === 'media/clip.gif') return Promise.resolve({ url: `data:image/gif;base64,${gif}` });
        if (command === 'read_transcript_video' && args.path === 'media/clip.mp4') return Promise.resolve(`data:video/mp4;base64,${mp4}`);
        if (command === 'read_transcript_video') return Promise.reject(new Error('Missing file'));
        return invoke(command, args);
      };
      const card = value => '```dial-app\n' + JSON.stringify(value) + '\n```';
      const walkthrough = card({ title: 'How it moves', kind: 'explore',
        diagram: 'flowchart LR\n  A[Start] --> B[Finish]', playback: ['B', 'A'],
        nodes: { A: { text: 'Start explanation' }, B: { text: 'Finish explanation' } } });
      const demo = card({ title: 'Sandbox example', kind: 'demo', html: `<button>Count: 0</button><output></output>
        <script>
          document.querySelector('button').onclick = event => { event.target.textContent = 'Count: 1'; };
          let dom = 'open';
          try { void parent.document.body; } catch { dom = 'blocked'; }
          const bridge = typeof window.__TAURI_INTERNALS__ === 'undefined' && typeof window.__dialDevInternals === 'undefined';
          fetch(${JSON.stringify(probe)}).then(() => 'open', () => 'blocked').then(network => {
            document.querySelector('output').textContent = [dom, bridge ? 'no bridge' : 'bridge', network].join(', ');
          });
        </script>` });
      const text = [walkthrough, '![Project animation](media/clip.gif)', '![Project clip](media/clip.mp4)',
        '![Missing clip](media/missing.mp4)', '![Remote clip](https://example.org/remote.mp4)', demo].join('\n\n');
      const row = window.__preview.snap.entries.length;
      window.__preview.patch({ entriesFrom: row, entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false }] });
      return row;
    }, { gif, mp4, probe });
    const answer = page.locator(`[data-entry="${row}"] .prose`);
    const controls = answer.getByRole('navigation', { name: 'Walkthrough controls' });
    const play = controls.getByRole('button', { name: 'Play walkthrough' });
    await play.waitFor();
    assert.equal(await answer.locator('.hotspot.on, video, img[alt="Project animation"], iframe').count(), 0);
    await play.click();
    const finish = answer.getByText('Finish explanation', { exact: true });
    const start = answer.getByText('Start explanation', { exact: true });
    await finish.waitFor();
    await controls.getByRole('button', { name: 'Pause' }).click();
    await controls.getByRole('button', { name: 'Resume' }).click();
    await start.waitFor();
    await controls.getByRole('button', { name: 'Replay' }).click();
    await finish.waitFor();
    await controls.getByRole('button', { name: 'Next' }).click();
    await start.waitFor();
    await controls.getByRole('button', { name: 'Previous' }).click();
    await finish.waitFor();

    await answer.getByRole('button', { name: 'Play animation' }).click();
    const image = answer.getByRole('img', { name: 'Project animation' });
    await image.evaluate(el => el.decode());
    assert.equal(await image.evaluate(el => el.naturalWidth), 16);
    await answer.getByRole('button', { name: 'Stop animation' }).click();
    assert.equal(await image.count(), 0);
    const clip = answer.locator('.transcript-media').filter({ hasText: 'Project clip' });
    await clip.getByRole('button', { name: 'Load video' }).click();
    const player = clip.locator('video');
    await player.evaluate(el => el.play());
    await page.waitForFunction(() => document.querySelector('video[aria-label="Project clip"]')?.currentTime > 0);
    assert.equal(await player.evaluate(el => el.videoWidth), 32);
    assert.equal(await player.evaluate(el => el.controls), true);
    await answer.locator('.transcript-media').filter({ hasText: 'Missing clip' }).getByRole('button', { name: 'Load video' }).click();
    await answer.getByRole('status').filter({ hasText: 'Video unavailable' }).waitFor();
    assert.equal(await answer.getByRole('link', { name: 'Image: Remote clip' }).count(), 1);

    await answer.getByRole('button', { name: 'Run demo' }).click();
    const frame = answer.frameLocator('iframe[title="Sandbox example"]');
    await frame.getByText('blocked, no bridge, blocked').waitFor();
    assert.equal(await frame.locator('html').evaluate(el => getComputedStyle(el).colorScheme), 'dark');
    await frame.getByRole('button', { name: 'Count: 0' }).click();
    await frame.getByRole('button', { name: 'Count: 1' }).waitFor();
    assert.equal(requests, 0);
    await answer.getByRole('button', { name: 'Stop demo' }).click();
    assert.equal(await answer.locator('iframe').count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: surface cards preserve independent controls and fall back to source as a unit`, async () => {
  const page = await browser.newPage({ viewport: { width: 400, height: 800 }, reducedMotion: 'reduce' });
  try {
    page.setDefaultTimeout(10000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.k-assistant .prose').first().waitFor();
    const row = await page.evaluate(() => {
      const card = value => '```dial-app\n' + JSON.stringify(value) + '\n```';
      const tabs = [{ label: 'A', text: 'First option' }, { label: 'B', text: 'Second option' }];
      const blocks = ['Cost', 'Speed'].map(title => ({ kind: 'compare', title, tabs }));
      const surface = { kind: 'surface', version: 1, title: 'Tradeoffs', layout: 'grid', blocks };
      const text = [card(surface), card({ ...surface, blocks: [...blocks, { kind: 'demo', title: 'Blocked', html: '<p>demo</p>' }] })].join('\n\n');
      const row = window.__preview.snap.entries.length;
      window.__preview.patch({ entriesFrom: row, entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false }] });
      return row;
    });
    const answer = page.locator(`[data-entry="${row}"]`);
    // The first JSON grammar load replaces the source fragment and its card mount.
    await answer.locator('.reply-app > details pre span').first().waitFor({ state: 'attached' });
    const surface = answer.getByRole('region', { name: 'Tradeoffs' });
    const cost = surface.getByRole('region', { name: 'Cost' });
    await cost.getByRole('tab', { name: 'A' }).press('ArrowRight');
    await cost.getByText('Second option').waitFor();
    await surface.getByRole('region', { name: 'Speed' }).getByText('First option').waitFor();
    assert.ok(await surface.evaluate(el => el.scrollWidth <= el.clientWidth));
    assert.equal(await answer.locator('.reply-app > details[open]').count(), 1);
    assert.equal(await answer.locator('iframe').count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: transcript animations start on screen unless motion is reduced`, async () => {
  const page = await browser.newPage({ reducedMotion: 'no-preference', viewport: { width: 1024, height: 900 } });
  const gif = await readFile(new URL('./fixtures/transcript.gif', import.meta.url), 'base64');
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.k-assistant .prose').first().waitFor();
    const row = await page.evaluate(({ gif }) => {
      const backend = window.__dialDevInternals;
      const invoke = backend.invoke.bind(backend);
      backend.invoke = (command, args) => command === 'read_transcript_image' && args.path === 'media/clip.gif'
        ? Promise.resolve({ url: `data:image/gif;base64,${gif}` }) : invoke(command, args);
      const card = value => '```dial-app\n' + JSON.stringify(value) + '\n```';
      const text = [
        card({ title: 'How it moves', kind: 'explore', diagram: 'flowchart LR\n  A[Start] --> B[Finish]',
          playback: ['A', 'B'], nodes: { A: { text: 'Start explanation' }, B: { text: 'Finish explanation' } } }),
        '![Project animation](media/clip.gif)',
        card({ title: 'Broken demo', kind: 'demo', html: '<p>hi</p><script>const y = -2**2;</script>' }),
      ].join('\n\n');
      const row = window.__preview.snap.entries.length;
      window.__preview.patch({ entriesFrom: row, entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false }] });
      return row;
    }, { gif });
    const answer = page.locator(`[data-entry="${row}"] .prose`);
    const controls = answer.getByRole('navigation', { name: 'Walkthrough controls' });
    await controls.waitFor();
    await controls.scrollIntoViewIfNeeded();
    await answer.getByText('Start explanation', { exact: true }).waitFor();
    await answer.getByText('Finish explanation', { exact: true }).waitFor({ timeout: 6000 });
    await controls.getByRole('button', { name: 'Replay' }).waitFor();

    const media = answer.locator('.transcript-media');
    await media.scrollIntoViewIfNeeded();
    await answer.getByRole('img', { name: 'Project animation' }).waitFor();
    await answer.getByRole('button', { name: 'Stop animation' }).click();
    assert.equal(await answer.getByRole('img', { name: 'Project animation' }).count(), 0);

    await answer.locator('.demo').scrollIntoViewIfNeeded();
    const frame = answer.frameLocator('iframe[title="Broken demo"]');
    // WebKit can redact errors from the opaque sandbox origin.
    const error = browserName === 'webkit' ? /^Demo error: (?:Script error\.$|.*SyntaxError)/i : /^Demo error: .*SyntaxError/i;
    await frame.getByText(error).waitFor();
    await answer.getByRole('button', { name: 'Stop demo' }).click();
    assert.equal(await answer.locator('iframe').count(), 0);
    // The reader's stop wins: scrolling away and back does not restart it.
    await page.mouse.wheel(0, -3000);
    await answer.locator('.demo').scrollIntoViewIfNeeded();
    await page.waitForTimeout(300);
    assert.equal(await answer.locator('iframe').count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: compaction settings switch trigger modes without leaving a conflicting threshold`, async () => {
  const page = await browser.newPage({ viewport: { width: 1200, height: 850 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const settings = page.locator('.settings');
    const nav = settings.getByRole('navigation', { name: 'Settings pages' });
    const compaction = { click: () => openSettingsTab(settings, 'Model tuning', 'Compaction') };
    const open = () => page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    await open();
    await settings.getByPlaceholder('Search settings').fill('fixed token trigger');
    await settings.locator('.link-row').filter({ hasText: 'Compaction' }).click();

    const mode = settings.getByRole('radiogroup', { name: 'Compaction trigger mode' });
    const choose = name => mode.getByRole('radio', { name, exact: true }).click();
    const input = name => settings.getByRole('textbox', { name, exact: true });
    const apply = settings.getByRole('button', { name: 'Apply trigger' });
    const saved = text => settings.getByText(`Saved trigger: ${text}. Model or agent overrides can take precedence.`, { exact: true }).waitFor();
    const threshold = suffix => `compaction.threshold_${suffix}`;
    const checkThresholds = async (percent, tokens, source) => {
      const rows = await page.evaluate(keys => keys.map(key => {
        const { value, source } = window.__preview.snap.settingsPage.settings.find(s => s.key === key);
        return [value, source];
      }), [threshold('percent'), threshold('tokens')]);
      assert.deepEqual(rows, [[percent, source], [tokens, source]]);
    };
    await saved('Auto');
    await choose('Tokens');
    await input('Compaction trigger (tokens)').fill('2.5');
    assert.equal(await apply.isEnabled(), false);
    await input('Compaction trigger (tokens)').fill('120000');
    await saved('Auto');
    await checkThresholds('auto', 'auto', undefined);
    await apply.click();
    const tokenText = await page.evaluate(() => (120000).toLocaleString());
    await saved(`${tokenText} tokens`);
    await checkThresholds('auto', 120000, 'global');

    await choose('Percentage');
    await input('Compaction trigger (%)').fill('101');
    assert.equal(await apply.isEnabled(), false);
    await input('Compaction trigger (%)').fill('80.5');
    await apply.click();
    await saved('80.5% of context');
    await checkThresholds(80.5, 'auto', 'global');
    await settings.getByRole('button', { name: 'Advanced compaction', exact: true }).click();
    await settings.getByText('Compaction strategy', { exact: true }).waitFor();
    await settings.getByRole('button', { name: 'Close settings' }).click();

    await open();
    await compaction.click();
    await saved('80.5% of context');
    assert.equal(await input('Compaction trigger (%)').inputValue(), '80.5');
    if (process.env.DIAL_COMPACTION_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_COMPACTION_SCREENSHOT, animations: 'disabled' });
    await settings.getByRole('radiogroup', { name: 'Save changes for' }).getByRole('radio', { name: 'This project' }).click();
    await choose('Auto');
    await apply.click();
    await saved('Auto');
    await checkThresholds('auto', 'auto', 'project');

    const listing = nav.getByRole('button', { name: /this project/ });
    await listing.click();
    for (const label of ['Percentage trigger', 'Fixed token trigger']) {
      const row = settings.locator('.s-row').filter({ has: page.getByText(label, { exact: true }) });
      await row.getByRole('button', { name: "Reset this project's value" }).click();
      await row.waitFor({ state: 'detached' });
    }
    await compaction.click();
    await saved('80.5% of context');
    await checkThresholds(80.5, 'auto', 'global');
  } finally { await page.close(); }
});

for (const [platform, backend, prerequisite, permission, manual] of [
  ['macos', 'Apple Virtualization', 'macos-image', 'Download and install macOS', null],
  ['windows', 'Windows Hypervisor Platform', 'hypervisor', 'Turn on', 'Restart Windows to finish.'],
  ['linux', 'KVM', 'kvm', 'Give me access', 'Log out and back in to finish.'],
]) {
  test(`${browserName}: guided VM setup on ${platform}`, async () => {
    const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
    try {
      await page.goto(origin + '/dev/ui-preview.html?state=idle');
      await page.waitForFunction(() => window.__dialDevInternals && document.querySelector('#app')?.childElementCount);
      await page.evaluate(({ platform, backend, prerequisite, permission, manual }) => {
        const ipc = window.__dialDevInternals;
        const original = ipc.invoke.bind(ipc);
        let phase = 'missing';
        const step = (id, label, status, detail, action) => ({ id, label, status, detail, action });
        const setup = () => ({
          platform, backend, guest: platform, ready: phase === 'ready',
          steps: [
            step(prerequisite, backend, ['import', 'ready'].includes(phase) ? 'ready' : phase === 'manual' ? 'blocked' : 'missing',
              phase === 'manual' ? manual : 'Needed for the guest.', phase === 'missing'
                ? { kind: 'install', label: permission, admin: !!manual, cancellable: !manual } : null),
            ...(manual ? [step('guest-disk', 'Guest disk', phase === 'ready' ? 'ready' : 'missing', 'Choose a bootable disk.',
              phase !== 'ready' ? { kind: 'import', label: 'Import guest disk…', admin: false } : null)] : []),
          ],
        });
        let run;
        window.vmSetupFixture = { calls: [], resume: () => { phase = 'import'; }, finish: null };
        ipc.invoke = async (cmd, args) => {
          if (cmd === 'app_runner_preferred_target') return platform;
          if (cmd === 'app_runner_host') return setup();
          if (cmd === 'app_runner_state') return { status: run?.status ?? (phase === 'ready' ? 'idle' : 'missing_runtime'), guestTarget: platform, runtime: 'guest-image', run };
          if (cmd === 'app_runner_frame_bytes') return new ArrayBuffer(0);
          if (cmd === 'app_runner_start') {
            run = { runId: 'startup-test', workspaceRoot: args.workspaceRoot, title: 'Test guest',
              status: 'starting', controller: 'user', origin: 'user', guestTarget: platform };
            return run;
          }
          if (cmd === 'app_runner_host_install') {
            window.vmSetupFixture.calls.push(args.step);
            await new Promise(resolve => { window.vmSetupFixture.finish = resolve; });
            phase = manual ? 'manual' : 'ready';
            return setup();
          }
          if (cmd === 'app_runner_import') {
            window.vmSetupFixture.calls.push(`import:${args.guestTarget}`);
            phase = 'ready';
            return true;
          }
          return original(cmd, args);
        };
      }, { platform, backend, prerequisite, permission, manual });
      const panels = page.getByRole('button', { name: 'Plan and changes', exact: true });
      if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
      const more = page.getByRole('button', { name: 'More panels', exact: true });
      // Opening the inspector can still be scrolling the menu trigger into place.
      // Let layout settle before opening a menu that dismisses itself on scroll.
      await more.scrollIntoViewIfNeeded();
      await page.evaluate(async () => {
        const transitions = document.getAnimations().filter(a => a instanceof CSSTransition);
        await Promise.allSettled(transitions.map(a => a.finished));
      });
      await more.click();
      await page.getByRole('menuitem', { name: 'App', exact: true }).press('Enter');
      const card = page.getByRole('region', { name: 'Virtualization on this computer' });
      const next = card.locator('[aria-current=step]');
      const start = page.getByRole('button', { name: 'Start guest' });
      const importDisk = card.getByRole('button', { name: 'Import guest disk…' });
      await next.getByText(backend, { exact: true }).waitFor();
      assert.equal(await start.count(), 0);
      assert.equal(await importDisk.count(), manual ? 1 : 0);
      await next.getByRole('button', { name: permission }).click();
      await next.getByRole('button', { name: 'Working…' }).waitFor();
      assert.equal(await next.getByRole('button', { name: 'Stop', exact: true }).count(), manual ? 0 : 1);
      const meter = next.getByRole('progressbar');
      assert.equal(await meter.evaluate(el => el.position), -1);
      if (platform === 'macos') {
        await page.evaluate(step => window.__preview.emit('app_runner_host', {
          step, line: 'download progress: 42% (42 MB of 100 MB)',
        }), prerequisite);
        await next.getByText(/42 MB of 100 MB/).first().waitFor();
        assert.equal(await meter.getAttribute('aria-valuenow'), '42');
      }
      await page.evaluate(() => window.vmSetupFixture.finish());
      if (manual) {
        await next.getByText(manual, { exact: true }).waitFor();
        assert.ok(await importDisk.isEnabled(), 'software emulation still permits disk import');
        await page.evaluate(() => window.vmSetupFixture.resume());
        await card.getByRole('button', { name: 'Check again' }).click();
        await next.getByRole('button', { name: 'Import guest disk…' }).waitFor();
        if (process.env.DIAL_VM_SETUP_SCREENSHOT && platform === 'windows') {
          await card.screenshot({ path: process.env.DIAL_VM_SETUP_SCREENSHOT });
        }
        await importDisk.click();
      }
      await card.getByText('Setup checklist complete.').waitFor();
      assert.equal(await card.getByRole('progressbar', { name: `${backend} progress` }).count(), 0);
      if (platform === 'macos') assert.equal(await card.getByText('Show log (1 line)').count(), 1);
      await start.waitFor();
      assert.equal(await next.count(), 0);
      assert.deepEqual(await page.evaluate(() => window.vmSetupFixture.calls), manual ? [prerequisite, `import:${platform}`] : [prerequisite]);
      await start.click();
      if (platform === 'macos') {
        const waiting = page.getByText(/Waiting for the Dial Guest Companion…/);
        await waiting.waitFor();
        assert.match(await waiting.innerText(), /Check the Virtual Mac Startup window for boot progress or a sign-in prompt/);
        if (process.env.DIAL_MAC_STARTUP_SCREENSHOT) {
          await page.screenshot({ path: process.env.DIAL_MAC_STARTUP_SCREENSHOT, animations: 'disabled' });
        }
      } else {
        await page.getByText('Starting the guest… Stop cancels the start.').waitFor();
        assert.equal(await page.getByText(/Virtual Mac Startup window/).count(), 0);
      }
      await page.getByRole('button', { name: 'Stop', exact: true }).waitFor();
    } finally { await page.close(); }
  });
}

test(`${browserName}: Changes diffs and restores a file in a folder without Git`, { timeout: 60_000 }, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => window.__preview?.snap?.workspace && document.querySelector('#app')?.childElementCount);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc), state = window.__preview;
      const root = state.snap.workspace.root;
      const calls = window.noGitFixture = [];
      let restored = false;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'file_git_status') return { repo: false, branch: null, nestedRepos: [], files: [] };
        if (cmd === 'file_diff') { calls.push('git-diff'); throw new Error('Not a Git repository'); }
        if (cmd === 'engine_call') {
          const { method, params } = args;
          if (method === 'evidence' && params.action === 'turns') return { session_id: state.snap.sessionId, turns: [
            { id: 't5', label: 'Later', outcome: 'complete', step_limit: false, turn: 5, files: ['notes/plan.md'], details: [] },
            { id: 't2', label: 'First', outcome: 'complete', step_limit: false, turn: 2, files: ['notes/plan.md'], details: [] },
          ] };
          if (method === 'checkpoint_diff') {
            calls.push(`diff:${params.turn}:${params.session_id === state.snap.sessionId}`);
            return { path: params.path, turn: params.turn, token: 'tok', safe_restore: true, diff: restored ? '' : '@@ -1 +1 @@\n-old plan\n+new plan\n' };
          }
          if (method === 'restore_checkpoint_files') {
            calls.push(`restore:${params.turn}:${params.files[0].path}:${params.files[0].token}`);
            restored = true;
            return { restored: 1 };
          }
        }
        return original(cmd, args);
      };
      state.patch({ changes: [{ path: `${root}/notes/plan.md`, dir: 'notes/', name: 'plan.md', revision: 1 }] });
    });
    const panels = page.getByRole('button', { name: 'Plan and changes', exact: true });
    if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
    const inspector = page.locator('aside.inspector');
    await inspector.getByRole('button', { name: 'Changes', exact: true }).click();
    await inspector.locator('.file-row button.file', { hasText: 'plan.md' }).click();
    await inspector.getByText('Before Dial’s first edit in this chat → now').waitFor();
    await inspector.getByText('+new plan').waitFor();
    assert.equal(await inspector.getByRole('tablist', { name: 'Diff view' }).count(), 0, 'Git-only scopes shown without Git');
    assert.equal(await inspector.getByRole('button', { name: 'Stage hunk' }).count(), 0);
    await inspector.getByRole('button', { name: 'More file actions' }).click();
    await page.getByRole('menuitem', { name: 'Restore file…' }).press('Enter');
    await page.getByRole('dialog', { name: 'Restore file' }).getByRole('button', { name: 'Restore file' }).click();
    await inspector.getByText('No changes left').waitFor();
    assert.deepEqual(await page.evaluate(() => window.noGitFixture), ['diff:2:true', 'restore:2:notes/plan.md:tok', 'diff:2:true']);
    assert.deepEqual(errors, []);
  } finally { await page.close(); }
});

test(`${browserName}: editor recovers only its project draft and keeps changed files read-only`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(6000);
  const editor = page.getByRole('textbox', { name: 'Edit recover.txt' });
  const preview = page.getByRole('button', { name: 'Click to edit recover.txt' });
  const open = async (changed = false) => {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async changed => {
      const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
      window.saves = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'read_file' && args.path === 'recover.txt') return {
          path: args.path, text: changed ? 'other' : 'first', size: 5, truncated: false,
          sha256: (changed ? 'b' : 'a').repeat(64),
        };
        if (cmd === 'write_file') {
          window.saves.push(args.expectedSha256);
          return { path: args.path, text: args.content, size: args.content.length, truncated: false, sha256: 'c'.repeat(64) };
        }
        return original(cmd, args);
      };
      (await import('/src/workspace.ts')).showFile('recover.txt');
    }, changed);
  };
  try {
    await open();
    await preview.press('Enter');
    await editor.fill('mine');
    await page.evaluate(async () => {
      const state = window.__preview;
      state.patch({ workspace: { ...state.snap.workspace, root: '/other-project' } });
      (await import('/src/workspace.ts')).showFile('recover.txt');
    });
    await preview.waitFor();
    assert.equal(await editor.count(), 0);
    assert.deepEqual(await page.evaluate(() => window.saves), []);
    await open(true);
    const conflict = page.getByRole('textbox', { name: 'Unsaved draft for recover.txt' });
    assert.equal(await conflict.inputValue(), 'mine');
    assert.equal(await conflict.isEditable(), false);
    assert.equal(await editor.count(), 0);
    assert.deepEqual(await page.evaluate(() => window.saves), []);
    await page.evaluate(async () => { (await import('/src/ui.ts')).ui.filePath = null; });
    await open();
    assert.equal(await editor.inputValue(), 'mine');
    assert.deepEqual(await page.evaluate(() => window.saves), []);
    await editor.press('Control+s');
    await preview.waitFor();
    assert.deepEqual(await page.evaluate(() => window.saves), ['a'.repeat(64)]);
    await page.evaluate(async () => { (await import('/src/ui.ts')).ui.filePath = null; });
    await open();
    await preview.waitFor();
    assert.equal(await editor.count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: Changes previews and edits the current file without a baseline`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const state = window.__preview, ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
      const root = state.snap.workspace.root;
      const path = 'local-notes.txt', clean = 'clean.txt';
      let text = 'Current local notes\n';
      window.fileSave = null;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'file_git_status') return { repo: true, branch: null, nestedRepos: [], files: [] };
        if (cmd === 'file_diff') {
          if (args.path.endsWith(clean)) return { path: clean, base: 'head', deleteOnRevert: false, diff: '' };
          throw new Error('No Git comparison available');
        }
        if (cmd === 'read_file' && args.workspaceRoot === root) {
          if (args.path === path) return { path, text, size: text.length, sha256: 'baseline', truncated: false };
          if (args.path === clean) return { path: clean, text: 'Unchanged file contents\n', size: 24, sha256: 'clean', truncated: false };
        }
        if (cmd === 'write_file' && args.path === path) {
          window.fileSave = args;
          text = args.content;
          return { path, text, size: text.length, sha256: 'saved', truncated: false };
        }
        return original(cmd, args);
      };
      state.patch({ changes: [path, clean].map(name => ({ path: `${root}/${name}`, dir: '', name, revision: 1 })) });
    });
    const panels = page.getByRole('button', { name: 'Plan and changes', exact: true });
    if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
    const inspector = page.locator('aside.inspector');
    await inspector.getByRole('button', { name: 'Changes', exact: true }).click();
    await inspector.locator('.file-row button.file', { hasText: 'clean.txt' }).click();
    await inspector.getByText('No uncommitted changes', { exact: true }).waitFor();
    await inspector.getByText('Unchanged file contents', { exact: true }).waitFor();
    await inspector.getByRole('button', { name: 'All changed files' }).click();
    await inspector.locator('.file-row button.file', { hasText: 'local-notes.txt' }).click();
    await inspector.getByText('Current local notes', { exact: true }).waitFor();
    await inspector.getByRole('button', { name: 'Open file', exact: true }).click();
    const preview = inspector.getByRole('button', { name: 'Click to edit local-notes.txt' });
    await preview.waitFor();
    assert.equal(await inspector.getByRole('button', { name: 'Edit', exact: true }).count(), 0);
    if (process.env.DIAL_FILE_PREVIEW_SCREENSHOT) await inspector.screenshot({ path: process.env.DIAL_FILE_PREVIEW_SCREENSHOT });
    await page.evaluate(() => document.fonts.ready);
    await preview.click({ trial: true });
    const point = await preview.locator('code').evaluate(code => {
      const range = document.createRange();
      range.setStart(code.firstChild, 7);
      range.collapse(true);
      const { x, y, height } = range.getBoundingClientRect();
      return { x: x + 1, y: y + height / 2 };
    });
    await page.mouse.move(point.x, point.y);
    await page.mouse.down();
    await page.mouse.move(point.x + 45, point.y, { steps: 6 });
    await page.mouse.up();
    assert.ok(await page.evaluate(() => window.getSelection().toString().includes('local')));
    assert.equal(await preview.isVisible(), true);
    await page.mouse.click(point.x, point.y);
    const editor = inspector.getByRole('textbox', { name: 'Edit local-notes.txt' });
    assert.equal(await editor.inputValue(), 'Current local notes\n');
    await page.keyboard.type(' updated');
    assert.equal(await editor.inputValue(), 'Current updated local notes\n');
    if (process.env.DIAL_FILE_EDIT_SCREENSHOT) await inspector.screenshot({ path: process.env.DIAL_FILE_EDIT_SCREENSHOT });
    await editor.fill('Updated local notes\n');
    await inspector.getByRole('button', { name: 'Save', exact: true }).click();
    await inspector.getByText('Updated local notes', { exact: true }).waitFor();
    await preview.press('Enter');
    await editor.press('Escape');
    await preview.waitFor();
    const saved = await page.evaluate(() => window.fileSave);
    assert.equal(saved.path, 'local-notes.txt');
    assert.equal(saved.expectedSha256, 'baseline');
    assert.equal(saved.content, 'Updated local notes\n');
    // The preview has no draft recovery; its one-time warning floats over the panel's header.
    for (const close of await page.locator('.toasts').getByRole('button', { name: 'Dismiss', exact: true }).all()) await close.click();
    await inspector.getByRole('button', { name: 'Back', exact: true }).click();
    await inspector.getByText('Updated local notes', { exact: true }).waitFor();
    if (process.env.DIAL_FILE_FALLBACK_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_FILE_FALLBACK_SCREENSHOT, animations: 'disabled' });
  } finally { await page.close(); }
});

test(`${browserName}: direct sidebar and Files actions keep the current chat`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(4000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const row = page.locator('.sidebar .session').filter({ hasText: 'Fix flaky websocket' });
    await row.waitFor();
    const session = await page.evaluate(() => {
      const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
      Object.defineProperty(navigator, 'clipboard', { value: { writeText: async text => { window.copied = text; } } });
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'pin_session') { window.pinRequest = args; return true; }
        if (cmd === 'list_dir') return [{ name: 'router.rs', path: 'src/server/router.rs', dir: false }];
        return original(cmd, args);
      };
      return window.__preview.snap.sessionId;
    });
    await row.locator('.pin-btn').press('Enter');
    await page.waitForFunction(() => window.pinRequest?.pinned === true);
    assert.notEqual(await page.evaluate(() => window.pinRequest.sessionId), session);
    await page.evaluate(async () => (await import('/src/workspace.ts')).showPanel('files'));
    await page.getByRole('button', { name: 'New file', exact: true }).click();
    await page.locator('.menu-form input:focus').waitFor();
    await page.keyboard.press('Escape');
    const file = page.locator('.tree .entry').filter({ hasText: 'router.rs' });
    await file.hover();
    await file.getByRole('button', { name: /Copy path:/ }).click();
    assert.equal(await page.evaluate(() => window.copied), 'src/server/router.rs');
    await file.getByRole('button', { name: /Mention .* in prompt/ }).press('Enter');
    assert.equal(await page.locator('textarea[data-prompt]').inputValue(), '`src/server/router.rs`');
    await file.getByRole('button', { name: /Show changes for/ }).click();
    await page.locator('.diff .filename', { hasText: 'router.rs' }).waitFor();
    assert.equal(await page.evaluate(() => window.__preview.snap.sessionId), session);
  } finally { await page.close(); }
});

test(`${browserName}: direct attachment, running send alternatives and editable settings first`, async () => {
  const page = await browser.newPage({ viewport: { width: 720, height: 800 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      window.picks = 0;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'plugin:dialog|open') { window.picks++; return null; }
        return invoke(cmd, args);
      };
    });
    await composerMenu(page, 'Attach files…');
    await page.waitForFunction(() => window.picks === 1);
    await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
    const more = page.getByRole('button', { name: 'More ways to send' });
    assert.equal(await more.count(), 0);
    await page.locator('textarea[data-prompt]').fill('Keep going');
    await page.getByRole('button', { name: 'Send note', exact: true }).waitFor();
    await more.press('Enter');
    await page.getByText('Queue for next turn', { exact: true }).waitFor();
    await page.getByText('Send to independent worker', { exact: true }).waitFor();
    assert.equal(await page.getByText('Send note now', { exact: true }).count(), 0);
    await page.keyboard.press('Escape');
    await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsOpen = true; });
    const settings = page.locator('.settings');
    await settings.getByPlaceholder('Search settings').fill('model');
    await settings.locator('.result-scope').waitFor();
    await settings.locator('.link-row').first().waitFor();
    assert.ok(await settings.getByText('Auto thinking', { exact: true }).evaluate(label =>
      label.compareDocumentPosition(label.closest('.settings').querySelector('.link-row')) & Node.DOCUMENT_POSITION_FOLLOWING));
  } finally { await page.close(); }
});

test(`${browserName}: checkpoint shortcuts only preview unambiguous retained turns`, async () => {
  const page = await browser.newPage({ viewport: { width: 1120, height: 780 } });
  page.setDefaultTimeout(4000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(() => {
      const state = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      const files = ['one.ts', 'both.ts'];
      window.actions = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'engine_call') {
          if (args.method === 'evidence') return { session_id: state.snap.sessionId, turns: [7, 6].map(turn => ({
            id: String(turn), label: `Turn ${turn}`, turn, outcome: 'complete', files: turn === 7 ? files : ['both.ts'],
            details: ['Checks: passed', `Main model attempts: ${turn}`],
          })) };
          if (args.method.includes('checkpoint')) {
            const { turn, path } = args.params;
            window.actions.push([args.method, turn, path]);
            return { path, turn, safe_restore: true, token: 'fixture', diff: `@@ -1 +1 @@\n-before\n+preview ${turn}\n` };
          }
        }
        return invoke(cmd, args);
      };
      state.snap = { ...state.snap, historyLoading: true, entries: [{ kind: 'user', text: 'Update', images: 0 },
        { kind: 'assistant', text: 'Updated.', reasoning: '', streaming: false }], turnFiles: { 0: { paths: files, incomplete: null } } };
    });
    await page.evaluate(() => window.__preview.patch({ historyLoading: false }));
    const summary = page.locator('.turn-summary'), panel = page.locator('.recorded');
    await summary.locator('.what').click();
    const open = async file => {
      await summary.getByRole('button', { name: `Evidence for ${file}` }).click();
      await summary.getByRole('button', { name: 'Review saved checkpoint…', exact: true }).last().click();
    };
    await open('one.ts');
    await panel.getByText(/preview 7/).waitFor();
    assert.ok(await panel.getByText('Checks: passed').isVisible());
    const details = panel.getByText('Main model attempts: 7');
    assert.ok(await details.isHidden());
    await panel.locator('.receipt summary').press('Enter');
    await details.waitFor();
    assert.equal(await panel.locator('select').count(), 0);
    await open('both.ts');
    assert.equal(await panel.locator('select').inputValue(), '');
    assert.deepEqual(await page.evaluate(() => window.actions), [['checkpoint_diff', 7, 'one.ts']]);
    await panel.locator('select').selectOption('6');
    await panel.getByText(/preview 6/).waitFor();
    assert.ok(await panel.getByText('Main model attempts: 6').isHidden());
    assert.deepEqual(await page.evaluate(() => window.actions.slice(1)), [['checkpoint_diff', 6, 'both.ts']]);
  } finally { await page.close(); }
});

test(`${browserName}: an untracked file pill opens its turn diff in the Changes sidebar`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(3500);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const state = window.__preview, ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
      const path = 'models/configuration/development/overrides/local.json';
      Object.defineProperty(navigator, 'clipboard', { value: { writeText: async text => { window.copied = text; } } });
      const assertCheckpoint = (params) => {
        if (params.turn !== 7 || params.path !== path || params.session_id !== state.snap.sessionId) throw new Error('Wrong checkpoint');
      };
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'file_git_status') return { repo: true, branch: null, files: [], nestedRepos: [] };
        if (cmd === 'file_diff' && args.path === path) return { path, base: 'untracked', deleteOnRevert: true, diff: '@@ -0,0 +1 @@\n+whole model\n@@ -8 +9 @@\n-old\n+new\n' };
        if (cmd === 'engine_call' && args.method === 'checkpoint_diff') {
          assertCheckpoint(args.params);
          return { path, turn: 7, token: 'local', safe_restore: true, truncated: !!window.partialCheckpoint, diff: '@@ -1 +1 @@\n-old model\n+new model\n' };
        }
        return original(cmd, args);
      };
      state.snap = { ...state.snap, turnRunning: false, entries: [
        { kind: 'user', text: 'Update the local model', images: 0 },
        { kind: 'assistant', text: 'Updated.', reasoning: '', streaming: false, abandoned: false },
      ], turnFiles: { 0: { paths: [path], incomplete: null, changeset: {
        outcome: 'completed', checkpoint_turn: 7, summary: {}, contract: {}, checks: [],
        groups: [{ id: 'local', label: 'Local settings', files: [{ path }] }],
      } } } };
    });
    const summary = page.getByRole('region', { name: 'Turn summary' });
    await summary.getByRole('button', { name: 'Review changes' }).click();
    await page.locator('aside.inspector').getByText('-old model', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'All changed files' }).click();
    await summary.getByRole('button', { name: /1 file changed/ }).click();
    const pill = summary.locator('.file-pill').and(summary.getByRole('button', { name: 'models/configuration/development/overrides/local.json' }));
    await pill.click();
    const inspector = page.locator('aside.inspector');
    await inspector.getByText('Before this turn → now').waitFor({ timeout: 3000 });
    await inspector.getByText('-old model', { exact: true }).waitFor();
    await inspector.getByText('+new model', { exact: true }).waitFor();
    assert.equal(await inspector.getByRole('button', { name: 'Stage hunk' }).count(), 0);
    assert.equal(await inspector.getByRole('tablist', { name: 'Diff view' }).count(), 0);
    assert.ok(await inspector.locator('.file-path .filename').evaluate(el => el.textContent === 'local.json' && el.scrollWidth <= el.clientWidth));
    for (const [action, feedback, expected] of [
      ['Copy relative path', 'Path copied', 'models/configuration/development/overrides/local.json'],
      ['Copy diff', 'Diff copied', '@@ -1 +1 @@\n-old model\n+new model\n'],
    ]) {
      await inspector.getByRole('button', { name: 'More file actions' }).click();
      await page.getByRole('menuitem', { name: action }).click();
      await page.getByText(feedback, { exact: true }).first().waitFor();
      assert.equal(await page.evaluate(() => window.copied), expected);
    }
    if (process.env.DIAL_TURN_DIFF_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_TURN_DIFF_SCREENSHOT });
    await inspector.getByRole('button', { name: 'Ask Dial about this change' }).click();
    assert.match(await page.locator('textarea[data-prompt]').inputValue(), /Before this turn → now.*local\.json/);
    await inspector.getByRole('button', { name: 'Compare current Git diff' }).press('Enter');
    await inspector.getByText('Git · Untracked file vs. empty file', { exact: true }).waitFor();
    await inspector.getByText('+whole model', { exact: true }).waitFor();
    assert.equal(await inspector.getByText('-old model', { exact: true }).count(), 0);
    const next = inspector.getByRole('button', { name: 'Next hunk' });
    await next.press('ArrowDown');
    assert.equal(await inspector.locator('.hunk-nav [role=status]').innerText(), 'Hunk 2/2');
    assert.match(await inspector.locator('.lines section[aria-current=true]').innerText(), /\+new/);
    await next.press('Enter');
    assert.equal(await inspector.locator('.hunk-nav [role=status]').innerText(), 'Hunk 1/2');
    const tabs = inspector.getByRole('tablist', { name: 'Diff view' });
    const all = tabs.getByRole('tab', { name: 'All' });
    await all.focus();
    for (const [key, name] of [['ArrowLeft', 'Staged'], ['ArrowRight', 'All'], ['End', 'Staged'], ['Home', 'All'], ['ArrowRight', 'Unstaged']]) {
      await page.keyboard.press(key);
      const selected = tabs.getByRole('tab', { selected: true });
      assert.equal(await selected.innerText(), name);
      assert.ok(await selected.evaluate(el => el === document.activeElement));
      assert.equal(await tabs.locator('[tabindex="0"]').count(), 1);
    }
    if (process.env.DIAL_SCOPE_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_SCOPE_SCREENSHOT });
    await page.keyboard.press('Home');
    await page.evaluate(() => { window.partialCheckpoint = true; });
    await pill.click();
    await inspector.getByText('-old model', { exact: true }).waitFor();
    await inspector.getByText('Large diff · partial preview').waitFor({ timeout: 2000 });
    assert.equal(await inspector.getByRole('button', { name: 'Undo change' }).count(), 0);
    if (process.env.DIAL_PARTIAL_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_PARTIAL_SCREENSHOT });
  } finally { await page.close(); }
});

test(`${browserName}: Type runtime follows unique links and compares dated readings within a unit`, async () => {
  const page = await browser.newPage({ viewport: { width: 360, height: 650 }, colorScheme: 'dark', locale:'en-US' });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/type-layout.html');
    const app = page.frameLocator('iframe');
    const fits = async () => assert.ok(await app.locator('html').evaluate(node => node.scrollWidth <= node.clientWidth));
    await app.getByRole('button', {name:'Interview guide'}).waitFor();
    await app.getByRole('heading', {name:'First impressions'}).waitFor();
    await app.getByRole('button', {name:'Read in full'}).waitFor();
    await fits();
    assert.equal(await app.getByRole('button', {name:'Newsletter'}).count(), 0);
    await app.getByRole('button', {name:'Interview guide'}).click();
    await app.getByRole('heading', {name:'Follow-up'}).waitFor();
    await app.getByText('Confirm <contact> preferences.').waitFor();
    await fits();
    await app.getByRole('button', {name:'Interview new members'}).click();
    await app.getByRole('heading', {name:'Interview new members'}).waitFor();
    await app.getByRole('button', {name:'Insights'}).click();
    const audience = app.locator('article').filter({ hasText: 'Audience · people' });
    assert.equal(await audience.locator('strong').textContent(), '120');
    await audience.getByText('From 100 on 2026-03-01 (+20%)').waitFor();
    const rate = app.locator('article').filter({ hasText: 'Conversion rate' });
    assert.equal(await rate.locator('strong').textContent(), '5%');
    await rate.locator('summary').click();
    assert.equal(await rate.locator('tr').count(), 1);
    await fits();
    await app.getByLabel('Filter by Completion').selectOption('Open');
    await app.getByText('0 of 3 complete · 5 total', { exact:true }).waitFor();
    assert.equal(await audience.locator('tr').count(), 1);
  } finally { await page.close(); }
});

test(`${browserName}: Type runtime builds searchable forms and views from fields alone`, async () => {
  const asset = name => readFile(new URL(`../src-tauri/src/types/${name}`, import.meta.url), 'utf8');
  const html = (await asset('layout.html')).replace('<head>', `<head><script>${await asset('runtime.js')}</script>`);
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await openHost(page, '<iframe width="360" height="600" sandbox="allow-scripts allow-forms"></iframe>');
    await page.evaluate(html => {
      const frame = document.querySelector('iframe');
      const type = { name: 'Lunch', icon: '✦', fields: [
        { key: 'name', label: 'Name', kind: 'text' }, { key: 'food', label: 'Ingredients', kind: 'list' },
        { key: 'method', label: 'Method', kind: 'steps' },
      ] };
      const items = [];
      const send = data => frame.contentWindow.postMessage({ dial: 1, ...data }, '*');
      window.openLayout = layout => { frame.srcdoc = html.replace('__DIAL_LAYOUT__', layout); };
      window.addEventListener('message', ({ data }) => {
        if (data.kind === 'call') {
          const { op, args } = data;
          if (op === 'add') items.push({ id: 'a', fields: args.fields, done: false });
          else if (op === 'remove' && args.itemId === 'a') items.pop();
          else if (op === 'update' && args.itemId === 'a') {
            Object.assign(items[0].fields, args.fields);
            if (args.done !== undefined) items[0].done = args.done;
          } else throw new Error(`Unexpected ${op}`);
          send({ kind: 'reply', id: data.id, ok: true });
        }
        if (['ready', 'call'].includes(data.kind)) send({ kind: 'data', type, items });
      });
      window.openLayout('collection');
    }, html);
    const app = page.frameLocator('iframe');
    await app.locator('#add:enabled').click();
    await app.getByLabel('Name', { exact: true }).fill('<b>Toast</b>');
    await app.getByLabel('Ingredients').fill('Bread\nSalt');
    await app.getByLabel('Method').fill('Toast\nSeason');
    await app.locator('#submit').click();
    assert.equal(await app.locator('article h2').textContent(), '<b>Toast</b>');
    await app.getByRole('searchbox').fill('unmatched');
    await app.locator('#empty').waitFor();
    await app.getByRole('searchbox').fill('salt');
    await app.getByText('Edit', { exact: true }).click();
    await app.getByLabel('Name', { exact: true }).fill('Toast');
    await app.locator('#submit').click();
    await app.getByRole('heading', { name: 'Toast', exact: true }).waitFor();
    await page.evaluate(() => window.openLayout('cookbook'));
    await app.getByLabel('Bread').check();
    assert.deepEqual(await app.locator('ol li').allTextContents(), ['Toast', 'Season']);
    await page.evaluate(() => window.openLayout('tracker'));
    await app.getByLabel('Complete Toast').click();
    await app.getByText('1 of 1 complete').waitFor();
    await app.locator('article').getByText('Remove').click();
    await app.locator('#submit').click();
    await app.locator('#empty').waitFor();
    assert.equal(await app.locator('article').count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: Type runtime limits layout and bound images to raster data URLs`, async () => {
  const asset = name => readFile(new URL(`../src-tauri/src/types/${name}`, import.meta.url), 'utf8');
  const html = (await asset('layout.html'))
    .replace('<head>', `<head><script>${await asset('runtime.js')}</script>`)
    .replace('</body>', '<template dial-items><img dial-field="photo"></template></body>');
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await openHost(page, '<iframe sandbox="allow-scripts"></iframe>');
    const valid = ['png', 'jpeg', 'gif', 'webp'].map(mime => `data:image/${mime};base64,AQIDBA==`);
    const invalid = ['javascript:void(0)', 'https://example.invalid/image', 'data:image/svg+xml;base64,AAAA',
      'data:text/html;base64,AAAA', 'data:image/png;base64,AAAA#bad', 'data:image/png;base64,A', [valid[0]]];
    await page.route('**/*', route => route.abort());
    await page.evaluate(({ html, urls }) => {
      const frame = document.querySelector('iframe');
      const images = {};
      const items = urls.map((url, i) => {
        const photo = `${i.toString(16).padStart(32, '0')}.png`;
        images[photo] = url;
        return { id: String(i), fields: { photo } };
      });
      items.push({ id: 'missing', fields: { photo: 'constructor' } });
      const type = { name: 'Images', fields: [{ key: 'photo', label: 'Photo', kind: 'image' }] };
      addEventListener('message', ({ data }) => {
        if (data.kind === 'ready') frame.contentWindow.postMessage({ dial: 1, kind: 'data', type, items, images }, '*');
      });
      frame.srcdoc = html;
    }, { html, urls: [...valid, ...invalid] });
    const app = page.frameLocator('iframe');
    await app.locator('img[dial-field]').first().waitFor({ state: 'attached' });
    const sources = nodes => nodes.map(node => node.getAttribute('src'));
    assert.deepEqual(await app.locator('article img').evaluateAll(sources), valid);
    assert.deepEqual(await app.locator('img[dial-field]').evaluateAll(sources), [...valid, ...Array(invalid.length + 1).fill(null)]);
  } finally { await page.close(); }
});

test(`${browserName}: Type buttons save a row and send only a reviewed request to the same chat`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    const runtime = await readFile(new URL('../src-tauri/src/types/runtime.js', import.meta.url), 'utf8');
    const guide = await readFile(new URL('../src-tauri/src/types/guide.md', import.meta.url), 'utf8');
    const example = guide.split('```html\n')[1].split('```')[0];
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.sidebar').waitFor();
    await page.evaluate(async () => {
      const { openType, applyTypeChange } = await import('/src/savedTypes.ts');
      const { sessionId, workspace } = window.__preview.snap;
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      const sessions = { [workspace.root]: sessionId };
      const item = { id: 'lead', fields: { status: 'New' } };
      window.actionLog = [];
      window.reassign = () => { sessions[workspace.root] = 'other'; };
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'types_get') return { def: { id: 'desk', name: 'Desk', fields: [], sessions: {...sessions} },
          items: [structuredClone(item)], hasApp: true, appVersion: 'v1', assets: '' };
        if (cmd === 'types_update_item') {
          window.actionLog.push([args.itemId, args.patch.fields, args.allowImport]);
          Object.assign(item.fields, args.patch.fields);
          applyTypeChange('desk');
          return item;
        }
        if (cmd === 'send_prompt') {
          window.actionLog.push([args.typeId, args.expectSession.sessionId === sessionId, args.text]);
          return args.text;
        }
        return invoke(cmd, args);
      };
      await openType('desk');
    });
    const frame = page.locator('.type-view .app-frame');
    await frame.evaluate((el, html) => { el.srcdoc = html; }, `<script>${runtime}</script>
      <template dial-items><button dial-set="status" value="Ready">Mark ready</button></template>${example}`);
    const app = frame.contentFrame();
    const mark = app.getByRole('button', { name: 'Mark ready', pressed: false });
    await pointerReaches(page, mark);
    await mark.click();
    await app.getByRole('button', { name: 'Mark ready', pressed: true }).waitFor();
    const request = app.locator('#research');
    const log = () => page.evaluate(() => window.actionLog);
    const row = ['lead', { status: 'Ready' }, false];
    await request.click();
    const prompt = 'Find three new leads with evidence and add them to this Type.';
    assert.equal(await page.locator('#confirmation-message').textContent(), prompt);
    assert.deepEqual(await log(), [row]);
    await page.keyboard.press('Escape');
    await app.getByText('Cancelled').waitFor();
    assert.deepEqual(await log(), [row]);
    const send = page.getByRole('button', { name: 'Send to Dial', exact: true });
    await request.click();
    await send.click();
    await app.getByText('Sent to Type chat').waitFor();
    await request.click();
    await send.waitFor();
    await page.evaluate(() => window.reassign());
    await send.click();
    await app.getByText(/Request not sent/).waitFor();
    assert.deepEqual(await log(), [row, ['desk', true, prompt]]);
  } finally { await page.close(); }
});

test(`${browserName}: Type runtime supports generation, cancellation and reviewed actions without a template`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(6000);
  try {
    const runtime = await readFile(new URL('../src-tauri/src/types/runtime.js', import.meta.url), 'utf8');
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.sidebar').waitFor();
    await page.evaluate(async () => {
      const { openType, typeApi } = await import('/src/savedTypes.ts');
      const { sessionId, workspace } = window.__preview.snap;
      const full = { def: { id: 'desk', name: 'Desk', fields: [], sessions: { [workspace.root]: sessionId } },
        items: [], hasApp: true, appVersion: 'v1', assets: '' };
      window.requests = [];
      typeApi.get = async () => structuredClone(full);
      typeApi.generate = async (prompt, signal, delta) => {
        window.requests.push(prompt);
        delta('Writing a post');
        if (window.requests.length === 1) return new Promise((_, reject) => {
          signal.addEventListener('abort', () => reject(signal.reason), { once: true });
        });
        return 'A draft';
      };
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'send_prompt') { window.requests.push(args.text); return args.text; }
        return invoke(cmd, args);
      };
      await openType('desk');
    });
    const button = name => page.getByRole('button', { name, exact: true });
    const review = page.locator('#confirmation-message');
    const frame = page.locator('.type-view .app-frame');
    await frame.evaluate((el, html) => { el.srcdoc = html; }, `<script>${runtime}</script>
      <input id="title"><button id="generate">Write</button><button id="cancel">Cancel</button>
      <output></output><textarea id="body"></textarea><input id="account">
      <button id="publish">Publish</button><button id="schedule">Schedule</button>
      <script>
        const field = id => document.getElementById(id);
        const result = document.querySelector('output');
        field('generate').onclick = async () => {
          const controller = new AbortController();
          field('cancel').onclick = () => controller.abort();
          try {
            field('body').value = await dial.generate(field('title').value, {
              signal: controller.signal, onDelta: chunk => result.textContent = chunk
            });
            result.textContent = 'Ready';
          } catch (error) { result.textContent = error.name; }
        };
        field('publish').onclick = async () => {
          const sent = await dial.publish({ platform: 'X', account: field('account').value, text: field('body').value });
          result.textContent = sent ? 'Requested' : 'Declined';
        };
        field('schedule').onclick = () => dial.schedule('Review the notes');
      </script>`);
    const app = frame.contentFrame();
    await pointerReaches(page, app.locator('#generate'));
    await app.locator('#title').fill('Release notes');
    await app.locator('#generate').click();
    const prompt = await review.textContent();
    assert.match(prompt, /Release notes/);
    await button('Generate').click();
    await app.getByText('Writing a post').waitFor();
    await app.locator('#cancel').click();
    await app.getByText('AbortError').waitFor();
    await app.locator('#generate').click();
    await button('Generate').click();
    await app.getByText('Ready').waitFor();
    assert.equal(await app.locator('#body').inputValue(), 'A draft');
    await app.locator('#account').fill('@example');
    const post = 'Edited "draft"\nSecond line';
    await app.locator('#body').fill(post);
    await app.locator('#publish').click();
    assert.match(await page.locator('#confirmation-title').textContent(), /X as @example/);
    assert.ok((await review.textContent()).startsWith(post + '\n\n'));
    await page.keyboard.press('Escape');
    await app.getByText('Declined').waitFor();
    assert.deepEqual(await page.evaluate(() => window.requests), [prompt, prompt]);
    await app.locator('#publish').click();
    await button('Request publication').click();
    await app.getByText('Requested').waitFor();
    const requests = await page.evaluate(() => window.requests);
    assert.equal(requests.length, 3);
    assert.match(requests[2], /X post as @example/);
    assert.equal(JSON.parse(requests[2].split('\n\n').at(-1)), post);
    await app.locator('#schedule').click();
    await button('Open editor').click();
    const draft = page.getByRole('form', { name: 'New routine' }).locator('textarea');
    assert.equal(await draft.inputValue(), 'Type desk: Review the notes');
  } finally { await page.close(); }
});

test(`${browserName}: Type runtime binds plain HTML to host data and writes`, async () => {
  const runtime = await readFile(new URL('../src-tauri/src/types/runtime.js', import.meta.url), 'utf8');
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await openHost(page, '<iframe sandbox="allow-scripts allow-forms"></iframe>');
    await page.evaluate(runtime => {
      const frame = document.querySelector('iframe');
      window.calls = [];
      window.snapshot = items => frame.contentWindow.postMessage({ dial: 1, kind: 'data', items, state: { goal: '12' } }, '*');
      window.addEventListener('message', ({ data }) => {
        if (data.kind === 'ready') window.snapshot([{ id: 'a', fields: { title: '<b>Book</b>' }, done: false }]);
        if (data.kind !== 'call') return;
        window.calls.push([data.op, data.args]);
        frame.contentWindow.postMessage({ dial: 1, kind: 'reply', id: data.id, ok: data.op !== 'update' || !data.args.done, error: 'Not saved' }, '*');
      });
      frame.srcdoc = `<script>${runtime}</script><input dial-state=goal>
        <form dial-add><input name=title><button>Add</button></form>
        <template dial-items><article><span dial-field=title></span><input dial-field=title>
        <input type=checkbox dial-done><button dial-remove>Remove</button></article></template>`;
    }, runtime);
    const app = page.frameLocator('iframe');
    assert.equal(await app.locator('article span').textContent(), '<b>Book</b>');
    assert.equal(await app.locator('[dial-state]').inputValue(), '12');
    await app.locator('[dial-state]').fill('15');
    await app.locator('[name=title]').fill('Another');
    await app.locator('form button').click();
    await app.locator('input[name=title]:not([aria-busy])').waitFor();
    await app.locator('input[dial-field]').fill('Revised');
    await app.locator('input[dial-field]').blur();
    await app.locator('[dial-done]').click();
    assert.equal(await app.getByRole('alert').textContent(), 'Not saved');
    assert.equal(await app.locator('[dial-done]').isChecked(), false);
    assert.equal(await app.locator('[name=title]').inputValue(), '');
    await app.locator('[dial-remove]').click();
    await page.waitForFunction(() => window.calls.length >= 5);
    assert.deepEqual(await page.evaluate(() => window.calls), [
      ['setStateKey', { key: 'goal', value: '15' }], ['add', { fields: { title: 'Another' } }],
      ['update', { itemId: 'a', fields: { title: 'Revised' }, done: undefined }],
      ['update', { itemId: 'a', fields: undefined, done: true }], ['remove', { itemId: 'a' }],
    ]);
    await page.evaluate(() => window.snapshot([]));
    await app.locator('article').waitFor({ state: 'detached' });
  } finally { await page.close(); }
});

test(`${browserName}: Type tools apply a starter and keep private originals out of sharing`, async () => {
  const page = await browser.newPage({ viewport: { width: 360, height: 650 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/type-tools.html');
    const button = name => page.getByRole('button', { name, exact: true });
    await button('Templates').focus();
    await page.keyboard.press('Enter');
    await button('Use template').click();
    await button('Sources').click();
    await page.getByText('2 not found literally').waitFor();
    assert.match(await page.locator('pre[tabindex]').textContent(), /Start a pilot\./);
    assert.ok(await page.locator('dialog:open').evaluate(el => el.scrollWidth <= el.clientWidth));
    await page.keyboard.press('Escape');
    await button('Share template').click();
    const schema = await page.getByLabel('Template JSON').inputValue();
    assert.ok(JSON.parse(schema).fields.some(field => field.key === 'title'));
    assert.doesNotMatch(schema, /pilot|example|Launch plan/);
  } finally { await page.close(); }
});

test(`${browserName}: Type runtime measures narrow frames without activating custom or live controls`, async () => {
  const asset = name => readFile(new URL(`../src-tauri/src/types/${name}`, import.meta.url), 'utf8');
  const runtime = await asset('runtime.js');
  const layout = (await asset('layout.html')).replace('__DIAL_LAYOUT__', 'collection');
  const page = await browser.newPage();
  try {
    await openHost(page, '<iframe width="360" height="600" inert sandbox="allow-scripts"></iframe>');
    await page.evaluate(runtime => {
      const frame = document.querySelector('iframe');
      const send = data => frame.contentWindow.postMessage({ dial: 1, ...data }, '*');
      window.snapshot = options => send({ kind: 'data', type: { name: 'Tests', fields: [{ key: 'title', kind: 'text', label: 'Title' }] },
        items: [{ id: 'one', fields: { title: 'First' } }], ...options });
      window.logs = [];
      window.reports = [];
      addEventListener('message', ({ data }) => {
        if (data.kind === 'ready') window.snapshot(window.options);
        if (data.kind === 'log' || data.kind === 'call') window.logs.push(data);
        if (data.kind === 'loaded') window.reports.push(data);
      });
      window.mount = (markup, options) => {
        window.options = options;
        frame.srcdoc = markup.replace('<head>', `<head><script>${runtime}</script>`);
      };
      window.mount(`<!doctype html><html data-layout="collection"><head></head><body>
        <input type="search" tabindex="-1" oninput="dial.remove('one')"><p hidden id="empty"></p>
        <div style="position:absolute;inset:0;width:490px"></div>
        <script>console.warn('Example'); console.error('Error')</script></body></html>`, { revision: 1, preview: true });
    }, runtime);
    const report = async revision => (await page.waitForFunction(revision =>
      window.reports.find(r => r.revision === revision)?.checks, revision, { timeout: 4000 })).jsonValue();
    const custom = await report(1);
    assert.equal(custom.viewport.width, 360);
    assert.deepEqual(custom.console, { errors: 1, warnings: 1 });
    assert.equal(custom.controls, 1);
    assert.match(custom.issues.join('\n'), /overflow/i);
    assert.match(custom.issues.join('\n'), /pointer/i);
    assert.match(custom.issues.join('\n'), /tab order/i);
    assert.ok(await page.evaluate(() => logs.some(log => log.level === 'warn' && /overflow/i.test(log.text))));
    await page.evaluate(() => window.snapshot({ revision: 2, builtIn: true, preview: false }));
    await report(2);
    assert.deepEqual(await page.evaluate(() => logs.filter(log => log.kind === 'call')), []);
    await page.evaluate(layout => window.mount(layout, { revision: 3, builtIn: true, preview: true }), layout);
    const preview = await report(3);
    assert.deepEqual(preview.issues, []);
    assert.match(preview.exercised.join('\n'), /search and restore/);
    const app = page.frameLocator('iframe');
    assert.equal(await app.locator('input[type=search]').inputValue(), '');
    assert.equal(await app.locator('#empty').isVisible(), false);
    assert.equal(await app.getByText('First', { exact: true }).first().isVisible(), true);
    assert.deepEqual(await page.evaluate(() => logs.filter(log => log.kind === 'call')), []);
  } finally { await page.close(); }
});

test(`${browserName}: Type runtime accepts DOM actions, not scripts`, async () => {
  const runtime = await readFile(new URL('../src-tauri/src/types/runtime.js', import.meta.url), 'utf8');
  const page = await browser.newPage();
  try {
    await openHost(page, '<iframe sandbox="allow-scripts"></iframe>');
    const receipts = await page.evaluate(async runtime => {
      const frame = document.querySelector('iframe');
      const next = kind => new Promise(resolve => {
        function receive(event) {
          if (event.source !== frame.contentWindow || event.data.kind !== kind) return;
          window.removeEventListener('message', receive);
          resolve(event.data);
        }
        window.addEventListener('message', receive);
      });
      const ready = next('ready');
      frame.srcdoc = `<script>${runtime}</script><input><button onclick="document.querySelector('p').textContent=document.querySelector('input').value">Copy</button><p>Initial</p>`;
      await ready;
      const send = msg => frame.contentWindow.postMessage({ dial: 1, id: 1, ...msg }, '*');
      const run = async operation => {
        const receipt = next('interaction-result');
        send({ kind: 'interact', operation });
        return receipt;
      };
      send({ kind: 'eval', script: 'document.querySelector("p").textContent="unexpected"' });
      return [await run({ action: 'inspect', selector: 'p' }), await run({ action: 'fill', selector: 'input', value: 'Hello' }),
        await run({ action: 'click', selector: 'button' }), await run({ action: 'inspect', selector: 'p' }),
        await run({ action: 'unsupported', selector: 'p' })];
    }, runtime);
    assert.deepEqual(receipts.map(r => r.ok), [true, true, true, true, false]);
    assert.deepEqual([receipts[0].value.text, receipts[3].value.text], ['Initial', 'Hello']);
    assert.equal(receipts[3].value.checks.controls, 2);
    assert.deepEqual(receipts[3].value.checks.issues, []);
    assert.match(receipts[4].error, /Unknown Type action/);
  } finally { await page.close(); }
});

test(`${browserName}: scheduler service setup shows pending work and releases the switch on failure`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(6000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'scheduler_service_status') return { installed: true, supported: true, detail: 'Registered' };
        if (cmd === 'scheduler_service_set') return new Promise((_, reject) => { window.failService = reject; });
        if (cmd === 'scheduler_status') return { phase: 'stopped', log: [] };
        if (cmd === 'engine_call' && args.method === 'list_schedules') return { schedules: [] };
        if (cmd === 'engine_call' && args.method === 'schedule_status') return { running: false };
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'schedules';
      ui.settingsOpen = true;
    });
    const toggle = page.getByLabel('Keep running after Dial quits', { exact: true });
    await toggle.click();
    await page.getByText('Removing the scheduler service…').waitFor();
    assert.equal(await toggle.isDisabled(), true);
    await page.evaluate(() => window.failService('Permission denied'));
    await page.getByText(/Could not remove the scheduler service: Permission denied/).waitFor();
    assert.equal(await toggle.isEnabled(), true);
  } finally { await page.close(); }
});

test(`${browserName}: combined update stops on engine error and retries the app with unknown size`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(6000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    const failed = await page.evaluate(async () => {
      const { updatesApi } = await import('/src/bridge.ts');
      const { ui } = await import('/src/ui.ts');
      const { updates, checkApp, updateAvailable, installApp } = await import('/src/updates.ts');
      window.downloads = 0;
      updatesApi.checkApp = async () => ({ version: '9.9.9', download: async report => {
        window.downloads++;
        report({ event: 'Started', data: {} });
        report({ event: 'Progress', data: { chunkLength: 2000000 } });
        await new Promise((_, reject) => { window.failTransfer = reject; });
      } });
      updatesApi.updateEngine = async () => { throw new Error('engine offline'); };
      updates.appEnabled = true;
      updates.engine = { state: 'checked', status: { update_available: true, can_update: true } };
      await checkApp();
      await updateAvailable();
      const result = [updates.engineError, window.downloads];
      updates.engine = null;
      ui.settingsTab = 'updates';
      ui.settingsOpen = true;
      void installApp();
      void installApp();
      return result;
    });
    assert.match(failed[0], /engine offline/);
    assert.equal(failed[1], 0);
    const meter = page.locator('progress[aria-label="Dial Desktop update"]').last();
    await meter.waitFor();
    assert.equal(await meter.evaluate(node => node.position), -1);
    assert.equal(await page.evaluate(() => window.downloads), 1);
    await page.getByText(/Downloading.*2 MB/).last().waitFor();
    await page.evaluate(() => window.failTransfer(new Error('network interrupted')));
    await meter.waitFor({ state: 'hidden' });
    await page.getByText(/network interrupted/).last().waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: health setup reviews a batch, skips manual steps, and verifies before success`, async () => {
  const page = await browser.newPage();
  const expected = [['ffmpeg', false], ['whisper-cpp', false], ['ffmpeg', true], ['whisper-cpp', true]];
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const installed = new Set();
      window.setupCalls = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'doctor_report') return { notes: [], capabilities: [
          { id: 'ffmpeg', name: 'FFmpeg', installed: installed.has('ffmpeg'), setupBlocker: '' },
          { id: 'whisper-cpp', name: 'Whisper', installed: installed.has('whisper-cpp'), setupBlocker: '' },
          { id: 'hindsight', name: 'Hindsight', installed: false, setupBlocker: 'Start Docker first.' },
          { id: 'gleam', name: 'Gleam', installed: false, setupBlocker: 'install Gleam from https://gleam.run/getting-started/installing/ and put gleam on PATH' },
          { id: 'texlab', name: 'TexLab', installed: false, setupBlocker: 'texlab publishes no build for this system: run `cargo install --locked --git https://github.com/latex-lsp/texlab --tag v5.26.0 texlab` (needs Rust), then check again' },
          { id: 'vllm', name: 'vLLM', installed: false, supported: false, setupBlocker: 'Not available on this computer: it runs on Linux only.' },
        ] };
        if (cmd === 'doctor_fix') {
          window.setupCalls.push([args.id, args.apply]);
          if (args.apply && (args.id === 'ffmpeg' || window.verifyWhisper)) installed.add(args.id);
          return `${args.apply ? 'Finished' : 'Review'} ${args.id}`;
        }
        if (cmd === 'shell_env_reload') { window.reloads = (window.reloads ?? 0) + 1; return { changed: ['EXAMPLE_API_KEY', 'PATH'], stale: ['OLD_KEY'] }; }
        if (cmd === 'reconnect') { window.reconnects = (window.reconnects ?? 0) + 1; return; }
        if (cmd === 'cli_link_status') return { engine: '/preview/dial', link: '/preview/bin/dial', linked: true, onPath: true };
        if (cmd === 'engine_call' && args.method === 'apply_settings') return { applied: 'live' };
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'health';
      ui.settingsOpen = true;
    });
    await page.getByText('Start Docker first.').waitFor();
    // Every manual step offers something to do: its page, its command, or its text.
    assert.equal(await page.getByRole('button', { name: 'Open instructions for Gleam' }).getAttribute('title'), 'https://gleam.run/getting-started/installing/');
    assert.equal(await page.getByRole('button', { name: 'Copy setup command for TexLab' }).getAttribute('title'), 'cargo install --locked --git https://github.com/latex-lsp/texlab --tag v5.26.0 texlab');
    await page.getByRole('button', { name: 'Copy instructions for Hindsight' }).waitFor();
    await page.getByRole('button', { name: 'Reload', exact: true }).click();
    await page.getByText('Updated EXAMPLE_API_KEY, PATH. This chat now uses it.', { exact: false }).waitFor();
    await page.getByText('Reopen Desktop to drop OLD_KEY.', { exact: false }).waitFor();
    assert.deepEqual(await page.evaluate(() => [window.reloads, window.reconnects]), [1, 1]);
    await page.getByText('3 more need a manual step and are not included.').waitFor();
    await page.getByText('0 of 5 optional capabilities are set up', { exact: false }).waitFor();
    await page.getByText('Not available on this computer (1)').click();
    await page.getByText('it runs on Linux only.', { exact: true }).waitFor();
    assert.equal(await page.locator('.unavailable button').count(), 0);
    await page.getByRole('button', { name: 'Review 2 available setups' }).click();
    const confirm = page.getByRole('button', { name: 'Install 2 capabilities' });
    await confirm.waitFor();
    assert.deepEqual(await page.evaluate(() => window.setupCalls), expected.slice(0, 2));
    await confirm.click();
    await page.getByText("Dial couldn't verify: Whisper.").waitFor();
    assert.equal(await page.getByText('Setup complete.', { exact: false }).count(), 0);
    assert.deepEqual(await page.evaluate(() => window.setupCalls), expected);
    await page.evaluate(() => { window.verifyWhisper = true; });
    await page.getByRole('button', { name: 'Review setup', exact: true }).click();
    await page.getByRole('button', { name: 'Install', exact: true }).click();
    await page.getByText('Setup complete. Dial verified the selected capabilities are ready.').waitFor();
    assert.deepEqual(await page.evaluate(() => window.setupCalls), [...expected, ['whisper-cpp', false], ['whisper-cpp', true]]);
  } finally { await page.close(); }
});

test(`${browserName}: Model library lists compatible routes and downloads suggested embeddings during a turn`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.libraryCalls = [];
      const ready = { state: 'ready' }, probe = { state: 'unverified' }, blocked = { state: 'needs_setup' };
      const row = (label, kind, readiness, sources = ['listing']) => ({ provider: 'fixture', provider_label: 'Fixture', model_id: label, label, kind, role_readiness: readiness, sources });
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'doctor_fix') {
          window.libraryCalls.push([args.id, args.apply]);
          return 'Local embedding installed';
        }
        if (cmd === 'apply_saved_settings') return true;
        if (cmd === 'engine_call' && args.method === 'list_models' && args.params?.inventory) {
          return { inventory_version: 1, models: [
            row('Chat only', 'chat', { embedding: blocked }),
            row('Unknown operation', 'unknown', { embedding: probe }),
            row('Catalog-only embedder', 'embedding', { embedding: probe }, ['catalog']),
            row('Working embedder', 'embedding', { embedding: ready }),
            row('Compatible judge', 'chat', { decision: probe }),
            row('Catalog-only judge', 'chat', { decision: probe }, ['catalog']),
            row('Blocked judge', 'chat', { decision: blocked }),
            row('Vision only', 'chat', { image: probe }),
            row('Working generator', 'image', { image: ready }),
          ] };
        }
        if (cmd === 'engine_call' && ['verify_model_role', 'set_role_model'].includes(args.method)) {
          window.libraryCalls.push([args.method, args.params.model_id]);
          return {};
        }
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'library';
      ui.modelLibrarySection = 'Embedding models';
      ui.settingsOpen = true;
    });
    const library = page.locator('.library');
    await library.getByRole('button', { name: 'Use Working embedder for embeddings' }).waitFor({ timeout: 4000 });
    assert.doesNotMatch(await library.innerText(), /Chat only|Unknown operation|Catalog-only embedder|Needs setup/);
    await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
    assert.ok(await library.getByRole('button', { name: 'Download and use all-minilm' }).isEnabled(), 'embedding download is available during the turn');
    await library.getByRole('button', { name: 'Download and use all-minilm' }).click();
    await page.getByRole('dialog', { name: 'Download and use all-minilm?' }).getByRole('button', { name: 'Download and use', exact: true }).click();
    await library.getByText('Local embedding installed').waitFor({ timeout: 4000 });
    await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsTab = 'roles'; });
    await page.getByRole('button', { name: 'Download & use', exact: true }).click({ timeout: 5000 });
    await page.getByRole('dialog', { name: 'Download and use embeddinggemma?' }).getByRole('button', { name: 'Download and use', exact: true }).click();
    await page.getByText('Local embedding installed').waitFor({ timeout: 4000 });
    await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsTab = 'library'; });
    await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
    await library.getByRole('button', { name: 'Image models', exact: true }).click();
    const images = library.getByRole('combobox', { name: 'Available image model' });
    await images.locator('option').filter({ hasText: 'Working generator' }).waitFor({ state: 'attached' });
    assert.doesNotMatch(await images.innerText(), /Vision only|Needs setup/);
    await library.getByRole('button', { name: 'More', exact: true }).click();
    await library.getByRole('button', { name: 'Decision models', exact: true }).click();
    const judge = library.getByRole('button', { name: 'Use Compatible judge for decisions' });
    await judge.waitFor({ timeout: 4000 });
    assert.doesNotMatch(await library.innerText(), /Catalog-only judge|Blocked judge|Verify for this role/);
    await judge.click();
    await page.waitForFunction(() => window.libraryCalls.some(([method]) => method === 'set_role_model'), null, { timeout: 4000 });
    assert.deepEqual(await page.evaluate(() => window.libraryCalls), [
      ['embeddings:all-minilm', false], ['embeddings:all-minilm', true],
      ['embeddings:embeddinggemma', false], ['embeddings:embeddinggemma', true],
      ['set_role_model', 'Compatible judge'],
    ]);
  } finally { await page.close(); }
});

test(`${browserName}: Model library shares one search with suggestions, available models and Hugging Face`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const preview = window.__preview;
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.hubQueries = [];
      preview.snap = { ...preview.snap, platform: 'windows', appleSilicon: false, models: [
        ...preview.snap.models,
        { provider: 'ollama', modelId: 'smollm2', label: 'SmolLM2 Local', listed: true, local: true },
        { provider: 'ollama', modelId: 'different', label: 'Different Local', listed: true, local: true },
      ] };
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'model_hub_search') {
          window.hubQueries.push(args);
          if (!args.query) throw 'Hub temporarily unavailable';
          return [{ id: 'fixture/SmolLM2-GGUF', downloads: 42, likes: 1 }];
        }
        if (cmd === 'model_hub_files') return [{ path: 'SmolLM2-Q4_K_M.gguf', size: 1100000000 }];
        if (cmd === 'model_download_status') return null;
        if (cmd === 'model_cache_list') return [{ repo: 'fixture/Different-Cache', bytes: 1024, files: [] }];
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'library';
      ui.modelLibrarySection = 'Language models';
      ui.settingsOpen = true;
    });

    const library = page.locator('.library');
    const search = library.getByRole('searchbox', { name: 'Search models' });
    await library.getByRole('button', { name: 'Retry Hugging Face search' }).waitFor();
    assert.equal(await library.locator('input').count(), 1);
    assert.equal(await library.getByRole('radio', { name: 'MLX' }).count(), 0);
    assert.equal(await library.getByRole('button', { name: 'Set up model downloads' }).count(), 0);
    await library.getByText('fixture/Different-Cache', { exact: true }).waitFor();
    const available = library.getByRole('combobox', { name: 'Available chat model' });
    await available.locator('option').filter({ hasText: 'Different Local' }).waitFor({ state: 'attached' });
    await search.fill('smollm2');
    await library.getByText('fixture/SmolLM2-GGUF', { exact: true }).waitFor();
    await available.locator('option').filter({ hasText: 'SmolLM2 Local' }).waitFor({ state: 'attached' });
    assert.doesNotMatch(await available.textContent(), /Different Local/);
    assert.equal(await library.getByText('fixture/Different-Cache', { exact: true }).count(), 0);
    await library.getByRole('button', { name: 'Download SmolLM2 1.7B Instruct (GGUF)' }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.hubQueries), [
      { query: '', format: 'GGUF', sort: 'downloads' },
      { query: 'smollm2', format: 'GGUF', sort: 'downloads' },
    ]);
    assert.ok(await library.evaluate(el => {
      const search = el.querySelector('input');
      const headings = [...el.querySelectorAll('h3')];
      const suggested = headings.find(h => h.textContent.trim().startsWith('Suggested'));
      const hub = headings.find(h => h.textContent.trim() === 'Browse Hugging Face');
      return (search.compareDocumentPosition(suggested) & Node.DOCUMENT_POSITION_FOLLOWING)
        && (suggested.compareDocumentPosition(hub) & Node.DOCUMENT_POSITION_FOLLOWING);
    }));
    await library.getByRole('button', { name: 'Image models', exact: true }).click();
    assert.equal(await search.inputValue(), '');
    await search.fill('not a model');
    await library.getByText('No suggested image models match.').waitFor();
    assert.equal(await library.locator('input').count(), 1);
  } finally { await page.close(); }
});

test(`${browserName}: Image picker shows configured generators immediately and saves without a probe`, async () => {
  const page = await browser.newPage({ viewport: { width: 760, height: 800 } });
  try {
    page.setDefaultTimeout(5000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.topbar').waitFor();
    await page.evaluate(async () => {
      const { ui } = await import('/src/ui.ts');
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.imageCalls = [];
      ipc.invoke = (cmd, args) => {
        if (cmd === 'engine_call' && ['verify_model_role', 'set_role_model'].includes(args.method)) window.imageCalls.push(args.method);
        return invoke(cmd, args);
      };
      ui.settingsTab = 'images';
      ui.settingsOpen = true;
    });
    const picker = page.getByRole('button', { name: 'Image model', exact: true });
    await picker.click();
    const option = page.getByRole('option', { name: 'Illustrator', exact: true });
    await option.waitFor();
    assert.equal(await page.getByRole('option', { name: 'Flux checkpoint' }).count(), 0);
    await option.click();
    await picker.filter({ hasText: 'Illustrator' }).waitFor();
    await page.getByText('Route configured · images').waitFor();
    await page.getByText('Image model status', { exact: true }).click();
    assert.equal(await page.getByRole('button', { name: /Verify .* for the image role|Generate a test image/ }).count(), 0);
    assert.deepEqual(await page.evaluate(() => window.imageCalls), ['set_role_model']);
  } finally { await page.close(); }
});

test(`${browserName}: inference engines browse by format and install independently of model weights`, async () => {
  const page = await browser.newPage({ viewport: { width: 840, height: 780 } });
  page.setDefaultTimeout(7000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const { ui } = await import('/src/ui.ts');
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.runtimeCalls = [];
      let installed = false;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'doctor_report') return { notes: [], capabilities: [
          { id: 'mlx-runtime', installed: true },
          { id: 'muse-inference', installed },
          { id: 'vllm', installed: false, setupBlocker: 'Requires Linux' },
        ] };
        if (cmd === 'runtime_setup') {
          window.runtimeCalls.push(args.runtime);
          if (window.runtimeCalls.length === 1) return new Promise(resolve => { window.stopSetup = resolve; });
          if (window.runtimeCalls.length === 2) throw new Error('Setup interrupted');
          installed = true;
          return true;
        }
        // The first request finds nothing to stop; the second ends the setup.
        if (cmd === 'setup_cancel') {
          window.cancelled = [...(window.cancelled ?? []), args.id];
          if (window.cancelled.length === 1) return false;
          setTimeout(() => window.stopSetup(false), 300);
          return true;
        }
        return invoke(cmd, args);
      };
      ui.settingsTab = 'library';
      ui.settingsOpen = true;
    });
    const library = page.locator('.library');
    await library.getByRole('button', { name: 'More', exact: true }).click();
    await library.getByRole('button', { name: 'Inference engines', exact: true }).click();
    const search = library.getByRole('searchbox', { name: 'Search inference engines' });
    await library.getByText('Installed', { exact: true }).waitFor();
    await library.getByText('Requires Linux').waitFor();
    assert.equal(await library.getByRole('button', { name: 'Download vLLM', exact: true }).count(), 0);
    assert.ok(await library.evaluate(el => el.scrollWidth <= el.clientWidth));
    await search.fill('gguf');
    await library.getByRole('button', { name: 'Download llama.cpp' }).waitFor();
    assert.equal(await library.getByText('Muse Inference', { exact: true }).count(), 0);
    await search.fill('unknown-engine');
    await library.getByText(/No matching engines/).waitFor();
    await search.fill('Muse');
    const download = library.getByRole('button', { name: 'Download Muse Inference' });
    await search.press(browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab');
    assert.ok(await download.evaluate(el => el === document.activeElement));
    await download.press('Enter');
    const cancel = library.getByRole('button', { name: 'Stop Muse Inference setup' });
    await cancel.click();
    await page.getByText("This step can't be stopped right now.").waitFor();
    await cancel.click();
    await library.getByRole('status').filter({ hasText: 'Stopping Muse Inference…' }).waitFor();
    assert.ok(await cancel.isDisabled());
    await library.getByText(/setup stopped/).waitFor();
    assert.equal(await cancel.count(), 0);
    assert.deepEqual(await page.evaluate(() => window.cancelled), ['muse-inference', 'muse-inference']);
    await download.click();
    await library.getByRole('alert').filter({ hasText: 'Setup interrupted' }).waitFor();
    await download.click();
    await library.getByText('Installed', { exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.runtimeCalls), Array(3).fill('muse-inference'));
    assert.equal(await download.count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: Model library asks separately for Muse Inference and Glimmer before refreshing models`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const { ui } = await import('/src/ui.ts');
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.museCalls = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'runtime_setup') {
          window.museCalls.push(args.runtime);
          return args.runtime !== window.declineSetup;
        }
        if (cmd === 'discover_models' && args?.force && window.museCalls.length) window.museCalls.push(cmd);
        return invoke(cmd, args);
      };
      ui.settingsTab = 'library';
      ui.modelLibrarySection = 'Language models';
      ui.settingsOpen = true;
    });
    const library = page.locator('.library');
    const search = library.getByRole('searchbox', { name: 'Search models' });
    const download = library.getByRole('button', { name: 'Download Muse Glimmer 1.5' });
    await search.fill('unrelated');
    assert.equal(await download.count(), 0);
    await search.fill('glimmer');
    for (const [decline, notice, calls] of [
      ['muse-inference', /setup stopped/, ['muse-inference']],
      ['muse-glimmer', /download stopped/, ['muse-inference', 'muse-glimmer']],
      [null, /Glimmer is installed/, ['muse-inference', 'muse-glimmer', 'discover_models']],
    ]) {
      await page.evaluate(id => { window.declineSetup = id; window.museCalls = []; }, decline);
      await download.press('Enter');
      await library.getByRole('status').filter({ hasText: notice }).waitFor();
      assert.deepEqual(await page.evaluate(() => window.museCalls), calls);
    }
  } finally { await page.close(); }
});

test(`${browserName}: Model library downloads and assigns only a usable local image checkpoint`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    const repo = 'stabilityai/sdxl-turbo';
    await page.evaluate(async (repo) => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.imageCalls = [];
      let status = null;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'runtime_setup') { window.imageCalls.push(args.runtime); return true; }
        if (cmd === 'model_cache_list') return [];
        if (cmd === 'model_download_start') {
          window.imageCalls.push(args.repo);
          status = window.completeImmediately
            ? { repo, completed: true, running: false, message: 'Download complete.' }
            : { repo: args.repo, running: true, message: 'Downloading checkpoint' };
          return status;
        }
        if (cmd === 'model_download_status') return status;
        if (cmd === 'model_download_cancel') {
          status = { repo, running: false, retryable: true, message: 'Cancelled.' };
          return status;
        }
        if (cmd === 'apply_saved_settings') return true;
        if (cmd === 'engine_call' && args.method === 'list_models' && args.params?.inventory) {
          return { inventory_version: 1, models: window.finishImage ? [{
            provider: 'mlx', model_id: '/fixture/checkpoint', label: repo, kind: 'image', sources: ['local'],
            role_readiness: { image: { state: 'unverified' } },
          }] : [] };
        }
        if (cmd === 'engine_call' && args.method === 'verify_model_role') {
          window.imageCalls.push(args.method);
          return { role: 'image', readiness: { state: 'ready' } };
        }
        if (cmd === 'engine_call' && args.method === 'set_role_model') {
          window.imageCalls.push([args.params.role, args.params.model_id]);
          return {};
        }
        return invoke(cmd, args);
      };
      window.completeImageDownload = () => {
        window.finishImage = true;
        status = { repo, completed: true, running: false, message: 'Download complete.' };
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'library';
      ui.modelLibrarySection = 'Image models';
      ui.settingsOpen = true;
    }, repo);

    const library = page.locator('.library');
    assert.equal(await library.getByRole('button', { name: 'Set up model downloads' }).count(), 0);
    const download = library.getByRole('button', { name: `Download and use ${repo}` });
    const confirmation = page.getByRole('dialog', { name: 'Download model?' });
    await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
    assert.ok(await download.isEnabled(), 'image download is available during the turn');
    await download.click();
    await confirmation.getByRole('button', { name: 'Cancel' }).click();
    assert.deepEqual(await page.evaluate(() => window.imageCalls), []);
    await download.click();
    await confirmation.getByRole('button', { name: 'Download' }).click();
    await library.getByRole('button', { name: 'Stop download' }).click();
    await library.getByText('Cancelled.', { exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.imageCalls), [repo]);
    await page.evaluate(() => { window.completeImmediately = true; window.__preview.patch({ turnRunning: false }); });
    await download.click();
    await confirmation.getByRole('button', { name: 'Download' }).click();
    await library.getByRole('alert').filter({ hasText: 'checkpoint is not usable' }).waitFor({ timeout: 5000 });
    assert.deepEqual(await page.evaluate(() => window.imageCalls), [repo, repo, 'sd-cpp']);

    await page.evaluate(() => { window.completeImmediately = false; });
    await download.click();
    await confirmation.getByRole('button', { name: 'Download' }).click();
    await library.getByText('Downloading checkpoint', { exact: true }).waitFor();
    await library.getByRole('button', { name: 'More', exact: true }).click();
    await library.getByRole('button', { name: 'Image models', exact: true }).click();
    await page.evaluate(() => window.completeImageDownload());
    await library.getByText('Download complete.', { exact: true }).waitFor();
    assert.ok(await download.isEnabled());
    assert.deepEqual(await page.evaluate(() => window.imageCalls), [repo, repo, 'sd-cpp', repo]);

    await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
    await download.click();
    await confirmation.getByRole('button', { name: 'Download' }).click();
    await library.getByText('Downloading checkpoint', { exact: true }).waitFor();
    await page.evaluate(() => window.completeImageDownload());
    await library.getByText(/Downloaded\. Waiting for this turn to finish/).waitFor();
    assert.deepEqual(await page.evaluate(() => window.imageCalls), [repo, repo, 'sd-cpp', repo, repo]);
    await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
    await library.getByText(`${repo} is now assigned to the image role.`).waitFor({ timeout: 5000 });
    assert.deepEqual(await page.evaluate(() => window.imageCalls), [repo, repo, 'sd-cpp', repo, repo, 'sd-cpp', ['image', '/fixture/checkpoint']]);
  } finally { await page.close(); }
});

test(`${browserName}: Health uses an existing model server only after the engine accepts it`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.useCalls = [];
    let chosen = null;
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'doctor_report') return { notes: [], capabilities: [
        { id: 'gopls', name: 'Go language server', installed: false, setupBlocker: '' },
        { id: 'llama-cpp', name: 'llama.cpp', installed: !!chosen, path: chosen, setupBlocker: '', takesExecutable: true, chosenExecutable: chosen },
      ] };
      if (cmd === 'plugin:dialog|open') return window.pick;
      if (cmd === 'use_executable') {
        window.useCalls.push([args.id, args.path]);
        if (args.path === '/bad') throw '/bad did not answer as llama.cpp';
        chosen = args.path;
        return chosen ? `llama.cpp now uses ${chosen}.` : 'llama.cpp is no longer set to an executable.';
      }
      if (cmd === 'cli_link_status') return { engine: '/preview/dial', link: '/preview/bin/dial', linked: true, onPath: true };
      return invoke(cmd, args);
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'health';
    ui.settingsOpen = true;
  });
  const choose = page.getByRole('button', { name: 'Choose an existing llama.cpp executable' });
  await choose.waitFor();
  assert.equal(await page.getByRole('button', { name: /existing Go language server/ }).count(), 0);
  await page.evaluate(() => { window.pick = null; });
  await choose.click();
  await page.waitForFunction(() => !document.body.innerText.includes('Checking…'));
  assert.deepEqual(await page.evaluate(() => window.useCalls), []);
  await page.evaluate(() => { window.pick = '/bad'; });
  await choose.click();
  await page.getByRole('alert').filter({ hasText: '/bad did not answer as llama.cpp' }).waitFor();
  await page.evaluate(() => { window.pick = '/my/llama-server'; });
  await choose.click();
  await page.getByText('llama.cpp now uses /my/llama-server.').waitFor();
  await page.getByRole('button', { name: 'Stop using the chosen llama.cpp executable' }).click();
  await choose.waitFor();
  assert.deepEqual(await page.evaluate(() => window.useCalls), [['llama-cpp', '/bad'], ['llama-cpp', '/my/llama-server'], ['llama-cpp', null]]);
});

test(`${browserName}: Health shows one next step for each project debugger`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.fixCalls = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'doctor_report') return { notes: [], capabilities: [
        { id: 'dlv', name: 'Delve (dlv)', installed: false, setupBlocker: '' },
      ], debuggers: [
        { adapter: 'dlv', fileTypes: ['.go'], installed: false, setupId: 'dlv', fix: 'Set up dlv in a terminal' },
        { adapter: 'php-debug-adapter', fileTypes: ['.php'], installed: false, setupId: null, fix: 'Install `php-debug-adapter` and put it on PATH' },
        { adapter: 'debugpy', fileTypes: ['.py'], installed: true, setupId: null, fix: '' },
      ] };
      if (cmd === 'doctor_fix') { window.fixCalls.push([args.id, args.apply]); return 'Would install dlv'; }
      return invoke(cmd, args);
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'health';
    ui.settingsOpen = true;
  });
  await page.getByText('Debuggers for this project', { exact: true }).waitFor();
  await page.getByText('Install `php-debug-adapter` and put it on PATH').waitFor();
  assert.equal(await page.getByText('Set up dlv in a terminal').count(), 0, 'the review button replaces the command');
  assert.equal(await page.getByRole('button', { name: /Review setup for the/ }).count(), 1);
  await page.getByRole('button', { name: 'Review setup for the dlv debugger' }).click();
  await page.getByText('Would install dlv').waitFor();
  assert.deepEqual(await page.evaluate(() => window.fixCalls), [['dlv', false]], 'nothing installs before confirmation');
});

test(`${browserName}: installing the Desktop engine offers the terminal command once`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.linkCalls = [];
    const shell = { profile: '~/.zshrc', line: 'export PATH="$HOME/.local/bin:$PATH"', present: false };
    window.link = { engine: '/preview/dial', link: '/preview/bin/dial', linked: false, managed: false, onPath: false, other: null, blocked: false, shell };
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'cli_link_status') return window.link;
      if (cmd === 'cli_link_set') { window.linkCalls.push(cmd); return window.link = { ...window.link, linked: true, managed: true }; }
      if (cmd === 'cli_path_add') { window.linkCalls.push(cmd); return window.link = { ...window.link, shell: { ...shell, present: true } }; }
      return invoke(cmd, args);
    };
    window.offer = () => import('/src/terminalCommand.ts').then(m => m.offerTerminalCommand());
  });
  const dialog = page.getByRole('dialog', { name: 'Use dial in your terminal too?' });
  await page.evaluate(() => { void window.offer(); });
  await dialog.getByText('export PATH=', { exact: false }).waitFor();
  await dialog.getByRole('button', { name: 'Not now' }).click();
  await dialog.waitFor({ state: 'detached' });
  assert.deepEqual(await page.evaluate(() => window.linkCalls), []);
  await page.evaluate(() => { void window.offer(); });
  await dialog.getByRole('button', { name: 'Add command' }).click();
  await page.getByText('Added. Open a new terminal to use dial.').waitFor();
  assert.deepEqual(await page.evaluate(() => window.linkCalls), ['cli_link_set', 'cli_path_add']);
  // Already added, or another dial owns the name: nothing to ask.
  await page.evaluate(() => window.offer());
  await page.evaluate(() => { window.link = { ...window.link, linked: false, managed: false, other: '/usr/local/bin/dial' }; return window.offer(); });
  assert.equal(await dialog.count(), 0);
});

test(`${browserName}: Kokoro setup downloads and selects in one click, only reporting verified success`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.kokoroCalls = [];
      let installed = false;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'doctor_report') return { notes: [], capabilities: [
          { id: 'kokoro', name: 'Kokoro-82M local voice', installed, setupBlocker: '' },
        ] };
        if (cmd === 'doctor_fix') {
          window.kokoroCalls.push([args.id, args.apply]);
          if (!window.kokoroRetry) throw new Error('Download checksum mismatch');
          installed = true;
          return 'Kokoro selected';
        }
        if (cmd === 'cli_link_status') return { engine: '/preview/dial', link: '/preview/bin/dial', linked: true, onPath: true };
        if (cmd === 'engine_call' && args.method === 'apply_settings') return { applied: 'live' };
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'health';
      ui.settingsOpen = true;
    });
    const download = page.getByRole('button', { name: 'Download and use', exact: true });
    await download.click();
    await page.getByRole('alert').filter({ hasText: 'Download checksum mismatch' }).waitFor();
    assert.equal(await page.getByText('Kokoro selected.', { exact: false }).count(), 0);
    await page.evaluate(() => { window.kokoroRetry = true; });
    await download.click();
    await page.getByText('Kokoro selected. Try Read aloud', { exact: false }).waitFor();
    await page.getByRole('button', { name: 'Use Kokoro', exact: true }).click();
    await page.getByText('Kokoro selected. Try Read aloud', { exact: false }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.kokoroCalls), Array.from({ length: 3 }, () => ['kokoro', true]));
  } finally { await page.close(); }
});

test(`${browserName}: Piper voice setup in Health retries an offline download and reloads only after verification`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async (options) => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.piperCalls = [];
      window.isTauri = true; // Exercise the native progress-channel branch with the preview IPC.
      let ready = false;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'doctor_report') return { notes: [], capabilities: [
          { id: 'kokoro', name: 'Kokoro-82M local voice', installed: false, setupBlocker: '' },
        ] };
        if (cmd === 'voice_setup') {
          window.piperCalls.push([args.kind, args.choice ?? null]);
          if (args.choice === 'piper:ryan') await new Promise((resolve, reject) => {
            window.piperProgress = value => args.progress.onmessage(value);
            window.finishPiper = (success) => {
              if (success) { ready = true; resolve(); }
              else reject('Could not download the Piper voice. Check your internet connection and try again.');
            };
          });
          return ready ? { ready, options: options.map(o => o.id === 'piper:ryan' ? { ...o, selected: true, installed: true } : o) }
            : { ready, problem: 'Piper needs a voice.', options };
        }
        if (cmd === 'engine_call' && args.method === 'apply_settings') {
          window.piperCalls.push(['apply_settings']);
          return { applied: 'live' };
        }
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'health';
      ui.settingsOpen = true;
    }, piperModels);
    const dialog = page.getByRole('dialog', { name: 'Settings' });
    const picker = dialog.getByRole('combobox', { name: 'Piper voice' });
    const download = picker.locator('..').getByRole('button', { name: 'Download and use', exact: true });
    await dialog.getByText('Piper needs a voice.', { exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.piperCalls), [['speaker', null]]);
    await picker.selectOption({ label: 'Ryan' });
    await download.click();
    await dialog.getByText('Downloading and verifying the Piper voice…', { exact: true }).waitFor();
    assert.equal(await picker.isDisabled(), true);
    assert.equal(await dialog.getByRole('button', { name: 'Downloading…', exact: true }).isDisabled(), true);
    const bar = dialog.getByRole('progressbar', { name: 'Piper setup' });
    assert.equal(await bar.evaluate(el => el.position), -1);
    await page.evaluate(() => window.piperProgress({ done: 15, total: 60 }));
    assert.equal(await bar.evaluate(el => el.position), 0.25);
    await page.evaluate(() => window.piperProgress(null));
    assert.equal(await bar.evaluate(el => el.position), -1);
    await page.evaluate(() => window.finishPiper(false));
    await dialog.getByRole('alert').filter({ hasText: 'Check your internet connection' }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.piperCalls), [['speaker', null], ['speaker', 'piper:ryan'], ['speaker', null]]);
    await picker.locator('..').getByRole('button', { name: 'Retry' }).click();
    await page.evaluate(() => window.finishPiper(true));
    await page.getByText('Piper voice is ready.', { exact: true }).waitFor();
    await picker.waitFor();
    assert.equal(await picker.inputValue(), 'piper:ryan');
    assert.equal(await bar.count(), 0);
    assert.deepEqual(await page.evaluate(() => window.piperCalls), [
      ['speaker', null], ['speaker', 'piper:ryan'], ['speaker', null], ['speaker', 'piper:ryan'], ['apply_settings'], ['speaker', null],
    ]);
  } finally { await page.close(); }
});

test(`${browserName}: model picker exposes session overrides and route setup by keyboard`, async t => {
  const page = await browser.newPage({ viewport: { width: 430, height: 740 }, reducedMotion: 'reduce' });
  t.after(() => page.close());
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  const trigger = page.locator('.picker .trigger');
  await trigger.waitFor();
  await page.evaluate(() => {
    const route = { provider: 'fixture', modelId: 'shared', label: 'Shared' };
    window.__preview.patch({
      model: { ...route, thinking: 'medium', defaultThinking: 'medium', thinkingSettable: true, levels: ['low', 'medium'] },
      context: { tokens: 200, window: 4096, loadedWindow: 4096, requestedWindow: 8192 },
      models: [
        { ...route, listed: true, roleReadiness: { chat: { state: 'unverified' } } },
        { ...route, provider: 'other', listed: true, roleReadiness: { chat: { state: 'needs_setup', detail: 'Connect this account' } } },
      ],
    });
  });
  await trigger.press('Enter');
  const dialog = page.locator('dialog.menu');
  await dialog.locator('summary').press('Enter');
  assert.match(await dialog.locator('details').innerText(), /medium · Chat override/);
  assert.match(await dialog.locator('details').innerText(), /loaded.*requested/s);
  assert.equal(await dialog.getByRole('button', { name: 'medium', exact: true, pressed: true }).count(), 1);
  await dialog.getByRole('button', { name: /Shared.*Unverified/ }).focus();
  await dialog.getByRole('button', { name: /Shared.*Needs setup/ }).focus();
  assert.ok(await dialog.getByText('Connect this account', { exact: false }).isVisible());
  assert.ok(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight));
  if (process.env.DIAL_MODEL_PICKER_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_MODEL_PICKER_SCREENSHOT, animations: 'disabled' });
});

test(`${browserName}: model picker sorts newest across providers and keeps filters`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const trigger = page.locator('.picker .trigger');
    await trigger.waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.modelDiscoveries = [];
      ipc.invoke = (cmd, args) => {
        if (cmd === 'discover_models') window.modelDiscoveries.push(!!args?.force);
        return invoke(cmd, args);
      };
      const row = (provider, modelId, label, createdAt) => ({ provider, modelId, label, createdAt, listed: true });
      window.__preview.patch({ models: [
        { ...row('anthropic', 'older', 'Older model', 1_700_000_000), roleReadiness: { chat: { state: 'ready', evidence: 'declared' } } },
        row('openai', 'unknown', 'Undated model'),
        { ...row('openai', 'newer', 'Newer model', 1_800_000_000), roleReadiness: { chat: { state: 'ready', evidence: 'probe' } } },
      ] });
    });
    await trigger.click();
    const dialog = page.getByRole('dialog', { name: 'Choose a model' });
    const sort = dialog.getByRole('combobox', { name: 'Sort models' });
    const names = () => dialog.locator('.model-line .name').allTextContents();
    assert.equal(await sort.inputValue(), 'grouped');
    await dialog.getByRole('button', { name: /Older model.*Chat declared · not verified/ }).waitFor();
    await dialog.getByRole('button', { name: /Newer model.*Verified chat/ }).waitFor();
    await dialog.getByRole('button', { name: 'Reload the model list' }).click();
    assert.deepEqual(await page.evaluate(() => window.modelDiscoveries), [true], 'only explicit refresh requests discovery when the list is populated');
    await sort.selectOption('newest');
    assert.deepEqual(await names(), ['Newer model', 'Older model', 'Undated model']);
    const openai = dialog.getByRole('group', { name: 'Show models from' }).getByRole('button', { name: /^OpenAI/ });
    await openai.click();
    assert.deepEqual(await names(), ['Newer model', 'Undated model']);
    await openai.click();
    assert.equal((await names()).length, 3, 'a second click shows every provider again');
    await openai.click();
    await dialog.getByRole('textbox', { name: 'Search models' }).fill('undated');
    assert.deepEqual(await names(), ['Undated model']);
    await sort.selectOption('grouped');
    assert.deepEqual(await names(), ['Undated model']);
    await dialog.getByRole('button', { name: 'Get models…' }).press('Enter');
    await page.getByRole('navigation', { name: 'Settings pages' }).waitFor();
    await page.getByRole('navigation', { name: 'Models & providers pages' }).getByRole('button', { name: 'Local models', exact: true }).and(page.locator('[aria-current="page"]')).waitFor({ timeout: 3000 });
  } finally { await page.close(); }
});

test(`${browserName}: model picker filters by provider in one click and keeps its size`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const trigger = page.locator('.picker .trigger');
    await trigger.waitFor();
    await page.evaluate(() => window.__preview.patch({ models: ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'zeta'].map(p =>
      ({ provider: `${p}-host`, modelId: `${p}-model`, label: `Model ${p}`, listed: true, ...(p === 'zeta' ? { roleReadiness: { chat: { state: 'ready', evidence: 'probe' } } } : {}) })) }));
    await trigger.click();
    const from = page.getByRole('dialog', { name: 'Choose a model' }).getByRole('group', { name: 'Show models from' });
    const hosts = from.getByRole('button', { name: /-host/ });
    assert.equal(await hosts.count(), 8, 'every provider is one click away');
    assert.match(await hosts.first().innerText(), /zeta/, 'a verified provider is not hidden by the alphabet');
    const size = () => page.getByRole('dialog', { name: 'Choose a model' }).evaluate(e => e.offsetHeight);
    const before = await size();
    await from.getByRole('button', { name: /^g-host/ }).press('Enter');
    assert.deepEqual(await page.locator('.model-line .name').allTextContents(), ['Model g']);
    await from.getByRole('button', { name: /^g-host/, pressed: true }).waitFor();
    assert.equal(await size(), before, 'filtering does not resize the window');
  } finally { await page.close(); }
});

test(`${browserName}: model picker Voice tab changes speech without changing the model`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const trigger = page.locator('.picker .trigger');
    await trigger.waitFor();
    const model = await trigger.innerText();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.pickerVoiceCalls = [];
      ipc.invoke = (cmd, args) => {
        if (cmd === 'voice_setup') window.pickerVoiceCalls.push(args.choice ?? null);
        if (cmd === 'write_setting' || cmd === 'set_model' || cmd === 'set_thinking') {
          window.pickerVoiceCalls.push([cmd, args.scope, args.write?.key, args.write?.value]);
        }
        return invoke(cmd, args);
      };
    });
    await trigger.click();
    const dialog = page.locator('dialog.menu');
    const search = dialog.getByRole('textbox', { name: 'Search models' });
    await search.waitFor();
    const voice = dialog.getByRole('button', { name: 'Voice', exact: true });
    await voice.click();
    assert.equal(await voice.getAttribute('aria-pressed'), 'true');
    assert.equal(await search.count(), 0);
    await dialog.getByRole('radio', { name: 'Piper', exact: true }).click();
    const picker = dialog.getByRole('combobox', { name: 'Piper voice' });
    const download = dialog.getByRole('button', { name: 'Download and use' });
    await picker.selectOption({ label: 'Cori' });
    const beforeDownload = [['write_setting', 'project', 'voice.tts.backend', 'piper'], null];
    assert.deepEqual(await page.evaluate(() => window.pickerVoiceCalls), beforeDownload);
    await download.press('Enter');
    await dialog.getByText('Piper needs a program and voice.', { exact: true }).waitFor({ state: 'hidden' });
    await picker.waitFor();
    assert.deepEqual(await page.evaluate(() => window.pickerVoiceCalls), [...beforeDownload, 'piper:cori', null]);
    await dialog.getByRole('button', { name: 'Model', exact: true }).click();
    await search.waitFor();
    assert.equal(await search.evaluate(el => el === document.activeElement), true);
    await search.press('Escape');
    assert.equal(await trigger.innerText(), model);
  } finally { await page.close(); }
});

test(`${browserName}: Voice settings offers explicit Piper downloads and allows switching a ready voice`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.voiceChecks = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'voice_setup') window.voiceChecks.push([args.kind, args.choice ?? null]);
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'engine:Voice';
      ui.settingsOpen = true;
    });
    const dialog = page.getByRole('dialog', { name: 'Settings' });
    const piper = dialog.getByRole('radio', { name: 'Piper', exact: true });
    await piper.waitFor();
    const picker = dialog.getByRole('combobox', { name: 'Piper voice' });
    const download = dialog.getByRole('button', { name: 'Download and use', exact: true });
    assert.equal(await picker.count(), 0);
    await piper.click();
    await picker.waitFor();
    assert.deepEqual(await picker.locator('option:enabled').evaluateAll(opts => opts.map(o => ({ id: o.value, label: o.label }))), piperModels);
    assert.equal(await download.isDisabled(), true);
    await picker.selectOption({ label: 'Jarvis' });
    assert.deepEqual(await page.evaluate(() => window.voiceChecks), [['speaker', null]]);
    await download.click();
    await dialog.getByText('Piper needs a program and voice.', { exact: true }).waitFor({ state: 'hidden' });
    await picker.waitFor();
    assert.equal(await picker.inputValue(), 'piper:jarvis');
    assert.equal(await download.count(), 0);
    await picker.selectOption({ label: 'Mei' });
    await download.click();
    await picker.waitFor();
    assert.deepEqual(await page.evaluate(() => window.voiceChecks), [
      ['speaker', null], ['speaker', 'piper:jarvis'], ['speaker', null], ['speaker', 'piper:mei'], ['speaker', null],
    ]);
    assert.equal(await picker.inputValue(), 'piper:mei');
    await picker.selectOption({ label: 'Jarvis · Installed' });
    assert.equal(await download.count(), 0);
    await dialog.getByText('Selected: Mei', { exact: true }).waitFor();
    await dialog.getByRole('button', { name: 'Use voice', exact: true }).click();
    await dialog.getByText('Selected: Jarvis', { exact: true }).waitFor();
    await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsOpen = false; });
    await picker.waitFor({ state: 'hidden' });
    await page.evaluate(async () => {
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'engine:Voice';
      ui.settingsOpen = true;
    });
    assert.equal(await picker.inputValue(), 'piper:jarvis');
    assert.equal(await download.count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: Voice settings has microphone sliders and a test that never starts by itself`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.micCalls = [];
      window.savedMic = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'engine_call' && args.method === 'mic_test') {
          window.micCalls.push(args.params.action);
          if (window.micProblem) return { listening: false, source: null, level: null, threshold: null, speech: false, problem: window.micProblem };
        }
        if (cmd === 'write_setting') window.savedMic.push([args.write.key, args.write.value]);
        return invoke(cmd, args);
      };
    });
    const dialog = page.getByRole('dialog', { name: 'Settings' });
    const open = async () => {
      await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
      await openSettingsPage(dialog, 'Voice');
    };
    await open();
    const sensitivity = dialog.getByRole('slider', { name: /Input sensitivity/ });
    await dialog.getByRole('slider', { name: /Input volume/ }).waitFor();
    await sensitivity.focus();
    await page.keyboard.press('ArrowRight');
    await page.waitForFunction(() => window.savedMic.some(([key, value]) => key === 'voice.stt.input_sensitivity' && value === 55));
    await dialog.getByRole('switch', { name: /Noise suppression/ }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.micCalls), [], 'opening settings leaves the microphone closed');

    await dialog.getByRole('button', { name: 'Test microphone' }).click();
    await dialog.getByText('Speech detected', { exact: true }).waitFor();
    await dialog.getByRole('meter', { name: 'Microphone test level' }).waitFor();
    if (process.env.DIAL_UI_SHOTS) {
      await dialog.getByRole('button', { name: 'Stop test' }).scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${process.env.DIAL_UI_SHOTS}/mic-test.png` });
      await sensitivity.scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${process.env.DIAL_UI_SHOTS}/mic-settings.png` });
    }
    await dialog.getByRole('button', { name: 'Stop test' }).click();
    await page.waitForFunction(() => window.micCalls.at(-1) === 'stop');

    await dialog.getByRole('button', { name: 'Test microphone' }).click();
    await dialog.getByText('Speech detected', { exact: true }).waitFor();
    await dialog.getByRole('button', { name: 'Close settings' }).click();
    await page.waitForFunction(() => window.micCalls.at(-1) === 'stop');

    await page.evaluate(() => { window.micProblem = 'no microphone was found'; });
    await open();
    await dialog.getByRole('button', { name: 'Test microphone' }).click();
    await dialog.getByRole('alert').getByText('no microphone was found').waitFor();
    await dialog.getByRole('button', { name: 'Test microphone' }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Piper speech failure opens Voice settings for models and keeps program-only repair`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.piperChoices = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'voice_setup') {
          window.piperChoices.push(args.choice ?? null);
          if (!args.choice) return window.piperReport;
          await new Promise(resolve => { window.finishPiper = resolve; });
          return { ready: true, options: [] };
        }
        if (cmd === 'engine_call' && args.method === 'apply_settings') return { applied: 'live' };
        return invoke(cmd, args);
      };
    });
    const emit = (problem, report) => page.evaluate(({ problem, report }) => {
      window.piperReport = { ready: false, ...report };
      window.__preview.emit('toast', `Voice: ${problem}`);
    }, { problem, report });
    const toasts = page.locator('.toasts');
    const customProblem = 'Piper’s configured program is unavailable. Restore it or reset the program to Piper.';
    await emit('Piper is not installed.', { problem: customProblem, options: [] });
    await toasts.getByText(customProblem, { exact: true }).waitFor();
    assert.equal(await toasts.getByRole('button', { name: 'Set up Piper', exact: true }).count(), 0);

    const missingVoice = 'Piper needs a voice.';
    await emit(missingVoice, { problem: missingVoice, options: piperModels });
    await toasts.getByRole('button', { name: 'Choose a Piper voice', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: 'Settings' });
    await dialog.getByRole('heading', { name: 'Voice', exact: true }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.piperChoices), [null, null]);
    await dialog.getByRole('button', { name: 'Close settings' }).click();

    const missingProgram = 'Piper is not installed.';
    await emit(missingProgram, { problem: missingProgram, options: [{ id: 'piper', label: 'Set up Piper' }] });
    await toasts.getByRole('button', { name: 'Set up Piper', exact: true }).click();
    const progress = toasts.getByText('Installing and testing Piper…', { exact: true });
    await progress.waitFor();
    await page.evaluate(() => window.finishPiper());
    await toasts.getByText('Piper voice is ready.', { exact: true }).waitFor();
    await progress.waitFor({ state: 'hidden' });
    assert.deepEqual(await page.evaluate(() => window.piperChoices), [null, null, null, 'piper']);
  } finally { await page.close(); }
});

for (const [name, path, expected] of [
  ['providerScenarios', '/dev/ui-preview.html?state=idle', 7],
  ['sessionScenarios', '/dev/ui-preview.html?state=idle', 9],
  ['questionScenarios', '/dev/ui-preview.html?state=question', 3],
  ['companionScenarios', '/companion.html', 5],
  ['checkpointScenarios', '/dev/ui-preview.html?state=idle', 7],
  ['permissionScenarios', '/dev/ui-preview.html?state=idle', 2],
  ['toolProgressScenarios', '/dev/ui-preview.html?state=session', 1],
  ['toolOutcomeScenarios', '/dev/ui-preview.html?state=session', 1],
]) {
  test(`${browserName}: ${name}`, { timeout: 60_000 }, async t => {
    // Chat actions are not a scroll test; the preview's initial animated scroll closes menus.
    const page = await browser.newPage({ viewport: { width: 1280, height: 900 },
      ...(name === 'sessionScenarios' ? { reducedMotion: 'reduce' } : {}) });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    try {
      const response = await page.goto(origin + path);
      assert.ok(response?.ok(), `Could not open preview: ${response?.status()}`);
      if (path !== '/companion.html') {
        await page.waitForFunction(() => window.__preview?.snap?.workspace && document.querySelector('#app')?.childElementCount, { }, { timeout: 15_000 });
      }
      const results = await page.evaluate(async name => (await import('/dev/ui-regressions.js'))[name](), name);
      for (const result of results) t.diagnostic(result);
      assert.equal(new Set(results).size, expected, 'Unexpected number of completed scenarios');
      assert.deepEqual(errors, []);
    } finally {
      await page.close();
    }
  });
}

test(`${browserName}: saved roles and presets show before a slow model list, and saving one doesn't wait for it`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals;
    const invoke = ipc.invoke.bind(ipc);
    const save = (key, value) => invoke('engine_call', { method: 'set_setting', params: { key, value, scope: 'global' } });
    const saved = { provider: 'anthropic', model: 'claude-sonnet-4-5' };
    await save('model_roles.small', saved);
    await save('model_roles.embedding', { provider: 'fixture', model: 'saved-embedder' });
    window.pendingLists = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'engine_call' && args.method === 'list_models' && args.params?.inventory && !args.params.purpose)
        await new Promise(resolve => window.pendingLists.push(resolve));
      const reply = await invoke(cmd, args);
      if (cmd === 'engine_call' && args.method === 'get_settings' && !args.params?.key)
        reply.settings.push(...Object.entries(saved).map(([field, value]) => ({ key: `model_presets.everyday.main.${field}`, value, redacted: false })));
      return reply;
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'roles';
    ui.settingsOpen = true;
  });
  const settings = page.getByRole('dialog', { name: 'Settings' });
  const small = settings.getByRole('button', { name: 'Small model', exact: true });
  await small.getByText('Claude Sonnet 4.5').waitFor();
  await settings.getByText('everyday', { exact: true }).waitFor();
  await settings.getByRole('button', { name: 'Loading models…' }).waitFor();
  assert.ok(await small.isDisabled(), 'choices wait for the model list');
  assert.doesNotMatch(await settings.innerText(), /not listed|No compatible/, 'an unfinished list is not evidence of a missing model');

  await page.evaluate(() => window.pendingLists.splice(0).forEach(resolve => resolve()));
  await settings.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
  await small.click();
  await settings.getByRole('option', { name: 'Unassigned', exact: true }).click();
  await small.getByText('Unassigned').waitFor();
  await page.waitForFunction(() => window.pendingLists.length > 0);
  await page.waitForFunction(() => !document.querySelector('[aria-label="Small model"]').disabled);
  await page.evaluate(() => window.pendingLists.splice(0).forEach(resolve => resolve()));
  await settings.getByRole('button', { name: 'Refresh', exact: true }).waitFor();
});

test(`${browserName}: Companion settings reuse role settings, link to voice settings and open project memory`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const settings = page.getByRole('dialog', { name: 'Settings' });
    const open = async () => {
      await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
      await openSettingsPage(settings, 'Companion');
    };
    await open();
    for (const [name, role] of [['Companion model', 'companion'], ['Task model', 'task']]) {
      const picker = settings.getByRole('button', { name, exact: true });
      await picker.getByText('Main model (fallback)').waitFor();
      await picker.click();
      const menu = page.getByRole('dialog', { name: 'Choose a model' });
      await menu.getByRole('textbox', { name: 'Search models' }).fill('Claude Sonnet');
      await menu.getByRole('button', { name: /Claude Sonnet 4.5.*Anthropic/ }).click();
      await picker.getByText('Claude Sonnet 4.5').waitFor();
      const assignment = await page.evaluate(key => window.__dialDevInternals.invoke('engine_call', { method: 'get_settings', params: { key } }), `model_roles.${role}`);
      assert.deepEqual(assignment.value, { provider: 'anthropic', model: 'claude-sonnet-4-5' });
      await picker.click();
      await menu.getByRole('button', { name: 'Main model (fallback)' }).click();
      await picker.getByText('Main model (fallback)').waitFor();
    }

    // Live voice moved to the Voice page; Companion links to it.
    await settings.getByRole('button', { name: 'Voice settings', exact: true }).click();
    await settings.getByRole('heading', { name: 'Voice', exact: true }).waitFor();
    await settings.getByRole('radio', { name: 'This project', exact: true }).click();
    const talkOver = settings.getByRole('switch', { name: 'Talk over replies' });
    assert.equal(await talkOver.getAttribute('aria-checked'), 'true');
    await talkOver.press('Space');
    await page.waitForFunction(() => window.__preview.snap.settingsPage.settings.some(
      s => s.key === 'voice.live.barge_in' && s.value === false && s.source === 'project'));
    const guidance = 'Keep it short.\nRead units aloud.';
    const instructions = settings.getByRole('textbox', { name: 'Live voice instructions' });
    await instructions.fill(guidance);
    await instructions.press('Tab');
    await page.waitForFunction(value => window.__preview.snap.settingsPage.settings.some(
      s => s.key === 'voice.live.instructions' && s.value === value && s.source === 'project'), guidance);

    for (let i = 0; i < 2; i++) {
      // Back from Voice to Companion first; later rounds reopen Settings, which also works when
      // Companion Memory is already active.
      if (i) await open();
      else await openSettingsPage(settings, 'Companion');
      await settings.getByRole('button', { name: 'Open Companion Memory' }).press('Enter');
      await page.getByRole('heading', { name: 'Project memory' }).waitFor();
      const memory = page.getByRole('group', { name: 'Companion panels' }).getByRole('button', { name: /^Memory/ });
      await page.waitForFunction(() => document.activeElement?.id === 'companion-pill-memory');
      assert.equal(await memory.getAttribute('aria-expanded'), 'true');
      await settings.waitFor({ state: 'hidden' });
    }
  } finally { await page.close(); }
});

test(`${browserName}: Workers animate Running only while actively running`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.workerStatusFixture = 'running';
      ipc.invoke = (cmd, args) => cmd === 'watch_workers' ? Promise.resolve([
        { id: 'task-1', watchToken: 'one', name: 'Test writer', status: window.workerStatusFixture, phase: 'editing' },
        { id: 'task-2', watchToken: 'two', name: 'Docs pass', status: 'done' },
        { id: 'task-3', watchToken: 'three', name: 'Follow-up', status: 'running', waiting_for_outputs: true },
        { id: 'task-4', watchToken: 'four', name: 'Review', status: 'running', health: 'stalled', steps: 2, tools: 1 },
      ]) : invoke(cmd, args);
    });
    const panels = page.getByRole('button', { name: 'Plan and changes', exact: true });
    if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
    await page.getByRole('button', { name: 'More panels', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Work', exact: true }).press('Enter');
    await page.getByRole('button', { name: 'Workers', exact: true }).press('Enter');
    const roster = page.getByRole('region', { name: 'Chat workers' });
    const row = roster.getByRole('button', { name: /Test writer/ });
    const working = roster.getByText('Running', { exact: true });
    await row.getByText('Running', { exact: true }).waitFor({ timeout: 3000 });
    assert.equal(await working.filter({ visible: true }).count(), 1);
    assert.equal(await roster.getByRole('button', { name: /Docs pass/ }).getByText('Done', { exact: true }).isVisible(), true);
    assert.equal(await roster.getByRole('button', { name: /Follow-up/ }).getByText('Queued', { exact: true }).isVisible(), true);
    assert.notEqual(await working.evaluate(el => getComputedStyle(el).animationName), 'none');
    await page.emulateMedia({ reducedMotion: 'reduce' });
    assert.equal(await working.evaluate(el => getComputedStyle(el).animationName), 'none');
    await row.click();
    await roster.locator('.detail').getByText('Running', { exact: true }).waitFor({ timeout: 3000 });
    await page.evaluate(() => { window.workerStatusFixture = 'done'; });
    await roster.getByRole('button', { name: 'Refresh workers' }).click();
    await roster.locator('.detail').getByText('Done', { exact: true }).waitFor();
    await roster.getByRole('button', { name: 'All workers' }).click();
    await row.getByText('Done', { exact: true }).waitFor();
    assert.equal(await working.count(), 0);
    await roster.getByRole('button', { name: 'Attention 1' }).press('Enter');
    assert.equal(await row.count(), 0);
    const review = roster.getByRole('button', { name: /Review.*Stalled/ });
    await review.press('Enter');
    await roster.getByText('2 steps · 1 tool call', { exact: true }).filter({ visible: true }).waitFor();
    await roster.getByRole('button', { name: 'Draft a check-in' }).press('Enter');
    const draft = roster.getByRole('textbox', { name: 'Message worker' });
    assert.ok(await draft.inputValue());
    assert.ok(await draft.evaluate(el => el === document.activeElement && !el.disabled));
    await roster.getByRole('button', { name: 'All workers' }).press('Enter');
    assert.ok(await review.evaluate(el => el === document.activeElement));
  } finally { await page.close(); }
});

test(`${browserName}: a new turn does not start with the last turn's finished plan`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.sidebar').waitFor();
    const card = page.locator('.scroller .stages');
    const set = (fields) => page.evaluate((f) => { window.__preview.snap = { ...window.__preview.snap, ...f }; }, fields);
    const user = { kind: 'user', text: 'Next request', images: 0 };
    const finished = [{ text: 'Old step one', status: 'completed' }, { text: 'Old step two', status: 'completed' }];
    // The last turn ended with every step done; the engine keeps that list.
    await set({ turnRunning: false, plan: finished, entries: [user] });
    await set({ turnRunning: true, entries: [user, { kind: 'assistant', text: '', reasoning: 'Thinking', streaming: true, abandoned: false }] });
    await page.waitForTimeout(150);
    assert.equal(await card.count(), 0, 'the finished plan from the last turn is not shown as this turn\'s plan');
    // A plan this turn makes shows, and stays shown as it is checked off.
    await set({ plan: [{ text: 'New step', status: 'in_progress' }] });
    await card.getByText('New step').waitFor();
    await set({ plan: [{ text: 'New step', status: 'completed' }] });
    await card.locator('[data-s=done]', { hasText: 'New step' }).waitFor();
    // An unfinished plan carried into the next turn keeps showing.
    await set({ turnRunning: false });
    await set({ plan: [{ text: 'Carry on', status: 'completed' }, { text: 'Still open', status: 'pending' }] });
    await set({ turnRunning: true });
    await card.getByText('Still open').waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: calls Dial batched are joined by one green line`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.sidebar').waitFor();
    await page.evaluate(() => {
      const tool = (key, batch) => ({
        kind: 'tool', key, activity: 'read', target: `src/${key}.rs`, outcome: null, check: false, state: 'succeeded',
        label: 'read', progress: null, input: null, output: null, facts: [], changedPaths: [], images: [], batch,
      });
      window.__preview.snap = {
        ...window.__preview.snap,
        turnRunning: false,
        entries: [
          { kind: 'user', text: 'Look around', images: 0 },
          tool('a', 1), tool('b', 1), tool('c', 2), tool('d', 3), tool('e', 3), tool('f', 3),
          { kind: 'assistant', text: 'Done.', reasoning: '', streaming: false, abandoned: false },
        ],
      };
    });
    await page.locator('.k-work .work-line').click();
    const run = page.locator('.k-work .run').last();
    await run.locator('.routine').click();
    const calls = run.locator('.call');
    await calls.nth(5).waitFor();
    const shape = await calls.evaluateAll(rows => rows.map(row => [row.classList.contains('batched'), row.classList.contains('batch-link')]));
    assert.deepEqual(shape, [[true, true], [true, false], [false, false], [true, true], [true, true], [true, false]]);
    const line = await calls.nth(0).evaluate(row => {
      const style = getComputedStyle(row, '::before');
      const dots = [row, row.nextElementSibling].map(r => r.querySelector('.dot').getBoundingClientRect());
      const box = row.getBoundingClientRect();
      const top = box.top + parseFloat(style.top), left = box.left + parseFloat(style.left) + parseFloat(style.width) / 2;
      return {
        color: style.backgroundColor,
        fromDot: Math.abs(top - (dots[0].top + dots[0].height / 2)),
        toDot: Math.abs(top + parseFloat(style.height) - (dots[1].top + dots[1].height / 2)),
        centered: Math.abs(left - (dots[0].left + dots[0].width / 2)),
      };
    });
    assert.notEqual(line.color, 'rgba(0, 0, 0, 0)');
    assert.ok(line.fromDot <= 1.5 && line.toDot <= 1.5 && line.centered <= 1.5, JSON.stringify(line));
  } finally { await page.close(); }
});

test(`${browserName}: sidebar Companion row renames, creates and deletes chats`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const sidebar = page.locator('.sidebar');
    const companion = sidebar.locator('.collab-session');
    const header = page.locator('.topbar');
    await companion.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Rename…', exact: true }).click();
    const name = page.getByRole('textbox', { name: 'Companion chat name' });
    await name.fill('Project notes');
    await name.press('Enter');
    await companion.getByText('Project notes', { exact: true }).waitFor();
    assert.equal(await companion.getAttribute('aria-current'), null, 'rename does not open Companion');
    assert.equal(await header.getByRole('button', { name: 'New Companion chat' }).count(), 0);

    await sidebar.getByRole('button', { name: 'New Companion chat', exact: true }).click();
    const picker = header.getByRole('button', { name: 'Switch Companion chats: Companion chat 2' });
    await picker.waitFor();
    await companion.getByText('Companion chat 2', { exact: true }).waitFor();
    assert.equal(await companion.getAttribute('aria-current'), 'true');

    await companion.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Delete…', exact: true }).click();
    await page.getByRole('button', { name: 'Delete', exact: true }).click();
    await header.getByRole('button', { name: 'Switch Companion chats: Project notes' }).waitFor();
    await companion.getByText('Project notes', { exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: sidebar Companion switcher opens another chat from a regular chat`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=companion');
    const sidebar = page.locator('.sidebar');
    const header = page.locator('.topbar');
    await header.getByRole('button', { name: 'Switch Companion chats: Companion chat', exact: true }).waitFor();
    await sidebar.locator('.session:not(.collab-session)').first().click();
    assert.equal(await sidebar.locator('.collab-session').getAttribute('aria-current'), null);
    const switcher = sidebar.getByRole('button', { name: 'Switch Companion chats: Companion chat', exact: true });
    await switcher.press('ArrowDown');
    const menu = page.getByRole('menu', { name: 'Companion chats' });
    await menu.getByRole('menuitemradio', { name: 'Companion chat', checked: true, exact: true }).waitFor();
    assert.equal(await menu.getByRole('menuitem').count(), 0, 'the sidebar picker only switches chats');
    await menu.getByRole('menuitemradio', { name: 'Project notes', checked: false, exact: true }).click();
    await menu.waitFor({ state: 'hidden' });
    await header.getByRole('button', { name: 'Switch Companion chats: Project notes', exact: true }).waitFor();
    const row = sidebar.getByRole('button', { name: 'Project notes', exact: true });
    assert.equal(await row.getAttribute('aria-current'), 'true');
  } finally { await page.close(); }
});

test(`${browserName}: Companion creation reuses a deleted number without changing surviving titles`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const sidebar = page.locator('.sidebar');
    const row = sidebar.locator('.collab-session');
    const create = sidebar.getByRole('button', { name: 'New Companion chat', exact: true });
    await create.click();
    await row.getByText('Companion chat 2', { exact: true }).waitFor();
    await create.click();
    await row.getByText('Companion chat 3', { exact: true }).waitFor();
    const picker = page.locator('.topbar').getByRole('button', { name: 'Switch Companion chats: Companion chat 3', exact: true });
    await picker.click();
    const menu = page.getByRole('menu', { name: 'Companion chats' });
    await menu.getByRole('menuitemradio', { name: 'Companion chat 2', exact: true }).click({ button: 'right' });
    await menu.getByRole('menuitem', { name: 'Delete…', exact: true }).click();
    await page.getByRole('dialog', { name: 'Delete Companion chat?' }).getByRole('button', { name: 'Delete', exact: true }).click();
    await create.click();
    await row.getByText('Companion chat 2', { exact: true }).waitFor();
    const selected = page.locator('.topbar').getByRole('button', { name: 'Switch Companion chats: Companion chat 2', exact: true });
    await selected.click();
    assert.deepEqual(await menu.getByRole('menuitemradio').allTextContents(), ['Companion chat', 'Companion chat 3', 'Companion chat 2']);
    await menu.getByRole('menuitemradio', { name: 'Companion chat 2', checked: true, exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Companion chat shows how many of its sessions are working`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const sidebar = page.locator('.sidebar');
    const companion = sidebar.locator('.collab-session');
    await companion.waitFor();
    assert.equal(await companion.getByText(/Running/).count(), 0);
    await page.evaluate(() => {
      const preview = window.__preview;
      const collab = preview.snap.collabSessionId ?? 'preview-collab';
      const base = preview.snap.sessions[0];
      const extra = [
        { ...base, id: collab, title: 'Companion chat', selected: false, running: true, waiting: false },
        { ...base, id: 'companion-a', title: 'Research', selected: false, running: true, waiting: false },
        { ...base, id: 'companion-b', title: 'Delegated', selected: false, running: true, waiting: false },
        { ...base, id: 'companion-c', title: 'Idle', selected: false, running: false, waiting: false },
        { ...base, id: 'elsewhere', title: 'Unrelated working chat', selected: false, running: true, waiting: false },
      ];
      preview.patch({
        collabSessionId: collab,
        collabSessions: ['companion-a', 'companion-b', 'companion-c'],
        sessions: [...preview.snap.sessions.filter(s => s.id !== collab), ...extra],
      });
    });
    await companion.getByText('Running · 3', { exact: true }).waitFor();
    assert.equal(await companion.getAttribute('aria-label'), 'Companion chat, Running · 3');
    await page.evaluate(() => {
      const preview = window.__preview;
      preview.patch({ sessions: preview.snap.sessions.map(s => ({ ...s, running: false })) });
    });
    await companion.getByText(/Running/).waitFor({ state: 'detached' });
  } finally { await page.close(); }
});

test(`${browserName}: Identities and Types open from the sidebar foot, one at a time`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const sidebar = page.locator('.sidebar');
    const foot = name => sidebar.locator('.rail-foot').getByRole('button', { name, exact: true });
    const region = name => sidebar.getByRole('region', { name, exact: true });
    await foot('Types').waitFor();
    for (const name of ['Identities', 'Types']) assert.equal(await region(name).count(), 0, `${name} starts closed`);
    await foot('Types').press('Enter');
    await region('Types').waitFor();
    assert.equal(await foot('Types').getAttribute('aria-expanded'), 'true');
    await foot('Identities').press('Enter');
    await region('Identities').waitFor();
    assert.equal(await region('Types').count(), 0);
    assert.equal(await foot('Types').getAttribute('aria-expanded'), 'false');
    await foot('Identities').press('Enter');
    assert.equal(await region('Identities').count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: Settings sidebar sections stay hidden on reload and can be restored`, async () => {
  const page = await browser.newPage();
  const url = origin + '/dev/ui-preview.html?state=idle';
  const sidebar = page.locator('.sidebar');
  const settings = page.getByRole('dialog', { name: 'Settings' });
  const nav = settings.getByRole('navigation', { name: 'Settings pages' });
  const open = () => sidebar.getByRole('button', { name: 'Settings', exact: true }).click();
  const close = () => settings.getByRole('button', { name: 'Close settings' }).click();
  const targets = [
    ['Companion', 'Companion chat', sidebar.getByRole('button', { name: 'Companion chat', exact: true })],
    ['Types', 'Types', sidebar.getByRole('button', { name: 'Types', exact: true })],
    ['Identities', 'Identities', sidebar.getByRole('button', { name: 'Identities', exact: true })],
  ];
  const choose = async (tab, name, checked) => {
    await openSettingsPage(settings, tab);
    return settings.getByRole('switch', { name: `Show ${name} in sidebar`, checked });
  };
  try {
    await page.goto(url);
    for (const [, , row] of targets) await row.waitFor();
    await open();
    const labels = nav.locator('.nav-label');
    await labels.first().waitFor();
    assert.deepEqual((await labels.allTextContents()).map(t => t.trim()), ['Set up', 'Preferences', 'Safety', 'Features', 'Advanced']);
    for (const label of await labels.all()) assert.equal(await label.getAttribute('aria-expanded'), String(await label.textContent().then(t => t.trim() !== 'Advanced')));
    await labels.first().press('Enter');
    assert.equal(await labels.first().getAttribute('aria-expanded'), 'false');
    await labels.first().press('Enter');
    assert.equal(await labels.first().getAttribute('aria-expanded'), 'true');
    for (const [tab, name, row] of targets) {
      await (await choose(tab, name, true)).press('Space');
      await close();
      assert.equal(await row.count(), 0, `${name} should be removed from the sidebar`);
      await open();
    }
    await page.reload();
    await sidebar.getByRole('button', { name: 'New chat', exact: true }).first().waitFor();
    for (const [, , row] of targets) assert.equal(await row.count(), 0);
    await open();
    for (const [tab, name, row] of targets) {
      await (await choose(tab, name, false)).click();
      await close();
      await row.waitFor();
      await open();
    }
  } finally { await page.close(); }
});

test(`${browserName}: Providers explains Antigravity CLI setup even with no subscription accounts`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    await openSettingsPage(settings, 'Models & providers');
    await settings.getByText('Antigravity CLI', { exact: true }).waitFor({ timeout: 4000 });
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const outcomes = [[], [{ id: 'antigravity-cli', state: 'unavailable', detail: 'Not signed in: run agy once in a terminal to sign in' }],
        [{ id: 'antigravity-cli', state: 'reachable', models: 2 }]];
      ipc.invoke = (command, args) => {
        if (command === 'engine_call' && args.method === 'list_models' && args.params?.provider === 'antigravity-cli' && args.params?.refresh) {
          return Promise.resolve({ models: [], checked: { provider_status: outcomes.shift() } });
        }
        return invoke(command, args);
      };
    });
    const cli = settings.getByRole('region', { name: 'Other ways to connect' });
    await cli.getByText('Antigravity CLI', { exact: true }).waitFor();
    assert.equal(await cli.getByRole('button', { name: 'Sign in', exact: true }).count(), 0);
    const check = cli.getByRole('button', { name: 'Check CLI' });
    for (const result of ['The engine did not report Antigravity CLI', 'Not signed in: run agy once', 'Connected · 2 models']) {
      await check.click();
      await cli.getByText(result, { exact: false }).waitFor({ timeout: 4000 });
    }
  } finally { await page.close(); }
});

test(`${browserName}: Copy diagnostics adds the engine report and still copies when the engine cannot answer`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.copied = [];
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {
      write: async ([item]) => { window.copied.push(await (await item.getType('text/plain')).text()); },
    } });
    ipc.invoke = async (command, args) => {
      if (command === 'engine_call' && args.method === 'diagnostic_report') {
        if (window.reportFails) throw new Error('unknown RPC method');
        await new Promise(resolve => { window.finishReport = resolve; });
        return { text: 'Provider: fixture' };
      }
      return invoke(command, args);
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'updates';
    ui.settingsOpen = true;
  });
  const settings = page.locator('section.settings');
  const copy = settings.getByRole('button', { name: 'Copy diagnostics', exact: true });
  await copy.click();
  assert.equal(await settings.getByRole('button', { name: 'Copying…', exact: true }).isDisabled(), true);
  await page.waitForFunction(() => !!window.finishReport);
  await page.evaluate(() => window.finishReport());
  await copy.waitFor();
  await page.evaluate(() => { window.reportFails = true; });
  await copy.click();
  await page.waitForFunction(() => window.copied.length === 2);
  const [full, fallback] = await page.evaluate(() => window.copied);
  assert.match(full, /^Dial Desktop [\s\S]*\n\nProvider: fixture$/);
  assert.match(fallback, /^Dial Desktop [\s\S]*Engine report unavailable: update the Dial engine/);
});

test(`${browserName}: settings import lists accounts to connect and programs missing here`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.__preview.settingsFile = { input: JSON.stringify({
      format: 'dial-settings', version: 1,
      settings: { 'lsp.gopls.program': '/gone/gopls', 'lsp.zls.program': '/here/zls' },
      accounts: [{ id: 'fixture', name: 'Fixture' }, { id: 'api-key:other', name: 'Other' }],
    }) };
    ipc.invoke = async (command, args) => {
      if (command === 'provider_setup_open') return 7;
      if (command === 'provider_setup_call') return { providers: [{ provider: 'fixture', name: 'Fixture', signed_in: true }], key_providers: [], endpoint_keys: [] };
      if (command === 'settings_missing_programs') return args.paths.filter(path => path.startsWith('/gone/'));
      return invoke(command, args);
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'transfer';
    ui.settingsOpen = true;
  });
  const settings = page.locator('section.settings');
  const button = name => settings.getByRole('button', { name, exact: true });
  await button('Export…').click();
  await settings.getByText(/^Exported /).waitFor();
  const exported = await page.evaluate(() => JSON.parse(window.__preview.settingsFile.output));
  assert.deepEqual(exported.accounts, [{ id: 'fixture', name: 'Fixture' }]);

  await button('Import…').click();
  await settings.getByText('Program not found on this computer: /gone/gopls', { exact: true }).waitFor();
  assert.equal(await settings.getByText(/not found on this computer/).count(), 1);
  // Only the account that is not connected here is listed.
  await settings.getByText(/^Other\. Credentials are never/).waitFor();
  await button('Open Providers').click();
  await settings.getByRole('heading', { name: 'Providers & accounts' }).first().waitFor();
});

test(`${browserName}: Providers offers the next step after sign-in and after switching accounts`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    let signedIn = false, active = 'a';
    window.nextCalls = [];
    const row = (modelId, label) => ({ provider: 'fixture', modelId, label, listed: true, contextWindow: null, reasoning: false });
    window.setModels = rows => window.__preview.patch({ models: rows.map(([id, label]) => row(id, label)) });
    ipc.invoke = async (command, args) => {
      if (command === 'provider_setup_open') return 7;
      if (command === 'provider_setup_call') {
        if (args.method === 'login') { signedIn = true; return {}; }
        if (args.method === 'logout') { window.nextCalls.push(['logout']); signedIn = false; return {}; }
        return { providers: [{ provider: 'fixture', name: 'Fixture', signed_in: signedIn }], key_providers: [], endpoint_keys: [] };
      }
      if (command === 'auth_accounts') {
        if (args.action === 'select') active = args.key;
        return ['a', 'b'].map(key => ({ key, detail: `${key}@example.com`, active: key === active }));
      }
      if (command === 'set_model') { window.nextCalls.push([command, args.provider, args.modelId]); return true; }
      if (command === 'reconnect') { window.nextCalls.push([command]); return true; }
      return invoke(command, args);
    };
    window.setModels([['one', 'Fixture One']]);
  });
  const settings = page.locator('section.settings');
  const open = () => page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'providers';
    ui.settingsOpen = true;
  });
  const button = name => settings.getByRole('button', { name, exact: true });
  await open();
  await button('Sign in to Fixture').click();
  await button('Use Fixture One').click();
  await settings.waitFor({ state: 'detached' });
  assert.deepEqual(await page.evaluate(() => window.nextCalls), [['set_model', 'fixture', 'one']]);

  // With several models, none is singled out.
  await page.evaluate(() => window.setModels([['one', 'Fixture One'], ['two', 'Fixture Two']]));
  await open();
  assert.equal(await button('Sign out').count(), 0, 'a connected provider keeps its controls under Manage');
  await button('Manage Fixture account').click();
  await button('Sign out').click();
  const signOut = page.getByRole('dialog', { name: 'Sign out of Dial?' });
  await signOut.getByRole('button', { name: 'Cancel' }).click();
  assert.deepEqual(await page.evaluate(() => window.nextCalls), [['set_model', 'fixture', 'one']]);
  await button('Sign out').click();
  await signOut.getByRole('button', { name: 'Sign out', exact: true }).click();
  await settings.getByText('Signed out.').waitFor();
  assert.equal(await button('Choose a model').count(), 0);
  await button('Sign in to Fixture').click();
  await button('Choose a model').waitFor();
  assert.equal(await settings.getByRole('button', { name: /^Use Fixture/ }).count(), 0);

  await button('Use this account').click();
  await button('Reconnect now').click();
  await settings.getByText('This chat reconnected with the account you chose.').waitFor();
  assert.equal(await button('Reconnect now').count(), 0);
  assert.deepEqual(await page.evaluate(() => window.nextCalls.at(-1)), ['reconnect']);
});

test(`${browserName}: Home leads to one provider list where a key is saved in place`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc), saved = new Set();
    const names = ['Anthropic', 'OpenAI', 'Groq', 'Mistral', 'DeepSeek', 'Together', 'Venice', 'Zed'];
    let output, finish;
    window.answers = [];
    ipc.invoke = async (command, args) => {
      if (command === 'provider_setup_open') { output = args.output; return 7; }
      if (command !== 'provider_setup_call') return invoke(command, args);
      const { method, params } = args;
      if (method === 'auth_providers') return { providers: [{ provider: 'openai', name: 'ChatGPT subscription', signed_in: false }],
        key_providers: names.map(name => ({ provider: `api-key:${name.toLowerCase()}`, name, key_saved: saved.has(name.toLowerCase()), can_remove: true })), endpoint_keys: [] };
      if (method === 'get_settings') return { key: 'providers', value: {} };
      if (method === 'login') {
        output.onmessage({ event: 'auth_prompt', provider: params.provider, prompt_id: 'p1', message: 'Paste the key', allow_empty: false, secret: true });
        return new Promise(resolve => { finish = () => { saved.add(params.provider.slice('api-key:'.length)); resolve({}); }; });
      }
      if (method === 'auth_code') { window.answers.push(params.code); finish(); return {}; }
      throw `unexpected ${method}`;
    };
    window.__preview.patch({ workspace: null, sessionId: null, settingsPage: null });
    (await import('/src/ui.ts')).ui.settingsOpen = true;
  });
  const settings = page.locator('section.settings');
  const button = name => settings.getByRole('button', { name, exact: true });
  await button('Connect a model: AI model').click();
  // One entry per provider, offering only what it supports.
  await button('Sign in to OpenAI').waitFor();
  assert.equal(await button('Add key for OpenAI').count(), 1);
  assert.equal(await button('Sign in to Anthropic').count(), 0);
  assert.equal(await button('Add key for Zed').count(), 0, 'the long tail waits for a search');
  await button('Show all 8 providers').press('Enter');
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute('aria-label')), 'Add key for Venice', 'focus continues at the first revealed row');
  await settings.getByLabel('Search providers').fill('groq');
  assert.equal(await settings.getByRole('button', { name: /^Add key for/ }).count(), 1);
  await button('Add key for Groq').press('Enter');
  const key = settings.getByLabel('Paste the key');
  assert.equal(await key.getAttribute('type'), 'password');
  await key.fill('fixture');
  await button('Save key').click();
  await settings.getByText(/^\S.* key saved\./).waitFor();
  await button('Remove key').waitFor();
  assert.deepEqual(await page.evaluate(() => window.answers), ['fixture']);
  await settings.getByRole('navigation', { name: 'Settings pages' }).getByRole('button', { name: 'Home', exact: true }).click();
  await settings.getByText(/^Connected: Groq\./).waitFor();
});

test(`${browserName}: Providers adds, tests and removes a custom endpoint without a project`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    const tables = {}, saved = new Set();
    let output, finishLogin;
    window.setup = { calls: [], old: false };
    ipc.invoke = async (command, args) => {
      if (command === 'provider_setup_open') { if (args.tools) return 8; output = args.output; return 7; }
      if (command !== 'provider_setup_call') return invoke(command, args);
      const { method, params } = args;
      // The default model is covered on its own; one is chosen here.
      if (args.id === 8) return { key: params.key, value: params.key === 'model' ? 'chosen' : 'lab' };
      if (method === 'auth_providers') return { providers: [], key_providers: [],
        endpoint_keys: Object.keys(tables).map(id => ({ provider: `api-key:${id}`, name: id, key_saved: saved.has(id), can_remove: true })) };
      window.setup.calls.push([method, params]);
      if (method === 'login') {
        output.onmessage({ event: 'auth_prompt', provider: params.provider, prompt_id: 'p1', message: 'Paste the key', allow_empty: false, secret: true });
        return new Promise(resolve => { finishLogin = () => { saved.add(params.provider.slice('api-key:'.length)); resolve({}); }; });
      }
      if (method === 'auth_code') { finishLogin(); return {}; }
      if (window.setup.old) throw 'unknown RPC method: the engine does not serve this';
      if (method === 'get_settings') return { key: 'providers', value: { ...tables } };
      const id = params.key?.slice('providers.'.length);
      if (method === 'set_setting') { tables[id] = params.value; return { saved: true }; }
      if (method === 'reset_setting') { delete tables[id]; return { removed: true }; }
      if (method === 'list_models') return { models: [], checked: { provider_status: [{ id: params.provider, state: 'reachable', models: 3 }] } };
      throw `unexpected ${method}`;
    };
    window.__preview.patch({ workspace: null, sessionId: null, settingsPage: null });
  });
  const settings = page.locator('section.settings');
  const open = () => page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'providers';
    ui.settingsOpen = true;
  });
  const add = async (id, url) => {
    await settings.getByRole('button', { name: 'Add endpoint', exact: true }).click();
    assert.equal(await settings.getByLabel('API key variable (optional)').isVisible(), false, 'the variable stays under Advanced');
    await settings.getByPlaceholder('my-proxy', { exact: true }).fill(id);
    await settings.getByLabel('Base URL').fill(url);
    await settings.getByRole('button', { name: 'Save endpoint' }).click();
  };
  const count = method => page.evaluate(method => window.setup.calls.filter(([m]) => m === method).length, method);
  await open();

  // A remote server asks for its key, then is tested.
  await add('lab', 'https://lab.example.com/v1');
  const key = settings.getByLabel('Paste the key');
  await key.waitFor();
  assert.equal(await key.getAttribute('type'), 'password');
  assert.equal(await count('list_models'), 0, 'the test waits for the key');
  await key.fill('fixture');
  await settings.getByRole('button', { name: 'Save key' }).click();
  await settings.getByText(/lab\.example\.com.*Key saved.*Connected · 3 models/).waitFor();

  // A local one is tested straight away.
  await add('local', 'http://localhost:11434/v1');
  await settings.getByText(/localhost:11434.*Connected · 3 models/).waitFor();
  assert.equal(await count('login'), 1);
  const writes = await page.evaluate(() => window.setup.calls.filter(([m]) => m === 'set_setting').map(([, p]) => [p.key, p.scope]));
  assert.deepEqual(writes, [['providers.lab', 'global'], ['providers.local', 'global']]);

  await settings.getByRole('button', { name: 'Remove', exact: true }).last().click();
  await page.getByRole('dialog', { name: 'Remove endpoint?' }).getByRole('button', { name: 'Remove', exact: true }).click();
  await settings.getByText('Removed “local”.').waitFor();
  assert.equal(await settings.getByText(/localhost:11434/).count(), 0);

  // An engine without these methods says what to do instead of offering a form that fails.
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    window.setup.old = true;
    ui.settingsOpen = false;
  });
  await settings.waitFor({ state: 'detached' });
  await open();
  await settings.getByText(/open a project, or update the engine/).waitFor();
  assert.equal(await settings.getByRole('button', { name: 'Add endpoint', exact: true }).count(), 0);
});

test(`${browserName}: Web search takes a key without a project and says what searches use`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    let output, finish, fail, saved = false;
    window.search = { answers: [], removed: 0, old: false };
    ipc.invoke = async (command, args) => {
      if (command === 'provider_setup_open') { output = args.output; return 7; }
      if (command !== 'provider_setup_call') return invoke(command, args);
      const { method, params } = args;
      const row = (service, name, over) => ({ provider: `api-key:search:${service}`, name, service, variable: `${service.toUpperCase()}_API_KEY`,
        key_saved: false, can_remove: true, in_environment: false, key_url: 'https://example.com', ...over });
      if (method === 'auth_providers') return { providers: [], key_providers: [], ...(window.search.old ? {} : {
        search_keys: [row('exa', 'Exa', { key_saved: saved }), row('brave', 'Brave Search', { in_environment: true }), row('kagi', 'Kagi')],
        search_order: [...(saved ? ['exa'] : []), 'brave', 'duckduckgo'] }) };
      if (method === 'login') {
        output.onmessage({ event: 'auth_prompt', provider: params.provider, prompt_id: 'p1', message: 'API key', allow_empty: false, secret: true });
        return new Promise((resolve, reject) => { finish = () => { saved = true; resolve({}); }; fail = () => reject('setup cancelled'); });
      }
      if (method === 'auth_code') { window.search.answers.push(params.code); finish(); return {}; }
      if (method === 'auth_cancel') { fail(); return {}; }
      if (method === 'remove_api_key') { window.search.removed++; saved = false; return {}; }
      throw `unexpected ${method}`;
    };
    window.__preview.patch({ workspace: null, sessionId: null, settingsPage: null });
  });
  const settings = page.locator('section.settings');
  const button = name => settings.getByRole('button', { name, exact: true });
  await page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.settingsOpen = true; });
  await settings.getByLabel('Search settings').fill('exa api key');
  await settings.getByRole('button', { name: /Web search/ }).first().click();
  await settings.getByText('Brave Search. If it fails, free search engines.').waitFor();
  await settings.getByText('Uses BRAVE_API_KEY from your environment.').waitFor();
  assert.deepEqual(await settings.getByLabel('Search service').locator('option').allTextContents(), ['Exa', 'Kagi']);

  await button('Add key').click();
  const key = settings.getByLabel('Exa API key');
  assert.equal(await key.getAttribute('type'), 'password');
  assert.ok(await button('Get a key').isEnabled(), 'the key page stays reachable while the field is open');
  await button('Cancel').click();
  await settings.getByText('No key was changed.').waitFor();

  await button('Add key').click();
  await key.fill(' fixture ');
  await button('Save key').click();
  await settings.getByText('Exa, then Brave Search. If they fail, free search engines.').waitFor();
  assert.deepEqual(await page.evaluate(() => window.search.answers), ['fixture'], 'pasted spaces are dropped');
  assert.equal(await key.count(), 0);

  await button('Remove Exa key').click();
  await page.getByRole('dialog', { name: 'Remove search key?' }).getByRole('button', { name: 'Remove key', exact: true }).click();
  await settings.getByText('Exa key removed from this computer.').waitFor();

  // An engine that cannot save search keys says so instead of offering a form that fails.
  await page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); window.search.old = true; ui.settingsOpen = false; });
  await settings.waitFor({ state: 'detached' });
  await page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.settingsTab = 'websearch'; ui.settingsOpen = true; });
  await settings.getByText('Update Dial to add search keys here').waitFor();
  assert.equal(await button('Add key').count(), 0);
});

test(`${browserName}: Providers finds a running local server and offers its models`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.serverUp = false;
    ipc.invoke = async (command, args) => {
      if (command === 'provider_setup_open') return 7;
      if (command === 'provider_setup_call') return { providers: [{ provider: 'fixture', name: 'Fixture', signed_in: true }], key_providers: [], endpoint_keys: [] };
      if (command === 'auth_accounts') return [];
      if (command === 'engine_call' && args.method === 'list_models' && args.params?.refresh) {
        return { models: [], checked: { provider_status: window.serverUp ? [{ id: 'ollama', state: 'reachable', models: 2, base_url: 'http://127.0.0.1:11434' }] : [] } };
      }
      return invoke(command, args);
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'providers';
    ui.settingsOpen = true;
  });
  const settings = page.locator('section.settings');
  await settings.getByText('Signed in', { exact: true }).waitFor();
  assert.equal(await settings.getByRole('button', { name: 'Check again' }).count(), 0, 'nothing else is open until asked');
  await settings.getByRole('button', { name: 'Look for servers', exact: true }).click();
  await settings.getByText('Start Ollama, then check again.').waitFor();
  // A chat reload clears the old results and looks again without closing the section.
  await page.evaluate(() => window.__preview.patch({ historyLoading: true }));
  await settings.getByText('Start Ollama, then check again.').waitFor({ state: 'detached' });
  await page.evaluate(() => window.__preview.patch({ historyLoading: false }));
  await settings.getByText('Start Ollama, then check again.').waitFor();
  await page.evaluate(() => { window.serverUp = true; });
  await settings.getByRole('button', { name: 'Check again' }).click();
  await settings.getByText('http://127.0.0.1:11434 · 2 models').waitFor();
  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/providers.png` });
  await settings.getByRole('button', { name: 'Choose a model from Ollama' }).click();
  await settings.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(async () => (await import('/src/ui.ts')).ui.modelPickerOpen), true);
});

test(`${browserName}: the recommended model downloads and becomes the chat model, even after Settings closes`, async t => {
  const page = await browser.newPage();
  t.after(() => page.close());
  page.setDefaultTimeout(8000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    const repo = 'Qwen/Qwen2.5-Coder-7B-Instruct-GGUF';
    const file = 'qwen2.5-coder-7b-instruct-q4_k_m.gguf';
    const modelId = `/h/hub/models--${repo.replace('/', '--')}/snapshots/13fb94bfda8c8cf22497dc57b78f391a9acb426a/${file}`;
    window.setupCalls = [];
    window.modelId = modelId;
    let started = false;
    window.downloaded = false;
    const status = () => ({ repo: started ? repo : '', file: started ? file : null, running: started && !window.downloaded, completed: window.downloaded, message: 'Downloading', expectedBytes: 1, elapsedSecs: 1, retryable: false });
    ipc.invoke = async (command, args) => {
      if (command === 'model_host_memory') return 48 * 1024 ** 3;
      if (command === 'model_cache_list' || command === 'model_hub_search') return [];
      if (command === 'model_download_status') return status();
      if (command === 'model_download_start') { started = true; window.setupCalls.push(['download', args.repo, args.file]); return status(); }
      if (command === 'discover_models') {
        if (window.downloaded) window.__preview.patch({ models: [{ provider: 'mlx', modelId, label: 'Qwen 7B', local: true, listed: true, contextWindow: null, reasoning: false, vision: false, configured: false }] });
        return true;
      }
      if (command === 'set_model') { window.setupCalls.push(['use', args.modelId]); return true; }
      return invoke(command, args);
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'library';
    ui.settingsOpen = true;
  });
  const card = page.getByRole('region', { name: 'Recommended model' });
  await card.getByText('Qwen2.5 Coder 7B').waitFor();
  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/recommended.png` });
  await card.getByRole('button', { name: 'Download & use Qwen2.5 Coder 7B' }).click();
  const consent = page.getByRole('dialog', { name: 'Download model?' });
  await consent.getByText(/uses it in this chat/).waitFor();
  await consent.getByRole('button').last().click();
  await card.getByRole('button', { name: /^Downloading/ }).waitFor();
  await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsOpen = false; window.downloaded = true; });
  await page.getByText('This chat now uses Qwen2.5 Coder 7B.').waitFor();
  const [calls, id] = await page.evaluate(() => [window.setupCalls, window.modelId]);
  assert.deepEqual(calls, [['download', 'Qwen/Qwen2.5-Coder-7B-Instruct-GGUF', 'qwen2.5-coder-7b-instruct-q4_k_m.gguf'], ['use', id]]);
});

test(`${browserName}: Types model preference is saved and used before sending in a new Type chat`, async () => {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  const settings = page.getByRole('dialog', { name: 'Settings' });
  const picker = settings.getByRole('button', { name: 'Default Types model' });
  const menu = page.getByRole('dialog', { name: 'Choose a model' });
  const openTypes = async () => {
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    await openSettingsPage(settings, 'Types');
  };
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await openTypes();
    await picker.getByText('Main model (fallback)').waitFor();
    await picker.click();
    await menu.getByRole('button', { name: /Claude Opus 4.1.*Anthropic/ }).click();
    await picker.getByText(/Claude Opus 4.1/).waitFor();
    assert.equal(await page.evaluate(() => window.__preview.calls.includes('set_model')), false);
    await page.reload();
    await openTypes();
    await picker.getByText(/Claude Opus 4.1/).waitFor();
    await settings.getByRole('button', { name: 'Close settings' }).click();

    const exercise = (fallback = false) => page.evaluate(async (fallback) => {
      const preview = window.__preview;
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const base = preview.snap;
      const root = base.workspace.root;
      const chosen = base.models.find(model => model.label === 'Claude Opus 4.1');
      const chats = new Map();
      const calls = [];
      let refuse = true, next = 0;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'types_get') return { def: { sessions: { [root]: chats.get(args.id) } } };
        if (cmd === 'types_claim_session') return void chats.set(args.id, args.session);
        if (cmd === 'types_list') return [];
        if (cmd === 'types_location') return { saveIn: 'app', project: null };
        if (cmd === 'new_session') {
          preview.snap = { ...base, sessionId: `type-chat-${++next}`, entries: [], title: '', historyLoading: false };
          return;
        }
        if (cmd === 'rename_session') return void preview.patch({ title: args.title });
        if (cmd === 'set_model') {
          calls.push([cmd, args.expectSession.sessionId, args.provider, args.modelId]);
          if (refuse) throw new Error('Model unavailable');
          const model = { ...base.model, ...chosen };
          setTimeout(() => preview.patch({ model }), 50);
          return true;
        }
        if (cmd === 'send_prompt') {
          calls.push([cmd, args.expectSession.sessionId, args.typeId, preview.snap.model.modelId]);
          preview.patch({ entriesFrom: 0, entriesTail: [{ kind: 'user', text: args.text }] });
          return args.text;
        }
        return invoke(cmd, args);
      };
      const { openType, sendInType } = await import('/src/savedTypes.ts');
      await openType('notes');
      if (fallback) return { sent: await sendInType('notes', 'first'), calls };
      const rejected = await sendInType('notes', 'first');
      refuse = false;
      const retried = await sendInType('notes', 'first');
      // Simulate an existing conversation with a manual model choice.
      preview.patch({ model: base.model });
      const existing = await sendInType('notes', 'follow-up');
      return { rejected, retried, existing, calls, normal: base.model.modelId, chosen: chosen.modelId };
    }, fallback);
    const result = await exercise();
    assert.deepEqual([result.rejected, result.retried, result.existing], [false, true, true]);
    assert.deepEqual(result.calls, [
      ['set_model', 'type-chat-1', 'anthropic', result.chosen],
      ['set_model', 'type-chat-1', 'anthropic', result.chosen],
      ['send_prompt', 'type-chat-1', 'notes', result.chosen],
      ['send_prompt', 'type-chat-1', 'notes', result.normal],
    ]);

    await page.reload();
    await openTypes();
    await picker.click();
    await menu.getByRole('button', { name: 'Main model (fallback)', exact: true }).click();
    await picker.getByText('Main model (fallback)').waitFor();
    await settings.getByRole('button', { name: 'Close settings' }).click();
    assert.deepEqual(await exercise(true), {
      sent: true, calls: [['send_prompt', 'type-chat-1', 'notes', result.normal]],
    });
  } finally { await page.close(); }
});

test(`${browserName}: Companion repairs bare model IDs and saves the selected provider, endpoint and account`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle&companion-routes');
    await page.waitForFunction(() => window.__dialDevInternals?.invoke);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.companionProbeCalls = [];
      ipc.invoke = (cmd, args) => {
        if (cmd === 'engine_call' && args.method === 'verify_model_role') {
          window.companionProbeCalls.push(args.params);
          return Promise.reject(new Error('The text probe failed'));
        }
        return invoke(cmd, args);
      };
    });
    await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await openSettingsPage(settings, 'Companion');
    const menu = page.getByRole('dialog', { name: 'Choose a model' });
    const search = menu.getByRole('textbox', { name: 'Search models' });
    const repair = settings.getByRole('button', { name: 'Choose exact route' });
    const read = async role => (await page.evaluate(key => window.__dialDevInternals.invoke('engine_call', { method: 'get_settings', params: { key } }), `model_roles.${role}`)).value;
    await repair.click();
    assert.equal(await search.inputValue(), 'shared-chat');
    assert.equal(await menu.getByRole('button', { name: /Shared Chat/ }).count(), 3);
    await menu.getByRole('button', { name: /Shared Chat.*chatgpt.*test-workspace/ }).click();
    const conversation = settings.getByRole('button', { name: 'Companion model', exact: true });
    await conversation.getByText(/Shared Chat.*chatgpt.*test-workspace/).waitFor();
    assert.equal(await repair.count(), 0);
    assert.deepEqual(await read('companion'), { provider: 'chatgpt', model: 'shared-chat', base_url: 'https://chatgpt.example/v1', account_id: 'test-workspace' });
    await conversation.click();
    await menu.getByRole('button', { name: 'high', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('dialog.menu button.chip.on')?.textContent.trim() === 'high');
    assert.equal((await read('companion')).account_id, 'test-workspace');
    await page.keyboard.press('Escape');
    await settings.getByRole('button', { name: 'Task model', exact: true }).click();
    await menu.getByRole('button', { name: /^relay 2$/ }).click();
    await menu.getByRole('button', { name: /Shared Chat.*secondary.example/ }).click();
    await settings.getByRole('button', { name: 'Task model' }).getByText(/secondary.example/).waitFor({ timeout: 3000 });
    assert.deepEqual(await page.evaluate(() => window.companionProbeCalls), []);
    assert.deepEqual(await read('task'), { provider: 'relay', model: 'shared-chat', base_url: 'https://secondary.example/v1' });
    assert.equal(await settings.getByText(/needs setup/i).count(), 0);
    await conversation.click();
    await menu.getByRole('button', { name: 'Main model (fallback)' }).click();
    await conversation.getByText('Main model (fallback)').waitFor();
    assert.equal(await read('companion'), undefined);
    assert.equal((await read('task')).base_url, 'https://secondary.example/v1');
  } finally { await page.close(); }
});

async function companionBoard(page) {
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
  await page.evaluate(() => {
    const preview = window.__preview;
    const ipc = window.__dialDevInternals;
    const invoke = ipc.invoke.bind(ipc);
    const at = 1_780_000_000;
    const row = (id, goal, state) => ({ id, goal, state, prompt: goal, sessionId: `delegate-${id}`, summary: null, startedAt: at, updatedAt: at + 60 });
    const mind = {
      notes: [{ id: 1, kind: 'decision', text: 'Use the shared cache', createdAt: at, updatedAt: at }],
      episodes: [[at, 'Reviewed the checklist']],
      leads: [{ id: 2, title: 'Retry policy', why: 'Avoid duplicate calls' }, { id: 3, title: 'Old lead', why: 'No longer needed' }],
      proposals: [{ id: 4, kind: 'edit', title: 'Amend the guide', detail: 'Document the cache' }, { id: 5, kind: 'edit', title: 'Remove the appendix', detail: 'Delete outdated instructions' }],
      tasks: [row(6, 'Active research', 'running'), row(7, 'Queued research', 'queued')],
      findings: [{ id: 8, goal: 'Snapshot history', result: 'The report is ready.', failed: false, finishedAt: at }],
      delegations: [row(9, 'Finished draft', 'done'), row(10, 'Awaiting confirmation', 'needs_approval'), row(11, 'Run the checks', 'running')],
      held: false, stepsLeft: 6, checkInAt: null,
    };
    preview.patch({ collabSessionId: preview.snap.sessionId, collabMind: mind });
    window.boardCalls = [];
    ipc.invoke = (command, args) => {
      const action = args?.action;
      const remove = (key, id) => { mind[key] = mind[key].filter(row => row.id !== id); };
      if (!['collab_manage', 'collab_remove_note', 'collab_research', 'collab_set_autonomy', 'resume'].includes(command)) return invoke(command, args);
      window.boardCalls.push([command, args]);
      if (command === 'resume') return Promise.resolve('external');
      if (command === 'collab_set_autonomy') mind.held = !args.enabled;
      if (command === 'collab_remove_note') remove('notes', args.id);
      if (command === 'collab_research') mind.tasks.push(row(12, args.topic, 'queued'));
      if (action?.kind === 'addNote') mind.notes.push({ id: 13, kind: action.category, text: action.text, createdAt: at, updatedAt: at });
      if (action?.kind === 'editNote') mind.notes.find(note => note.id === action.id).text = action.text;
      if (['researchLead', 'dismissLead'].includes(action?.kind)) remove('leads', action.id);
      if (action?.kind === 'resolveProposal') remove('proposals', action.id);
      if (['stopResearch', 'removeQueuedTask'].includes(action?.kind)) remove('tasks', action.id);
      if (action?.kind === 'removeReport') remove('findings', action.id);
      if (action?.kind === 'stopDelegation') mind.delegations.find(item => item.id === action.id).state = 'failed';
      if (action?.kind === 'removeDelegation') remove('delegations', action.id);
      preview.patch({ collabMind: mind });
      return Promise.resolve(null);
    };
  });
  const pills = page.getByRole('group', { name: 'Companion panels' });
  await pills.waitFor();
  return pills;
}

test(`${browserName}: Companion tabs are exclusive, keyboard operable and close with Escape`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    const memory = pills.getByRole('button', { name: /^Memory/ });
    const research = pills.getByRole('button', { name: /^Research/ });
    await memory.focus();
    await page.keyboard.press('Enter');
    await page.getByRole('heading', { name: 'Project memory' }).waitFor();
    await page.keyboard.press('ArrowRight');
    assert.equal(await research.evaluate(el => el === document.activeElement), true);
    await page.keyboard.press('Space');
    await page.getByRole('heading', { name: 'Background research' }).waitFor();
    assert.equal(await memory.getAttribute('aria-expanded'), 'false');
    await page.getByRole('textbox', { name: 'Research topic' }).press('Escape');
    assert.equal(await research.getAttribute('aria-expanded'), 'false');
    assert.equal(await research.evaluate(el => el === document.activeElement), true);
    await memory.click();
    await memory.click();
    assert.equal(await memory.getAttribute('aria-expanded'), 'false');
    await page.evaluate(() => window.__preview.patch({ collabSessionId: 'another-session' }));
    await pills.waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: Companion header keeps delegation notices out of the pills row`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    const notice = 'Stop Companion hearing its own voice: done. [last activity: 0s ago; journal lines: 899]';
    await page.evaluate(text => window.__preview.patch({ collabMind: { ...window.__preview.snap.collabMind, delegationNotice: text } }), notice);
    await page.waitForFunction(text => window.__preview.snap.collabMind.delegationNotice === text, notice);
    const board = page.getByRole('region', { name: 'Companion workspace' });
    await pills.getByRole('button', { name: /^Memory/ }).waitFor();
    assert.equal(await board.getByText(notice).count(), 0);
    const box = await board.boundingBox();
    assert.ok(box.height <= 44, `Companion header is ${box.height}px tall`);
  } finally { await page.close(); }
});

test(`${browserName}: Companion Memory searches and manages notes, leads and proposals`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    await pills.getByRole('button', { name: /^Memory/ }).click();
    await page.getByRole('searchbox', { name: 'Search memory' }).fill('checklist');
    await page.getByText('Reviewed the checklist').waitFor();
    assert.equal(await page.getByText('Use the shared cache').count(), 0);
    await page.getByRole('searchbox', { name: 'Search memory' }).clear();
    await page.getByLabel('Filter note kind').selectOption('project');
    await page.getByText('No matching notes.').waitFor();
    await page.getByRole('button', { name: 'Add note' }).click();
    const added = page.getByRole('textbox', { name: 'Note text', exact: true });
    assert.equal(await added.evaluate(el => el === document.activeElement), true);
    await added.fill('Use UTF-8');
    await page.getByRole('button', { name: 'Save note' }).click();
    const note = page.locator('.companion-row').filter({ hasText: 'Use UTF-8' });
    await note.getByRole('button', { name: 'Edit', exact: true }).click();
    const edited = page.getByRole('textbox', { name: 'Edit note text' });
    assert.equal(await edited.evaluate(el => el === document.activeElement), true);
    await edited.fill('Use UTF-8 throughout');
    await page.getByRole('button', { name: 'Save changes' }).click();
    await note.getByRole('button', { name: 'Forget…' }).click();
    await note.getByRole('button', { name: 'Keep note' }).click();
    assert.equal(await note.count(), 1);
    await note.getByRole('button', { name: 'Forget…' }).click();
    await note.getByRole('button', { name: 'Forget note', exact: true }).click();
    await note.waitFor({ state: 'detached' });
    await page.getByRole('button', { name: 'Research lead' }).first().click();
    await page.getByRole('button', { name: 'Dismiss lead' }).click();
    await page.getByText('No open leads.').waitFor();
    await page.getByRole('button', { name: 'Accept', exact: true }).first().click();
    await page.getByRole('button', { name: 'Decline', exact: true }).click();
    await page.getByRole('heading', { name: 'Waiting for you' }).waitFor({ state: 'hidden' });
    const calls = await page.evaluate(() => window.boardCalls);
    assert.deepEqual(calls.map(([cmd, data]) => data.action?.kind ?? cmd), ['addNote', 'editNote', 'collab_remove_note', 'researchLead', 'dismissLead', 'resolveProposal', 'resolveProposal']);
    assert.deepEqual(calls.slice(-2).map(([, data]) => data.action.accepted), [true, false]);
  } finally { await page.close(); }
});

test(`${browserName}: Companion Research controls its queue and adds reports without sending`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    await pills.getByRole('button', { name: /^Research/ }).click();
    await page.getByRole('button', { name: 'Pause background research' }).click();
    await page.getByRole('button', { name: 'Resume background research' }).click();
    await page.getByRole('textbox', { name: 'Research topic' }).fill('Session leases');
    await page.getByRole('button', { name: 'Start research' }).click();
    await page.getByText('Session leases', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Stop research' }).click();
    await page.locator('.companion-row').filter({ hasText: 'Queued research' }).getByRole('button', { name: 'Remove from queue' }).click();
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.fill('Keep my draft');
    await page.locator('.companion-row').filter({ hasText: 'Snapshot history' }).getByRole('button', { name: 'Open report' }).click();
    await page.getByText('The report is ready.', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Add to draft' }).click();
    assert.equal(await prompt.inputValue(), 'Keep my draft\n\nResearch result: Snapshot history\nThe report is ready.');
    await page.getByRole('button', { name: 'Delete report…' }).click();
    await page.getByRole('button', { name: 'Delete report', exact: true }).click();
    await page.getByText('Completed reports and failures will appear here.').waitFor();
    assert.deepEqual(await page.evaluate(() => window.boardCalls.map(([cmd, data]) => data.action?.kind ?? cmd)), ['collab_set_autonomy', 'collab_set_autonomy', 'collab_research', 'stopResearch', 'removeQueuedTask', 'removeReport']);
  } finally { await page.close(); }
});

test(`${browserName}: an unsent draft to Companion holds its updates until cleared`, async () => {
  const page = await browser.newPage();
  try {
    await companionBoard(page);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.draftCalls = [];
      ipc.invoke = (command, args) => {
        if (command !== 'collab_draft') return invoke(command, args);
        window.draftCalls.push(args.drafting);
        return Promise.resolve(null);
      };
    });
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.fill('One moment');
    await page.waitForFunction(() => window.draftCalls.at(-1) === true);
    await prompt.fill('');
    await page.waitForFunction(() => window.draftCalls.at(-1) === false);
    await page.evaluate(() => { window.draftCalls = []; window.__preview.patch({ collabSessionId: 'another-chat' }); });
    await prompt.fill('Not for Companion');
    await page.waitForTimeout(100);
    assert.deepEqual(await page.evaluate(() => window.draftCalls), []);
  } finally { await page.close(); }
});

test(`${browserName}: Companion Working on separates unknown, recovered and stalled activity`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 820 } });
  try {
    const pills = await companionBoard(page);
    const at = 1_780_000_000;
    await page.clock.install({ time: at * 1000 });
    await page.clock.pauseAt((at + 1) * 1000);
    await pills.getByRole('button', { name: /^Working on/ }).click();
    const update = (state, lastActivityAt) => page.evaluate(({ state, lastActivityAt }) => {
      const preview = window.__preview;
      const mind = preview.snap.collabMind;
      const item = mind.delegations.find(d => d.id === 11);
      const liveness = { lastActivityAt, step: null, journalLines: null };
      preview.patch({ collabMind: { ...mind, delegations: [{ ...item, state, liveness }] } });
    }, { state, lastActivityAt });
    await update('unknown', null);
    await page.getByRole('region', { name: 'Status unknown' }).getByText(/Last activity unknown/).waitFor();
    assert.equal(await page.getByText('Stalled').count(), 0);
    await update('running', at + 1);
    const running = page.getByRole('region', { name: 'Running & queued' });
    await running.getByText(/Last activity 0s ago/).waitFor();
    assert.match(await running.locator('time').getAttribute('title'), /Status updated/);
    await page.clock.fastForward(180_000);
    await running.getByText(/Last activity 3m 0s ago/).waitFor();
    await update('idle', at + 1);
    await page.getByRole('region', { name: 'Stalled' }).getByText(/Last activity 3m 0s ago/).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Companion Working on counts active rows, puts attention first and targets the exact session`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    const work = pills.getByRole('button', { name: /^Working on/ });
    const count = () => work.locator('.companion-count').evaluate(el => Number(el.firstChild.textContent.trim()));
    await work.click();
    const rows = page.locator('.companion-row');
    const activeRows = page.getByRole('region', { name: /^(Needs you|Running & queued)$/ }).locator('.companion-row');
    assert.equal(await activeRows.count(), 2);
    assert.equal(await count(), await activeRows.count());
    assert.match(await work.ariaSnapshot(), /Working on\s+2\s*,\s*1 waiting for you/);
    assert.match(await rows.first().innerText(), /Needs approval/);
    await rows.first().getByRole('button', { name: 'Open chat' }).click();
    await rows.first().getByRole('button', { name: 'Stop chat' }).click();
    await page.getByRole('heading', { name: 'Needs you', exact: true }).waitFor({ state: 'hidden' });
    assert.equal(await count(), 1);
    await rows.filter({ hasText: 'Finished draft' }).getByRole('button', { name: 'Remove from list' }).click();
    assert.deepEqual(await page.evaluate(() => window.boardCalls.map(([cmd, data]) => [data.action?.kind ?? cmd, data.action?.id ?? data.sessionId])), [['resume', 'delegate-10'], ['stopDelegation', 10], ['removeDelegation', 9]]);
    await page.evaluate(() => {
      const preview = window.__preview;
      const mind = preview.snap.collabMind;
      preview.patch({ collabMind: { ...mind, delegations: mind.delegations.map(item => item.state === 'running' ? { ...item, state: 'done' } : item) } });
    });
    await page.getByRole('heading', { name: 'Running & queued' }).waitFor({ state: 'hidden' });
    assert.equal(await rows.count(), 2); // History remains visible, but is not counted.
    assert.equal(await count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: Activity updates Outcome and Behavior without reopening the panel`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 820 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const panels = page.getByRole('button', { name: 'Plan and changes', exact: true });
    if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
    await page.getByRole('button', { name: 'More panels', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Work', exact: true }).press('Enter');
    const chart = page.getByRole('region', { name: 'Chat behavior' });
    const outcome = page.getByRole('region', { name: 'Outcome', exact: true });
    const recordOutcome = (status, passed, failed, running) => page.evaluate(({ status, passed, failed, running }) => {
      window.__preview.patch({ turnRunning: running, turnFiles: {
        2: { paths: [], incomplete: null, changeset: { outcome: 'completed' } },
        7: { paths: [], incomplete: null, changeset: { outcome: status, summary: {
          checks_passed: passed, checks_failed: failed, checks_stale: 0, checks_not_run: 0, regressions: 0, pre_existing_failures: 0,
        } } },
      } });
    }, { status, passed, failed, running });
    await outcome.getByText('No recorded outcome yet.').waitFor();
    await recordOutcome('incomplete', 0, 1, false);
    await outcome.getByText('Incomplete', { exact: true }).waitFor();
    await outcome.getByText('1 failed', { exact: true }).waitFor();
    await recordOutcome('incomplete', 0, 1, true);
    await outcome.getByText('Turn running').waitFor();
    await outcome.getByText('Incomplete', { exact: true }).waitFor();
    const update = (score, live = null) => page.evaluate(({ score, live }) => window.__preview.patch({ sessionReview: {
      critical: score === 100 || live === 30000,
      live_reasoning_ms: live,
      metrics: [
        { label: 'Reasoning time', score: live == null ? null : Math.floor(live / 300), prior: null, detail: live == null ? 'Visible span unavailable.' : 'Visible reasoning is streaming.' },
        { label: 'Actions / reads', score: 60, prior: null, detail: '0 actions / 3 reads.' },
        { label: 'Repeats', score, prior: 0, detail: 'read ×3' },
        { label: 'Wandering', score: 20, prior: null, detail: 'One switch.' },
      ],
    } }), { score, live });
    const bar = chart.locator('.metric').filter({ hasText: 'Repeats' });
    const reasoning = chart.locator('.metric').filter({ hasText: 'Reasoning time' });
    await update(30, 9000);
    await chart.getByText(/^Across this chat:/).waitFor();
    await chart.getByText('Reasoning now · 9.0s', { exact: true }).waitFor();
    const reasoningBefore = await reasoning.locator('.fill').boundingBox();
    await update(30, 30000);
    await chart.getByText('Reasoning now · 30.0s', { exact: true }).waitFor();
    await chart.getByText('Review threshold reached', { exact: true }).waitFor();
    assert.ok((await reasoning.locator('.fill').boundingBox()).width > reasoningBefore.width * 3);
    if (process.env.DIAL_REVIEW_SCREENSHOT) await outcome.locator('..').screenshot({path: process.env.DIAL_REVIEW_SCREENSHOT});
    await update(30);
    await chart.getByText('Reasoning now', { exact: false }).waitFor({ state: 'hidden' });
    await bar.getByText('30/100').waitFor();
    const before = await bar.locator('.fill').boundingBox();
    await update(100);
    await bar.getByText('100/100').waitFor();
    assert.ok((await bar.locator('.fill').boundingBox()).width > before.width * 3);
    await page.evaluate(() => {
      const preview = window.__preview;
      const report = preview.snap.sessionReview;
      preview.snap = { ...preview.snap, sessionReview: { ...report, metrics: report.metrics.map(metric =>
        metric.label === 'Repeats' ? { ...metric, score: 95 } : metric) } };
    });
    await bar.getByText('95/100').waitFor();
    await chart.getByText('Unavailable', { exact: true }).waitFor();
    await chart.getByText('Observed details', { exact: true }).click();
    await chart.getByText('read ×3', { exact: true }).waitFor();
    await recordOutcome('completed', 0, 0, false);
    await outcome.getByText('Done', { exact: true }).waitFor();
    await outcome.getByText('No checks recorded', { exact: true }).waitFor();
    await outcome.getByText('Turn running').waitFor({ state: 'hidden' });
    await page.evaluate(() => window.__preview.patch({ sessionId: 'different-session', sessionReview: null, turnFiles: {} }));
    await outcome.getByText('No recorded outcome yet.').waitFor();
    await chart.getByText('Waiting for the first model or tool observation.').waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: choices made during a turn show at once and apply when it ends`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 820 } });
  page.setDefaultTimeout(5000);
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      window.engineModes = { plan: false, external_thinking: false, advisor: { enabled: false, completion_only: false, model: null },
        modes: { vibe: false, skillful: false, goal: { goal: null } }, settings: {} };
      ipc.invoke = (command, args) => {
        if (command === 'engine_call' && args.method === 'get_modes') return Promise.resolve(structuredClone(window.engineModes));
        if (command === 'engine_call' && args.method === 'plan') { window.engineModes.plan = args.params.enabled; return Promise.resolve({}); }
        return invoke(command, args);
      };
      const { snap, patch } = window.__preview;
      const next = { ...snap.models[0], provider: 'preview', modelId: 'next', label: 'Next model', local: false, thinkingLevels: ['low', 'max'], defaultThinking: 'low' };
      patch({ model: { ...snap.model, thinking: 'low', levels: ['low', 'high'], thinkingSettable: true }, models: [...snap.models, next], turnRunning: true });
    });
    const trigger = page.locator('.picker .trigger').first();
    await trigger.click();
    const picker = page.getByRole('dialog', { name: 'Choose a model' });
    const level = name => picker.locator('.thinking').getByRole('button', { name, exact: true });
    await level('high').click();
    await level('high').and(page.locator('[aria-pressed=true]')).waitFor();
    assert.match(await trigger.innerText(), /high/);
    assert.equal(await page.evaluate(() => window.__preview.snap.model.thinking), 'low');
    if (process.env.DIAL_QUEUE_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_QUEUE_SCREENSHOT, animations: 'disabled' });

    // A queued model offers its own levels, and the effort picked for it stays with it.
    await picker.getByRole('textbox', { name: 'Search models' }).fill('Next model');
    await picker.getByRole('textbox', { name: 'Search models' }).press('Enter');
    await page.waitForFunction(() => window.__preview.snap.pendingChanges?.model?.modelId === 'next');
    if (!await picker.isVisible()) await trigger.click();
    await level('max').click();
    await level('max').and(page.locator('[aria-pressed=true]')).waitFor();
    assert.match(await trigger.innerText(), /Next model[\s\S]*max/);

    await picker.getByRole('button', { name: 'Chat modes', exact: true }).click();
    const plan = page.getByRole('dialog', { name: 'Chat modes' }).getByRole('switch', { name: /^Plan mode/ });
    await plan.click();
    await plan.and(page.getByRole('switch', { checked: true })).waitFor();
    assert.equal(await page.evaluate(() => window.engineModes.plan), false);

    await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
    await page.waitForFunction(() => window.engineModes.plan && !window.__preview.snap.pendingChanges);
    assert.deepEqual(await page.evaluate(() => { const { modelId, thinking } = window.__preview.snap.model; return { modelId, thinking }; }), { modelId: 'next', thinking: 'max' });
    await plan.and(page.getByRole('switch', { checked: true })).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Activity saves chat thresholds and sends a scoped manual nudge`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 820 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const panels = page.getByRole('button', { name: 'Plan and changes', exact: true });
    if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
    await page.getByRole('button', { name: 'More panels', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Work', exact: true }).press('Enter');
    const chart = page.getByRole('region', { name: 'Chat behavior' });
    const settings = page.getByRole('dialog', { name: 'Settings' });
    const slider = settings.getByRole('slider', { name: 'Repeats nudge threshold' });
    const nudge = chart.getByRole('button', { name: 'Nudge: Repeats', exact: true });
    assert.equal(await chart.getByRole('slider').count(), 0);
    assert.equal(await chart.getByRole('button', { name: /^Nudge:/ }).count(), 4);
    assert.equal(await nudge.isDisabled(), true);
    await chart.getByRole('button', { name: 'Automatic nudge settings', exact: true }).click();
    await slider.waitFor();
    assert.equal(await settings.getByRole('slider', { name: /nudge threshold$/ }).count(), 4);
    assert.equal(await slider.inputValue(), '3');
    await slider.press('Home');
    await page.waitForFunction(() => window.__preview.snap.sessionReview?.thresholds?.repeats === 0);
    assert.equal(await slider.getAttribute('aria-valuetext'), 'Off');
    const first = await page.evaluate(() => {
      const { sessionId, sessionReview } = window.__preview.snap;
      window.__preview.patch({ sessionId: 'another-chat', sessionReview: null });
      return { sessionId, sessionReview };
    });
    await page.waitForFunction(() => document.querySelector('input[aria-label="Repeats nudge threshold"]')?.value === '3');
    assert.equal(await slider.inputValue(), '3');
    await page.evaluate(first => window.__preview.patch({ ...first, turnRunning: true }), first);
    await page.waitForFunction(() => document.querySelector('input[aria-label="Repeats nudge threshold"]')?.value === '0');
    assert.equal(await slider.inputValue(), '0');
    await slider.press('End');
    await page.waitForFunction(() => window.__preview.snap.pendingChanges?.changes[0]?.params.value === 9);
    assert.equal(await slider.inputValue(), '9');
    assert.equal(await page.evaluate(() => window.__preview.snap.sessionReview.thresholds.repeats), 0);
    await page.keyboard.press('Escape');
    await settings.waitFor({ state: 'hidden' });
    await nudge.click();
    await page.getByText('Repeats nudge queued for the next turn step.', { exact: true }).waitFor();
    assert.equal(await page.evaluate(() => window.__preview.snap.entries.at(-1).message),
      'Reuse existing results. State the current hypothesis and take a step that distinguishes it from the alternative. Rerun a check after relevant inputs change.');
    if (process.env.DIAL_NUDGE_SCREENSHOT) await chart.screenshot({ path: process.env.DIAL_NUDGE_SCREENSHOT });
  } finally { await page.close(); }
});

test(`${browserName}: task recipes draft without submitting during a running turn`, async t => {
  for (const source of ['command palette', 'composer slash menu']) await t.test(source, async () => {
    const page = await browser.newPage();
    page.setDefaultTimeout(3000);
    try {
      await page.goto(origin + '/dev/ui-preview.html?state=idle');
      const prompt = page.getByRole('textbox', { name: 'Prompt', exact: true });
      await prompt.waitFor();
      const initial = await page.evaluate(() => {
        const p = window.__preview;
        p.patch({ turnRunning: true, canSend: false });
        return { sessionId: p.snap.sessionId, entries: p.snap.entries.length };
      });
      if (source === 'command palette') {
        await prompt.fill('Existing draft');
        await prompt.press('ControlOrMeta+k');
        const palette = page.getByRole('dialog', { name: 'Command palette' });
        await palette.getByRole('combobox').fill('Map this codebase');
        await palette.getByRole('option', { name: 'Map this codebase', exact: true }).click();
      } else {
        await prompt.fill('/map-codebase');
        await page.getByRole('button', { name: '/map-codebase Map this codebase' }).waitFor();
        await prompt.press('Enter');
      }
      assert.match(await prompt.inputValue(), source === 'command palette'
        ? /^Existing draft\n\nMap the main modules/ : /^Map the main modules/);
      const result = await page.evaluate(() => {
        const { snap, calls } = window.__preview;
        return {
          sessionId: snap.sessionId, entries: snap.entries.length, turnRunning: snap.turnRunning,
          submissions: calls.filter(cmd => ['send_prompt', 'steer', 'abort'].includes(cmd)),
        };
      });
      assert.deepEqual(result, { ...initial, turnRunning: true, submissions: [] });
      assert.equal(await page.getByRole('region', { name: 'Follow-up queue' }).count(), 0);
    } finally { await page.close(); }
  });
});

test(`${browserName}: microphone readiness and recovery are visible and stoppable without opening another recorder`, async () => {
  const page = await browser.newPage({ viewport: { width: 420, height: 800 } });
  try {
    page.setDefaultTimeout(5000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.composer textarea').first().waitFor();
    await page.evaluate(() => {
      const api = window.__dialDevInternals;
      const invoke = api.invoke.bind(api);
      window.voiceCommands = [];
      api.invoke = (cmd, args) => {
        if (cmd.startsWith('voice_')) window.voiceCommands.push(cmd);
        return invoke(cmd, args);
      };
    });
    const update = fields => page.evaluate(fields => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, ...fields } });
    }, fields);
    const panel = page.getByRole('region', { name: 'Voice mode' });
    await update({ phase: 'starting', listening: false, micPending: 'opening' });
    await panel.getByText('Waiting for microphone audio…').waitFor();
    assert.ok(await panel.getByRole('button', { name: 'End voice mode' }).isEnabled());
    await update({ phase: 'waiting', micPending: 'recovering', micAttempt: 2 });
    await panel.getByText(/Reconnecting microphone · Attempt 2/).waitFor();
    assert.ok(await panel.getByRole('button', { name: 'Mute microphone' }).isEnabled());
    await panel.getByRole('button', { name: 'Open voice settings' }).press('Enter');
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await settings.getByText(/Reconnecting microphone · Attempt 2/).waitFor();
    const meter = settings.locator('meter[aria-label="Microphone input level"]');
    assert.equal(await meter.count(), 0);
    await update({ phase: 'listening', micPending: null, listening: true, source: 'USB mic', level: 45 });
    await settings.getByText('USB mic', { exact: true }).waitFor();
    assert.equal(await meter.evaluate(el => el.value), 45);
    await update({ phase: 'paused', listening: false, problem: 'Microphone permission denied' });
    await settings.getByText('Microphone permission denied').waitFor();
    assert.equal(await meter.count(), 0);
    await settings.getByRole('button', { name: 'End voice mode' }).press('Enter');
    assert.deepEqual(await page.evaluate(() => window.voiceCommands), ['voice_stop']);
  } finally { await page.close(); }
});

test(`${browserName}: reading layouts, replay chips, bookmarks and nested answer sections`, async () => {
  const page = await browser.newPage({ viewport: { width: 1160, height: 850 }, reducedMotion: 'reduce' });
  try {
    page.setDefaultTimeout(5000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.scroller .row').first().waitFor();
    await page.evaluate(() => window.__preview.patch({ sessionId: 'layout-example', entriesFrom: 0, entriesTail: [
      { kind: 'user', images: 0, voice: true, text: 'Hello, hello.' },
      { kind: 'notice', lane: null, noticeKind: 'omni', message: 'Omni · Strategy: none' },
      { kind: 'assistant', text: 'Hi there!', reasoning: '', streaming: false },
      { kind: 'user', images: 1, text: 'Review this.\n\nAttached files (read these workspace copies as needed):\n- `.dial-attachments-96YQUt/1-Screen_replay_sound__last_26s_.wav`\n  - speech transcript with timestamps: `.dial-attachments-96YQUt/1-Screen_replay_sound__last_26s_.wav.transcript.txt`' },
      { kind: 'assistant', text: 'Review complete.\n\n## Details\n\n### Evidence\n\n' + 'First observation. '.repeat(50) + '\n\n## Next step\n\nCheck your microphone.', reasoning: '', streaming: false },
    ] }));
    const view = page.locator('.scroller');
    const button = name => page.getByRole('button', { name, exact: true });
    await view.getByText('Screen replay sound · 26s').waitFor();
    assert.doesNotMatch(await view.innerText(), /dial-attachments|Strategy: none/);
    assert.equal(await view.locator('.voice-badge').count(), 1);
    await button('Collapse Details').press('Enter');
    assert.doesNotMatch(await view.innerText(), /Evidence|First observation/);
    assert.match(await view.innerText(), /Check your microphone/);
    await button('Expand Details').press('Enter');
    await button('Collapse Evidence').press('Space');
    assert.doesNotMatch(await view.innerText(), /First observation/);
    const openLayouts = async () => {
      await button('View options').press('Enter');
      await page.getByRole('menuitem', { name: /^Layout:/ }).press('Enter');
    };
    const normalSize = await view.locator('.prose').first().evaluate(el => parseFloat(getComputedStyle(el).fontSize));
    await openLayouts();
    await page.getByRole('menuitemradio', { name: /^Focus/ }).press('Enter');
    await page.locator('.reading-focus .scroller').waitFor();
    await page.waitForFunction(size => {
      const answer = document.querySelector('.reading-focus .scroller .prose');
      return answer && parseFloat(getComputedStyle(answer).fontSize) === size + 2;
    }, normalSize);
    await openLayouts();
    await page.getByRole('menuitem', { name: /^Restore previous layout/ }).press('Enter');
    assert.equal(await page.locator('.reading-focus').count(), 0);
    const find = await page.evaluate(() => window.__preview.snap.platform === 'macos' ? 'Meta+f' : 'Control+f');
    await page.keyboard.press(find);
    const outline = page.getByLabel('Jump to a request');
    await outline.selectOption('1');
    await button('Bookmark selected request').press('Space');
    await button('Close chat search').click();
    await page.keyboard.press(find);
    assert.equal(await outline.locator('option').last().textContent(), '★ 2. Review this.');
  } finally { await page.close(); }
});

test(`${browserName}: narrow composer keeps the prompt wide and only announces slow sends`, async () => {
  const page = await browser.newPage({ viewport: { width: 420, height: 760 }, reducedMotion: 'reduce' });
  try {
    page.setDefaultTimeout(5000);
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.waitFor();
    assert.ok((await prompt.boundingBox()).width > 320);
    await page.getByRole('button', { name: 'Show sidebar' }).press('Enter');
    await page.getByRole('button', { name: 'Hide sidebar' }).press('Enter');
    await page.evaluate(async () => {
      const { draftFor } = await import('/src/drafts.ts');
      const draft = draftFor(window.__preview.snap);
      window.setPending = value => { draft.pending = value ? { text: 'Example', attachments: [] } : null; };
    });
    const status = page.locator('.composer .submitting[role=status]');
    await page.evaluate(() => window.setPending(true));
    await page.waitForTimeout(100);
    assert.equal(await status.count(), 0);
    await page.evaluate(() => window.setPending(false));
    await page.waitForTimeout(300);
    assert.equal(await status.count(), 0);
    await page.evaluate(() => window.setPending(true));
    await status.waitFor();
    assert.equal(await status.innerText(), 'Sending…');
    await page.evaluate(() => window.setPending(false));
    await status.waitFor({ state: 'detached' });
  } finally { await page.close(); }
});

test(`${browserName}: saved browser tabs require consent after restart and restore the selected page`, async t => {
  const page = await browser.newPage({ viewport: { width: 1100, height: 760 } });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  const button = name => page.getByRole('button', { name, exact: true });
  const more = async name => {
    await button('More browser actions').click();
    await page.getByRole('menuitem', { name, exact: true }).press('Enter');
  };
  const urls = ['https://first.test/', 'https://second.test/'];
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  const panels = button('Plan and changes');
  if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
  await button('Browser').click();
  const address = page.getByRole('textbox', { name: 'Address' });
  for (const url of urls) {
    if (url !== urls[0]) await button('New browser tab').click();
    await address.fill(url);
    await address.press('Enter');
    await button(url).waitFor();
  }
  await button(urls[0]).click();
  await more('Save open tabs for this chat…');
  await button('Save tabs').click();
  await page.reload();
  const reopen = button('Reopen saved tabs (2)…');
  await reopen.press('Enter');
  await button('Cancel').click();
  assert.equal(await address.inputValue(), '');
  assert.equal(await button(urls[0]).count(), 0);
  const sessionId = await page.evaluate(() => window.__preview.snap.sessionId);
  await reopen.click();
  await button('Load pages').waitFor();
  await page.evaluate(() => window.__preview.patch({ sessionId: 'other-session' }));
  await button('Load pages').waitFor({ state: 'hidden' });
  assert.equal(await reopen.count(), 0);
  await page.evaluate(sessionId => window.__preview.patch({ sessionId }), sessionId);
  await reopen.click();
  await button('Load pages').click();
  await button(urls[1]).waitFor();
  await page.locator('.tab-name[aria-current=page]').filter({ hasText: urls[0] }).waitFor();
  await more('Forget saved tabs');
  await button('Undo').click();
  // The menu offers this only while tabs are saved, so finding it again shows Undo restored them.
  await more('Forget saved tabs');
  await page.reload();
  await address.waitFor();
  assert.equal(await reopen.count(), 0);
});

test(`${browserName}: connectors, skills and the default model can be set up with no project open`, async t => {
  const page = await browser.newPage({ viewport: { width: 1000, height: 800 } });
  t.after(() => page.close());
  page.setDefaultTimeout(5000);
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.waitForFunction(() => !!window.__dialDevInternals && !!window.__preview?.snap?.workspace);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc), log = window.__setupLog = [];
    const mcp = [
      { id: 'brave', title: 'Brave Search', state: 'available', origin: 'curated', summary: 'Web search', tags: ['curated', 'API key/token required'] },
      { id: 'filesystem', title: 'Filesystem', state: 'available', origin: 'curated', summary: 'Files', tags: ['curated'], needs_project: true },
    ];
    let id = 0, skill = 'on';
    ipc.invoke = async (command, args) => {
      if (command === 'engine_call') { log.push(['engine', args.method]); throw new Error('no project is open'); }
      if (command === 'provider_setup_open') return ++id;
      if (command === 'provider_setup_close') return;
      if (command !== 'provider_setup_call') return invoke(command, args);
      const { method, params } = args;
      log.push([method, params]);
      if (method === 'auth_providers') return { providers: [], key_providers: [{ provider: 'api-key:groq', name: 'Groq', key_saved: true }] };
      if (method === 'get_settings') return { key: params.key, value: params.key === 'providers' ? {} : '' };
      if (method === 'list_models') return { models: [
        { provider: 'groq', model_id: 'fast', label: 'Fast', sources: ['listing'] },
        { provider: 'openai', model_id: 'unreachable', label: 'Unreachable', sources: ['catalog'] },
      ] };
      if (method === 'list_extensions') return { mcp: mcp.map(row => ({ ...row })) };
      if (method === 'extension_action') { Object.assign(mcp[0], { state: 'enabled', origin: 'installed' }); return { ok: true, message: 'Installed.', apply_settings: true }; }
      if (method === 'list_skills') return { text: params.action ? '' : `debugging [${skill}; bundled] x — Fix bugs` };
      if (method === 'skill_action') skill = 'off';
      return {};
    };
    window.__preview.patch({ workspace: null, sessionId: null, settingsPage: null, connection: { state: 'starting' } });
  });
  await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsOpen = true; });
  const settings = page.locator('section.settings'), button = name => settings.getByRole('button', { name, exact: true });
  const nav = name => settings.locator('.nav').getByRole('button', { name, exact: true });

  await nav('Models & providers').click();
  await button('Use Fast from Groq').click();
  await button('Change model').waitFor();
  assert.equal(await settings.getByText('Unreachable').count(), 0);

  await nav('Connectors').click();
  assert.equal(await button('Open a project first').isDisabled(), true, 'it would save a folder and none is open');
  await button('Install').click();
  await page.getByRole('dialog', { name: 'Install connector' }).getByRole('button', { name: 'Install', exact: true }).click();
  await settings.getByRole('switch').waitFor();

  await nav('Skills').click();
  await settings.getByRole('switch', { name: 'debugging' }).click();
  await settings.getByText('Off', { exact: true }).waitFor();

  const log = await page.evaluate(() => window.__setupLog);
  assert.deepEqual(log.filter(([method]) => method === 'engine'), [], 'no project engine is asked');
  assert.deepEqual(log.find(([method]) => method === 'set_settings')[1], { values: { provider: 'groq', model: 'fast' }, scope: 'global' });
  assert(log.some(([method]) => method === 'extension_action') && log.some(([method]) => method === 'skill_action'));
});
