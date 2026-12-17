import test from "node:test";
import assert from "node:assert/strict";
import { restartDone, settingFeedback, settingOwner, settingRowKey, trackSettingChange } from "./settingsFeedback.ts";

const owner = (root, engineId, sessionId = "s") => settingOwner({ workspace: { root }, engineId, sessionId });
const row = (key, destination = owner("/a", 1), scope = "project", restart = false) =>
  ({ key, owner: destination, scope, label: key, restart });
const state = ({ owner, scope, key }) => settingFeedback.rows[settingRowKey(owner, scope, key)];

test("a refresh is not a write acknowledgement", async () => {
  const setting = row("Context window");
  const reply = Promise.withResolvers();
  const write = trackSettingChange(setting, () => reply.promise, assert.fail);
  assert.equal(state(setting), "saving");
  // A snapshot refresh only replaces the page, never touching feedback.
  await Promise.resolve({ settings: [{ key: setting.key, value: 32000 }] });
  assert.equal(state(setting), "saving");
  reply.resolve({ saved: true });
  assert.equal(await write, true);
  assert.equal(state(setting), "saved");
});

test("out-of-order writes to the same key are isolated by layer, workspace and session/worker", async () => {
  const destinations = [row("Thinking"), row("Thinking", owner("/a", 1), "global"),
    row("Thinking", owner("/b", 2)), row("Thinking", owner("/a", 3)), row("Thinking", owner("/a", 1, "other"))];
  const replies = destinations.map(() => Promise.withResolvers());
  const toasts = [];
  const writes = destinations.map((setting, i) => trackSettingChange(setting, () => replies[i].promise, m => toasts.push(m)));
  for (const i of [4, 2, 1, 3]) {
    replies[i].resolve({ saved: true });
    assert.equal(await writes[i], true);
    assert.equal(state(destinations[i]), "saved");
    assert.equal(state(destinations[0]), "saving");
  }
  replies[0].reject({ code: "invalid_params", message: "Out of range" });
  assert.equal(await writes[0], false);
  assert.equal(state(destinations[0]), "failed");
  assert.deepEqual(toasts, ["Could not save “Thinking”: Out of range"]);
});

test("an earlier failure cannot overwrite a newer success on the same row", async () => {
  const setting = row("Model");
  const reply = Promise.withResolvers();
  const earlier = trackSettingChange(setting, () => reply.promise, () => {});
  assert.equal(await trackSettingChange(setting, async () => ({ saved: true }), assert.fail), true);
  reply.reject("Unsupported model");
  assert.equal(await earlier, false);
  assert.equal(state(setting), "saved");
});

test("no-op resets do not require restart and a restart only clears its own worker", async () => {
  const a = row("MCP", owner("/a", 1), "project", true);
  const b = row("MCP", owner("/a", 2), "project", true);
  assert.equal(await trackSettingChange(a, async () => ({ removed: false }), assert.fail, "reset"), true);
  assert.equal(state(a), "unchanged");
  assert.equal(settingFeedback.restart.has(a.owner), false);
  await trackSettingChange(a, async () => ({ removed: true }), assert.fail, "reset");
  await trackSettingChange(b, async () => ({ saved: true }), assert.fail);
  restartDone(a.owner);
  assert.equal(state(a), undefined);
  assert.equal(settingFeedback.restart.has(a.owner), false);
  assert.equal(state(b), "restart");
  restartDone(b.owner);
});

test("missing, malformed and lost replies are unconfirmed rather than saved or rejected", async () => {
  const setting = row("Effort");
  const toasts = [];
  for (const [action, write] of [["save", async () => undefined], ["save", async () => ({ saved: false })],
    ["reset", async () => ({ removed: "false" })], ["save", async () => { throw { code: "unconfirmed", message: "Disconnected" }; }]]) {
    assert.equal(await trackSettingChange(setting, write, m => toasts.push(m), action), false);
    assert.equal(state(setting), "unconfirmed");
  }
  assert.equal(toasts.length, 4);
  assert.ok(toasts.every(message => message.startsWith("Could not confirm the change to “Effort”")));
});

