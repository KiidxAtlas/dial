import assert from 'node:assert/strict';
import test from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { bridgeServer } from '../dev/bridge-fixture.mjs';


// Minimal in-memory IndexedDB shim so queue persistence works in plain Node tests.
function installMemoryIdb() {
  const stores = new Map([['drafts', new Map()], ['queues', new Map()]]);
  const db = {
    objectStoreNames: { contains: (n) => stores.has(n) },
    createObjectStore: (n) => { if (!stores.has(n)) stores.set(n, new Map()); },
    close: () => {},
    transaction(names) {
      const tx = { oncomplete: null, onabort: null, onerror: null, abort() {} };
      tx.objectStore = (name) => {
        const map = stores.get(name) ?? new Map();
        return {
          get(key) {
            const req = { result: map.get(key), onsuccess: null, onerror: null };
            queueMicrotask(() => req.onsuccess?.());
            return req;
          },
          getAllKeys() {
            const req = { result: [...map.keys()], onsuccess: null, onerror: null };
            queueMicrotask(() => req.onsuccess?.());
            return req;
          },
          put(value, key) { map.set(key, value); },
          delete(key) { map.delete(key); },
        };
      };
      queueMicrotask(() => tx.oncomplete?.());
      return tx;
    },
  };
  globalThis.indexedDB = {
    open() {
      const req = { result: db, onupgradeneeded: null, onsuccess: null, onerror: null };
      queueMicrotask(() => { req.onupgradeneeded?.(); req.onsuccess?.(); });
      return req;
    },
  };
  return stores;
}
const stores = installMemoryIdb();
function snap(over = {}) {
  return {
    workspace: { root: '/proj', name: 'proj', display: 'proj' },
    sessionId: 's1',
    connection: { state: 'live', model: 'm', engineVersion: '0.4.2' },
    turnRunning: false,
    canSend: true,
    historyLoading: false,
    approvals: [],
    question: null,
    entries: [{ kind: 'user', text: 'initial', images: 0 }],
    sessions: [],
    ...over,
  };
}

test('queued follow-up sends automatically when turn finishes, even if canSend settles a frame later', async t => {
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const queueMod = await vite.ssrLoadModule('/src/queue.ts');

  const sent = [];
  const origSend = bridge.engine.send;
  bridge.engine.send = async (text, attachments, scope) => {
    sent.push({ text, attachments, scope });
    return true;
  };
  t.after(() => { bridge.engine.send = origSend; });

  // 1. Running turn, queue two prompts.
  const running = snap({ turnRunning: true, canSend: false });
  bridge.snapshot.value = running;
  queueMod.syncQueue(running);
  const q = queueMod.queueFor(running);
  q.loading = false;
  assert.equal(await queueMod.enqueuePrompt(running, 'first follow-up', []), true);
  assert.equal(await queueMod.enqueuePrompt(running, 'second follow-up', []), true);
  assert.equal(q.items.length, 2);

  // 2. Turn ends, but canSend is transiently false (e.g. deferred apply_settings).
  const settling = snap({ turnRunning: false, canSend: false });
  bridge.snapshot.value = settling;
  queueMod.syncQueue(settling);
  await setImmediate();
  assert.equal(sent.length, 0, 'must wait until canSend settles');
  assert.equal(q.paused, false, 'must not permanently pause while settling');
  assert.equal(q.pendingDispatch, true);

  // 3. Next snapshot: canSend becomes true -> dispatches first queued prompt automatically.
  const ready = snap({ turnRunning: false, canSend: true });
  bridge.snapshot.value = ready;
  queueMod.syncQueue(ready);
  await setImmediate();
  assert.equal(sent.length, 1);
  assert.equal(sent[0].text, 'first follow-up');
  assert.equal(q.items.length, 1);

  // 4. Second turn runs and finishes -> dispatches second queued prompt automatically.
  const running2 = snap({ turnRunning: true, canSend: false });
  bridge.snapshot.value = running2;
  queueMod.syncQueue(running2);
  bridge.snapshot.value = ready;
  queueMod.syncQueue(ready);
  await setImmediate();
  assert.equal(sent.length, 2);
  assert.equal(sent[1].text, 'second follow-up');
  assert.equal(q.items.length, 0);
});

