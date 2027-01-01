import test from 'node:test';
import assert from 'node:assert/strict';
import { bridgeServer } from '../dev/bridge-fixture.mjs';
import { nextTick } from 'vue';

test('Back from a citation restores its panel, file selection and activating link, only in its session', async t => {
  const vite = await bridgeServer(t);
  const { showFile, canGoBackFromFile, goBackFromFile } = await vite.ssrLoadModule('/src/workspace.ts');
  const { ui } = await vite.ssrLoadModule('/src/ui.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  snapshot.value = { workspace: { root: '/project' }, sessionId: 'first', connection: { state: 'live', model: 'test', engineVersion: null }, sessions: [] };
  Object.assign(ui, { inspectorTab: 'terminal', inspectorOpen: false, filePath: 'previous.md', fileLines: null });
  let focused = false;
  const link = { isConnected: true, focus() { focused = true; }, scrollIntoView() {} };
  const range = { start: 12, end: 13 };
  showFile('src/app.ts', range, link);
  showFile('notes.md', null, link);
  goBackFromFile();
  assert.deepEqual([ui.inspectorTab, ui.filePath, ui.fileLines], ['files', 'src/app.ts', range]);
  goBackFromFile();
  await nextTick();
  assert.deepEqual([ui.inspectorTab, ui.inspectorOpen, ui.filePath, ui.fileLines], ['terminal', false, 'previous.md', null]);
  assert.equal(focused, true);
  assert.equal(canGoBackFromFile(), false);
  showFile('src/app.ts', range, link);
  snapshot.value = { ...snapshot.value, sessionId: 'different' };
  assert.equal(canGoBackFromFile(), false);
});

test('workspace resume isolates projects and chats, keeping only relative files and display choices', async t => {
  const values = new Map();
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: key => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
    removeItem: key => values.delete(key),
  } });
  t.after(() => original ? Object.defineProperty(globalThis, 'localStorage', original) : delete globalThis.localStorage);
  const vite = await bridgeServer(t);
  const { showFile, workspace } = await vite.ssrLoadModule('/src/workspace.ts');
  const { ui } = await vite.ssrLoadModule('/src/ui.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const open = (root, sessionId) => {
    snapshot.value = { workspace: { root }, sessionId, connection: { state: 'live', model: 'test', engineVersion: null }, sessions: [] };
  };
  open('/a', 'one');
  const lines = { start: 4, end: 7 };
  showFile('src/main.rs', lines);
  ui.dockedPanel = 'workers';
  workspace.pendingUrl = 'https://invalid.example/private';
  open('/a', 'two');
  assert.equal(workspace.pendingUrl, null);
  assert.equal(ui.filePath, null);
  showFile('../outside');
  open('/b', 'one');
  assert.equal(ui.filePath, null);
  Object.assign(ui, { inspectorOpen: false, inspectorTab: 'activity', dockedPanel: null });
  open('/a', 'one');
  assert.deepEqual([ui.filePath, ui.fileLines, ui.inspectorOpen, ui.inspectorTab, ui.dockedPanel], ['src/main.rs', lines, true, 'files', 'workers']);
  open('/a', 'two');
  assert.equal(ui.filePath, null);
  assert.doesNotMatch([...values.values()].join(''), /outside|invalid\.example/);
  await nextTick();
});

test('citation highlights preserve anchors, stay scoped to the chat and never turn invalid links into searches', async t => {
  const vite = await bridgeServer(t);
  const { openEvidencePassage, openInBrowser, workspace } = await vite.ssrLoadModule('/src/workspace.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  snapshot.value = { workspace: { root: '/a' }, sessionId: 'one', connection: { state: 'live' }, sessions: [] };
  const url = 'https://docs.example/guide?version=2#limits';
  openEvidencePassage('not a url', 'Never a search');
  assert.equal(workspace.pendingUrl, null);
  openEvidencePassage(url, '… Retry-after,  in seconds … more');
  assert.equal(workspace.pendingUrl, `${url}:~:text=Retry%2Dafter%2C%20in%20seconds`);
  assert.equal(workspace.passage.text, '… Retry-after, in seconds … more');
  openEvidencePassage(url, '[2026-01-07] Match this passage');
  assert.equal(workspace.pendingUrl, `${url}:~:text=Match%20this%20passage`);
  openInBrowser(url);
  assert.equal(workspace.passage, null);
  openEvidencePassage('http://localhost:9000/', 'No public highlight');
  assert.equal(workspace.pendingUrl, 'http://localhost:9000/');
  assert.equal(workspace.passage, null);
  openEvidencePassage(url, 'Too short');
  assert.equal(workspace.pendingUrl, url);
  assert.equal(workspace.passage.text, 'Too short');
  snapshot.value = { ...snapshot.value, sessionId: 'two' };
  assert.equal(workspace.passage, null);
  assert.equal(workspace.pendingUrl, null);
});

test('historical previews are offered but never opened during resume, even with auto-open enabled', async t => {
  const vite = await bridgeServer(t);
  const { trackPreviews, workspace } = await vite.ssrLoadModule('/src/workspace.ts');
  workspace.autoOpenPreviews = true;
  const server = port => ({ kind: 'tool', output: { text: `Local: http://localhost:${port}/` } });
  const snap = { workspace: { root: '/a' }, sessionId: 'one', historyLoading: true, entries: [] };
  trackPreviews(snap);
  snap.historyLoading = false;
  snap.entries.push(server(8100));
  trackPreviews(snap);
  assert.deepEqual(workspace.previews, ['http://localhost:8100/']);
  assert.equal(workspace.pendingUrl, null);
  snap.workspace.root = '/b';
  snap.entries.push(server(8101));
  trackPreviews(snap);
  assert.equal(workspace.pendingUrl, null);
  snap.entries.push(server(8102));
  trackPreviews(snap);
  assert.equal(workspace.pendingUrl, 'http://localhost:8102/');
});
