import test from 'node:test';
import assert from 'node:assert/strict';
import { bridgeServer } from '../dev/bridge-fixture.mjs';

async function commandFixture(t) {
  const vite = await bridgeServer(t);
  const previous = globalThis.window;
  t.after(() => {
    if (previous === undefined) delete globalThis.window; else globalThis.window = previous;
  });
  return vite;
}

function liveProject() {
  return { workspace: { root: '/project' }, connection: { state: 'live', model: 'test', engineVersion: null }, sessions: [] };
}

test('quoted arguments preserve drive and UNC paths and still support escaped quotes', async t => {
  const vite = await commandFixture(t);
  const { words } = await vite.ssrLoadModule('/src/commandRunner.ts');
  for (const [text, expected] of [
    [String.raw`move "C:\My Projects\dial" --flag`, ['move', String.raw`C:\My Projects\dial`, '--flag']],
    [String.raw`"\\server\share name\file.txt"`, [String.raw`\\server\share name\file.txt`]],
    [String.raw`"D:\work\\" next`, ['D:\\work\\', 'next']],
    [String.raw`set "say \"hello\"" ''`, ['set', 'say "hello"', '']],
    [String.raw`'C:\app dir' /etc/file`, [String.raw`C:\app dir`, '/etc/file']],
  ]) assert.deepEqual(words(text), expected, text);
});

test('typed tier and context toggles respect queued changes and reject extra words before writing', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const snap = { ...liveProject(), sessionId: 'chat', engineId: 1, entries: [], voice: { phase: 'off' }, pendingChanges: { changes: [
    { method: 'set_mode', params: { mode: 'slow', enabled: true } },
  ] } };
  snapshot.value = snap;
  const writes = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    if (cmd === 'change_session') { writes.push(args.params); return true; }
    return { settings: { service_tier: 'ultrafast', slow_mode: false, extended_context: false } };
  } } };
  for (const [name, rest, expected] of [
    ['fast', '', { mode: 'fast', state: 'off' }],
    ['fast', 'ultrafast', { mode: 'fast', state: 'ultra' }],
    ['slow', 'toggle', { mode: 'slow', enabled: false }],
    ['extended-context', '', { mode: 'extended_context', enabled: true }],
  ]) {
    assert.equal(runTyped(snap, name, rest, []), true);
    await new Promise(setImmediate);
    assert.deepEqual(writes.splice(0), [expected], name);
  }
  const { slashCommands } = await vite.ssrLoadModule('/src/slashCommands.ts');
  const commands = slashCommands({ snap }, [{ name: 'slow', kind: 'builtin', usage: '[on|off|status]', description: 'Slow', rpc: { surface: 'method', method: 'set_mode' } }]);
  commands.find(c => c.name === '/slow').run();
  await new Promise(setImmediate);
  assert.deepEqual(writes.splice(0), [{ mode: 'slow', enabled: false }]);
  for (const [name, text] of [['fast', 'Fast mode is ultra.'], ['slow', 'Slow mode is on (flex tier).'], ['extended-context', 'Extended context is off.']]) {
    assert.equal(runTyped(snap, name, 'status', []), true);
    await new Promise(setImmediate);
    assert.equal(commandResult.value.text, text);
    assert.equal(runTyped(snap, name, 'on extra', []), false);
  }
  runTyped(snap, 'fast', '', []);
  snapshot.value = { ...snap, engineId: 2 };
  await new Promise(setImmediate);
  assert.deepEqual(writes, []);
});

test('Desktop routes learning, extensions and redacted reports without starting another engine', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const { ui } = await vite.ssrLoadModule('/src/ui.ts');
  const snap = liveProject();
  snapshot.value = snap;
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (_, args) => { calls.push(args.method); return { text: 'redacted' }; } } };
  for (const [name, rest, tab] of [['learn', '', 'learning'], ['learn', 'train', 'training'], ['improve', 'settings', 'learning'], ['marketplace', 'skills', 'skills'], ['marketplace', '', 'extensions']]) {
    ui.settingsOpen = false;
    runTyped(snap, name, rest, []);
    assert.equal(ui.settingsOpen, true, name);
    assert.equal(ui.settingsTab, tab);
  }
  const terminal = [{ name: 'debug', kind: 'builtin', rpc: { surface: 'terminal' } }];
  runTyped(snap, 'debug', 'report', terminal);
  await new Promise(setImmediate);
  assert.equal(commandResult.value.text, 'redacted');
  runTyped(snap, 'mcp', 'prompts', []);
  const { confirmation } = await vite.ssrLoadModule('/src/confirmation.ts');
  assert.match(confirmation.value.message, /enabled MCP servers/);
  confirmation.value.finish(false);
  await new Promise(setImmediate);
  assert.equal(commandResult.value.text, 'redacted');
  runTyped(snap, 'laya', 'start', []);
  assert.match(commandResult.value.text, /retired/);
  assert.deepEqual(calls, ['diagnostic_report']);
  assert.equal(terminalRequest.value, null);
  calls.length = 0;
  for (const [item, method, key, value] of [['dump', 'session_diagnostic', 'action', 'dump_all'], ['transcript', 'export', 'format', 'markdown'], ['memory', 'memory', 'command', 'diagnose']]) {
    const sent = [];
    globalThis.window.__TAURI_INTERNALS__.invoke = async (_, args) => { sent.push(args); return { text: 'ok', message: 'ok', path: 'ok' }; };
    assert.equal(runTyped(snap, 'debug', item, terminal), true);
    await new Promise(setImmediate);
    assert.deepEqual(sent.map(args => [args.method, args.params[key]]), [[method, value]]);
  }
  globalThis.window.__TAURI_INTERNALS__.invoke = async (_, args) => { calls.push(args.method); return { text: 'redacted' }; };
  runTyped(snap, 'debug', 'performance', terminal);
  assert.match(commandResult.value.text, /run only there/);
  assert.equal(terminalRequest.value, null);
  assert.deepEqual(calls, []);
  for (const [name, sub, tab] of [['extensions', 'tools', 'tools'], ['marketplace', 'hooks', 'integrations'], ['extensions', 'skills', 'skills'], ['skills', '', 'skills']]) {
    runTyped(snap, name, sub, []);
    assert.equal(ui.settingsTab, tab);
  }
  for (const [name, rest, method] of [['extensions', 'skills search two words', 'list_skills'], ['marketplace', 'mcp test example', 'extension_action'], ['steering', '', 'learning_status'], ['learn', 'versions', 'learning_status'], ['improve', 'tasks', 'learning_status']]) {
    runTyped(snap, name, rest, []);
    await new Promise(setImmediate);
    assert.deepEqual(calls.splice(0), [method]);
  }
  runTyped(snap, 'weights', 'promote 1', [{ name: 'weights', kind: 'builtin', rpc: { surface: 'terminal' } }]);
  assert.match(commandResult.value.text, /weights status/);
  assert.equal(terminalRequest.value, null);
  assert.deepEqual(calls, []);
  snapshot.value = liveProject();
  for (const [name, rest, command] of [['weights', '', '/weights status'], ['weights', 'edit "two words" --layers 10,11', '/weights edit "two words" --layers 10,11'], ['learn', 'weights history', '/weights history']]) {
    assert.equal(runTyped(snapshot.value, name, rest, [{ name, kind: 'builtin', rpc: { surface: 'terminal' } }]), true);
    assert.equal(terminalRequest.value?.task.command, command);
    terminalRequest.value = null;
  }
  assert.deepEqual(calls, []);
});

