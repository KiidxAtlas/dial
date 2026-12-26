// The sidebar does what a click says: first time, visibly, and with a way back.
import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const wide = { viewport: { width: 1280, height: 900 } };
const narrow = { viewport: { width: 620, height: 800 } };
const row = (page, title) => page.locator('.sidebar .list .session').filter({ hasText: title });
const folder = (page, name) => page.locator('.sidebar .folder-toggle').filter({ hasText: name });
const undo = page => page.getByRole('button', { name: 'Undo', exact: true });
const toggleClick = { modifiers: ['ControlOrMeta'] };

/** A known list: the open chat, three others (Beta pinned) and a working one, filed in `folders`. */
async function open(t, options, folders = []) {
  const page = await preview(t, options);
  await page.evaluate(folders => {
    const p = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.pins = [];
    ipc.invoke = (command, args, ...rest) => {
      if (command === 'pin_session') window.pins.push(args.sessionId);
      if (command === 'search_transcripts') return Promise.resolve({ has_more: false,
        hits: [{ session_id: p.snap.sessionId, entry_id: 'e1', title: 'Open chat', snippet: 'needle here', role: 'user' }] });
      return invoke(command, args, ...rest);
    };
    const chat = (id, title, extra) => ({ ...p.snap.sessions[0], id, title, meta: '2h ago · 3 messages', selected: false,
      running: false, waiting: false, pinned: false, empty: false, activity: 'idle', openElsewhere: false, ...extra });
    p.patch({ sessions: [chat(p.snap.sessionId, 'Open chat', { selected: true }), chat('a', 'Alpha'),
      chat('b', 'Beta', { pinned: true }), chat('c', 'Gamma'), chat('d', 'Busy one', { running: true, activity: 'running' })] });
    const key = 'dial.chat-folders:' + p.snap.workspace.root, value = JSON.stringify(folders);
    localStorage.setItem(key, value);
    window.dispatchEvent(new StorageEvent('storage', { key, newValue: value }));
  }, folders);
  await row(page, 'Open chat').waitFor();
  return page;
}
const saved = page => page.evaluate(() =>
  JSON.parse(localStorage.getItem('dial.chat-folders:' + window.__preview.snap.workspace.root))
    .map(f => [f.name, f.sessions, f.collapsed]));
const three = [
  { id: 'f1', name: 'First', sessions: [], collapsed: false },
  { id: 'f2', name: 'Work', sessions: ['a', 'c'], collapsed: false },
  { id: 'f3', name: 'Last', sessions: [], collapsed: true },
];

test(`${browserName}: Undo puts a removed folder back in place with its chats`, async t => {
  const page = await open(t, wide, three);
  const before = await saved(page);
  await folder(page, 'Work').click(toggleClick);
  await page.keyboard.press('Delete');
  await folder(page, 'Work').waitFor({ state: 'detached' });
  await row(page, 'Alpha').waitFor();
  await undo(page).click();
  await folder(page, 'Work').waitFor();
  assert.deepEqual(await saved(page), before);
});

test(`${browserName}: the folder menu's Remove offers the same Undo`, async t => {
  const page = await open(t, wide, three);
  const before = await saved(page);
  await page.getByRole('button', { name: 'Actions for Work' }).click();
  await page.getByRole('menuitem', { name: 'Remove folder (keep chats)' }).click();
  await folder(page, 'Work').waitFor({ state: 'detached' });
  // A chat filed elsewhere before Undo stays where it was put.
  await page.evaluate(async () => (await import('/src/chatFolders.ts')).fileChats(window.__preview.snap.workspace.root, ['a'], 'f1'));
  await undo(page).click();
  await folder(page, 'Work').waitFor();
  assert.deepEqual(await saved(page), [['First', ['a'], false], ['Work', ['c'], false], before[2]]);
});

test(`${browserName}: one Undo restores a folder and chats deleted together`, async t => {
  const page = await open(t, wide, three);
  const before = await saved(page);
  await folder(page, 'Work').click(toggleClick);
  await row(page, 'Alpha').click(toggleClick);
  await page.keyboard.press('Delete');
  await row(page, 'Alpha').waitFor({ state: 'detached' });
  assert.equal(await folder(page, 'Work').count(), 0);
  assert.equal(await undo(page).count(), 1);
  await undo(page).click();
  await row(page, 'Alpha').waitFor();
  assert.deepEqual(await saved(page), before);
});

test(`${browserName}: Undo also brings back a blank chat the removed folder was keeping`, async t => {
  const page = await open(t, wide, three);
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ sessions: p.snap.sessions.map(s => s.id === 'c' ? { ...s, empty: true } : s) });
  });
  await folder(page, 'Work').click(toggleClick);
  await page.keyboard.press('Delete');
  await row(page, 'Gamma').waitFor({ state: 'detached' });
  await undo(page).click();
  await row(page, 'Gamma').waitFor();
});

