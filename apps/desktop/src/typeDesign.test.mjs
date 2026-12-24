import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'vite';
import { bridgeServer } from '../dev/bridge-fixture.mjs';

test('build steps accrue only for the matching type and never invent progress', async () => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, hmr: false, watch: null } });
  try {
    const { applyTypeChange, typeState, types } = await vite.ssrLoadModule('/src/savedTypes.ts');
    const saves = typeState.firstSaves;
    saves.set('book', {});
    applyTypeChange(null);
    applyTypeChange('book'); // A list or item refresh is not a build step.
    applyTypeChange({ id: 'other', choices: { fields: ['Name'] } });
    assert.deepEqual(saves.get('book'), {});
    assert.equal(saves.has('other'), false);
    applyTypeChange({ id: 'book', choices: { fields: ['Title', 'Ingredients'] } });
    applyTypeChange({ id: 'book', choices: { saved: 1 } });
    applyTypeChange({ id: 'book', choices: { app: 14 } });
    applyTypeChange({ id: 'book', choices: { checked: true } });
    assert.deepEqual(saves.get('book'), { fields: ['Title', 'Ingredients'], saved: 1, app: 14, checked: true });
    assert.equal(types.revision.book, 5);
    saves.delete('book');
    applyTypeChange({ id: 'book', choices: { app: 15 } });
    assert.equal(saves.size, 0);
  } finally {
    await vite.close();
  }
});

test('answers name the local images they show', async () => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, hmr: false, watch: null } });
  try {
    const { markdownImages } = await vite.ssrLoadModule('/src/typeExtract.ts');
    const text = '![a](/tmp/a.png) ![b](./out/b%20c.jpg) ![w](https://x/y.png) ![a](/tmp/a.png)';
    assert.deepEqual(markdownImages(text, '/proj/'), ['/tmp/a.png', '/proj/out/b c.jpg']);
    const unc = String.raw`\\server\share\image.png`;
    assert.deepEqual(markdownImages(`![bad](a%ZZ) ![a](file:///C:/work/a%20b.png) ![b](${unc}) ![c](file://server/share/c.png)`, 'C:/work'),
      ['C:/work/a b.png', unc, '//server/share/c.png']);
  } finally {
    await vite.close();
  }
});

test('Save to Type preserves the answer before extraction and stops on storage or scope failures', async t => {
  const vite = await bridgeServer(t);
  const { typeApi, saveTo, pendingSave } = await vite.ssrLoadModule('/src/savedTypes.ts');
  const { snapshot, engine } = await vite.ssrLoadModule('/src/bridge.ts');
  const session = { workspace: { root: 'project' }, sessionId: 's', connection: { state: 'offline' }, entries: [], sessions: [] };
  snapshot.value = session;
  const save = pendingSave('  🍋\r\n', ['/tmp/image.png'], 'project', 's');
  const calls = [];
  t.mock.method(typeApi, 'get', async () => ({ def: { id: 'book', sessions: { project: 's' } }, hasApp: true }));
  t.mock.method(typeApi, 'preserve', async (id, source) => {
    calls.push([id, source]);
    return { bytes: Buffer.byteLength(source.text), imageCount: source.images.length };
  });
  t.mock.method(engine, 'send', async () => { calls.push('extract'); return true; });
  assert.equal(await saveTo('book', save), true);
  assert.deepEqual(calls, [['book', save], 'extract']);
  typeApi.preserve.mock.mockImplementationOnce(async () => { throw Error('disk full'); });
  assert.equal(await saveTo('book', save), false);
  typeApi.preserve.mock.mockImplementationOnce(async () => ({ bytes: 0, imageCount: 1 }));
  assert.equal(await saveTo('book', save), false);
  snapshot.value = { ...session, workspace: { root: 'other' } };
  assert.equal(await saveTo('book', save), false);
  assert.equal(typeApi.preserve.mock.callCount(), 3);
  assert.equal(engine.send.mock.callCount(), 1);
});