async function bridgeFixture(t, handle) {
  const { createServer } = await import('vite');
  const server = await createServer({ root: new URL('../', import.meta.url).pathname, configFile: false, appType: 'custom', server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const bridge = await server.ssrLoadModule('/src/bridge.ts');
  const { settingFeedback } = await server.ssrLoadModule('/src/settingsFeedback.ts');
  const { applySettingsChange, settingsApplyNote } = await server.ssrLoadModule('/src/engineTools.ts');
  const listeners = new Map();
  const callbacks = [];

  const current = { title: 'Test', sessions: [], entries: [], workspace: { root: '/a' }, engineId: 1, sessionId: 'second', connection: { state: 'live' }, models: [], settingsPage: null };
  let seq = 1;
  const previous = globalThis.window;
  t.after(() => { if (previous === undefined) delete globalThis.window; else globalThis.window = previous; });
  globalThis.window = { __TAURI_INTERNALS__: {
    transformCallback(callback) { return callbacks.push(callback) - 1; },
    async invoke(command, args) {
      if (command === 'plugin:event|listen') { listeners.set(args.event, callbacks[args.handler]); return args.handler; }
      if (command === 'snapshot') return { seq, snapshot: current };
      return handle(command, args);
    },
  } };
  await bridge.connect();
  return {
    ...bridge, confirmation: (await server.ssrLoadModule('/src/confirmation.ts')).confirmation,
    applySettingsChange, settingsApplyNote,
    state: ({ owner, scope, key }) => settingFeedback.rows[settingRowKey(owner, scope, key)],
    current,
    emit: (event, payload) => listeners.get(event)({ payload }),
    show: snap => { listeners.get('snapshot')({ payload: { seq: ++seq, full: snap } }); return seq; },
  };
}

test('read aloud reuses readiness until a voice setting changes or playback fails', async t => {
  let checks = 0, plays = 0;
  const b = await bridgeFixture(t, cmd => {
    if (cmd === 'voice_setup') { checks++; return { ready: true, options: [] }; }
    if (cmd === 'write_setting') return { saved: true };
    if (cmd === 'read_aloud' && ++plays === 3) throw new Error('Voice unavailable');
  });
  t.after(() => b.toasts.value.forEach(({ id }) => b.dismissToast(id)));
  const read = () => b.engine.readAloud('hello');
  await read();
  await read();
  assert.deepEqual([checks, plays], [1, 2]);
  assert.equal(await b.saveSettingRow(b.current, row('voice.tts.backend'), 'piper', 'project'), true);
  await read();
  assert.deepEqual([checks, plays], [2, 3]);
  await read();
  assert.deepEqual([checks, plays], [3, 4]);
});

test('a single purge reconciles successes, missing sessions and failures in one storage write', async t => {
  let writes = 0, calls = 0;
  const prior = globalThis.localStorage;
  const values = new Map();
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: key => values.get(key) ?? null,
    setItem(key, value) { writes++; values.set(key, value); },
  } });
  t.after(() => Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: prior }));
  const ids = ['a', 'b', 'c'];
  const b = await bridgeFixture(t, (cmd, args) => {
    if (cmd === 'delete_sessions') {
      calls++;
      assert.deepEqual(args.sessionIds, ids);
      return [null, 'busy', 'session id not found'];
    }
  });
  values.set('dial.recentlyDeleted."/a"', JSON.stringify(ids));
  b.show({ ...b.current, workspace: { root: '/b' } });
  b.show(b.current);
  const result = b.purgeSessions('/a', ids.map(id => ({ id, title: id })));
  b.confirmation.value.finish(true);
  await result;
  assert.equal(calls, 1);
  assert.equal(writes, 1);
  assert.deepEqual([...b.hiddenSessions], ['b']);
});

test('model inventory follows the selected snapshot even when the conversation ID is unchanged', async t => {
  const first = [{ provider: 'first', modelId: 'm1' }];
  const second = [{ provider: 'second', modelId: 'm2' }];
  const { current, models, emit, show } = await bridgeFixture(t, (command) => assert.fail(command));
  show({ ...current, models: first });
  assert.deepEqual(models.value, first);
  const cleared = show({ ...current, workspace: { root: '/b' }, engineId: 2, models: [] });
  assert.deepEqual(models.value, []);
  emit('snapshot', { seq: cleared + 1, base: cleared, patch: { models: second } });
  assert.deepEqual(models.value, second);
  emit('snapshot', { seq: cleared, full: { ...current, models: first } });
  assert.deepEqual(models.value, second);
});