test('/update opens Updates, and a chosen version still runs in the terminal', async t => {
  const vite = await commandFixture(t);
  const { runTyped, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const { ui } = await vite.ssrLoadModule('/src/ui.ts');
  const snap = liveProject();
  snapshot.value = snap;
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async command => { calls.push(command); return { state: 'current' }; } } };
  const list = [{ name: 'update', kind: 'builtin', rpc: { surface: 'terminal' } }];
  ui.settingsOpen = false;
  assert.equal(runTyped(snap, 'update', '', list), true);
  assert.equal(ui.settingsOpen, true);
  assert.equal(ui.settingsTab, 'updates');
  await vite.ssrLoadModule('/src/updates.ts');
  await new Promise(setImmediate);
  assert.equal(calls.length, 1, 'checks the engine once and installs nothing');
  assert.equal(terminalRequest.value, null);
  ui.settingsOpen = false;
  assert.equal(runTyped(snap, 'update', '0.4.13', list), true);
  await new Promise(setImmediate);
  assert.equal(ui.settingsOpen, false);
  assert.ok(JSON.stringify(terminalRequest.value).includes('/update 0.4.13'));
  assert.equal(calls.length, 1);
  // A stopped engine is a reason to open Updates, not to refuse it.
  const stopped = { ...snap, connection: { ...snap.connection, state: 'ended' } };
  snapshot.value = stopped;
  assert.equal(runTyped(stopped, 'update', '', list), true);
  assert.equal(ui.settingsOpen, true);
  await new Promise(setImmediate);
});

test('relay status stays with Desktop, network exposure asks, and image settings do not launch another chat', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { confirmation } = await vite.ssrLoadModule('/src/confirmation.ts');
  const { ui } = await vite.ssrLoadModule('/src/ui.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const snap = liveProject();
  snapshot.value = snap;
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls.push([cmd, args.action]);
    return { bind: '127.0.0.1:7331' };
  } } };
  const list = ['relay', 'image'].map(name => ({ name, kind: 'builtin', rpc: { surface: 'terminal' } }));
  assert.equal(runTyped(snap, 'relay', 'status', list), true);
  await new Promise(setImmediate);
  assert.deepEqual(calls, [['relay', 'status']]);
  assert.match(commandResult.value.text, /127.0.0.1:7331/);
  assert.equal(runTyped(snap, 'relay', 'stop extra', list), false);
  runTyped(snap, 'relay', 'start 0.0.0.0:7331', list);
  assert.match(confirmation.value.message, /0.0.0.0:7331/);
  confirmation.value.finish(false);
  await new Promise(setImmediate);
  assert.equal(runTyped(snap, 'image', 'settings', list), true);
  assert.equal(ui.settingsTab, 'images');
  assert.equal(runTyped(snap, 'image', 'edit file.png brighten', list), false);
  assert.equal(terminalRequest.value, null);
  assert.equal(calls.length, 1);
});

test('typed image generation stays with its chat and restores the draft only when nothing ran', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot, toasts } = await vite.ssrLoadModule('/src/bridge.ts');
  const { draftFor } = await vite.ssrLoadModule('/src/drafts.ts');
  const snap = { ...liveProject(), sessionId: 'image-chat', engineId: 7, entries: [], voice: { phase: 'off' } };
  snapshot.value = snap;
  const draft = draftFor(snap), calls = [];
  let answer = { output: 'image-a-red-kite.png', text: '', is_error: false, interrupted: false };
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (_cmd, args) => {
    calls.push(args);
    if (answer.reject) throw answer.reject;
    return answer;
  } } };
  const list = [{ name: 'image', kind: 'builtin', rpc: { surface: 'method', method: 'generate_image' } }];
  const run = async rest => {
    const accepted = runTyped(snap, 'image', rest, list);
    await new Promise(resolve => setTimeout(resolve, 10));
    return accepted;
  };
  for (const [rest, params] of [
    ['generate a "red" kite', { action: 'generate', prompt: 'a "red" kite' }],
    ['gif spinning top', { action: 'gif', prompt: 'spinning top' }],
    ['edit "my file.png" make it brighter', { action: 'edit', prompt: 'make it brighter', source: 'my file.png' }],
  ]) {
    assert.equal(await run(rest), true);
    assert.deepEqual(calls.splice(0), [{ workspaceRoot: '/project', method: 'generate_image', params,
      expectSession: { sessionId: 'image-chat', engineId: 7 } }]);
  }
  assert.ok(toasts.value.some(toast => toast.message === 'Saved image-a-red-kite.png'));
  assert.ok(toasts.value.every(toast => toast.action?.label !== 'Stop'));
  for (const rest of ['generate', 'edit file.png', 'draw a kite']) assert.equal(await run(rest), false, rest);
  assert.equal(runTyped({ ...snap, turnRunning: true }, 'image', 'gif spin', list), false);
  assert.deepEqual(calls, []);

  answer = { reject: { code: 'refused', message: 'denied by the user' } };
  await run('generate a kite');
  assert.equal(draft.text, '/image generate a kite');
  assert.equal(commandResult.value.error, 'denied by the user');
  draft.text = 'typed meanwhile';
  await run('generate a kite');
  assert.equal(draft.text, 'typed meanwhile');
  draft.text = '';
  answer = { reject: 'No reply from Dial' };
  await run('generate a kite');
  assert.equal(draft.text, '');
  assert.match(commandResult.value.error, /may still have been created/);
  assert.equal(terminalRequest.value, null);
});