test('queued follow-up resumes if user returns while turn still runs, but pauses on abort or error', async t => {
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const queueMod = await vite.ssrLoadModule('/src/queue.ts');

  const sent = [];
  const origSend = bridge.engine.send;
  bridge.engine.send = async (text) => { sent.push(text); return true; };
  t.after(() => { bridge.engine.send = origSend; });

  // Switch away and back while turn still runs -> still dispatches when turn completes.
  const runningA = snap({ sessionId: 'sa', turnRunning: true, canSend: false });
  bridge.snapshot.value = runningA;
  queueMod.syncQueue(runningA);
  const qA = queueMod.queueFor(runningA);
  qA.loading = false;
  assert.equal(await queueMod.enqueuePrompt(runningA, 'after glance', []), true);

  const other = snap({ sessionId: 'sb', turnRunning: false, canSend: true });
  bridge.snapshot.value = other;
  queueMod.syncQueue(other);
  assert.equal(qA.paused, true);

  bridge.snapshot.value = runningA;
  queueMod.syncQueue(runningA);
  assert.equal(qA.paused, false, 'returning while turn still runs resumes auto-dispatch');

  const doneA = snap({ sessionId: 'sa', turnRunning: false, canSend: true });
  bridge.snapshot.value = doneA;
  queueMod.syncQueue(doneA);
  await setImmediate();
  assert.deepEqual(sent, ['after glance']);

  // A Stop refusal is reported, but the queue must not auto-send against the user's intent.
  const runningErr = snap({ sessionId: 'sc', turnRunning: true, canSend: false });
  bridge.snapshot.value = runningErr;
  queueMod.syncQueue(runningErr);
  const qC = queueMod.queueFor(runningErr);
  qC.loading = false;
  assert.equal(await queueMod.enqueuePrompt(runningErr, 'do not auto send', []), true);
  const origAbort = bridge.engine.abort;
  let finishStop;
  bridge.engine.abort = () => new Promise(resolve => { finishStop = resolve; });
  t.after(() => { bridge.engine.abort = origAbort; });
  const stopping = queueMod.stopTurn(runningErr);
  assert.ok(qC.stopping);
  assert.equal(queueMod.stopTurn(runningErr), stopping, 'repeated Stop shares the in-flight request');
  // Adding a follow-up while Stop is in flight must not clear the pause.
  assert.equal(await queueMod.enqueuePrompt(runningErr, 'also held', []), true);
  finishStop(false);
  assert.equal(await stopping, false);
  assert.ok(!qC.stopping, 'a refused Stop can be retried');
  const doneC = snap({ sessionId: 'sc', turnRunning: false, canSend: true });
  bridge.snapshot.value = doneC;
  queueMod.syncQueue(doneC);
  await setImmediate();
  assert.deepEqual(sent, ['after glance']);
  assert.equal(qC.paused, true);
  assert.equal(qC.items.length, 2);

  bridge.snapshot.value = runningErr;
  queueMod.syncQueue(runningErr);
  const retry = queueMod.stopTurn(runningErr);
  const replacement = { ...runningErr, engineId: 2 };
  bridge.snapshot.value = replacement;
  queueMod.syncQueue(replacement);
  assert.ok(!qC.stopping, 'a replacement worker is immediately stoppable');
  finishStop(true);
  await retry;

  // Failed turn (ends in error entry -> canRetry) pauses queue and does not send.
  const runningFail = snap({ sessionId: 'sd', turnRunning: true, canSend: false });
  bridge.snapshot.value = runningFail;
  queueMod.syncQueue(runningFail);
  const qD = queueMod.queueFor(runningFail);
  qD.loading = false;
  assert.equal(await queueMod.enqueuePrompt(runningFail, 'after error', []), true);
  const failedD = snap({
    sessionId: 'sd',
    turnRunning: false,
    canSend: true,
    entries: [{ kind: 'user', text: 'hi', images: 0 }, { kind: 'error', message: 'boom' }],
  });
  bridge.snapshot.value = failedD;
  queueMod.syncQueue(failedD);
  await setImmediate();
  assert.deepEqual(sent, ['after glance']);
  assert.equal(qD.paused, true);
});

