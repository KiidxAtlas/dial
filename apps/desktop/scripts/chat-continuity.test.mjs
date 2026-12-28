// What a chat keeps when you clear it, leave it, come back to it or try another model.
import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const wide = { viewport: { width: 1280, height: 900 } };
const composer = page => page.getByRole('textbox', { name: 'Prompt' });
const run = async (page, text) => { await composer(page).fill(text); await composer(page).press('Enter'); };
const snap = (page, key) => page.evaluate(key => window.__preview.snap[key], key);
const chat = (page, title) => page.locator('.sidebar .session').filter({ hasText: title });

/** Record IPC arguments, and make the preview's `set_model` behave like the engine's: a change made
 * during a turn applies when it ends. */
async function record(page) {
  await page.evaluate(() => {
    const p = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.sent = [];
    const option = (provider, modelId, label, extra) => ({ provider, modelId, label, contextWindow: 200000, reasoning: true,
      vision: true, configured: true, local: false, listed: true, ...extra });
    p.patch({
      models: [option('anthropic', 'alpha', 'Alpha'), option('anthropic', 'beta', 'Beta'), option('openai', 'gamma', 'Gamma')],
      model: { provider: 'anthropic', modelId: 'alpha', label: 'Alpha', thinking: 'high', defaultThinking: null, levels: ['low', 'high'],
        thinkingSettable: true, acceptsImages: true },
    });
    const apply = args => {
      const m = p.snap.models.find(m => m.provider === args.provider && m.modelId === args.modelId);
      p.patch({ model: { ...p.snap.model, provider: m.provider, modelId: m.modelId, label: m.label, thinking: args.thinking ?? null } });
    };
    window.endTurn = (...tail) => {
      p.patch({ turnRunning: false, entriesFrom: p.snap.entries.length, entriesTail: tail });
      if (window.queuedModel) apply(window.queuedModel);
      window.queuedModel = null;
    };
    ipc.invoke = async (cmd, args) => {
      window.sent.push({ cmd, args });
      if (window.refuse === cmd) throw new Error('Refused for this test');
      if (cmd === 'chat_prompts') return window.otherPrompts ?? [];
      if (cmd !== 'set_model') return invoke(cmd, args);
      if (p.snap.turnRunning) window.queuedModel = args; else apply(args);
      return true;
    };
  });
}
const sent = (page, cmd) => page.evaluate(cmd => window.sent.filter(call => call.cmd === cmd).map(call => call.args), cmd);
const answer = (text = 'Done.') => ({ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false });

test(`${browserName}: /clear with a prompt keeps the setup, and Undo returns to the old chat`, async t => {
  const page = await preview(t, wide);
  await record(page);
  const old = { id: await snap(page, 'sessionId'), title: await snap(page, 'title') };
  await page.evaluate(async id => {
    const { nameChatFolder } = await import('/src/chatFolders.ts');
    nameChatFolder(window.__preview.snap.workspace.root, 'Research', undefined, [id]);
  }, old.id);
  await run(page, '/clear Start with the tests');
  await page.waitForFunction(() => window.sent.some(call => call.cmd === 'send_prompt'));
  const [created] = await sent(page, 'new_session');
  assert.equal(created.sessionId, old.id);
  assert.deepEqual([created.sameWork, created.onlyIfIdle, created.confirmCreated], [true, true, true]);
  const fresh = await snap(page, 'sessionId');
  assert.notEqual(fresh, old.id);
  const [prompt] = await sent(page, 'send_prompt');
  assert.equal(prompt.text, 'Start with the tests');
  assert.equal(prompt.expectSession.sessionId, fresh, 'the prompt goes to the new chat only');
  const filed = await page.evaluate(async () => {
    const { chatFolders } = await import('/src/chatFolders.ts');
    return chatFolders(window.__preview.snap.workspace.root)[0].sessions;
  });
  assert.ok(filed.includes(fresh), 'the new chat stays in the old one’s folder');
  await page.evaluate(() => window.endTurn());
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  await page.waitForFunction(id => window.__preview.snap.sessionId === id, old.id);
  await chat(page, old.title).first().waitFor();
});

test(`${browserName}: /clear during a turn asks first, and Cancel leaves the turn alone`, async t => {
  const page = await preview(t, wide);
  await record(page);
  const old = await snap(page, 'sessionId');
  await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
  await run(page, '/clear');
  const dialog = page.locator('dialog[open]').filter({ hasText: 'Stop and clear?' });
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  assert.deepEqual([await snap(page, 'sessionId'), await snap(page, 'turnRunning')], [old, true]);
  assert.equal((await sent(page, 'new_session')).length, 0);
  await run(page, '/clear');
  await dialog.getByRole('button', { name: 'Stop and clear' }).click();
  await page.waitForFunction(id => window.__preview.snap.sessionId !== id, old);
  assert.equal((await sent(page, 'abort')).length, 1);
});