test('MCP discovery lists servers without signing in; named operations keep their own routes', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, mcpLoginRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { confirmation } = await vite.ssrLoadModule('/src/confirmation.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const { ui } = await vite.ssrLoadModule('/src/ui.ts');
  const snap = { ...liveProject(), sessionId: 'A', engineId: 42 };
  snapshot.value = snap;
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (_, args) => {
    calls.push([args.method, args.params]);
    return { ok: true, message: 'user: review me' };
  } } };
  const list = [{ name: 'mcp', kind: 'builtin', rpc: { surface: 'method', method: 'list_mcp_servers' } }];
  const run = rest => runTyped(snap, 'mcp', rest, list);
  for (const rest of ['', 'list', 'add', 'help', 'login demo']) {
    ui.settingsOpen = false;
    run(rest);
    assert.ok(ui.settingsOpen, rest);
    assert.equal(ui.settingsTab, 'extensions');
    assert.equal(mcpLoginRequest.value, rest === 'login demo' ? 'demo' : '');
  }
  assert.equal(run('prompt'), false);
  assert.equal(run('resources extra'), false);
  for (const rest of ['remove demo other', 'logout demo extra', 'disable', 'reload extra', 'add demo -- command', 'unknown demo']) {
    assert.equal(run(rest), false, rest);
    assert.equal(confirmation.value, null, rest);
  }
  run('prompts');
  confirmation.value.finish(false);
  await new Promise(setImmediate);
  for (const action of ['disable', 'remove']) {
    run(`${action} demo`);
    assert.match(confirmation.value.message, /demo/);
    confirmation.value.finish(false);
    await new Promise(setImmediate);
  }
  for (const change of [{ engineId: 43 }, { sessionId: 'B' }, { workspace: { root: '/other' } }]) {
    for (const action of ['remove demo', 'disable demo', 'resources']) {
      run(action);
      snapshot.value = { ...snap, ...change };
      confirmation.value.finish(true);
      await new Promise(setImmediate);
      snapshot.value = snap;
    }
  }
  assert.deepEqual(calls, []);
  for (const action of ['prompts', 'resources', 'notifications', 'prompt']) {
    const request = 'demo review topic="release notes"';
    run(action === 'prompt' ? `prompt ${request}` : action);
    assert.match(confirmation.value.message, /server/i);
    confirmation.value.finish(true);
    await new Promise(setImmediate);
    const intent = action === 'prompt' ? { op: 'mcp_prompt', request } : { op: `mcp_${action}` };
    assert.deepEqual(calls.splice(0), [['extension_action', { intent, confirm: true }]]);
    assert.equal(commandResult.value.text, 'user: review me');
  }
  for (const [rest, method] of [['reload', 'apply_settings'], ['reconnect', 'apply_settings'], ['logout demo', 'mcp_logout'], ['unauth demo', 'mcp_logout'], ['test demo', 'extension_action'], ['enable demo', 'extension_action']]) {
    calls.length = 0;
    run(rest);
    await new Promise(setImmediate);
    assert.equal(calls[0]?.[0], method, rest);
    if (method === 'extension_action') assert.equal(calls[0][1].intent.id, 'demo');
  }
  const reloads = [];
  let reply = { ok: true, message: 'Saved', apply_settings: true };
  globalThis.window.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
    if (cmd === 'engine_call') return reply;
    reloads.push([cmd, args]);
    return true;
  };
  run('remove demo');
  confirmation.value.finish(true);
  await new Promise(setImmediate);
  assert.deepEqual(reloads, [['apply_saved_settings', { workspaceRoot: snap.workspace.root, expectSession: { sessionId: 'A', engineId: 42 } }]]);
  assert.match(commandResult.value.text, /reload scheduled/);
  reply = { ok: false, message: 'Not saved', apply_settings: false };
  run('enable demo');
  await new Promise(setImmediate);
  assert.equal(commandResult.value.error, 'Not saved');
  assert.equal(reloads.length, 1);
});

test('file and goal hub commands use only their explicit Desktop routes', async t => {
  const vite = await commandFixture(t);
  const { runTyped, typedCommand, commandResult, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot, toasts } = await vite.ssrLoadModule('/src/bridge.ts');
  const { ui } = await vite.ssrLoadModule('/src/ui.ts');
  const calls = [];
  const selected = { ...liveProject(), sessionId: 'A', engineId: 42 };
  snapshot.value = { ...selected, sessionId: 'B' };
  let refusal;
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls.push([cmd, args]);
    if (refusal?.method === args.method) throw new Error(refusal.message);
    return args.method === 'checkpoint_diff' ? { diff: 'recorded difference' } : { goal: 'guided workflow result' };
  } } };
  const builtin = (name, method) => ({ name, kind: 'builtin', rpc: { surface: 'method', method } });
  const goal = builtin('goal', 'goal');
  const commands = [goal];
  const dispatch = (text, list = commands) => {
    const { name, rest } = typedCommand(text, list);
    runTyped(selected, name, rest, list);
  };
  for (const [text, method, params] of [
    ['/goal guided Fix the "setup"', 'goal', { action: 'guided', idea: 'Fix the "setup"' }],
    ['/goal contract Fix the "setup"', 'contract', { task: 'Fix the "setup"' }],
    ['/review files 3 "src/a b.ts"', 'checkpoint_diff', { turn: 3, path: 'src/a b.ts' }],
  ]) {
    dispatch(text);
    await new Promise(setImmediate);
    assert.deepEqual(calls.splice(0), [['engine_call', { workspaceRoot: '/project', method, params, expectSession: { sessionId: 'A', engineId: 42 } }]], text);
  }
  for (const form of ['guided', 'contract']) {
    dispatch(`/goal ${form}`);
    assert.match(toasts.value.at(-1).message, new RegExp(`Usage: /goal ${form}`));
    assert.deepEqual(calls, []);
    assert.equal(terminalRequest.value, null);
  }
  for (const [form, method, message] of [
    ['guided', 'goal', 'workflow requires a local interactive controller'],
    ['contract', 'contract', 'unknown method: contract'],
  ]) {
    refusal = { method, message };
    dispatch(`/goal ${form} Fix setup`);
    await new Promise(setImmediate);
    assert.deepEqual(calls.splice(0).map(([, args]) => args.method), [method]);
    assert.equal(commandResult.value.error, message);
    assert.equal(terminalRequest.value, null);
  }

  dispatch('/undo files 2');
  assert.match(commandResult.value.text, /without rewinding the chat/);
  assert.deepEqual(calls, []);
  ui.diffPath = 'src/a.ts';
  dispatch('/changes');
  assert.equal(ui.inspectorTab, 'changes');
  assert.equal(ui.diffPath, null);
  assert.deepEqual(calls, []);
});