test('replacing a worker never dispatches follow-ups from its unfinished turn', async t => {
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const queue = await vite.ssrLoadModule('/src/queue.ts');
  const sent = [];
  bridge.engine.send = async (text) => { sent.push(text); return true; };
  const show = (s) => { bridge.snapshot.value = s; queue.syncQueue(s); };

  for (const park of [false, true]) {
    const old = snap({ sessionId: `replacement-${park}`, engineId: 1, turnRunning: true, canSend: false });
    const next = { ...old, engineId: 2 };
    show(old);
    await setImmediate();
    assert.equal(await queue.enqueuePrompt(old, 'keep for review', []), true);
    if (park) show(snap({ sessionId: 'elsewhere', engineId: 3 }));
    show(next);
    assert.equal(await queue.stopTurn(old), false, 'stale Stop must not reach the replacement');
    assert.equal(queue.queueFor(next).paused, true, 'a new worker cannot resume the old auto-dispatch');
    const done = { ...next, turnRunning: false, canSend: true };
    show(done);
    await setImmediate();
    assert.equal(sent.length, Number(park));
    assert.equal(await queue.sendQueuedNext(done), true, 'the user can still send the saved item');
  }
});

test('Stop pressed after sending but before the turn shows is honored once', async t => {
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const queue = await vite.ssrLoadModule('/src/queue.ts');
  const submissions = await vite.ssrLoadModule('/src/submissions.ts');
  const aborts = [];
  let finishAbort;
  bridge.engine.abort = (target) => { aborts.push(target.sessionId); return new Promise(resolve => { finishAbort = resolve; }); };
  const show = (s) => { bridge.snapshot.value = s; queue.syncQueue(s); };
  const keyFor = (s) => submissions.submissionKey(s.workspace.root, s.sessionId, s.engineId);

  // Nothing sent and nothing running: Stop has nothing to reach.
  const idle = snap({ sessionId: 'early-idle', engineId: 1 });
  show(idle);
  assert.equal(await queue.stopTurn(idle), false);

  // Before the engine has the prompt: it is never sent and the caller gets it back.
  const unsent = snap({ sessionId: 'early-unsent', engineId: 1 });
  show(unsent);
  const sending = bridge.engine.send('do not run', [], { workspaceRoot: unsent.workspace.root, sessionId: unsent.sessionId, engineId: unsent.engineId });
  assert.ok(submissions.awaitingTurn(unsent), 'Stop is offered as soon as the prompt is sent');
  const stopUnsent = queue.stopTurn(unsent);
  assert.ok(queue.queueFor(unsent).stopping, 'the turn shows as stopping');
  assert.equal(await sending, false, 'a prompt stopped before submission is not sent');
  assert.equal(await stopUnsent, true);
  assert.ok(!submissions.awaitingTurn(unsent));
  assert.ok(!queue.queueFor(unsent).stopping, 'the composer is not left stopping');
  assert.deepEqual(aborts, []);

  // After the engine has the prompt: Stop waits for the turn, then aborts it exactly once.
  const queued = snap({ sessionId: 'early-queued', engineId: 1 });
  show(queued);
  const submission = submissions.beginSubmission(keyFor(queued));
  const stop = queue.stopTurn(queued);
  const q = queue.queueFor(queued);
  assert.equal(queue.stopTurn(queued), stop, 'repeated Stop shares the held request');
  show({ ...queued });
  assert.equal(q.stopping, stop, 'a frame before the turn starts keeps the Stop held');
  assert.deepEqual(aborts, [], 'no abort can race ahead of the prompt');
  const running = { ...queued, turnRunning: true, canSend: false };
  show(running);
  assert.deepEqual(aborts, ['early-queued'], 'the turn is aborted once it shows');
  assert.ok(!submissions.awaitingTurn(queued));
  assert.equal(queue.stopTurn(running), stop, 'Stop during the abort shares it');
  show({ ...running });
  assert.deepEqual(aborts, ['early-queued'], 'later frames never abort again');
  finishAbort(true);
  assert.equal(await stop, true);
  submission.finish(true);
  await setImmediate();
  assert.deepEqual(aborts, ['early-queued'], 'the settled send does not abort again');
  show({ ...queued, turnRunning: false, canSend: true });
  assert.ok(!q.stopping);

  // The send settles without a turn (refused): nothing ran, and a later turn is not stopped.
  const refused = snap({ sessionId: 'early-refused', engineId: 1 });
  show(refused);
  const rejected = submissions.beginSubmission(keyFor(refused));
  const stopRefused = queue.stopTurn(refused);
  rejected.finish(false);
  assert.equal(await stopRefused, true);
  assert.ok(!queue.queueFor(refused).stopping);
  show({ ...refused, turnRunning: true, canSend: false });
  assert.deepEqual(aborts, ['early-queued'], 'a later turn is not aborted by a settled Stop');

  // Once the turn shows, Stop goes straight to the engine as before.
  const direct = queue.stopTurn({ ...refused, turnRunning: true, canSend: false });
  assert.deepEqual(aborts, ['early-queued', 'early-refused']);
  finishAbort(true);
  assert.equal(await direct, true);
});

