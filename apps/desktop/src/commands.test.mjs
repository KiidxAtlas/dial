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
    assert.deepEqual(commands(snap, 1).filter(c => c.group === 'Go to session').map(c => c.label), ['Recent']);
    assert.equal(filterCommands(commands(snap), 'Older')[0].label, 'Older');
  } finally {
    await vite.close();
  }
});
