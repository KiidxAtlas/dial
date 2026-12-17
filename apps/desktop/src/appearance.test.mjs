import test from 'node:test';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { nextTick, watch } from 'vue';

async function previewServer(t) {
  const { createServer } = await import('vite');
  const server = await createServer({ root: fileURLToPath(new URL('../', import.meta.url)), configFile: false, appType: 'custom', server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  return server;
}

test('conversation blur is bounded without replacing the saved wallpaper or dim level', async t => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { value: { getItem: () => null }, configurable: true });
  t.after(() => original ? Object.defineProperty(globalThis, 'localStorage', original) : delete globalThis.localStorage);
  const server = await previewServer(t);
  const { parsePrefs } = await server.ssrLoadModule('/src/backgrounds.ts');
  const saved = { id: 'custom', path: 'scene.png', placement: 'always', dim: 0, motion: false };
  for (const [blur, expected] of [[undefined, 3], ['invalid', 3], [-1, 0], [0, 0], [8, 8], [99, 16]]) {
    assert.deepEqual(parsePrefs(JSON.stringify({ ...saved, blur })), { ...saved, blur: expected });
  }
});

// The terminal and board consoles read CSS colors when the effective theme changes.
test('a system theme change notifies consumers after the root theme changes', async t => {
  const changed = new EventTarget();
  changed.matches = false;
  const storage = new Map([['dial.appearance', '{"theme":"system","cards":false}']]);
  const globals = {
    matchMedia: () => changed,
    document: { documentElement: { dataset: {}, style: { setProperty(key, value) { this[key] = value; } } } },
    localStorage: { getItem: key => storage.get(key) ?? null, setItem: (key, value) => storage.set(key, value), removeItem: key => storage.delete(key) },
  };
  for (const [key, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true });
    t.after(() => original ? Object.defineProperty(globalThis, key, original) : delete globalThis[key]);
  }
  const server = await previewServer(t);
  const { appearance, resolvedTheme, startAppearance } = await server.ssrLoadModule('/src/appearance.ts');
  startAppearance();
  const seen = [];
  const root = globals.document.documentElement;
  const stop = watch(resolvedTheme, theme => seen.push([theme, root.dataset.theme]));
  t.after(stop);
  assert.equal(root.dataset.theme, 'light');
  assert.equal(appearance.cards, false);
  assert.equal(storage.has('dial.appearance'), false);
  assert.deepEqual(JSON.parse(storage.get('dial.appearance.v1')), { theme: 'system', palette: 'graphite', zoom: 1, transcriptSize: 15, cards: false, diagrams: true, companionCafe: 'off' });
  assert.equal(root.style['--transcript-size'], '15px');
  appearance.transcriptSize = 19;
  await nextTick();
  assert.equal(root.style['--transcript-size'], '19px');
  assert.equal(JSON.parse(storage.get('dial.appearance.v1')).transcriptSize, 19);
  assert.equal(root.dataset.palette, 'graphite');
  appearance.palette = 'midnight';
  await nextTick();
  assert.equal(root.dataset.palette, 'midnight');
  assert.equal(JSON.parse(storage.get('dial.appearance.v1')).palette, 'midnight');

  changed.matches = true;
  changed.dispatchEvent(new Event('change'));
  await nextTick();
  assert.deepEqual(seen, [['dark', 'dark']]);
  assert.equal(JSON.parse(storage.get('dial.appearance.v1')).theme, 'system');

  appearance.theme = 'light';
  await nextTick();
  assert.deepEqual(seen.at(-1), ['light', 'light']);
  changed.matches = false;
  changed.dispatchEvent(new Event('change'));
  changed.matches = true;
  changed.dispatchEvent(new Event('change'));
  await nextTick();
  assert.equal(seen.length, 2);
  assert.equal(root.dataset.theme, 'light');
  assert.equal(JSON.parse(storage.get('dial.appearance.v1')).cards, false);
});