test('failed Types lookup and stale workspace replies never hide ordinary sessions', async t => {
  const vite = await bridgeServer(t);
  const { typeApi, types, refreshTypes, followTypeSession, isTypeSession } = await vite.ssrLoadModule('/src/savedTypes.ts');
  const { sessionGroups } = await vite.ssrLoadModule('/src/sessionActions.ts');
  t.mock.method(typeApi, 'list', async () => { throw Error('offline'); });
  t.mock.method(typeApi, 'location', async () => ({}));
  const previous = globalThis.isTauri;
  globalThis.isTauri = true;
  t.after(() => { if (previous === undefined) delete globalThis.isTauri; else globalThis.isTauri = previous; });
  const rows = ['ordinary', 'classified'].map(id => ({ id, title: id, empty: false }));
  const groups = () => sessionGroups({ sessions: rows, workspace: { root: 'project' } }).flatMap(g => g.sessions.map(s => s.id));
  await refreshTypes();
  assert.equal(types.listError, true);
  assert.deepEqual(groups(), ['ordinary', 'classified']);
  assert.equal(isTypeSession('ordinary'), false);
  typeApi.list.mock.mockImplementation(async () => [{ sessions: ['classified'] }]);
  await refreshTypes();
  assert.equal(types.listError, false);
  assert.deepEqual(groups(), ['ordinary']);
  let resolveStale;
  typeApi.list.mock.mockImplementationOnce(() => new Promise(resolve => { resolveStale = resolve; }));
  const stale = refreshTypes();
  typeApi.list.mock.mockImplementation(async () => []);
  followTypeSession('next', null, 'project', null);
  resolveStale([{ sessions: ['ordinary'] }]);
  await stale;
  assert.deepEqual(groups(), ['ordinary', 'classified']);
});

test('recent sessions group by age once they span more than one', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { sessionGroups } = await vite.ssrLoadModule('/src/sessionActions.ts');
  const row = (id, meta, extra = {}) => ({ id, title: id, meta, empty: false, pinned: false, running: false, waiting: false, ...extra });
  const snap = sessions => ({ sessions, workspace: { root: 'grouping' } });
  const names = (s, filter) => sessionGroups(snap(s), filter).map(g => `${g.name}:${g.sessions.map(x => x.id).join(',')}`);
  const rows = [row('a', 'just now · 2 messages'), row('b', '5h ago · 1 message'), row('c', 'yesterday'), row('d', '3d ago'), row('e', 'Mar 4, 2025'), row('p', '1d ago', { pinned: true })];
  assert.deepEqual(names(rows), ['Pinned:p', 'Today:a,b', 'Yesterday:c', 'This week:d', 'Older:e']);
  assert.deepEqual(names(rows.slice(0, 2)), ['Recents:a,b']);
  assert.deepEqual(names(rows, 'a'), ['Recents:a']);
  const external = row('external', 'just now', { openElsewhere: true });
  assert.deepEqual(names([...rows, external]), names(rows));
  assert.deepEqual(names([external], 'external'), ['Recents:external'], 'explicit search still allows attachment');
  assert.deepEqual(names([row('attach 1234567890abcdef', ''), row('attach -- 1234567890abcdef', ''), row('attach a file', '')]), ['Recents:attach a file']);
  const busy = [...rows, row('run', 'just now', { running: true }), row('ask', '2d ago', { waiting: true, running: true, pinned: true })];
  assert.deepEqual(names(busy).slice(0, 3), ['Pinned:p,ask', 'Working:run', 'Today:a,b'], 'waiting pins stay pinned without a duplicate status row');
});

