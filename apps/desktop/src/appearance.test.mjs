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

test('idle preview animates behind an existing chat unless artwork was configured', async t => {
  let saved = null;
  for (const [key, value] of Object.entries({
    location: { pathname: '/dev/ui-preview.html', search: '?state=idle' },
    localStorage: { getItem: key => key === 'dial.background' ? saved : null },
  })) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true });
    t.after(() => original ? Object.defineProperty(globalThis, key, original) : delete globalThis[key]);
  }
  const load = async () => (await previewServer(t)).ssrLoadModule('/src/backgrounds.ts');
  const { background, preset } = await load();
  assert.equal(preset.value?.moving, true);
  assert.equal(background.placement, 'always');
  assert.equal(background.motion, true);
  saved = JSON.stringify({ id: 'none' });
  assert.equal((await load()).background.id, 'none');
  saved = null;
  location.pathname = '/';
  assert.equal((await load()).background.id, 'none');
});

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

test('economy suspends background motion and autoplay without overriding reduced motion', async t => {
  const query = new EventTarget();
  query.matches = false;
  const original = globalThis.matchMedia;
  globalThis.matchMedia = () => query;
  t.after(() => { if (original) globalThis.matchMedia = original; else delete globalThis.matchMedia; });
  const server = await previewServer(t);
  const { appearance } = await server.ssrLoadModule('/src/appearance.ts');
  const { motionReduced } = await server.ssrLoadModule('/src/autoplay.ts');
  const { motionAllowed, background } = await server.ssrLoadModule('/src/backgrounds.ts');
  background.motion = true;
  assert.equal(motionAllowed(), true);
  appearance.economy = true;
  assert.equal(motionReduced.value, true);
  assert.equal(motionAllowed(), false);
  query.matches = true;
  query.dispatchEvent(new Event('change'));
  appearance.economy = false;
  assert.equal(motionAllowed(), false);
  query.matches = false;
  query.dispatchEvent(new Event('change'));
  assert.equal(motionAllowed(), true);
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
  assert.deepEqual(JSON.parse(storage.get('dial.appearance.v1')), { theme: 'system', palette: 'graphite', zoom: 1, transcriptSize: 16, cards: false, diagrams: true, companionCafe: 'off', economy: false, performanceProfile: 'balanced' });
  assert.equal(root.style['--transcript-size'], '16px');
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
