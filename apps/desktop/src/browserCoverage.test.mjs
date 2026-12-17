import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

test('the native browser stays hidden until the last covering overlay closes', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { browserCovered } = await vite.ssrLoadModule('/src/browserCoverage.ts');
  const { ui } = await vite.ssrLoadModule('/src/ui.ts');
  const { commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { confirmation } = await vite.ssrLoadModule('/src/confirmation.ts');
  const { viewedImage } = await vite.ssrLoadModule('/src/imageViewer.ts');
  for (const [state, key, value] of [
    [ui, 'settingsOpen', true], [ui, 'identityEditorId', 'id'], [ui, 'paletteOpen', true],
    [ui, 'shortcutsOpen', true], [ui, 'modelPickerOpen', true], [ui, 'menu', {}],
    [commandResult, 'value', {}], [viewedImage, 'value', {}], [confirmation, 'value', {}],
  ]) {
    const initial = state[key];
    state[key] = value;
    assert.equal(browserCovered.value, true, key);
    ui.settingsOpen = true;
    state[key] = initial;
    if (key !== 'settingsOpen') assert.equal(browserCovered.value, true);
    ui.settingsOpen = false;
    assert.equal(browserCovered.value, false);
  }
});
