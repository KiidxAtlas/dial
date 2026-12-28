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

test(`${browserName}: several chats move without a prompt and one Undo restores them all`, async t => {
  const page = await open(t, wide, three);
  const before = await saved(page);
  await row(page, 'Alpha').click(toggleClick);
  await row(page, 'Gamma').click(toggleClick);
  await page.keyboard.press('Delete');
  await row(page, 'Alpha').waitFor({ state: 'detached' });
  await row(page, 'Gamma').waitFor({ state: 'detached' });
  assert.equal(await page.getByRole('dialog').count(), 0);
  await page.getByText('Moved 2 chats to Recently Deleted', { exact: true }).waitFor();
  await undo(page).click();
  await row(page, 'Alpha').waitFor();
  await row(page, 'Gamma').waitFor();
  assert.deepEqual(await saved(page), before);
});

test(`${browserName}: Restore and cancelled deletion never purge a chat; confirmation targets only the selection`, async t => {
  const page = await open(t, wide);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.purges = [];
    ipc.invoke = (command, args, ...rest) => {
      if (command === 'delete_sessions') window.purges.push(args);
      return invoke(command, args, ...rest);
    };
  });
  await row(page, 'Alpha').click(toggleClick);
  await row(page, 'Gamma').click(toggleClick);
  await page.keyboard.press('Delete');
  const trash = page.locator('details.trash');
  await trash.locator('summary').click();
  const purge = trash.getByRole('button', { name: 'Delete permanently…' });
  await trash.getByRole('checkbox', { name: 'Alpha' }).check();
  await purge.click();
  const confirm = page.getByRole('button', { name: 'Delete permanently', exact: true });
  await confirm.waitFor();
  await page.keyboard.press('Escape');
  await confirm.waitFor({ state: 'hidden' });
  await trash.getByRole('button', { name: 'Restore' }).click();
  await row(page, 'Alpha').waitFor();
  assert.equal(await purge.isDisabled(), true);
  assert.deepEqual(await page.evaluate(() => window.purges), []);
  await trash.getByRole('checkbox', { name: 'Gamma' }).check();
  await purge.click();
  await confirm.click();
  await trash.waitFor({ state: 'detached' });
  const { calls, root } = await page.evaluate(() => ({ calls: window.purges, root: window.__preview.snap.workspace.root }));
  assert.deepEqual(calls, [{ workspaceRoot: root, sessionIds: ['c'], confirmRemoval: true }]);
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
    const search = page.getByRole('textbox', { name: 'Search chats' });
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
  assert.equal(await page.locator('.chat-activity').count(), 0, 'the Running heading already shows it');
  await page.evaluate(() => { const p = window.__preview;
    p.patch({ sessions: p.snap.sessions.map(s => s.id === 'd' ? { ...s, pinned: true } : s) }); });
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

test(`${browserName}: activity inside a collapsed folder stays reachable when every chat is busy`, async t => {
  const page = await open(t, wide, [{ id: 'f', name: 'Work', sessions: ['d'], collapsed: true }]);
  await page.evaluate(() => { const p = window.__preview;
    p.patch({ sessions: p.snap.sessions.map(s => ({ ...s, running: true, activity: 'running' })) }); });
  assert.equal(await row(page, 'Busy one').count(), 0);
  const active = page.locator('.chat-activity').getByRole('button', { name: /^Active/ });
  await active.click();
  await row(page, 'Busy one').waitFor();
  await active.click();
  assert.equal(await folder(page, 'Work').getAttribute('aria-expanded'), 'false');
});