test('retired Engine builtins cannot be dispatched, but same-named custom commands remain', async t => {
  const vite = await commandFixture(t);
  const { runTyped, typedCommand, commandResult, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { isManualSlash, slashCommands } = await vite.ssrLoadModule('/src/slashCommands.ts');
  const { snapshot, toasts } = await vite.ssrLoadModule('/src/bridge.ts');
  const snap = { ...liveProject(), entries: [], voice: { phase: 'off' } };
  snapshot.value = snap;
  const calls = [];
  let advertised;
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls.push([cmd, args]);
    return { commands: advertised };
  } } };
  const specs = [
    ['plan-yolo', '@main', { surface: 'method', method: 'set_mode' }],
    ['review-file', '3 src/a.ts', { surface: 'method', method: 'checkpoint_diff' }],
    ['rollback', '2', { surface: 'terminal', reason: 'Terminal only' }],
    ['graphify', '', { surface: 'terminal', reason: 'Terminal only' }],
    ['prewalk', 'restart', { surface: 'method', method: 'set_mode' }],
    ['guided-goal', 'Fix setup', { surface: 'method', method: 'goal' }],
    ['contract', 'Fix setup', { surface: 'method', method: 'contract' }],
    ['vibe', 'on', { surface: 'method', method: 'set_mode' }],
    ['skillful', 'on', { surface: 'method', method: 'set_mode' }],
    ['ratchet', '', { surface: 'terminal', reason: 'Terminal only' }],
    ['tan', '', { surface: 'method', method: 'tan' }],
    ['outcome', 'success', { surface: 'method', method: 'record_outcome' }],
  ];
  advertised = specs.map(([name, , rpc]) => ({ name, kind: 'builtin', usage: '', description: name, rpc }));
  let fallbackRan = false;
  for (const [name, rest] of specs) {
    assert.equal(typedCommand(`/${name} ${rest}`, []), null, name);
    assert.equal(typedCommand(`/${name} ${rest}`, advertised), null, name);
    assert.equal(isManualSlash(`/${name}`, advertised), false, name);
    runTyped(snap, name, rest, advertised, () => { fallbackRan = true; });
  }
  assert.equal(fallbackRan, false);
  assert.equal(terminalRequest.value, null);
  assert.deepEqual(toasts.value, []);
  assert.deepEqual(calls, []);

  const promptCommands = advertised.map(({ name }, index) => ({
    name, kind: index % 2 ? 'custom' : 'skill', usage: '', description: 'Project prompt',
  }));
  const mixed = [...advertised, ...promptCommands];
  const suggestions = slashCommands({ snap, showApprovals() {}, showModes() {} }, mixed);
  for (const { name, kind } of promptCommands) {
    assert.equal(suggestions.find((command) => command.name === `/${name}`)?.kind, kind, name);
    assert.equal(typedCommand(`/${name} with args`, mixed), null, name);
  }

  advertised.push({ name: 'plan', kind: 'builtin', usage: '[on|off]', description: 'Plan mode', rpc: { surface: 'method', method: 'plan' } }, promptCommands[3]);
  runTyped(snap, 'commands', '', advertised);
  await new Promise(setImmediate);
  assert.deepEqual(calls.map(([, args]) => args.method), ['get_available_commands']);
  assert.deepEqual(commandResult.value.rows.map(({ title }) => title), ['/plan [on|off]', '/graphify']);
  assert.deepEqual(commandResult.value.data.commands.map(({ kind, name }) => [kind, name]), [['builtin', 'plan'], ['custom', 'graphify']]);
});

test('a command that cannot run now stays listed with the reason', async t => {
  const vite = await commandFixture(t);
  const { slashCommands } = await vite.ssrLoadModule('/src/slashCommands.ts');
  const names = ['undo', 'retry', 'compact', 'fork', 'delete', 'plan', 'exit'];
  const list = names.map(name => ({ name, kind: 'builtin', usage: '', description: name, rpc: { surface: 'method', method: name } }));
  const find = (over, name) => slashCommands({ snap: { ...liveProject(), voice: { phase: 'off' }, entries: [], ...over }, showApprovals() {}, showModes() {} }, list)
    .find(command => command.name === `/${name}`);
  const user = [{ kind: 'user', text: 'Hi' }];
  for (const [over, name, reason] of [
    [{}, 'undo', /no turn to undo/],
    [{}, 'compact', /no messages/],
    [{ entries: user }, 'retry', /failed turn/],
    [{ entries: user, turnRunning: true }, 'undo', /stop it first/],
    [{ entries: user, turnRunning: true }, 'fork', /stop it first/],
    [{ sessions: [{ selected: true, empty: true }] }, 'fork', /Send a message/],
    [{ sessions: [{ selected: true, waiting: true }] }, 'fork', /respond/i],
    [{ sessions: [{ selected: true, running: true }] }, 'delete', /stop it first/],
    [{ entries: user, connection: { state: 'offline' } }, 'plan', /Reconnect/],
  ]) {
    const command = find(over, name);
    assert.match(command.reason, reason, name);
    assert.equal(command.run, undefined, name);
  }
  assert.equal(typeof find({ sessions: [{ selected: true, empty: true }], connection: { state: 'offline' } }, 'delete').run, 'function');
  assert.equal(typeof find({ entries: user }, 'undo').run, 'function');
  assert.equal(find({ entries: user }, 'undo').reason, undefined);
  assert.equal(typeof find({ entries: user, turnRunning: true }, 'plan').run, 'function');
  assert.equal(find({}, 'exit'), undefined, 'commands Desktop has no use for stay hidden');
});

test('turning a skill off runs at once; removing one asks first', async t => {
  const vite = await commandFixture(t);
  const { runTyped } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => { calls.push(args); return { text: 'done' }; } } };
  const snap = snapshot.value = liveProject();
  const changes = () => calls.filter(call => call?.method === 'skill_action').map(call => call.params);
  runTyped(snap, 'skills', 'remove pdf', []);
  await new Promise(setImmediate);
  assert.deepEqual(changes(), []);
  runTyped(snap, 'skills', 'disable pdf', []);
  await new Promise(setImmediate);
  assert.deepEqual(changes(), [{ action: 'disable', confirm: true, name: 'pdf' }]);
});

test('dump and trace target the selected session; old engines never launch an unrelated terminal', async t => {
  const vite = await commandFixture(t);
  const { runTyped, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls.push([cmd, args]); return { message: 'saved', url: 'http://127.0.0.1/' };
  } } };
  const selected = { ...liveProject(), sessionId: 'A' };
  snapshot.value = { ...selected, sessionId: 'B' };
  for (const [name, rest, action] of [['dump', '', 'dump'], ['dump', 'anon', 'dump_anon'], ['anonymize', '', 'anonymize'], ['trace', '', 'trace']]) {
    runTyped(selected, name, rest, [{ name, kind: 'builtin', rpc: { surface: 'method', method: 'session_diagnostic' } }]);
    assert.deepEqual(calls.pop(), ['engine_call', { workspaceRoot: '/project', method: 'session_diagnostic', params: { session_id: 'A', action } }]);
    runTyped(selected, name, rest, [{ name, kind: 'builtin', rpc: { surface: 'terminal' } }]);
    assert.equal(terminalRequest.value, null);
    assert.equal(calls.length, 0);
  }
});

