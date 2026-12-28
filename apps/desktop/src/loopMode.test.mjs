import assert from 'node:assert/strict';
import test from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { reactive } from 'vue';
import { bridgeServer } from '../dev/bridge-fixture.mjs';

const base = () => ({
  workspace: { root: '/proj', name: 'proj', display: 'proj' }, sessionId: 's1', engineId: 1,
  connection: { state: 'live' }, turnRunning: false, canSend: true, historyLoading: false,
  approvals: [], question: null, entries: [], sessions: [], voice: { phase: 'off' },
});
const settleTasks = async () => { for (let i = 0; i < 4; i++) await setImmediate(); };

/** One chat whose engine records turns; time only moves through `advance`. */
async function chat(t, { condition } = {}) {
  t.mock.timers.enable({ apis: ['Date', 'setInterval', 'setTimeout'], now: 1_000_000 });
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const loop = await vite.ssrLoadModule('/src/loopMode.ts');
  const { runTyped } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { draftFor } = await vite.ssrLoadModule('/src/drafts.ts');
  const { queueFor } = await vite.ssrLoadModule('/src/queue.ts');
  const sent = [], conditions = [], decisions = [], turns = [];
  const window = globalThis.window;
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    if (cmd === 'approve') return void decisions.push([args.approvalId, args.decision]);
    if (args?.method === 'evidence') return { session_id: bridge.snapshot.value.sessionId, turns: [...turns] };
    if (args?.method === 'loop_condition') { conditions.push(args); return condition(); }
  } } };
  t.after(() => { loop.stopLoop(); globalThis.window = window; });
  const patch = over => { bridge.snapshot.value = { ...bridge.snapshot.value, ...over }; };
  bridge.snapshot.value = base();
  const start = text => patch({ turnRunning: true, entries: [...bridge.snapshot.value.entries, { kind: 'user', text, images: 0 }] });
  bridge.engine.send = async (text, attachments, scope) => { sent.push({ text, scope }); start(text); return true; };
  const finish = async (outcome = 'completed', extra = {}) => {
    if (outcome) turns.unshift({ id: `turn-${turns.length}`, outcome });
    patch({ turnRunning: false, ...extra });
    await settleTasks();
  };
  const advance = async ms => { t.mock.timers.tick(ms); await settleTasks(); };
  const run = async args => { const ok = runTyped(bridge.snapshot.value, 'loop', args, []); await settleTasks(); return ok; };
  const status = () => loop.loopStatus.value;
  return { bridge, loop, patch, start, finish, advance, run, status, sent, conditions, decisions,
    draft: reactive(draftFor(bridge.snapshot.value)), queue: queueFor(bridge.snapshot.value),
    // Node has no IndexedDB, so skip the storage warnings drafts and queues raise.
    toast: () => bridge.toasts.value.map(t => t.message).filter(m => !/^Could not (save|restore)/.test(m)).at(-1) };
}

test('the grammar matches the terminal', async t => {
  const { parseLoop } = await (await bridgeServer(t)).ssrLoadModule('/src/loopMode.ts');
  const plain = args => JSON.parse(JSON.stringify(parseLoop(args)));
  for (const [args, expected] of [
    ['', {}],
    ['keep going', { prompt: 'keep going' }],
    ['3 fix it', { limit: { count: 3 }, prompt: 'fix it' }],
    ['10 minutes fix it', { limit: { ms: 600_000 }, prompt: 'fix it' }],
    ['1h30m', { limit: { ms: 5_400_000 } }],
    ["20 --until 'bun test' fix  it", { limit: { count: 20 }, condition: { command: 'bun test', until: true }, prompt: 'fix  it' }],
    ['--while="a \\"b\\"" go', { condition: { command: 'a "b"', until: false }, prompt: 'go' }],
    ['--until a\\ b', { condition: { command: 'a b', until: true } }],
  ]) assert.deepEqual(plain(args), expected, args);
  for (const [args, message] of [
    ['0', /positive integer/], ['0m', /must be positive/], ['-1', /Usage/], ['1.5h', /Usage/], ['10x10', /Usage/],
    ['5d', /seconds, minutes, or hours/], ['9007199254740991h', /too large/],
    ['--until', /needs a shell command/], ['--until -x', /needs a shell command/], ["--until 'x", /unterminated/],
    ['--while a --until b', /only one/], ['--untilx a', /Unknown/], ['--Until a', /Unknown/],
  ]) assert.throws(() => parseLoop(args), message, args);
});