test(`${browserName}: palette leads with available shortcuts and navigates in displayed order`, async t => {
  const page = await open(t, wide);
  const mod = await page.evaluate(() => window.__preview.snap.platform === 'macos' ? 'Meta' : 'Control');
  await page.keyboard.press(`${mod}+k`);
  const palette = page.getByRole('dialog', { name: 'Command palette' });
  const rows = palette.getByRole('option');
  await rows.first().waitFor();
  assert.deepEqual((await rows.locator('.label').allTextContents()).slice(0, 3), ['New chat', 'Find in chat', 'Search chats']);
  for (let i = 0; i < 3; i++) {
    assert.equal(await rows.nth(i).getAttribute('aria-selected'), 'true');
    assert.ok(await rows.nth(i).locator('kbd').isVisible());
    await page.keyboard.press('ArrowDown');
  }
});

test(`${browserName}: jump to message results past a full page of chat titles`, async t => {
  const page = await open(t, wide);
  await page.evaluate(() => { const p = window.__preview;
    p.patch({ sessions: [...p.snap.sessions, ...Array.from({ length: 40 }, (_, i) =>
      ({ ...p.snap.sessions[1], id: `match-${i}`, title: `needle ${i}` }))] }); });
  await page.getByRole('button', { name: 'Search chats', exact: true }).click();
  await page.getByRole('textbox', { name: 'Search chats' }).fill('needle');
  await page.locator('.sidebar .message-jump').press('Enter');
  await page.locator('.sidebar [aria-label="Transcript search results"]:focus').waitFor();
  await page.keyboard.press('Tab');
  await page.locator('.sidebar .hit:focus').first().waitFor();
});

test(`${browserName}: a message result in the open chat puts the narrow-window sidebar away`, async t => {
  const page = await open(t, wide);
  await page.setViewportSize(narrow.viewport);
  await page.locator('.topbar .show-sidebar').click();
  await page.getByRole('button', { name: 'Search chats', exact: true }).click();
  const search = page.getByRole('textbox', { name: 'Search chats' });
  await search.fill('needle');
  await search.press('Enter');
  await page.locator('.sidebar .hit').first().waitFor();
  for (const label of ['Chat titles', 'Messages']) await page.locator('.sidebar .list').getByText(label, { exact: true }).waitFor();
  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/chat-search.png` });
  await page.locator('.sidebar .hit').first().click();
  await page.locator('.sidebar.floating').waitFor({ state: 'detached' });
});

test(`${browserName}: only a plain double-click renames a chat`, async t => {
  const page = await open(t, wide);
  const name = page.getByRole('textbox', { name: 'Chat name' });
  await row(page, 'Alpha').dblclick(toggleClick);
  assert.equal(await row(page, 'Alpha').getAttribute('aria-pressed'), 'false', 'picked, then dropped');
  assert.equal(await name.count(), 0);
  await row(page, 'Alpha').dblclick();
  await name.waitFor();
});

test(`${browserName}: resting on a chat previews it, and leaving or pressing puts the preview away`, async t => {
  const page = await open(t, wide);
  await page.evaluate(() => { const p = window.__preview;
    p.patch({ sessions: p.snap.sessions.map(s => s.id === 'a' ? { ...s, lastMessage: 'Fix the failing import' } : s) }); });
  const card = page.locator('.chat-preview');
  await row(page, 'Alpha').hover();
  await card.getByText('Fix the failing import').waitFor();
  await page.locator('.topbar').hover();
  await card.waitFor({ state: 'detached' });
});

test(`${browserName}: likely duplicates are selected for review, never deleted, and the newest is kept`, async t => {
  const page = await open(t, wide);
  await page.evaluate(() => { const p = window.__preview, base = p.snap.sessions.find(s => s.id === 'a');
    const chat = (id, extra) => ({ ...base, id, title: 'hello', ...extra });
    p.patch({ sessions: [...p.snap.sessions, chat('n1'), chat('n2'), chat('n3', { pinned: true }), chat('n4', { meta: '3h ago · 40 messages' })] }); });
  await page.locator('.chats-head .rail-head').click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Select likely duplicates…' }).click();
  await page.getByText('1 selected', { exact: true }).waitFor();
  assert.equal(await page.locator('.sidebar .session[aria-pressed=true]').count(), 1);
  assert.equal(await row(page, 'hello').count(), 4);
});
