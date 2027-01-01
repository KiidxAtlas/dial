import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

function createMemoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    get length() { return map.size; },
    key(index) { return [...map.keys()][index] ?? null; },
    getItem(k) { return map.has(k) ? map.get(k) : null; },
    setItem(k, v) { map.set(k, String(v)); },
  };
}

async function loadModule(t) {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  return vite.ssrLoadModule('/src/feedbackPrompt.ts');
}

test('compareVersions orders semver strings accurately', async (t) => {
  const mod = await loadModule(t);
  assert.equal(mod.compareVersions('0.4.15', '0.4.16'), -1);
  assert.equal(mod.compareVersions('0.4.16', '0.4.16'), 0);
  assert.equal(mod.compareVersions('0.4.17', '0.4.16'), 1);
  assert.equal(mod.compareVersions('0.5.0', '0.4.16'), 1);
  assert.equal(mod.compareVersions('v0.4.16', '0.4.16'), 0);
  assert.equal(mod.compareVersions('', '0.4.16'), null);
});

test('skips brand-new installs and remembers not to prompt them later', async (t) => {
  const mod = await loadModule(t);
  const storage = createMemoryStorage();

  const first = mod.evaluateFeedbackPrompt({
    appVersion: '0.4.16',
    isPreview: false,
    hasOpenWorkspace: false,
    recentProjectCount: 0,
    storage,
  });
  assert.equal(first, 'skip-new-install');
  assert.equal(storage.getItem(mod.FEEDBACK_SEEN_KEY), 'skipped-new');

  // Even after the new user opens a project later, the campaign stays skipped.
  const later = mod.evaluateFeedbackPrompt({
    appVersion: '0.4.16',
    isPreview: false,
    hasOpenWorkspace: true,
    recentProjectCount: 1,
    storage,
  });
  assert.equal(later, 'already-handled');
});

test('shows once for existing users upgrading to 0.4.16+', async (t) => {
  const mod = await loadModule(t);

  // Case 1: existing user with an open workspace
  const s1 = createMemoryStorage();
  assert.equal(mod.evaluateFeedbackPrompt({
    appVersion: '0.4.16',
    isPreview: false,
    hasOpenWorkspace: true,
    recentProjectCount: 0,
    storage: s1,
  }), 'show');
  mod.markFeedbackPromptHandled(s1);
  assert.equal(mod.evaluateFeedbackPrompt({
    appVersion: '0.4.16',
    isPreview: false,
    hasOpenWorkspace: true,
    recentProjectCount: 0,
    storage: s1,
  }), 'already-handled');

  // Case 2: existing user on Welcome screen with recent projects
  const s2 = createMemoryStorage();
  assert.equal(mod.evaluateFeedbackPrompt({
    appVersion: '0.4.16',
    isPreview: false,
    hasOpenWorkspace: false,
    recentProjectCount: 2,
    storage: s2,
  }), 'show');

  // Case 3: existing user with prior dial.* localStorage state
  const s3 = createMemoryStorage({ 'dial.appearance': '{"theme":"dark"}' });
  assert.equal(mod.evaluateFeedbackPrompt({
    appVersion: '0.4.17',
    isPreview: false,
    hasOpenWorkspace: false,
    recentProjectCount: 0,
    storage: s3,
  }), 'show');
});

test('waits on older versions and preview mode', async (t) => {
  const mod = await loadModule(t);
  const storage = createMemoryStorage({ 'dial.background': '{}' });

  assert.equal(mod.evaluateFeedbackPrompt({
    appVersion: '0.4.15',
    isPreview: false,
    hasOpenWorkspace: true,
    recentProjectCount: 1,
    storage,
  }), 'wait');
  assert.equal(storage.getItem(mod.FEEDBACK_SEEN_KEY), null);

  assert.equal(mod.evaluateFeedbackPrompt({
    appVersion: '0.4.16',
    isPreview: true,
    hasOpenWorkspace: true,
    recentProjectCount: 1,
    storage,
  }), 'wait');
  assert.equal(storage.getItem(mod.FEEDBACK_SEEN_KEY), null);
});

test('offers the form once in a notice without opening it over the chat', async (t) => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { value: createMemoryStorage(), configurable: true });
  t.after(() => original ? Object.defineProperty(globalThis, 'localStorage', original) : delete globalThis.localStorage);
  const mod = await vite.ssrLoadModule('/src/feedbackPrompt.ts');
  const { runToastAction, toasts } = await vite.ssrLoadModule('/src/bridge.ts');
  const upgraded = { appVersion: '0.4.16', isPreview: false, hasOpenWorkspace: true, recentProjectCount: 0 };

  assert.equal(mod.maybeShowFeedbackPrompt(upgraded), 'show');
  assert.equal(mod.feedbackPrompt.open, false);
  assert.equal(toasts.value.length, 1);
  assert.equal(mod.maybeShowFeedbackPrompt(upgraded), 'already-handled');
  assert.equal(toasts.value.length, 1);

  runToastAction(toasts.value[0].id);
  assert.equal(mod.feedbackPrompt.open, true);
  assert.equal(mod.feedbackPrompt.manual, false);
});

test('formatFeedbackForClipboard formats readable text with Discord fallback', async (t) => {
  const mod = await loadModule(t);
  const text = mod.formatFeedbackForClipboard({
    sentiment: 'pretty_good',
    focusAreas: ['speed_reliability', 'ui_workflow'],
    improve: 'Faster diff rendering',
    workingWell: 'Local model routing',
    contact: '@alex',
    appVersion: '0.4.16',
  });
  assert.match(text, /Dial Desktop feedback \(0\.4\.16\)/);
  assert.match(text, /Overall: Pretty good/);
  assert.match(text, /Improve most: Speed & reliability, UI & workflow/);
  assert.match(text, /Faster diff rendering/);
  assert.match(text, /Local model routing/);
  assert.match(text, /Contact: @alex/);
});