test('a count includes the first run, and an incomplete turn does not pause', async t => {
  const c = await chat(t);
  assert.equal(await c.run('2 go'), true);
  assert.deepEqual(c.sent.map(s => s.text), ['go']);
  assert.equal(c.sent[0].scope.sessionId, 's1');
  assert.equal(c.status().budget, '1 of 2 iterations remaining');
  await c.finish('incomplete');
  await c.advance(600);
  assert.equal(c.sent.length, 1, 'the pause before a repeat leaves time to stop it');
  await c.advance(400);
  assert.equal(c.sent.length, 2);
  await c.finish();
  await c.advance(5000);
  assert.equal(c.sent.length, 2);
  assert.equal(c.status(), null);
  assert.match(c.toast(), /limit reached/);
});

test('a duration starts at once and no run starts after it', async t => {
  const c = await chat(t);
  await c.run('10s go');
  await c.advance(4000);
  assert.equal(c.status().budget, '6s of 10 seconds left');
  await c.finish();
  await c.advance(1000);
  assert.equal(c.sent.length, 2);
  await c.advance(6000);
  assert.equal(c.status().state, 'running', 'the limit does not cut a running turn short');
  await c.finish();
  await c.advance(2000);
  assert.equal(c.sent.length, 2);
  assert.equal(c.status(), null);
});

test('without a prompt the next one typed repeats, with no limit until stopped', async t => {
  const c = await chat(t);
  await c.run('');
  assert.match(c.status().next, /next prompt will repeat/);
  c.start('typed');
  for (let i = 1; i <= 3; i++) {
    await c.finish();
    await c.advance(1000);
    assert.deepEqual(c.sent.map(s => s.text), Array(i).fill('typed'));
  }
  assert.equal(c.status().budget, 'No limit');
  await c.run('status');
  assert.match(c.toast(), /No limit/);
  assert.equal(await c.run('stop'), true, 'Stop works during a turn');
  await c.finish();
  await c.advance(5000);
  assert.equal(c.sent.length, 3);
});

for (const [flag, code, outcome] of [
  ['until', 1, 'runs'], ['until', 0, /now satisfied/], ['while', 0, 'runs'], ['while', 1, /no longer holds/],
]) test(`--${flag} with exit ${code}`, async t => {
  const c = await chat(t, { condition: () => ({ approved: true, interrupted: false, exit_code: code }) });
  await c.run(`--${flag} check go`);
  assert.equal(c.conditions.length, 0, 'the first run is not gated');
  await c.finish();
  await c.advance(1000);
  await c.advance(200);
  assert.deepEqual(c.conditions.map(a => [a.params, a.expectSession]), [[{ command: 'check' }, { sessionId: 's1', engineId: 1 }]]);
  if (outcome === 'runs') return assert.equal(c.sent.length, 2);
  assert.equal(c.sent.length, 1);
  assert.equal(c.status(), null);
  assert.match(c.toast(), outcome);
});

for (const [name, reply, message] of [
  ['denied', { approved: false, interrupted: false }, /not allowed/],
  ['interrupted', { approved: true, interrupted: true, exit_code: 1 }, /interrupted/],
  ['without a result', { approved: true, interrupted: false, exit_code: null }, /no usable result/],
  ['malformed', null, /not allowed/],
  ['refused', new Error('unknown RPC method'), /could not run/],
]) test(`a condition ${name} stops the loop`, async t => {
  const c = await chat(t, { condition: () => { if (reply instanceof Error) throw reply; return reply; } });
  await c.run('--until check go');
  await c.finish();
  await c.advance(1000);
  await c.advance(1000);
  assert.equal(c.sent.length, 1);
  assert.equal(c.status(), null);
  assert.match(c.toast(), message);
});