test(`${browserName}: a chat reopens where it was left, or at the end if it was left there`, async t => {
  const page = await preview(t, wide);
  await page.evaluate(() => window.__preview.patch({ sessionId: 'reading', title: 'Reading chat', sessions: [
    { id: 'reading', title: 'Reading chat', selected: true, messageCount: 100 },
    { id: 'other', title: 'Other chat', selected: false, messageCount: 100 },
  ], entriesFrom: 0, entriesTail: Array.from({ length: 100 }, (_, i) => ({ kind: 'user', text: `Message ${i}`, images: 0 })) }));
  const view = page.locator('.scroller');
  const open = async title => {
    await chat(page, title).click();
    await page.locator('.topbar .title').getByText(title, { exact: true }).waitFor();
  };
  await view.locator('[data-entry="72"]').evaluate(el => {
    const view = el.closest('.scroller');
    view.scrollTop += el.getBoundingClientRect().top - view.getBoundingClientRect().top;
    view.dispatchEvent(new Event('scroll'));
  });
  // Leave at once: the place is kept even before the scroll has settled.
  await open('Other chat');
  await page.locator('.scroller.following').waitFor();
  await open('Reading chat');
  await page.waitForFunction(() => {
    const view = document.querySelector('.scroller:not(.following)');
    const row = view?.querySelector('[data-entry="72"]');
    return row && Math.abs(row.getBoundingClientRect().top - view.getBoundingClientRect().top) < 4;
  });
  await page.getByRole('button', { name: 'Jump to the latest message' }).click();
  await page.locator('.scroller.following').waitFor();
  await open('Other chat');
  await open('Reading chat');
  await page.locator('.scroller.following').waitFor();
});

test(`${browserName}: each chat brings back its own open diff`, async t => {
  const page = await preview(t, wide);
  const [first, second] = await page.evaluate(() => window.__preview.snap.sessions.filter(s => !s.empty).slice(0, 2).map(s => s.id));
  const go = id => page.evaluate(async id => {
    const { goToSession } = await import('/src/sessionActions.ts');
    await goToSession({ id });
  }, id);
  const diff = () => page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    return [ui.diffPath, ui.diffTurn, ui.diffExpanded];
  });
  await go(first);
  await page.evaluate(async () => {
    const { showDiff } = await import('/src/workspace.ts');
    showDiff('src/server/limiter.rs', 3);
  });
  await go(second);
  assert.deepEqual(await diff(), [null, null, false], 'another chat does not inherit it');
  await go(first);
  assert.deepEqual(await diff(), ['src/server/limiter.rs', 3, false], 'the turn it compares with is kept');
  await page.evaluate(async () => { (await import('/src/ui.ts')).ui.diffPath = null; });
  await go(second);
  await go(first);
  assert.equal((await diff())[0], null, 'a closed diff stays closed');
});

test(`${browserName}: ↑ in a new chat recalls other chats' prompts, and its own once it has some`, async t => {
  const page = await preview(t, wide);
  await record(page);
  await page.evaluate(() => { window.otherPrompts = ['newest elsewhere', 'older elsewhere']; });
  await page.getByRole('button', { name: 'New chat', exact: true }).first().click();
  await page.waitForFunction(() => window.__preview.snap.entries.length === 0);
  const box = composer(page);
  const shows = text => page.waitForFunction(text => document.querySelector('textarea[data-prompt]').value === text, text);
  await box.press('ArrowUp');
  await shows('newest elsewhere');
  await box.press('ArrowUp');
  await shows('older elsewhere');
  await box.press('ArrowDown');
  await box.press('ArrowDown');
  await shows('');
  assert.equal((await sent(page, 'chat_prompts')).length, 1, 'read once per new chat');
  await run(page, 'mine');
  await page.waitForFunction(() => window.__preview.snap.entries.length === 1);
  await page.evaluate(done => window.endTurn(done), answer());
  await box.press('ArrowUp');
  await shows('mine');
});

test(`${browserName}: the picker keeps its order after a restart and sets the default for new chats`, async t => {
  const page = await preview(t, wide);
  const open = () => page.evaluate(async () => { (await import('/src/ui.ts')).ui.modelPickerOpen = true; });
  const sort = page.getByRole('combobox', { name: 'Sort models' });
  await open();
  await sort.selectOption('newest');
  await page.reload();
  await page.locator('.k-assistant .prose').first().waitFor();
  await record(page);
  await page.evaluate(async () => {
    const { settings, snapshot } = await import('/src/bridge.ts');
    await settings.load(snapshot.value);
    // The preview's settings have no default model row; the engine always sends one.
    const page = window.__preview.snap.settingsPage;
    window.__preview.patch({ settingsPage: { ...page, settings: [...page.settings,
      { ...page.settings[0], key: 'model', label: 'Default model', value: 'openai/gamma', source: 'global' }] } });
  });
  await open();
  assert.equal(await sort.inputValue(), 'newest');
  await page.getByRole('button', { name: 'Use for new chats' }).click();
  await page.waitForFunction(() => window.sent.some(call => call.cmd === 'write_setting'));
  const [{ write }] = await sent(page, 'write_setting');
  assert.equal((await sent(page, 'write_setting'))[0].scope, 'global');
  assert.deepEqual(write, { action: 'set', key: 'model', value: 'alpha', linked: { provider: 'anthropic' } });
});