test('session prefixes resolve across the whole project before choosing a tab', async t => {
  const vite = await commandFixture(t);
  const { runTyped } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const selected = liveProject();
  snapshot.value = selected;
  const opened = [];
  let legacy = '';
  const catalogue = [{ session_id: 'abc1' }, ...Array.from({ length: 499 }, (_, n) => ({ session_id: `other${n}` })), { session_id: 'abc2' }];
  let pagination = { total: catalogue.length, next_offset: 500 };
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    if (cmd === 'resume') { opened.push(args.sessionId); return; }
    if (args.method === 'list_sessions') return { sessions: catalogue.slice(0, 500), ...pagination };
    assert.equal(args.method, 'resolve_session');
    if (legacy) throw new Error(legacy);
    const matches = catalogue.filter(row => row.session_id.startsWith(args.params.prefix));
    if (matches.length !== 1) throw new Error('session id prefix is ambiguous');
    return matches[0];
  } } };
  runTyped(selected, 'sessions', 'abc', []);
  await new Promise(setImmediate);
  assert.deepEqual(opened, [], 'a second match past the page boundary prevents resume');
  runTyped(selected, 'sessions', 'abc2', []);
  await new Promise(setImmediate);
  assert.deepEqual(opened, ['abc2']);
  legacy = 'unknown_method: unknown RPC method';
  for (const [reason, metadata] of [
    ['truncated page', pagination],
    ['missing cursor but incomplete count', { total: 501, next_offset: null }],
    ['matching count but more pages', { total: 500, next_offset: 500 }],
  ]) {
    pagination = metadata;
    runTyped(selected, 'sessions', 'abc', []);
    await new Promise(setImmediate);
    assert.deepEqual(opened, ['abc2'], `${reason} is not proof of uniqueness`);
  }
  catalogue.splice(1);
  pagination = { total: 1, next_offset: null };
  // Every text an engine without the method can produce reaches the fallback.
  for (legacy of ['unknown_method: unknown RPC method', 'unknown RPC method', 'unknown RPC method: the engine does not serve `resolve_session` on this connection', 'the engine does not serve `resolve_session` on this connection']) {
    opened.length = 0;
    runTyped(selected, 'sessions', 'abc', []);
    await new Promise(setImmediate);
    assert.deepEqual(opened, ['abc1'], `a complete legacy catalogue still works: ${legacy}`);
  }
});

test('engine errors read as one sentence without RPC wording', async t => {
  const vite = await commandFixture(t);
  const { readable } = await vite.ssrLoadModule('/src/engineTools.ts');
  for (const [error, expected] of [
    [new Error('agent busy; use steer, abort or approve'), 'Dial is busy; try again when the turn ends.'],
    ['busy: agent busy; use steer, abort or approve', 'Dial is busy; try again when the turn ends.'],
    ['busy: another skill change is still running', 'another skill change is still running'],
    ['invalid_params: Choose check, review or apply', 'Choose check, review or apply'],
    ['The agent busy light is on', 'The agent busy light is on'],
  ]) assert.equal(readable(error), expected);
});

test('a script fault never reaches the reader, but engine text that mentions one does', async t => {
  const vite = await commandFixture(t);
  const { readable } = await vite.ssrLoadModule('/src/engineTools.ts');
  t.mock.method(console, 'error', () => {});
  for (const fault of [new TypeError("Cannot read properties of null (reading 'mcp')"), "TypeError: x is not a function"]) {
    assert.match(readable(fault), /^Dial got a reply it could not read\./);
  }
  assert.equal(console.error.mock.callCount(), 2);
  assert.equal(readable('The check printed TypeError: x'), 'The check printed TypeError: x');
});

test('shake, fresh and plan-review act on the selected session, never a separate terminal', async t => {
  const vite = await commandFixture(t);
  const { runTyped, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => { calls.push([cmd, args]); return { reset: true }; } } };
  const snap = { ...liveProject(), sessionId: 'A', engineId: 42, entries: [{ kind: 'user' }] };
  for (const name of ['shake', 'fresh', 'plan-review']) runTyped(snap, name, '', []);
  await new Promise(resolve => setTimeout(resolve, 20));
  assert.equal(terminalRequest.value, null);
  assert.deepEqual(calls.map(([cmd, args]) => [cmd, args.method]), [
    ['compact_session', 'shake'], ['engine_call', 'reset_provider_stream'], ['engine_call', 'review_plan'],
  ]);
  for (const [, args] of calls) assert.deepEqual(args.expectSession, { sessionId: 'A', engineId: 42 });
});

test('changelog uses the Engine RPC and displays the returned sections', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls.push([cmd, args]);
    return { entries: [{ markdown: '## Unreleased' }, { markdown: '## 0.4.2' }] };
  } } };
  runTyped(liveProject(), 'changelog', 'last 2', [
    { name: 'changelog', kind: 'builtin', rpc: { surface: 'method', method: 'changelog' } },
  ]);
  await new Promise(setImmediate);
  assert.deepEqual(calls, [['engine_call', { workspaceRoot: '/project', method: 'changelog', params: { args: 'last 2' } }]]);
  assert.equal(commandResult.value.text, '## Unreleased\n\n## 0.4.2');
});