test("delayed settings loads cannot overwrite the current destination or a newer page event", async t => {
  const requests = [];
  const { settings, settingsPage, current, emit, show } = await bridgeFixture(t, (command, args) => {
    assert.equal(command, 'refresh_settings');
    assert.deepEqual(args, { workspaceRoot: '/a', expectSession: { engineId: 1, sessionId: 'second' } });
    const request = Promise.withResolvers();
    requests.push(request);
    return request.promise;
  });
  const oldPage = { savedRevision: 9, settings: [], tabs: ['Original worker'] };
  const oldSeq = show({ ...current, settingsPage: oldPage });
  const pending = settings.load(current);
  const replacement = { ...current, engineId: 2, historyLoading: true };
  show(replacement);
  assert.equal(settingsPage.value, null);
  const ready = show({ ...replacement, historyLoading: false });
  const page = { savedRevision: 1, settings: [], tabs: ['Replacement worker'] };
  emit('snapshot', { seq: ready + 1, base: ready, patch: { settingsPage: page } });
  assert.deepEqual(settingsPage.value, page);

  requests[0].resolve(oldPage); // Even an unexpected payload on the reply cannot publish a page.
  assert.equal(await pending, true);
  emit('snapshot', { seq: oldSeq, full: { ...current, settingsPage: oldPage } });
  assert.deepEqual(settingsPage.value, page);
});

test("settings writes and confirmed restarts settle their original destination even off screen", async t => {
  const calls = [];
  const requests = [];
  const { current, show, state, saveSettingRow, restartForSettings } = await bridgeFixture(t, (command, args) => {
    calls.push({ command, args });
    const reply = Promise.withResolvers();
    requests.push(reply);
    return reply.promise;
  });
  const setting = { key: 'runtime', label: 'Runtime', restart: true };
  const original = row(setting.key, owner('/a', 1, 'second'), 'global', true);
  const other = { ...current, workspace: { root: '/b' }, engineId: 2, sessionId: 'other' };
  const otherRow = row(setting.key, owner('/b', 2, 'other'), 'project', true);
  const initial = saveSettingRow(current, setting, false, 'global');
  show(other);
  const later = saveSettingRow(other, setting, true, 'project');
  requests[0].resolve({ saved: true });
  await initial;
  assert.equal(state(original), 'restart');
  assert.equal(state(otherRow), 'saving');
  requests[1].resolve({ saved: true });
  await later;
  show(current);

  const failed = restartForSettings(current);
  show({ ...current, engineId: 3, sessionId: 'wrong' });
  requests[2].reject('The replacement did not reopen the requested session');
  assert.equal(await failed, false);
  assert.equal(state(original), 'restart');
  show(current);
  const succeeded = restartForSettings(current);
  show({ ...current, engineId: 4 });
  show(other);
  requests[3].resolve(); // Native completion can arrive after the user has navigated away.
  assert.equal(await succeeded, true);
  assert.equal(state(original), undefined);
  assert.equal(state(otherRow), 'restart');
  assert.deepEqual(calls, [
    { command: 'write_setting', args: { workspaceRoot: '/a', expectSession: { engineId: 1, sessionId: 'second' }, scope: 'global', write: { action: 'set', key: 'runtime', value: false, linked: undefined } } },
    { command: 'write_setting', args: { workspaceRoot: '/b', expectSession: { engineId: 2, sessionId: 'other' }, scope: 'project', write: { action: 'set', key: 'runtime', value: true, linked: undefined } } },
    ...Array.from({ length: 2 }, () => ({ command: 'reconnect', args: { workspaceRoot: '/a', expectSession: { engineId: 1, sessionId: 'second' } } })),
  ]);
});

test("model and effort changes name the originating worker regardless of inventory", async t => {
  const calls = [];
  const replies = [true, true, true, false, undefined];
  const { current, engine } = await bridgeFixture(t, (command, args) => { calls.push([command, args]); return replies.shift(); });
  assert.equal(await engine.setModel(current, 'local', 'my-model'), true);
  assert.equal(await engine.setModel(current, 'local', 'my-model', true), true);
  assert.equal(await engine.setThinking(current, 'default'), true);
  assert.equal(await engine.setThinking(current, 'high'), false); // Superseded.
  assert.equal(await engine.setThinking(current, 'low'), false); // Lost/malformed receipt.
  const destination = { workspaceRoot: '/a', expectSession: { sessionId: 'second', engineId: 1 } };
  assert.deepEqual(calls, [
    ['set_model', { ...destination, provider: 'local', modelId: 'my-model', inventory: false }],
    ['set_model', { ...destination, provider: 'local', modelId: 'my-model', inventory: true }],
    ['set_thinking', { ...destination, level: 'default' }],
    ['set_thinking', { ...destination, level: 'high' }],
    ['set_thinking', { ...destination, level: 'low' }],
  ]);
});