test(`${browserName}: a new chat in a folder starts with the folder's model`, async t => {
  const page = await preview(t, wide);
  await record(page);
  await page.evaluate(async () => {
    const { nameChatFolder } = await import('/src/chatFolders.ts');
    nameChatFolder(window.__preview.snap.workspace.root, 'Research');
  });
  const menu = name => page.getByRole('menu').getByRole('menuitem').filter({ has: page.getByText(name, { exact: true }) });
  const openMenu = () => page.getByRole('button', { name: 'Research', exact: true }).click({ button: 'right' });
  await openMenu();
  await menu('Default model').click();
  await menu('Gamma').click();
  await openMenu();
  await menu('New chat in folder').click();
  await page.waitForFunction(() => window.__preview.snap.model.modelId === 'gamma');
  const [set] = await sent(page, 'set_model');
  assert.equal(set.expectSession.sessionId, await snap(page, 'sessionId'), 'only the new chat changes model');
  // A model that is no longer offered is reported, not silently replaced.
  await page.evaluate(() => window.__preview.patch({ models: window.__preview.snap.models.filter(m => m.modelId !== 'gamma') }));
  await openMenu();
  await menu('New chat in folder').click();
  await page.getByText(/Gamma, this folder’s default model, is not available/).waitFor();
  assert.equal((await sent(page, 'set_model')).length, 1);
});

test(`${browserName}: retrying with another model leaves the chat on its own`, async t => {
  const page = await preview(t, wide);
  await record(page);
  await page.evaluate(done => window.__preview.patch({ turnFiles: {}, entries: [{ kind: 'user', text: 'Explain', images: 0 }, done] }), answer());
  const retry = async () => {
    await page.getByRole('button', { name: 'Regenerate with another model' }).click();
    await page.getByRole('menuitem', { name: /Beta/ }).click();
  };
  const dialog = page.locator('dialog[open]').filter({ hasText: 'with Beta' });
  await retry();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  assert.equal((await sent(page, 'set_model')).length, 0, 'nothing changes before you confirm');
  await retry();
  await dialog.getByRole('button', { name: 'Regenerate' }).click();
  await page.waitForFunction(() => window.queuedModel);
  assert.equal((await snap(page, 'model')).modelId, 'beta', 'the other model answers');
  assert.equal((await sent(page, 'send_prompt'))[0].text, 'Explain');
  await page.evaluate(done => window.endTurn(done), answer('From Beta.'));
  const model = await snap(page, 'model');
  assert.deepEqual([model.modelId, model.thinking], ['alpha', 'high'], 'its own model and effort return');

  // A refused undo sends nothing and still returns the chat to its model.
  await page.evaluate(() => { window.sent = []; window.refuse = 'undo_turn'; });
  await retry();
  await dialog.getByRole('button', { name: 'Regenerate' }).click();
  await page.waitForFunction(() => window.sent.filter(call => call.cmd === 'set_model').length === 2);
  assert.equal((await snap(page, 'model')).modelId, 'alpha');
  assert.equal((await sent(page, 'send_prompt')).length, 0);
});

test(`${browserName}: a failed turn offers the last model that answered`, async t => {
  const page = await preview(t, wide);
  await record(page);
  const button = page.getByRole('button', { name: /^Switch to .* and retry$/ });
  await page.evaluate(() => window.__preview.patch({ turnFiles: {}, turnRunning: true, entries: [{ kind: 'user', text: 'Explain', images: 0 }] }));
  await page.evaluate(() => window.endTurn({ kind: 'error', message: 'Provider unavailable' }));
  await page.getByText('Provider unavailable').waitFor();
  assert.equal(await button.count(), 0, 'no model has answered yet');
  await page.evaluate(() => window.__preview.patch({ turnRunning: true, entries: [{ kind: 'user', text: 'Explain', images: 0 }] }));
  await page.evaluate(done => window.endTurn(done), answer());
  await page.evaluate(() => window.__preview.patch({ model: { ...window.__preview.snap.model, modelId: 'beta', label: 'Beta' } }));
  await page.evaluate(() => window.__preview.patch({ turnRunning: true, entries: [{ kind: 'user', text: 'Again', images: 0 }] }));
  await page.evaluate(() => window.endTurn({ kind: 'error', message: 'Provider unavailable' }));
  assert.equal(await button.innerText(), 'Switch to Alpha and retry');
  await button.click();
  await page.waitForFunction(() => window.sent.some(call => call.cmd === 'retry_turn'));
  assert.equal((await snap(page, 'model')).modelId, 'alpha');
});