test('project reports use advertised RPC methods and keep the CLI fallback for older engines', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls.push([cmd, args]);
    if (args.method === 'project_understanding' || args.kind === 'understanding') return {
      indexed_files: 48, saved_findings: 1, coverage_partial: true,
      architecture: { components: [{ area: 'src/parser', representative_files: ['src/parser/mod.rs'], status: 'fresh' }] },
      synthesis: { sections: [{ title: 'Parser architecture', summary: 'The parser owns syntax trees.', status: 'unchecked', sources: [{ path: 'src/parser/mod.rs' }] }] },
      findings: [{ topic: 'Parser entry point', summary: 'Parse starts here.', status: 'fresh', sources: [{ path: 'src/parser/mod.rs' }] }],
    };
    return { entries: [{ title: 'Recorded recipe' }] };
  } } };
  const snap = liveProject();
  const commands = ['understanding', 'experience'].map(name => ({ name, kind: 'builtin', rpc: { surface: 'method', method: `project_${name}` } }));
  runTyped(snap, 'understanding', 'parser', commands);
  await new Promise(setImmediate);
  assert.match(commandResult.value.text, /48 files indexed · 1 saved findings · partial/);
  const [section, finding, component] = commandResult.value.rows;
  assert.equal(section.title, 'Parser architecture');
  assert.match(section.detail, /unchecked.*src\/parser\/mod\.rs.*owns syntax trees/s);
  assert.equal(finding.title, 'Parser entry point');
  assert.match(finding.detail, /fresh.*src\/parser\/mod\.rs.*Parse starts here/s);
  assert.equal(component.title, 'src/parser');
  runTyped(snap, 'experience', '', commands);
  await new Promise(setImmediate);
  assert.equal(commandResult.value.rows[0].title, 'Recorded recipe');
  assert.deepEqual(calls, [
    ['engine_call', { workspaceRoot: '/project', method: 'project_understanding', params: { query: 'parser' } }],
    ['engine_call', { workspaceRoot: '/project', method: 'project_experience', params: {} }],
  ]);
  runTyped(snap, 'experience', '', [{ name: 'experience', kind: 'builtin', rpc: { surface: 'terminal' } }]);
  await new Promise(setImmediate);
  assert.deepEqual(calls.at(-1), ['engine_report', { kind: 'experience', apply: false, target: null }]);
  assert.equal(commandResult.value.rows[0].title, 'Recorded recipe');
  runTyped(snap, 'understanding', 'parser', []);
  await new Promise(setImmediate);
  assert.deepEqual(calls.at(-1), ['engine_report', { kind: 'understanding', apply: false, target: 'parser' }]);
  assert.equal(commandResult.value.rows[0].title, 'Parser architecture');
});

test('schedule and Activity logs stay in their originating project and never fall back to a terminal', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const selected = { ...liveProject(), workspace: { root: '/selected' } };
  snapshot.value = { workspace: { root: '/now-open' } };
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    if (cmd !== 'engine_call') return;
    calls.push(args);
    if (args.params.id === 'old-engine') throw new Error('unknown RPC method');
    return { found: true, truncated: true, text: 'recent output' };
  } } };
  for (const [name, rest] of [['schedule', 'log audit-1'], ['activity', 'schedule log audit-1']]) {
    runTyped(selected, name, rest, []);
    await new Promise(setImmediate);
    assert.deepEqual(calls.pop(), { workspaceRoot: '/selected', method: 'schedule_log', params: { id: 'audit-1' } });
    assert.match(commandResult.value.text, /latest saved output.\nrecent output/);
  }
  runTyped(selected, 'activity', 'schedule log audit-1 extra', []);
  assert.equal(calls.length, 0);
  runTyped(selected, 'schedule', 'log old-engine', []);
  await new Promise(setImmediate);
  assert.match(commandResult.value.error, /unknown RPC method/);
  assert.equal(terminalRequest.value, null);
});

test('Activity preserves the exact session job list when a shared authority refuses persistent discovery', async t => {
  const vite = await commandFixture(t);
  const { listJobs } = await vite.ssrLoadModule('/src/engineTools.ts');
  const jobs = [{ name: 'build', running: true }];
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (_cmd, args) => {
    calls.push(args);
    if (args.params.include_persistent) throw new Error('shared job control is scoped to the authority');
    return { jobs };
  } } };
  const scope = { sessionId: 'original', engineId: 42 };
  const report = await listJobs('/project', scope);
  assert.deepEqual(report.jobs, jobs);
  assert.match(report.persistent_error, /scoped to the authority/);
  assert.deepEqual(calls, [{}, { include_persistent: true }].map(params => ({
    workspaceRoot: '/project', method: 'list_jobs', params, expectSession: scope,
  })));
});

test('typed check fields keep the whole command and refuse incomplete options', async t => {
  const vite = await commandFixture(t);
  const { checkFields } = await vite.ssrLoadModule('/src/commandRunner.ts');
  assert.deepEqual(checkFields('lint --ext ts,vue --timeout 9 -- npm run lint -- --fix'),
    { name: 'lint', fields: { command: 'npm run lint -- --fix', file_extensions: ['ts', 'vue'], timeout_secs: 9 } });
  assert.deepEqual(checkFields('lint --timeout 0'), { name: 'lint', fields: { timeout_secs: 0 } });
  for (const text of ['', '--ext ts', 'lint --ext', 'lint --timeout soon', 'lint --other x']) assert.equal(checkFields(text), null, text);
});

test('testing a check runs its saved command in the originating chat, outside the conversation', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const calls = [];
  let reply = { approved: true, text: '1 failing', is_error: true, interrupted: false };
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (_cmd, args) => {
    calls.push(args);
    return args.method === 'list_checks' ? { configured: [{ name: 'tests', command: 'npm test', timeout_secs: 30 }] } : reply;
  } } };
  const snap = { ...liveProject(), sessionId: 'A', engineId: 42 };
  const list = [{ name: 'checks', kind: 'builtin', rpc: { surface: 'method', method: 'list_checks' } }];
  const run = async () => { runTyped(snap, 'checks', 'test tests', list); await new Promise(resolve => setTimeout(resolve, 20)); };
  await run();
  const shell = calls.find(c => c.method === 'run_shell');
  assert.deepEqual(shell.params, { command: 'npm test', include_in_context: false, timeout_secs: 30 });
  assert.deepEqual(shell.expectSession, { sessionId: 'A', engineId: 42 });
  assert.match(commandResult.value.text, /^Failed\./);
  reply = { approved: false, text: '', is_error: false, interrupted: false };
  await run();
  assert.match(commandResult.value.text, /^Not run/);
});

test('recorded checks show a verdict, its gaps and the log of a name with spaces', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, recordedChecks } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (_cmd, args) => {
    calls.push(args);
    return args.params.action === 'checks' ? { checks_current: false, recorded_checks: [
      { name: 'cargo test', status: 'code_failed', evidence_ref: 'artifact://a', reused: true },
      { name: 'lint', status: 'something_new' },
    ] } : { action: 'check', text: 'Claim: tests failed' };
  } } };
  const snap = { ...liveProject(), sessionId: 'A', engineId: 42 };
  const list = [{ name: 'evidence', kind: 'builtin', rpc: { surface: 'method', method: 'evidence' } }];
  const run = async rest => { runTyped(snap, 'evidence', rest, list); await new Promise(resolve => setTimeout(resolve, 20)); };
  await run('checks');
  assert.match(commandResult.value.text, /may not cover the final edits/);
  assert.deepEqual(commandResult.value.rows.map(({ title, detail, actions }) => [title, detail, actions.length]), [
    ['cargo test', 'Failed · reused, not rerun', 1], ['lint', 'Unknown · log not saved', 0],
  ]);
  await run('check cargo test');
  assert.deepEqual(calls.at(-1).params, { action: 'check', name: 'cargo test' });
  assert.deepEqual(calls.at(-1).expectSession, { sessionId: 'A', engineId: 42 });
  assert.equal(commandResult.value.text, 'Claim: tests failed');
  assert.match(recordedChecks({ recorded_checks: [] }, () => {}).text, /^No checks were recorded/);
  assert.match(recordedChecks({ checks_current: null, recorded_checks: [{ name: 'test', status: 'passed' }] }, () => {}).text, /^It is unknown/);
});