test('a busy session row says what it is doing; the one on screen says what exactly', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { sessionNote, sessionStatus } = await vite.ssrLoadModule('/src/sessionActions.ts');
  const snap = { approvals: [{ approvalId: 'a', tool: 'bash', summary: 'git push' }], question: null, plan: [{ text: 'Write tests', status: 'in_progress' }] };
  const idle = { approvals: [], question: null, plan: [] };
  assert.equal(sessionStatus({ running: false, waiting: false, selected: true }, snap), '');
  assert.equal(sessionStatus({ running: true, waiting: true, selected: true }, snap), 'Approve: git push');
  assert.equal(sessionStatus({ running: true, waiting: true, selected: true }, { ...snap, question: {} }), 'Has a question for you');
  assert.equal(sessionStatus({ running: true, waiting: true, selected: false }, snap), 'Waiting for you');
  assert.equal(sessionStatus({ running: true, waiting: false, selected: true }, snap), 'Write tests');
  assert.equal(sessionStatus({ running: true, waiting: false, selected: true }, idle), 'Working');
  assert.equal(sessionStatus({ running: true, waiting: false, selected: false }, snap), 'Working');
  // The row's second line leaves plain work to the dot, and keeps everything that needs reading.
  assert.equal(sessionNote({ running: true, waiting: false, selected: true }, snap), '');
  assert.equal(sessionNote({ running: true, waiting: true, selected: true }, snap), 'Approve: git push');
  assert.equal(sessionNote({ running: true, waiting: false, activity: 'queued' }, snap), sessionStatus({ running: true, waiting: false, activity: 'queued' }, snap));
  assert.notEqual(sessionNote({ running: true, waiting: false, activity: 'queued' }, snap), '');
  for (const [activity, label] of [
    ['needsApproval', 'Needs approval'], ['needsAnswer', 'Has a question for you'],
    ['queued', 'Queued'], ['waitingForBackground', 'Waiting for background work'],
    ['done', 'Turn completed'], ['failed', 'Turn failed'], ['cancelled', 'Turn cancelled'], ['unknown', 'Status unknown'],
  ]) {
    assert.equal(sessionStatus({ activity, selected: activity !== 'needsApproval' }, snap), label);
  }
});

test('switching selection keeps the same rows in Recents, including around a blank session', async t => {
  const vite = await bridgeServer(t);
  const { sessionGroups } = await vite.ssrLoadModule('/src/sessionActions.ts');
  const rows = ['blank', 'one', 'two'].map(id => ({ id, title: id, empty: id === 'blank', meta: 'just now' }));
  for (const selected of ['one', 'blank', 'two', 'one']) {
    const groups = sessionGroups({ sessions: rows.map(s => ({ ...s, selected: s.id === selected })), workspace: { root: 'grouping' } });
    assert.deepEqual(groups.find(g => g.name === 'Recents')?.sessions.map(s => s.id), ['one', 'two']);
    assert.equal(groups[0].name, 'Recents', 'selecting the blank must not shift Recents down');
    assert.equal(groups.some(g => g.sessions.some(s => s.id === 'blank')), selected === 'blank');
  }
});

test('abandoned blanks disappear from history, title search, shortcuts and deletion fallbacks', async t => {
  const vite = await bridgeServer(t);
  const { sessionGroups, sessionOrder } = await vite.ssrLoadModule('/src/sessionActions.ts');
  const sessions = [{}, { selected: true }, { pinned: true }, { activity: 'queued' }, { running: true }, {}, {}]
    .map((extra, id) => ({ id: `s${id}`, title: `empty ${id}`, empty: true, ...extra }));
  const snap = { sessions, workspace: { root: 'project' }, collabSessionId: 's5', collabSessions: ['s6'] };
  assert.equal(sessionGroups(snap).some(g => g.name === 'Empty chats'), false);
  assert.deepEqual(sessionOrder(snap).map(s => s.id), ['s2', 's4', 's3', 's1']);
  assert.deepEqual(sessionGroups(snap, 'empty 0'), []);
  assert.equal(sessionGroups(snap, '', true).some(g => g.sessions.includes(sessions[0])), false);
});