for (const [name, button, worked] of [
  ['pin', '.pin-btn', page => page.waitForFunction(() => window.pins.join() === 'a')],
  ['…', '.row-btn:not(.pin-btn)', page => page.getByRole('menuitem', { name: 'Rename', exact: true }).waitFor()],
]) {
  test(`${browserName}: a chat's ${name} button works on the first press while an empty search is open`, async t => {
    const page = await open(t, wide);
    await page.getByRole('button', { name: 'Search chats', exact: true }).click();
    const search = page.getByRole('textbox', { name: 'Search sessions' });
    await search.waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => true));
    await row(page, 'Alpha').hover();
    const target = row(page, 'Alpha').locator(button), box = await target.boundingBox();
    // The fold moves the list by the height of the search tools (about 43px); ignore pixel rounding.
    const inPlace = async when => assert.ok(Math.abs((await target.boundingBox()).y - box.y) < 4, `the list moved ${when}`);
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.waitForTimeout(100);
    await inPlace('under a press');
    await page.mouse.up();
    await worked(page);
    // An open menu keeps the row it points at in place; the idle search folds after it closes.
    if (name === '…') { await inPlace('under its menu'); await page.keyboard.press('Escape'); }
    await search.waitFor({ state: 'detached' });
  });
}

test(`${browserName}: a filter shows its matches in collapsed folders and leaves them collapsed`, async t => {
  const page = await open(t, wide, [
    { id: 'f1', name: 'Work', sessions: ['b'], collapsed: true }, { id: 'f2', name: 'Other', sessions: ['c'], collapsed: true }]);
  assert.equal(await row(page, 'Beta').count(), 0);
  await page.getByRole('button', { name: 'Search chats', exact: true }).click();
  const filter = page.getByLabel('Filter chat titles');
  await filter.selectOption('Pinned');
  await row(page, 'Beta').waitFor();
  assert.equal(await row(page, 'Gamma').count(), 0);
  await page.getByText('No chats in this folder match.', { exact: true }).waitFor();
  assert.equal(await folder(page, 'Work').getAttribute('aria-expanded'), 'true');
  await folder(page, 'Work').click();
  await filter.selectOption('Today');
  await row(page, 'Gamma').waitFor();
  await filter.selectOption('');
  await row(page, 'Beta').waitFor({ state: 'detached' });
  assert.deepEqual((await saved(page)).map(f => f[2]), [true, true]);
});

test(`${browserName}: a chat or folder made under the Active filter appears`, async t => {
  const page = await open(t, wide);
  const active = page.locator('.chat-activity').getByRole('button', { name: /^Active/ });
  await active.click();
  await row(page, 'Alpha').waitFor({ state: 'detached' });
  await page.getByRole('button', { name: 'New chat folder', exact: true }).click();
  const named = page.getByRole('textbox', { name: 'Folder name' });
  const item = page.getByRole('menuitem', { name: 'New chat folder…' });
  await named.or(item).first().waitFor();
  if (await item.count()) await item.click();
  await named.fill('Fresh');
  await named.press('Enter');
  await folder(page, 'Fresh').waitFor();
  await active.click();
  await row(page, 'Alpha').waitFor({ state: 'detached' });
  await page.getByRole('button', { name: 'New chat', exact: true }).first().click();
  await page.locator('.sidebar .list .session[aria-current=true]').waitFor();
  await row(page, 'Alpha').waitFor();
});

test(`${browserName}: a message result in the open chat puts the narrow-window sidebar away`, async t => {
  const page = await open(t, wide);
  await page.setViewportSize(narrow.viewport);
  await page.locator('.topbar .show-sidebar').click();
  await page.getByRole('button', { name: 'Search chats', exact: true }).click();
  const search = page.getByRole('textbox', { name: 'Search sessions' });
  await search.fill('needle');
  await search.press('Enter');
  await page.locator('.sidebar .hit').first().click();
  await page.locator('.sidebar.floating').waitFor({ state: 'detached' });
});

test(`${browserName}: only a plain double-click renames a chat`, async t => {
  const page = await open(t, wide);
  const name = page.getByRole('textbox', { name: 'Session name' });
  await row(page, 'Alpha').dblclick(toggleClick);
  assert.equal(await row(page, 'Alpha').getAttribute('aria-pressed'), 'false', 'picked, then dropped');
  assert.equal(await name.count(), 0);
  await row(page, 'Alpha').dblclick();
  await name.waitFor();
});
