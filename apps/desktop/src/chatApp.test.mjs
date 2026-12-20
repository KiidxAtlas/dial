import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'vite';

test('surface v1 validates the complete composition without changing legacy card parsing', async () => {
  const vite = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, hmr: false, watch: null },
  });
  try {
    const { parseChatApp } = await vite.ssrLoadModule('/src/chatApp.ts');
    const parse = value => parseChatApp(JSON.stringify(value));
    const note = { kind: 'markdown', title: 'Start', text: '**Read**' };
    const guide = { kind: 'guide', title: 'Steps', steps: [{ title: 'Check', text: 'Try it' }] };
    const surface = { kind: 'surface', version: 1, title: 'Plan', blocks: [note, guide] };
    assert.equal(parse(surface).layout, 'stack');
    assert.deepEqual(parse(surface).blocks, [parse(note), parse(guide)]);
    assert.equal(parse({ ...surface, blocks: Array(6).fill(note) }).blocks.length, 6);
    assert.equal(parse({ title: 'Legacy', screens: [{ id: 'home', text: 'Home' }] }).kind, 'screens');
    const demo = { kind: 'demo', title: 'Standalone', html: '<p>Hello</p>' };
    assert.equal(parse(demo).kind, 'demo');
    for (const change of [
      { version: undefined }, { version: '1' }, { version: 2 }, { layout: 'absolute' },
      { blocks: [] }, { blocks: Array(7).fill(note) },
    ]) assert.equal(parse({ ...surface, ...change }), null, JSON.stringify(change));
    for (const child of [demo, surface, { ...note, version: 2 }, { ...guide, steps: [] }, { ...note, kind: 'constructor' }]) {
      assert.equal(parse({ ...surface, blocks: [note, child] }), null, JSON.stringify(child));
    }
  } finally { await vite.close(); }
});