test('draft migration, typing and queue transfers preserve attachments without rewriting images', async t => {
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const { draftFor, beginSend } = await vite.ssrLoadModule('/src/drafts.ts');
  const { queueFor, enqueuePrompt, editQueued } = await vite.ssrLoadModule('/src/queue.ts');
  const s = snap({ sessionId: 'migration', turnRunning: true });
  bridge.snapshot.value = s;
  const key = JSON.stringify([s.workspace.root, s.sessionId]);
  const image = { key: 'img', name: 'image.png', data: 'bytes', url: 'data:image/png;base64,bytes', path: null };
  const drafts = stores.get('drafts');
  // A legacy draft must migrate even when no startup edit triggers a save.
  const untouched = snap({ sessionId: 'migration-untouched' });
  const untouchedKey = JSON.stringify([untouched.workspace.root, untouched.sessionId]);
  drafts.set(untouchedKey, { text: 'legacy', attachments: [image] });
  const restored = draftFor(untouched);
  drafts.set(key, { text: 'legacy', attachments: [image] });
  const draft = draftFor(s);
  const q = queueFor(s);
  draft.text = 'startup';
  await setImmediate();
  assert.equal(draft.text, 'legacy\n\nstartup');
  assert.equal(drafts.get(key).text, 'legacy\n\nstartup');
  assert.equal(draft.attachments[0].data, image.data);
  assert.ok(!JSON.stringify(drafts.get(key)).includes(image.data));
  const files = stores.get('draftAttachments');
  assert.equal(restored.text, 'legacy');
  assert.deepEqual(drafts.get(untouchedKey), { text: 'legacy', count: 1 });
  assert.deepEqual(files.get(untouchedKey), [image]);
  const first = files.get(key);
  assert.deepEqual(first, [image]);
  t.mock.timers.enable({ apis: ['setTimeout'] });
  draft.text = 'edited';
  await setImmediate(); // Let the Vue watcher schedule the delayed save.
  t.mock.timers.tick(350);
  await setImmediate();
  assert.equal(drafts.get(key).text, 'edited');
  assert.equal(files.get(key), first, 'text save skipped the image store');
  draft.text = 'queued';
  const finish = beginSend(draft);
  const queued = await enqueuePrompt(s, draft.pending.text, draft.pending.attachments, draft);
  assert.ok(queued);
  assert.ok(!drafts.has(key) && !files.has(key), 'both draft stores cleared by queue commit');
  finish(queued);
  assert.ok(await editQueued(s, q.items[0].id));
  assert.equal(draft.text, 'queued');
  assert.deepEqual(files.get(key), [image]);
  assert.ok(!stores.get('queues').has(key));
  draft.attachments = [];
  await setImmediate();
  assert.ok(!files.has(key));
  assert.equal(drafts.get(key).text, 'queued');
});

test('revisiting a cold draft keeps active owners and restores split records without losing pending input', async t => {
  const vite = await bridgeServer(t);
  const { draftFor, beginSend, hasDraft } = await vite.ssrLoadModule('/src/drafts.ts');
  await vite.ssrLoadModule('/src/localPrompts.ts').then(mod => mod.localKeys('drafts'));
  const s = snap({ sessionId: 'cold' });
  const key = JSON.stringify([s.workspace.root, s.sessionId]);
  const drafts = stores.get('drafts');
  const files = stores.get('draftAttachments');
  const image = { key: 'cold-file', data: 'saved' };
  drafts.set(key, { text: 'restore', count: 1 });
  files.set(key, [image]);
  const draft = draftFor(s);
  await setImmediate();
  assert.deepEqual(draft.attachments, [image]);
  const finish = beginSend(draft);
  for (let i = 0; i < 50; i++) draftFor(snap({ sessionId: `cold-${i}` }));
  draft.text = 'next';
  await setImmediate();
  assert.equal(draftFor(s), draft);
  assert.equal(drafts.get(key).text, 'restore\n\nnext');
  assert.ok(hasDraft(s.workspace.root, s.sessionId));
  finish(true);
  await setImmediate();
  assert.equal(drafts.get(key).text, 'next');
  assert.ok(!files.has(key));
  draft.text = '';
  await setImmediate();
  assert.ok(!hasDraft(s.workspace.root, s.sessionId));
});