test('worktrees are created, opened and removed by branch without leaving Desktop', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const { confirmation } = await vite.ssrLoadModule('/src/confirmation.ts');
  const calls = [];
  const tree = (branch, path, extra = {}) => ({ branch, path, head: 'abcdef0123', primary: false, current: false, bare: false, detached: false, locked: false, ...extra });
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    if (cmd !== 'engine_call') { calls.push([cmd, args]); return null; }
    calls.push([args.method, args.params]);
    if (args.method === 'list_worktrees') return { repository: true, worktrees: [
      tree('main', '/project', { primary: true, current: true }), tree('fix', '/project-fix'), tree('held', '/project-held', { locked: true }),
    ] };
    return args.method === 'create_worktree' ? { path: '/project-new', branch: 'new', carried_changes: true } : { removed: true };
  } } };
  const snap = { ...liveProject(), sessionId: 'A', engineId: 42 };
  snapshot.value = snap;
  const list = [{ name: 'wt', kind: 'builtin', rpc: { surface: 'method', method: 'list_worktrees' } }];
  const settle = () => new Promise(resolve => setTimeout(resolve, 20));
  const run = async rest => { calls.length = 0; runTyped(snap, 'wt', rest, list); await settle(); };

  await run('');
  assert.deepEqual(commandResult.value.rows.map(row => row.actions.map(a => a.label)),
    [[], ['Open', 'Remove…'], ['Open'], ['From last commit', 'Copy my changes too']]);
  await run('create new');
  assert.deepEqual(calls, [['create_worktree', { branch: 'new', carry_changes: true, confirm: true }]]);
  assert.match(commandResult.value.text, /copy of your uncommitted changes/);
  await run('switch fix');
  assert.deepEqual(calls.at(-1), ['open_workspace', { path: '/project-fix' }]);

  await run('remove fix');
  assert.match(confirmation.value.message, /\/project-fix[\s\S]*branch fix is kept/);
  confirmation.value.finish(false);
  await settle();
  assert.deepEqual(calls.map(([name]) => name), ['list_worktrees']);
  await run('remove fix');
  confirmation.value.finish(true);
  await settle();
  assert.deepEqual(calls.at(-1), ['remove_worktree', { path: '/project-fix', confirm: true }]);

  for (const rest of ['remove', 'switch missing', 'nonsense', 'remove main']) {
    await run(rest);
    assert.equal(confirmation.value, null, rest);
    assert.ok(calls.every(([name]) => name === 'list_worktrees'), rest);
  }
  assert.equal(terminalRequest.value, null);
});

test('a code history hit leads to its diff and to the chat that made it', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot, toasts } = await vite.ssrLoadModule('/src/bridge.ts');
  const version = { id: 7, session: 'abc123', turn: 3, branch: 'main', label: 'fix login', path: 'src/login.ts', change: 'modified', added: 2, removed: 1, binary: false, truncated: true, created: 1_760_000_000 };
  const calls = [];
  let deleted = false;
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls.push([cmd, args]);
    if (args?.method === 'resolve_session') {
      if (deleted) throw new Error('No chat starts with abc123');
      return { session_id: 'abc123' };
    }
    if (args?.method === 'code_history') return args.params.action === 'show' ? { version, diff: '-old\n+new' } : { versions: [version] };
    return null;
  } } };
  const snap = { ...liveProject(), sessionId: 'A', engineId: 42 };
  snapshot.value = snap;
  const list = [{ name: 'code-history', kind: 'builtin', rpc: { surface: 'method', method: 'code_history' } }];
  const settle = () => new Promise(resolve => setTimeout(resolve, 20));
  runTyped(snap, 'code-history', 'login', list);
  await settle();
  const [row] = commandResult.value.rows;
  assert.equal(row.title, 'src/login.ts');
  assert.match(row.detail, /modified \+2 -1 .* main · turn 3 · “fix login”/);

  row.actions.find(a => a.label === 'Show diff').run();
  await settle();
  assert.match(commandResult.value.text, /^Partial diff[^\n]*\n-old\n\+new$/);

  deleted = true;
  commandResult.value.rows[0].actions[0].run();
  await settle();
  assert.ok(commandResult.value, 'the diff stays when its chat is gone');
  assert.match(toasts.value.at(-1).text ?? toasts.value.at(-1).message, /Could not open the chat/);

  deleted = false;
  calls.length = 0;
  commandResult.value.rows[0].actions[0].run();
  await settle();
  assert.equal(commandResult.value, null);
  assert.ok(calls.some(([cmd, args]) => cmd !== 'engine_call' && JSON.stringify(args).includes('abc123')));
});

test('a security scan asks first, can be stopped, and says what it did not review', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, terminalRequest } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const { confirmation } = await vite.ssrLoadModule('/src/confirmation.ts');
  const scan = { id: 'secscan_1', status: 'partial', interrupted: false, target: 'repository', created_at: '2026-01-01T00:00:00Z', findings: 1, open: 1, not_reviewed: 1 };
  const report = disposition => ({ scan, not_reviewed: ['src/b.rs: review failed'], findings: [
    { id: 'f1', title: 'SQL built from input', severity: 'high', confidence: 'medium', disposition, description: 'concat', validation: null, locations: [{ path: 'app/src/a.rs', project_path: 'src/a.rs', line: 7 }] },
  ] });
  const calls = [];
  let finish;
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    calls.push([cmd === 'engine_call' ? args.method : cmd, cmd === 'engine_call' ? args.params : args]);
    if (args?.method === 'security_scan') return new Promise(resolve => { finish = () => resolve(report('open')); });
    if (args?.method === 'security_disposition') return report(args.params.status);
    if (args?.method === 'security_report') return args.params.scan ? report('open') : { scans: [scan, { ...scan, id: 'secscan_0', status: 'running', interrupted: true }] };
    return null;
  } } };
  const snap = { ...liveProject(), sessionId: 'A', engineId: 42 };
  snapshot.value = snap;
  const list = [{ name: 'security', kind: 'builtin', rpc: { surface: 'method', method: 'security_scan' } }];
  const settle = () => new Promise(resolve => setTimeout(resolve, 20));
  const run = async rest => { calls.length = 0; runTyped(snap, 'security', rest, list); await settle(); };

  await run('');
  assert.deepEqual(commandResult.value.rows.map(row => row.title), ['New scan', 'Finished with gaps · 1 finding, 1 open', 'Interrupted · 1 finding, 1 open']);

  await run('scan');
  confirmation.value.finish(false);
  await settle();
  assert.deepEqual(calls, []);

  await run('scan base=main');
  assert.match(confirmation.value.message, /changes from main/);
  confirmation.value.finish(true);
  await settle();
  assert.deepEqual(calls, [['security_scan', { base: 'main', confirm: true }]]);
  commandResult.value.rows[0].actions.find(a => a.label === 'Stop').run();
  await settle();
  assert.equal(calls.at(-1)[0], 'abort');
  finish();
  await settle();
  assert.match(commandResult.value.text, /Not reviewed \(1\):\n  src\/b\.rs: review failed/);
  const [row] = commandResult.value.rows;
  assert.match(row.detail, /Open · medium confidence · not validated · app\/src\/a\.rs:7/);
  row.actions.find(a => a.label === 'Open file').run();
  await settle();
  assert.deepEqual(calls.at(-1), ['file_open', { path: 'src/a.rs', workspaceRoot: '/project', line: 7 }]);
  row.actions.find(a => a.label === 'Mark fixed').run();
  await settle();
  assert.deepEqual(calls.at(-1), ['security_disposition', { scan: 'secscan_1', finding: 'f1', status: 'fixed' }]);
  assert.deepEqual(commandResult.value.rows[0].actions.map(a => a.label), ['Open file', 'Reopen']);

  await run('export secscan_1');
  assert.deepEqual(calls, []);
  assert.equal(terminalRequest.value.task.command, '/security export secscan_1');
});

