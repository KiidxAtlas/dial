import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'vite';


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
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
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
  await new Promise(r => setTimeout(r, 10));
  assert.equal(sent.length, 0, 'must wait until canSend settles');
  assert.equal(q.paused, false, 'must not permanently pause while settling');
  assert.equal(q.pendingDispatch, true);

  // 3. Next snapshot: canSend becomes true -> dispatches first queued prompt automatically.
  const ready = snap({ turnRunning: false, canSend: true });
  bridge.snapshot.value = ready;
  queueMod.syncQueue(ready);
  await new Promise(r => setTimeout(r, 10));
  assert.equal(sent.length, 1);
  assert.equal(sent[0].text, 'first follow-up');
  assert.equal(q.items.length, 1);

  // 4. Second turn runs and finishes -> dispatches second queued prompt automatically.
  const running2 = snap({ turnRunning: true, canSend: false });
  bridge.snapshot.value = running2;
  queueMod.syncQueue(running2);
  bridge.snapshot.value = ready;
  queueMod.syncQueue(ready);
  await new Promise(r => setTimeout(r, 10));
  assert.equal(sent.length, 2);
  assert.equal(sent[1].text, 'second follow-up');
  assert.equal(q.items.length, 0);
});

test('queued follow-up resumes if user returns while turn still runs, but pauses on abort or error', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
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
  await new Promise(r => setTimeout(r, 10));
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
  await new Promise(r => setTimeout(r, 10));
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
  await new Promise(r => setTimeout(r, 10));
  assert.deepEqual(sent, ['after glance']);
  assert.equal(qD.paused, true);
});

test('replacing a worker never dispatches follow-ups from its unfinished turn', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const queue = await vite.ssrLoadModule('/src/queue.ts');
  const sent = [];
  bridge.engine.send = async (text) => { sent.push(text); return true; };
  const show = (s) => { bridge.snapshot.value = s; queue.syncQueue(s); };

  for (const park of [false, true]) {
    const old = snap({ sessionId: `replacement-${park}`, engineId: 1, turnRunning: true, canSend: false });
    const next = { ...old, engineId: 2 };
    show(old);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(await queue.enqueuePrompt(old, 'keep for review', []), true);
    if (park) show(snap({ sessionId: 'elsewhere', engineId: 3 }));
    show(next);
    assert.equal(await queue.stopTurn(old), false, 'stale Stop must not reach the replacement');
    assert.equal(queue.queueFor(next).paused, true, 'a new worker cannot resume the old auto-dispatch');
    const done = { ...next, turnRunning: false, canSend: true };
    show(done);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(sent.length, Number(park));
    assert.equal(await queue.sendQueuedNext(done), true, 'the user can still send the saved item');
  }
});

test('draft migration, typing and queue transfers preserve attachments without rewriting images', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const bridge = await vite.ssrLoadModule('/src/bridge.ts');
  const { draftFor, beginSend } = await vite.ssrLoadModule('/src/drafts.ts');
  const { queueFor, enqueuePrompt, editQueued } = await vite.ssrLoadModule('/src/queue.ts');
  const s = snap({ sessionId: 'migration', turnRunning: true });
  bridge.snapshot.value = s;
  const key = JSON.stringify([s.workspace.root, s.sessionId]);
  const image = { key: 'img', name: 'image.png', data: 'bytes', url: 'data:image/png;base64,bytes', path: null };
  const drafts = stores.get('drafts');
  drafts.set(key, { text: 'legacy', attachments: [image] });
  const draft = draftFor(s);
  const q = queueFor(s);
  draft.text = 'startup';
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(draft.text, 'legacy\n\nstartup');
  assert.equal(draft.attachments[0].data, image.data);
  assert.ok(!JSON.stringify(drafts.get(key)).includes(image.data));
  const files = stores.get('draftAttachments');
  const first = files.get(key);
  assert.deepEqual(first, [image]);
  draft.text = 'edited';
  await new Promise(resolve => setTimeout(resolve, 350));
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
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(!files.has(key));
  assert.equal(drafts.get(key).text, 'queued');
});

test('revisiting a cold draft keeps active owners and restores split records without losing pending input', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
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
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(draft.attachments, [image]);
  const finish = beginSend(draft);
  for (let i = 0; i < 50; i++) draftFor(snap({ sessionId: `cold-${i}` }));
  draft.text = 'next';
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(draftFor(s), draft);
  assert.equal(drafts.get(key).text, 'restore\n\nnext');
  assert.ok(hasDraft(s.workspace.root, s.sessionId));
  finish(true);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(drafts.get(key).text, 'next');
  assert.ok(!files.has(key));
  draft.text = '';
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(!hasDraft(s.workspace.root, s.sessionId));
});