test('Stop while a condition waits denies its request and ignores a late answer', async t => {
  let answer;
  const c = await chat(t, { condition: () => new Promise(resolve => { answer = resolve; }) });
  await c.run('--until check go');
  await c.finish();
  await c.advance(1000);
  assert.match(c.status().next, /Checking its condition/);
  c.patch({ approvals: [{ approvalId: 'other', tool: 'write', summary: 'x' }, { approvalId: 'a1', tool: 'loop condition', summary: 'check' }] });
  await c.run('stop');
  assert.deepEqual(c.decisions, [['a1', 'deny']]);
  answer({ approved: true, interrupted: false, exit_code: 1 });
  await settleTasks();
  await c.advance(5000);
  assert.equal(c.sent.length, 1);
});

for (const [name, outcome, extra, reason] of [
  ['failed', 'failed', {}, /failed/], ['stopped', 'interrupted', {}, /stopped/],
  ['asked for input', 'needs_input', {}, /waiting for you/], ['was blocked', 'blocked', {}, /waiting for you/],
  ['only answered', 'answered', {}, /waiting for you/], ['ended in an error', null, { entries: [{ kind: 'error', message: 'x' }] }, /failed/],
  ['left no new record', null, {}, /unknown/],
]) test(`a turn that ${name} pauses until the next prompt`, async t => {
  const c = await chat(t);
  await c.run('5 go');
  await c.finish(outcome, extra);
  await c.advance(5000);
  assert.equal(c.sent.length, 1);
  assert.equal(c.status().state, 'paused');
  assert.match(c.status().next, reason);
  c.start('new prompt');
  assert.equal(c.status().budget, '3 of 5 iterations remaining');
  await c.finish();
  await c.advance(1000);
  assert.equal(c.sent.at(-1).text, 'new prompt');
});

for (const [name, change] of [
  ['chat', { sessionId: 's2' }], ['engine', { engineId: 2 }],
  ['project', { workspace: { root: '/other', name: 'other', display: 'other' } }],
]) test(`changing ${name} ends the loop`, async t => {
  const c = await chat(t);
  await c.run('go');
  await c.finish();
  const before = c.bridge.snapshot.value;
  c.patch(change);
  assert.equal(c.status(), null);
  c.bridge.snapshot.value = before;
  await c.advance(5000);
  assert.equal(c.sent.length, 1, 'coming back does not revive it');
});

test('a draft or queued follow-up goes before the next run', async t => {
  const c = await chat(t, { condition: () => ({ approved: true, interrupted: false, exit_code: 1 }) });
  await c.run('--until check go');
  c.draft.text = 'half a thought';
  await c.finish();
  await c.advance(3000);
  assert.match(c.status().next, /draft/);
  c.draft.text = '';
  c.queue.items = [{ id: 1, text: 'follow-up', attachments: [] }];
  await c.advance(3000);
  assert.match(c.status().next, /queued follow-ups/);
  assert.deepEqual([c.sent.length, c.conditions.length], [1, 0]);
  c.queue.items = [];
  await c.advance(200);
  await c.advance(200);
  assert.equal(c.sent.length, 2);
});

test('a draft typed during the condition holds the run without asking again', async t => {
  let answer;
  const c = await chat(t, { condition: () => new Promise(resolve => { answer = resolve; }) });
  await c.run('--until check go');
  await c.finish();
  await c.advance(1000);
  c.draft.text = 'wait';
  answer({ approved: true, interrupted: false, exit_code: 1 });
  await settleTasks();
  await c.advance(2000);
  assert.equal(c.sent.length, 1);
  c.draft.text = '';
  await c.advance(200);
  assert.deepEqual([c.sent.length, c.conditions.length], [2, 1]);
});

test('typed command: usage errors keep the draft, a bare /loop toggles, and a turn blocks starting', async t => {
  const c = await chat(t);
  assert.equal(await c.run('0 go'), false);
  assert.match(c.toast(), /positive integer/);
  await c.run('');
  assert.ok(c.status());
  await c.run('');
  assert.equal(c.status(), null);
  c.start('busy');
  assert.equal(await c.run('3 go'), false);
  assert.match(c.toast(), /Wait for this turn/);
  assert.equal(await c.run('stop'), true);
  assert.match(c.toast(), /already off/);
});
