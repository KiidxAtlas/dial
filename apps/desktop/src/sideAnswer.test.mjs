import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

// `/btw` follows its own exchange in the engine. Thread ids restart at "1" in every session, so a
// reply is only applied to the session that asked, and never to an older answer in the thread.

function sideSession() {
  return { workspace: { root: '/project' }, sessionId: 'S', turnRunning: false, connection: { state: 'live', model: 'test', engineVersion: null }, sessions: [] };
}

const OLD = { question: 'old question', answer: 'OLD ANSWER', outcome: 'answered' };
const thread = (exchanges, anchor = 'A1') => ({ id: 'T1', title: 'first', anchor, exchanges });
const streaming = (answer) => ({ thread_id: 'T1', question: 'new question', answer });
const askReply = { message: 'thread T1 is streaming; /btw cancel stops it', state: { threads: [thread([OLD])], streaming: streaming('') } };
const saved = (outcome, answer, anchor) => thread([OLD, { question: 'new question', answer, outcome }], anchor);
const LEAVE = 'Switched to another session. This side answer stays with the session that asked; open that session to see it.';
const NOT_ASKED = 'Switched to another session before this question was sent; nothing was asked. Ask it again in that session.';

// `lists` are the successive `side_thread list` replies; the last one repeats once they run out.
// `onAsk` runs when the ask is accepted; `listError` makes every poll fail with that message, and
// `switchOnList` changes the shown session first (as a tab switch does). `stale` asks while another
// session is already shown; `asked: false` expects no ask at all.
const cases = [
  {
    name: 'shows the live stream of the new question, then its saved answer, never the older one',
    lists: [
      { threads: [thread([OLD])], streaming: streaming('NEW PAR') },
      { threads: [saved('answered', 'NEW ANSWER')], streaming: null },
    ],
    shown: [{ busy: true, text: 'NEW PAR' }, { busy: false, text: 'NEW ANSWER' }],
    listCalls: 2,
  },
  {
    // Identical text on two polls is not a finished answer; only the saved exchange ends the run.
    name: 'an unchanged partial keeps the run busy until the exchange is saved',
    lists: [
      { threads: [thread([OLD])], streaming: streaming('SAME') },
      { threads: [thread([OLD])], streaming: streaming('SAME') },
      { threads: [saved('answered', 'SAME')], streaming: null },
    ],
    shown: [{ busy: true, text: 'SAME' }, { busy: true, text: 'SAME' }, { busy: false, text: 'SAME' }],
    listCalls: 3,
  },
  {
    name: 'a cancelled exchange shows its partial answer, not the previous one',
    lists: [{ threads: [saved('cancelled', 'NEW PAR')], streaming: null }],
    shown: [{ busy: false, text: 'cancelled; partial answer:\nNEW PAR' }],
    listCalls: 1,
  },
  {
    name: 'a streaming job that vanishes without a saved exchange ends with an error',
    lists: [{ threads: [thread([OLD])], streaming: null }],
    shown: [{ busy: false, error: 'The side answer ended without being saved. /btw threads lists what was kept.' }],
    listCalls: 5,
  },
  {
    // The engine restarts thread ids at "1" per session: the same id in another session must not apply.
    name: 'a same-id thread from another conversation is never applied',
    forbidden: ['OTHER SESSION ANSWER'],
    lists: [{ threads: [thread([OLD, { question: 'new question', answer: 'OTHER SESSION ANSWER', outcome: 'answered' }], 'B9')], streaming: null }],
    shown: [{ busy: false, error: 'This side thread belongs to another conversation; ask again.' }],
    listCalls: 1,
  },
  {
    name: 'a poll that fails shows the engine error instead of spinning',
    listError: 'failed: engine stopped',
    lists: [],
    shown: [{ busy: false, error: 'engine stopped' }],
    listCalls: 1,
  },
  {
    name: 'a successful poll arriving after a session switch cannot reveal the saved answer',
    switchOnList: true,
    lists: [{ threads: [saved('answered', 'NEW ANSWER')], streaming: null }],
    forbidden: ['NEW ANSWER'],
    shown: [{ busy: false, text: LEAVE }],
    listCalls: 1,
  },
  {
    name: 'the same session id in a different workspace cannot continue polling',
    onAsk: (setSession) => setSession('S', '/other'),
    lists: [{ threads: [saved('answered', 'NEW ANSWER')], streaming: null }],
    shown: [{ busy: false, text: LEAVE }],
    listCalls: 0,
  },
  {
    name: 'the right exchange slot with the wrong question cannot supply the answer',
    lists: [{ threads: [thread([OLD, { question: 'different', answer: 'WRONG ANSWER', outcome: 'answered' }])], streaming: null }],
    forbidden: ['WRONG ANSWER'],
    shown: [{ busy: false, error: 'The saved side answer does not match this question.' }],
    listCalls: 1,
  },
  {
    // The engine refused the poll because the shown session changed: a notice, not an error or the answer.
    name: 'a poll refused for a changed session leaves a notice, not an error or the answer',
    switchOnList: true,
    listError: 'The active session changed while this side answer was in progress; open that session to see it.',
    lists: [],
    forbidden: ['NEW ANSWER'],
    shown: [{ busy: false, text: LEAVE }],
    listCalls: 1,
  },
  {
    // Nothing is sent for a session that is no longer the one shown.
    name: 'a question for a session that is no longer shown is not asked at all',
    stale: true,
    asked: false,
    lists: [],
    forbidden: ['NEW ANSWER'],
    shown: [{ busy: false, text: NOT_ASKED }],
    listCalls: 0,
  },
  {
    // The tab is switched while the ask is in flight: nothing is polled, nothing is applied.
    name: 'switching sessions before the first poll leaves a notice, not a spinner or the answer',
    onAsk: (setSession) => setSession('OTHER'),
    forbidden: ['NEW ANSWER', 'NEW PAR'],
    lists: [{ threads: [saved('answered', 'NEW ANSWER')], streaming: null }],
    shown: [{ busy: false, text: LEAVE }],
    listCalls: 0,
  },
  {
    // A long answer is followed to its end; there is no hidden poll cap that strands the spinner.
    name: 'an answer that streams past 240 polls still ends with its saved answer',
    lists: [
      ...Array.from({ length: 300 }, () => ({ threads: [thread([OLD])], streaming: streaming('partial') })),
      { threads: [saved('answered', 'LONG ANSWER')], streaming: null },
    ],
    shown: [{ busy: false, text: 'LONG ANSWER' }],
    listCalls: 301,
  },
];

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

