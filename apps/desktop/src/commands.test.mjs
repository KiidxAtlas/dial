import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'vite';

test('a palette action names its terminal command from the first slash word only', async () => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, hmr: false, watch: null } });
  try {
    const { slashOf } = await vite.ssrLoadModule('/src/commands.ts');
    assert.equal(slashOf({ keywords: 'usage cost tokens /stats /usage /cost' }), '/stats');
    assert.equal(slashOf({ keywords: '/models download local' }), '/models');
    assert.equal(slashOf({ keywords: 'dirs add-dir /dirs' }), '/dirs');
    // A path or flag is not a command; no keywords means no hint.
    assert.equal(slashOf({ keywords: 'open a/b path --from-claude' }), null);
    assert.equal(slashOf({}), null);
  } finally {
    await vite.close();
  }
});

test('streaming reuses palette results until command availability changes; searches reach past recent sessions', async () => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, hmr: false, watch: null } });
  try {
    const { commandSnapshot, commands, filterCommands } = await vite.ssrLoadModule('/src/commands.ts');
    const snap = {
      sessions: ['Recent', 'Older'].map(title => ({ id: title, title })),
      workspace: { root: '/palette-test' }, startupDraftKey: 'startup:palette-test', connection: { state: 'live' }, voice: { phase: 'off' },
      turnRunning: true, entries: [{ kind: 'user' }],
    };
    const streaming = { ...snap, entries: [...snap.entries, { kind: 'assistant', text: 'reply' }] };
    assert.equal(commandSnapshot(streaming, snap), snap);
    const idle = { ...streaming, turnRunning: false };
    const failed = { ...idle, entries: [...idle.entries, { kind: 'error' }] };
    assert.equal(commandSnapshot(idle, streaming), idle);
    assert.equal(commandSnapshot(failed, idle), failed);
    assert.deepEqual(commands(snap, 1).filter(c => c.group === 'Go to chat').map(c => c.label), ['Recent']);
    assert.equal(filterCommands(commands(snap), 'Older')[0].label, 'Older');
  } finally {
    await vite.close();
  }
});

test('palette prioritizes Stop and matches chat menu availability', async () => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, hmr: false, watch: null } });
  try {
    const { commands, filterCommands } = await vite.ssrLoadModule('/src/commands.ts');
    const { sessionItems } = await vite.ssrLoadModule('/src/sessionActions.ts');
    const snap = { sessionId: 'current', workspace: { root: '/palette-test' }, connection: { state: 'live' },
      voice: { phase: 'off' }, entries: [], turnRunning: false };
    const running = commands({ ...snap, sessions: [], turnRunning: true });
    assert.equal(filterCommands(running, 'st')[0].id, 'stop');
    assert.equal(filterCommands(running, 'start fresh')[0].id, 'collab-reset');
    const actions = [['fork', 'Duplicate'], ['move-project', 'Move to another project…'], ['trash-chat', 'Move to Recently Deleted']];
    for (const [state, expected] of [
      [{}, [true, true, true]], [{ empty: true }, [false, false, true]],
      [{ running: true }, [false, false, false]], [{ waiting: true }, [false, false, false]],
      [{ openElsewhere: true }, [true, false, true]],
    ]) {
      const chat = { id: 'current', selected: true, title: 'Current', ...state };
      const current = { ...snap, sessions: [chat] };
      const palette = commands(current);
      const menu = sessionItems(current, chat, 'title');
      const enabled = menu.filter(item => item.id && !item.disabled);
      for (const item of enabled) {
        const matches = palette.filter(c => c.id === item.id);
        assert.equal(matches.length, 1, item.id);
        assert.equal(typeof matches[0].run, 'function', item.id);
      }
      assert.deepEqual(actions.map(([id]) => palette.some(c => c.id === id)), expected, JSON.stringify(state));
      assert.deepEqual(actions.map(([, label]) => menu.some(c => c.label === label && !c.disabled)), expected, JSON.stringify(state));
    }
  } finally {
    await vite.close();
  }
});