test('specialized settings apply distinguishes replies, busy scheduling, and unconfirmed work', async t => {
  const calls = [];
  let apply, schedule;
  const fixture = await bridgeFixture(t, (command, args) => {
    calls.push([command, args]);
    return command === 'engine_call' ? apply() : schedule();
  });
  const { applySettingsChange, settingsApplyNote } = fixture;
  const busy = () => { throw { code: 'busy', message: 'Turn started' }; };
  for (const [running, result, admission, expected, methods] of [
    [false, () => ({ applied: 'live' }), assert.fail, 'applied', ['engine_call']],
    [false, () => ({ applied: 'rebuild' }), assert.fail, 'applied', ['engine_call']],
    [false, () => null, assert.fail, 'unconfirmed', ['engine_call']],
    [false, () => ({ applied: true }), assert.fail, 'unconfirmed', ['engine_call']],
    [false, () => { throw { code: 'unconfirmed' }; }, assert.fail, 'unconfirmed', ['engine_call']],
    [false, busy, () => true, 'queued', ['engine_call', 'apply_saved_settings']],
    [false, busy, () => null, 'unconfirmed', ['engine_call', 'apply_saved_settings']],
    [false, busy, () => { throw new Error('Worker stopped'); }, 'unconfirmed', ['engine_call', 'apply_saved_settings']],
    [true, assert.fail, () => true, 'queued', ['apply_saved_settings']],
  ]) {
    calls.length = 0;
    apply = result;
    schedule = admission;
    assert.equal(await applySettingsChange({ ...fixture.current, turnRunning: running }), expected);
    assert.deepEqual(calls.map(([name]) => name), methods);
    for (const [, args] of calls) {
      assert.equal(args.workspaceRoot, '/a');
      assert.deepEqual(args.expectSession, { engineId: 1, sessionId: 'second' });
    }
  }
  assert.match(settingsApplyNote('queued'), /scheduled/);
  assert.match(settingsApplyNote('unconfirmed'), /could not confirm/);
});

test('an unrelated refresh cannot confirm this request before the requested read succeeds', async t => {
  const reply = Promise.withResolvers();
  const { settings, current, show } = await bridgeFixture(t, () => reply.promise);
  const withPage = revision => ({ ...current, settingsPage: { savedRevision: revision, settings: [], tabs: [] } });
  show(withPage(4));
  let settled = false;
  const pending = settings.refresh(current).then(ok => { settled = true; return ok; });
  show(withPage(5)); // A different request completed first.
  reply.resolve(6);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(settled, false);
  show(withPage(6));
  assert.equal(await pending, true);
});

test('a refresh needs its valid receipt and a page from its original worker', async t => {
  let accept = () => 5;
  const { settings, current, show } = await bridgeFixture(t, (command, args) => {
    assert.equal(command, 'refresh_settings');
    assert.deepEqual(args.expectSession, { engineId: 1, sessionId: 'second' });
    return accept();
  });
  const withPage = revision => ({ ...current, settingsPage: { savedRevision: revision, settings: [], tabs: [] } });
  show(withPage(4));
  let settled = false;
  const refresh = settings.refresh(current).then(ok => { settled = true; return ok; });
  show(withPage(4));
  await Promise.resolve();
  assert.equal(settled, false);
  show(withPage(5));
  assert.equal(await refresh, true);
  accept = () => 6;
  assert.equal(await settings.refresh(current, 1), false);
  accept = () => null;
  assert.equal(await settings.refresh(current), false);
  accept = () => { throw new Error('Worker stopped'); };
  assert.equal(await settings.refresh(current), false);
  const reply = Promise.withResolvers();
  accept = () => reply.promise;
  const navigating = settings.refresh(current);
  show({ ...withPage(6), engineId: 2 });
  show(withPage(7));
  reply.resolve(6);
  assert.equal(await navigating, false);
});