test('/btw follows the answer of its own exchange in the session that asked, and never reads back an older one', async (t) => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { runTyped, commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');

  const previousWindow = globalThis.window;
  const realSetTimeout = globalThis.setTimeout;
  t.after(() => {
    globalThis.setTimeout = realSetTimeout;
    if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow;
    commandResult.value = null;
  });
  // The poll waits one second in production; here only the order of replies matters.
  globalThis.setTimeout = (fn, _ms, ...args) => realSetTimeout(fn, 0, ...args);

  const panel = (value) => (value ? { busy: !!value.busy, text: value.text, error: value.error } : null);
  const plain = (value) => JSON.parse(JSON.stringify(value));
  const snap = sideSession();
  const setSession = (sessionId, root = snap.workspace.root) => { snapshot.value = { ...snap, sessionId, workspace: { root } }; };
  let current = null;
  let lists = [];
  let shown = [];
  const methods = [];
  const wireErrors = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    assert.equal(cmd, 'engine_call');
    assert.equal(args.method, 'side_thread');
    assert.equal(args.workspaceRoot, '/project', 'every side call goes to the workspace that asked');
    const action = args.params.action;
    methods.push(action);
    // The scope travels only in the desktop's own argument; the engine request fields are unchanged.
    const fields = action === 'ask' ? { action, question: 'new question' } : { action };
    if (JSON.stringify(args.params) !== JSON.stringify(fields)) wireErrors.push(`params ${JSON.stringify(args.params)}`);
    if (JSON.stringify(args.expectSession) !== JSON.stringify({ sessionId: 'S' })) wireErrors.push(`scope ${JSON.stringify(args.expectSession)}`);
    if (action === 'ask') {
      current.onAsk?.(setSession);
      return askReply;
    }
    // Record what the panel showed when this poll was made, then answer the poll.
    shown.push(panel(commandResult.value));
    if (current.switchOnList) setSession('OTHER');
    if (current.listError) throw new Error(current.listError);
    return lists.length > 1 ? lists.shift() : lists[0];
  } } };

  snapshot.value = snap;
  const command = [{ name: 'btw', kind: 'builtin', rpc: { surface: 'method', method: 'side_thread' } }];

  for (const c of cases) {
    current = c;
    lists = c.lists.map((reply) => structuredClone(reply));
    methods.length = 0;
    shown = [];
    wireErrors.length = 0;
    if (c.stale) setSession('OTHER');
    runTyped(c.stale ? snap : snapshot.value, 'btw', 'new question', command);
    for (let i = 0; i < 2000 && (!commandResult.value || commandResult.value.busy); i++) await wait(0);
    shown.push(panel(commandResult.value));

    const asked = c.asked !== false;
    const polls = asked ? methods.slice(1) : methods;
    assert.deepEqual(methods.slice(0, asked ? 1 : 0), asked ? ['ask'] : [], c.name);
    assert.equal(polls.length, c.listCalls, c.name);
    assert.ok(polls.every((m) => m === 'list'), c.name);
    assert.deepEqual(wireErrors, [], c.name);
    for (const text of [...(c.forbidden ?? []), 'OLD ANSWER']) {
      assert.ok(!shown.some((s) => s?.text?.includes(text)), `${c.name}: "${text}" was shown`);
    }
    assert.deepEqual(plain(shown.slice(-c.shown.length)), plain(c.shown), c.name);
    commandResult.value = null;
    snapshot.value = snap;
  }
});

test('/btw with no question lists side questions only for the session on screen', async (t) => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { runTyped, commandResult } = await vite.ssrLoadModule('/src/commandRunner.ts');
  const { snapshot } = await vite.ssrLoadModule('/src/bridge.ts');
  const previousWindow = globalThis.window;
  t.after(() => {
    if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow;
    commandResult.value = null;
    snapshot.value = null;
  });
  const seen = [];
  globalThis.window = { __TAURI_INTERNALS__: { invoke: async (cmd, args) => {
    seen.push({ cmd, args });
    return { threads: [], streaming: null };
  } } };
  const snap = sideSession();
  snapshot.value = snap;
  runTyped(snap, 'btw', '', [{ name: 'btw', kind: 'builtin', rpc: { surface: 'method', method: 'side_thread' } }]);
  for (let i = 0; i < 200 && (!commandResult.value || commandResult.value.busy); i++) await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(seen, [{ cmd: 'engine_call', args: {
    workspaceRoot: '/project', method: 'side_thread', params: { action: 'list' }, expectSession: { sessionId: 'S' },
  } }]);
  assert.match(commandResult.value.text, /No side questions yet/);
});