test('opening a working session does not reorder the Working group', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { sessionGroups } = await vite.ssrLoadModule('/src/sessionActions.ts');
  const row = (id, extra = {}) => ({ id, title: id, meta: 'just now', empty: false, running: true, waiting: false, ...extra });
  const working = (sessions, filter) => sessionGroups({ sessions, workspace: { root: 'busy' } }, filter).find(g => g.name === 'Working')?.sessions.map(s => s.id);
  assert.deepEqual(working([row('a'), row('b'), row('c')]), ['a', 'b', 'c']);
  // The engine lists the opened session first; the group keeps its order.
  assert.deepEqual(working([row('c', { selected: true }), row('a'), row('b')]), ['a', 'b', 'c']);
  assert.deepEqual(working([row('b', { selected: true }), row('c'), row('a')]), ['a', 'b', 'c']);
  // A search that hides a row doesn't send it to the bottom afterwards.
  assert.deepEqual(working([row('a'), row('b'), row('c')], 'c'), ['c']);
  assert.deepEqual(working([row('c'), row('b'), row('a')]), ['a', 'b', 'c']);
  // Needs you and back keeps the place; a session that stops and starts again goes last.
  assert.deepEqual(working([row('a', { waiting: true }), row('b'), row('c')]), ['b', 'c']);
  assert.deepEqual(working([row('c'), row('a'), row('b')]), ['a', 'b', 'c']);
  working([row('b'), row('c'), row('a', { running: false })]);
  assert.deepEqual(working([row('a'), row('b'), row('c')]), ['b', 'c', 'a']);
});

test('sidebar and shortcuts put pins first, then folders, then remaining chats', async t => {
  const store = new Map();
  const prevStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: key => store.get(key) ?? null,
      setItem: (key, val) => store.set(key, String(val)),
      removeItem: key => store.delete(key),
    },
  });
  t.after(() => {
    if (prevStorage) Object.defineProperty(globalThis, 'localStorage', prevStorage);
    else delete globalThis.localStorage;
  });
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { nameChatFolder, toggleChatFolder } = await vite.ssrLoadModule('/src/chatFolders.ts');
  const { sessionGroups, sessionOrder, historyFilter, visibleHistory } = await vite.ssrLoadModule('/src/sessionActions.ts');
  const root = 'folders-top';
  nameChatFolder(root, 'Alpha', undefined, ['filed']);
  nameChatFolder(root, 'Empty');
  const row = (id, extra = {}) => ({ id, title: id, meta: 'just now', empty: false, pinned: false, running: false, waiting: false, ...extra });
  const snap = {
    workspace: { root },
    sessions: [
      row('recent'),
      row('pinned', { pinned: true }),
      row('work', { running: true }),
      row('ask', { waiting: true, running: true }),
      row('filed'),
    ],
  };
  const groups = sessionGroups(snap);
  assert.deepEqual(groups.map(g => `${g.name}:${g.sessions.map(s => s.id).join(',')}`), [
    'Pinned:pinned',
    'Alpha:filed',
    'Empty:',
    'Needs you:ask',
    'Working:work',
    'Recents:recent',
  ]);
  assert.deepEqual(sessionOrder(snap).map(s => s.id), ['pinned', 'filed', 'ask', 'work', 'recent']);

  // Activity is a single queue across pins and collapsed folders; Companion owns its own queue.
  toggleChatFolder(root, groups[1].folder.id);
  Object.assign(snap.sessions[4], { waiting: true, running: true });
  snap.sessions.push(row('queued', { pinned: true, activity: 'queued' }), row('private', { waiting: true }));
  snap.collabSessions = ['private'];
  historyFilter.value = 'Active';
  const page = visibleHistory(snap);
  assert.deepEqual([page.active, page.waiting], [4, 2]);
  assert.deepEqual(page.visible.map(g => g.name), ['Needs you', 'Working', 'Queued']);
  assert.deepEqual(sessionOrder(snap).map(s => s.id), ['ask', 'filed', 'work', 'queued']);
  historyFilter.value = 'Needs you';
  assert.deepEqual(sessionOrder(snap).map(s => s.id), ['ask', 'filed']);
  snap.sessions[4].waiting = false;
  assert.deepEqual(sessionOrder(snap).map(s => s.id), ['ask']);
  historyFilter.value = '';
  assert.deepEqual(sessionOrder(snap).map(s => s.id), ['pinned', 'queued', 'ask', 'work', 'recent']);
});
