import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';
import vue from '@vitejs/plugin-vue';
import { createSSRApp, h } from 'vue';
import { renderToString } from 'vue/server-renderer';

async function server(t) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null } });
  t.after(() => previous ? Object.defineProperty(globalThis, 'localStorage', previous) : delete globalThis.localStorage);
  const vite = await createServer({
    root: fileURLToPath(new URL('../', import.meta.url)),
    configFile: false, plugins: [vue()], server: { middlewareMode: true, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  t.after(() => vite.close());
  return vite;
}

test('an unconfirmed delegation stays visible without claiming progress or offering terminal actions', async t => {
  const vite = await server(t);
  const { default: Panel } = await vite.ssrLoadModule('/src/features/companion/CompanionWorkPanel.vue');
  const { asideLine } = await vite.ssrLoadModule('/src/features/companion/widgetTransport.ts');
  const job = { id: 1, sessionId: 's1', state: 'unknown', goal: 'Check docs' };
  const mind = { delegations: [job], tasks: [], proposals: [] };
  const html = await renderToString(createSSRApp({ render: () => h(Panel, { mind, busy: false, manage: async () => false }) }));
  assert.match(html, /Status unknown/);
  assert.match(html, /Check docs/);
  assert.match(html, /Open chat/);
  assert.doesNotMatch(html, /Stop chat|Remove from list/);
  assert.equal(asideLine(mind), 'status unknown: Check docs');
  job.state = 'queued';
  assert.equal(asideLine(mind), 'queued: Check docs');
  job.state = 'running';
  job.startedAt = null;
  assert.equal(asideLine(mind), 'starting: Check docs');
  job.startedAt = 1;
  assert.equal(asideLine(mind), 'working on: Check docs');
  job.state = 'idle';
  assert.equal(asideLine(mind), 'stalled: Check docs');
  const stalled = await renderToString(createSSRApp({ render: () => h(Panel, { mind, busy: false, manage: async () => false }) }));
  assert.match(stalled, /Stalled/);
  assert.doesNotMatch(stalled, /Interrupted|Remove from list/);
});

test('the Companion sidebar counts requests separately from working and queued sessions', async t => {
  const vite = await server(t);
  const { default: Sidebar } = await vite.ssrLoadModule('/src/components/Sidebar.vue');
  const sessions = ['needsApproval', 'waitingForBackground', 'queued'].map(activity => ({
    id: activity, title: activity, activity, running: true, waiting: activity === 'needsApproval',
  }));
  const snap = {
    sessions, workspace: { root: '/fixture', name: 'Fixture' }, connection: { state: 'live' },
    sessionId: 'c', collabSessionId: 'c', collabSessions: sessions.map(s => s.id),
    collabChats: { selected: '1', chats: [{ id: '1', title: 'Companion' }] }, plan: [], approvals: [],
  };
  const html = await renderToString(createSSRApp({ render: () => h(Sidebar, { snap }) }));
  assert.match(html, /Needs you · 1 · Running · 1 · Queued · 1/);
  assert.doesNotMatch(html, /aria-label="Chat activity"/);

  // Headings already show this work, so the filters would only repeat it.
  snap.sessions = [...sessions, { id: 'ask', title: 'Review', waiting: true }, { id: 'task', title: 'Build', running: true }, { id: 'old', title: 'Old' }];
  const headed = await renderToString(createSSRApp({ render: () => h(Sidebar, { snap }) }));
  assert.doesNotMatch(headed, /aria-label="Chat activity"/);

  // Work under Pinned has no such heading. The filters count only chats they can open, not Companion's work.
  snap.sessions = snap.sessions.map(s => s.id === 'task' ? { ...s, pinned: true } : s);
  const mixed = await renderToString(createSSRApp({ render: () => h(Sidebar, { snap }) }));
  assert.match(mixed, /aria-label="Chat activity"[^>]*>.*?Active · 2.*?Needs you · 1/s);
});