test('worker aliases keep actions bound to the chat and engine that listed them', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const { confirmation } = await vite.ssrLoadModule('/src/confirmation.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (_, args) => {
    calls.push(args);
    return [{ id: 'task-1', status: 'running', agent: 'worker' }];
  } } };
  const snap = { ...liveProject(), sessionId: 'A', engineId: 42, turnRunning: true };
  snapshot.value = snap;
  for (const name of ['workers', 'agents']) {
    runTyped(snap, name, '', []);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(calls.at(-1).expectSession, { sessionId: 'A', engineId: 42 });
    assert.equal(commandResult.value.rows[0].actions[0].label, 'Stop');
  }
  const stopping = commandResult.value.rows[0].actions[0].run();
  snapshot.value = { ...snap, engineId: 43 };
  confirmation.value.finish(true);
  await stopping;
  assert.deepEqual(calls.map(c => c.method), ['task_status', 'task_status']);
});

test('context previews cleanup without running it; sharing separates local files from uploads', async t => {
  const vite = await commandFixture(t);
  const { runTyped, commandResult, shareView } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (_, args) => { calls.push(args.method); return {}; } } };
  const snap = { ...liveProject(), entries: [{kind:'user', text:'Hi'}], sessionId: 'A', engineId: 42 };
  snapshot.value = snap;
  runTyped(snap, 'context', '', []);
  await new Promise(resolve => setImmediate(resolve));
  const actions = commandResult.value.rows.flatMap(row => row.actions ?? []);
  assert.deepEqual(actions.map(a => a.label), ['Compact', 'Handoff', 'Shake', 'Reset connection']);
  snapshot.value = { ...snap, turnRunning: true };
  actions[0].run();
  shareView();
  const choices = commandResult.value.rows.flatMap(row => row.actions.map(a => a.label));
  for (const label of ['Markdown', 'HTML', 'Anonymize', 'Pack', 'Dump', 'Trace', 'Create link', 'Create gist']) assert.ok(choices.includes(label));
  assert.deepEqual(calls, ['get_session_stats']);
});

test('running commands distinguish immediate work, queued modes, stopping and unavailable cleanup', async t => {
  const vite = await commandFixture(t);
  const { slashCommands } = await vite.ssrLoadModule('/src/slashCommands.ts');
  const list = ['fast', 'slow', 'workers', 'shake', 'fresh', 'context', 'learn', 'skills', 'status', 'restart', 'goal'].map(name => ({
    name, kind: 'builtin', usage: '', description: name, rpc: { surface: 'method', method: name },
  }));
  const find = (turnRunning, name, state = 'live') => slashCommands({ snap: {
    ...liveProject(), connection: { state }, turnRunning, sessionId: 'A', voice: { phase: 'off' }, entries: [{ kind: 'user' }],
  } }, list).find(c => c.name === `/${name}`);
  for (const name of ['fast', 'slow']) assert.match(find(true, name).detail, /^After this turn/);
  for (const name of ['workers', 'context', 'learn', 'skills', 'status', 'open', 'undo files']) assert.match(find(true, name).detail, /^Now/);
  assert.match(find(true, 'clear').detail, /stop this turn/i);
  for (const name of ['shake', 'fresh', 'restart']) {
    assert.match(find(true, name).reason, /Wait for this turn/);
    assert.equal(find(true, name).run, undefined);
    assert.equal(typeof find(false, name).run, 'function');
  }
  assert.equal(find(false, 'fast').detail, 'Fast');
  assert.match(find(true, 'workers', 'offline').reason, /Reconnect/);
  assert.match(find(true, 'goal guided').reason, /Wait for this turn/);
  assert.equal(find(true, 'goal guided').insert, undefined);
  assert.equal(find(false, 'goal guided').insert, true);
  const { runTyped, commandResult, typedAction } = await vite.ssrLoadModule('/src/commandRunner.ts');
  for (const [name, rest, timing] of [['fast', 'status', 'Now'], ['fast', 'on', 'After this turn'], ['model', 'local', 'Now'], ['model', 'provider/model', 'After this turn'], ['dirs', 'add project', 'After this turn']]) {
    assert.equal(typedAction({ ...liveProject(), turnRunning: true }, name, rest, list).timing, timing);
  }
  const { toasts } = await vite.ssrLoadModule('/src/bridge.ts');
  const calls = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async cmd => { calls.push(cmd); } } };
  for (const [state, name, rest] of [['live', 'goal', 'contract test'], ['live', 'compact', 'handoff'], ['live', 'undo', '2'], ['offline', 'message', 'worker hi'], ['offline', 'extensions', 'mcp test example'], ['offline', 'learn', 'versions']]) {
    assert.equal(runTyped({ ...liveProject(), connection: { state }, turnRunning: true }, name, rest, list), false);
    assert.match(toasts.value.at(-1).message, state === 'live' ? /Wait for this turn/ : /Reconnect/);
  }
  runTyped({ ...liveProject(), turnRunning: true }, 'undo', 'files', list);
  assert.match(commandResult.value.text, /without rewinding/);
  assert.deepEqual(calls, []);
});