test('Send next handles one recovered prompt; Resume queue authorizes the remaining prompts', async t => {
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const queue = await vite.ssrLoadModule('/src/queue.ts');
  const sent = [];
  bridge.engine.send = async text => { sent.push(text); return true; };
  const idle = snap({ sessionId: 'recovered', engineId: 1 });
  const show = turnRunning => {
    bridge.snapshot.value = { ...idle, turnRunning, canSend: !turnRunning };
    queue.syncQueue(bridge.snapshot.value);
  };
  const key = JSON.stringify([idle.workspace.root, idle.sessionId]);
  stores.get('queues').set(key, ['first', 'second', 'third'].map(text => ({ text, attachments: [] })));
  show(false);
  const q = queue.queueFor(idle);
  await setImmediate();
  assert.ok(q.paused && q.recovered);
  assert.ok(await queue.sendQueuedNext(idle));
  show(true);
  show(false);
  await setImmediate();
  assert.deepEqual(sent, ['first']);
  assert.ok(q.paused && q.recovered);
  queue.resumeQueue({ ...idle, engineId: 2 });
  assert.deepEqual(sent, ['first']);
  queue.resumeQueue(idle);
  assert.equal(q.paused || q.recovered, false);
  assert.deepEqual(sent, ['first', 'second']);
  // The whole next turn arrives before the second send's acceptance/save settles.
  show(true);
  show(false);
  await setImmediate();
  assert.deepEqual(sent, ['first', 'second', 'third']);
  assert.equal(q.items.length, 0);
  assert.equal(stores.get('queues').has(key), false);
});

test('turn end during queue persistence advances the committed head without a new snapshot', async t => {
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const queue = await vite.ssrLoadModule('/src/queue.ts');
  const sent = [];
  bridge.engine.send = async text => { sent.push(text); return true; };
  for (const remove of [false, true]) {
    const running = snap({ sessionId: `persist-${remove}`, turnRunning: true, canSend: false });
    bridge.snapshot.value = running;
    queue.syncQueue(running);
    const q = queue.queueFor(running);
    await setImmediate();
    if (remove) {
      await queue.enqueuePrompt(running, 'remove me', []);
      await queue.enqueuePrompt(running, 'after removal', []);
    }
    const saving = remove ? queue.removeQueued(running, q.items[0].id) : queue.enqueuePrompt(running, 'first', []);
    assert.ok(q.saving);
    bridge.snapshot.value = { ...running, turnRunning: false, canSend: true };
    queue.syncQueue(bridge.snapshot.value);
    await saving;
    await setImmediate();
    assert.equal(q.items.length, 0);
    assert.equal(q.pendingDispatch, false);
  }
  assert.deepEqual(sent, ['first', 'after removal']);
});

test('Send now steers only the chosen queued prompt and keeps it when refused', async t => {
  const vite = await bridgeServer(t);
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const queue = await vite.ssrLoadModule('/src/queue.ts');
  const steered = [];
  const sent = [];
  let answer = async () => true;
  bridge.engine.steer = async text => { steered.push(text); return answer(); };
  bridge.engine.send = async text => { sent.push(text); return true; };
  const running = snap({ sessionId: 'steer', engineId: 1, turnRunning: true, canSend: false });
  const show = over => {
    bridge.snapshot.value = { ...running, ...over };
    queue.syncQueue(bridge.snapshot.value);
  };
  queue.queueFor(running);
  await setImmediate();
  show({});
  for (const text of ['one', 'two', 'three']) assert.ok(await queue.enqueuePrompt(running, text, []));
  const q = queue.queueFor(running);
  const texts = () => q.items.map(item => item.text);
  assert.ok(await queue.steerQueued(running, q.items[1].id));
  assert.deepEqual([steered, texts()], [['two'], ['one', 'three']]);
  answer = async () => false;
  assert.equal(await queue.steerQueued(running, q.items[0].id), false);
  assert.deepEqual(texts(), ['one', 'three']);

  // The turn ends before the engine answers: the prompt is not also sent as a follow-up.
  let settle;
  answer = () => new Promise(resolve => { settle = resolve; });
  const pending = queue.steerQueued(running, q.items[0].id);
  show({ turnRunning: false, canSend: true });
  assert.deepEqual(sent, []);
  settle(true);
  assert.ok(await pending);
  await setImmediate();
  assert.deepEqual(sent, ['three']);
  assert.equal(await queue.steerQueued(bridge.snapshot.value, 0), false, 'idle chats cannot be steered');
});
