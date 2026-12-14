import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp, h, nextTick } from "vue";
import { renderToString } from "vue/server-renderer";
import { appliedDetail, cancelRuntimeUpdate, checkRuntimes, confirmRuntimes, engineStopped, newRuntimeState, planText, resumeRuntimes, reviewRuntimes, runtimeMessage, runtimeSummary, scopeKey, statusLabel, statusTone } from "./runtimeUpdates.ts";

test("scope keys separate workspaces and sessions, and an absent scope is empty", () => {
  const a = scopeKey({ root: "/work/a", sessionId: "s1" });
  assert.notEqual(a, scopeKey({ root: "/work/a", sessionId: "s2" }));
  assert.notEqual(a, scopeKey({ root: "/work/b", sessionId: "s1" }));
  assert.notEqual(scopeKey({ root: "/work/a", sessionId: null }), scopeKey({ root: "/work/a", sessionId: "s1" }));
  assert.equal(scopeKey(null), "");
});

test("the list summary never claims up to date while a row needs attention", () => {
  const row = (status) => ({ id: status.toLowerCase(), status, detail: "" });
  const cases = [
    [[], "No updatable runtimes are installed."],
    [[row("Current"), row("Current")], "All runtimes are up to date."],
    [[row("Available")], "1 update available."],
    [[row("Available"), row("Available"), row("Current")], "2 updates available."],
    [[row("Current"), row("Manual")], "1 runtime needs a manual update."],
    [[row("Current"), row("Failed")], "1 runtime failed."],
    [[row("Available"), row("Manual"), row("Failed")], "1 update available. 1 runtime needs a manual update. 1 runtime failed."],
  ];
  for (const [rows, expected] of cases) assert.equal(runtimeSummary(rows), expected);
});

test("status labels and tones name Manual and Failed honestly", () => {
  assert.equal(statusLabel("Manual"), "Manual update needed");
  assert.equal(statusLabel("Failed"), "Failed");
  assert.equal(statusLabel("Current"), "Up to date");
  assert.equal(statusTone("Manual"), undefined);
  assert.equal(statusTone("Failed"), "bad");
  assert.equal(statusTone("Available"), "warn");
});

// A fake engine for one scope: `review` hands out a new receipt each time and `apply` accepts only
// the latest one for that id, like the engine's reviewed-plan table.
function fakeHost(over = {}) {
  const calls = [], receipts = {};
  let issued = 0;
  const host = {
    idle: true, visible: true, calls,
    plans: { mlx: 'mlx: Available — 1 → 2\nargv: "uv" ["sync"]', llama: 'llama: Available — 1.0 → 1.1\nargv: "brew" ["upgrade"]' },
    checkReady: () => host.visible,
    ready: () => host.idle && host.visible,
    shown: () => host.visible,
    explain: error => String(error.message ?? error),
    async call(params) {
      calls.push(`${params.action}${params.id ? ` ${params.id}` : ''}`);
      await null;
      if (over[params.action]) { const result = await over[params.action](params, host); if (result !== undefined) return result; }
      if (params.action === 'check') return { rows: Object.keys(host.plans).map(id => ({ id, status: 'Available', detail: 'old' })) };
      if (params.action === 'review') return { detail: `${host.plans[params.id]}\nOnly if approved: /setup update ${params.id} yes`, receipt: (receipts[params.id] = `r${++issued}`) };
      if (receipts[params.id] !== params.receipt) throw new Error(`installation or available update changed; review /setup update ${params.id} again before confirming`);
      delete receipts[params.id];
      // Model the conservative case for batch updates: an install can invalidate other receipts.
      for (const id of Object.keys(receipts)) receipts[id] = 'stale';
      return { detail: `${params.id}: now current` };
    },
  };
  return host;
}
const available = () => ({ ...newRuntimeState(), rows: [{ id: 'mlx', status: 'Available', detail: 'old' }, { id: 'llama', status: 'Available', detail: 'old' }] });

test("the plan shown omits the terminal's confirm line and a finished row drops the id prefix", () => {
  assert.equal(planText('llama: Available — 1 → 2\nargv: "brew" ["upgrade"]\nOnly if approved: /setup update llama yes'), 'llama: Available — 1 → 2\nargv: "brew" ["upgrade"]');
  assert.equal(planText('llama: Current — 2'), 'llama: Current — 2');
  assert.equal(appliedDetail('llama', 'llama: 1.1 (Homebrew)'), '1.1 (Homebrew)');
  assert.equal(appliedDetail('llama', '1.1 (Homebrew)'), '1.1 (Homebrew)');
  assert.doesNotMatch(runtimeMessage('installation or available update changed; review /setup update llama again before confirming'), /\/setup/);
  assert.doesNotMatch(runtimeMessage('review /setup update llama first, then explicitly confirm with yes'), /\/setup/);
  assert.equal(runtimeMessage('brew exited with status 1'), 'brew exited with status 1');
});

test('one confirmation installs every reviewed runtime, reviewing each later one again just before it', async () => {
  const s = available(), phases = [];
  const record = () => { phases.push([s.reviewing, s.updating]); };
  const host = fakeHost({ review: record, apply: record });
  await reviewRuntimes(s, host, ['mlx', 'llama']);
  assert.deepEqual(s.pending.map(p => p.id), ['mlx', 'llama']);
  assert.deepEqual(host.calls, ['review mlx', 'review llama'], 'nothing is installed by a review');
  await confirmRuntimes(s, host);
  assert.deepEqual(host.calls.slice(2), ['apply mlx', 'review llama', 'apply llama']);
  assert.deepEqual(phases, [['mlx', ''], ['llama', ''], ['', 'mlx'], ['llama', ''], ['', 'llama']]);
  assert.deepEqual(s.rows, [{ id: 'mlx', status: 'Current', detail: 'now current' }, { id: 'llama', status: 'Current', detail: 'now current' }]);
  assert.deepEqual([s.updated, s.pending, s.batch, s.error, s.notice, s.updating], [['mlx', 'llama'], null, null, '', '', '']);
});

test('a plan that changed after an earlier install waits for a new confirmation; failures are all kept', async () => {
  const s = { ...available(), rows: ['mlx', 'llama', 'whisper'].map(id => ({ id, status: 'Available', detail: 'old' })) };
  const host = fakeHost({ apply: ({ id }) => { if (id === 'mlx') { host.plans.llama = 'llama: Available — 1.0 → 2.0\nargv: "brew" ["upgrade"]'; throw new Error('uv failed'); } } });
  host.plans.whisper = 'whisper: Available — 1 → 2';
  await reviewRuntimes(s, host, ['mlx', 'llama', 'whisper']);
  await confirmRuntimes(s, host);
  assert.deepEqual(host.calls.slice(3), ['apply mlx', 'review llama', 'review whisper', 'apply whisper'], 'the changed plan is not installed');
  assert.deepEqual(s.batch.approval.map(p => [p.id, planText(p.detail)]), [['llama', host.plans.llama]]);
  assert.match(s.notice, /confirm again/);
  assert.equal(s.error, 'mlx: uv failed');
  assert.deepEqual(s.rows.map(r => r.status), ['Failed', 'Available', 'Current']);
  assert.deepEqual(s.updated, ['whisper']);
  await confirmRuntimes(s, host);
  assert.deepEqual([host.calls.slice(-2), s.updated, s.batch], [['review llama', 'apply llama'], ['whisper', 'llama'], null]);
});

test('a result is recorded for the scope that asked, and an engine stop clears what it bound', async () => {
  // The page shows another session while this scope's install runs: the result still lands here.
  const s = available(), host = fakeHost({ apply: (_, h) => { h.visible = false; } });
  await reviewRuntimes(s, host, ['mlx']);
  await confirmRuntimes(s, host);
  assert.deepEqual([s.updated, s.rows[0].status], [['mlx'], 'Current']);
  engineStopped(s);
  assert.deepEqual([s.updated, s.pending], [[], null]);

  // The engine stopped while the install was in flight: its late success is no reason to restart again.
  const late = available(), lateHost = fakeHost({ apply: () => { engineStopped(late); } });
  await reviewRuntimes(late, lateHost, ['mlx']);
  await confirmRuntimes(late, lateHost);
  assert.deepEqual(late.updated, []);

  // A scoped dispatch refused before sending did not install anything. Resume can retry it safely.
  const refused = available();
  let reject = true;
  const refusedHost = fakeHost({ apply: () => { if (reject) throw { code: 'scope_changed', message: 'Arbitrary scope error wording' }; } });
  await reviewRuntimes(refused, refusedHost, ['mlx', 'llama']);
  await confirmRuntimes(refused, refusedHost);
  assert.deepEqual([refused.updated, refused.error, refused.rows[0].status], [[], '', 'Available']);
  assert.match(refused.notice, /before the next update was sent/);
  assert.deepEqual(refusedHost.calls.slice(2), ['apply mlx'], 'the batch stops');
  assert.deepEqual(refused.batch.remaining.map(p => p.id), ['mlx', 'llama']);
  reject = false;
  await resumeRuntimes(refused, refusedHost);
  assert.deepEqual(refused.updated, ['mlx', 'llama']);
});

test('resuming a paused batch never repeats a completed install or applies a changed or replacement-engine plan without consent', async () => {
  for (const mode of ['unchanged', 'changed', 'engine restarted', 'busy refusal', 'cancel']) {
    const s = available();
    const sent = Promise.withResolvers(), finish = Promise.withResolvers();
    let rejectBusy = mode === 'busy refusal';
    const host = fakeHost({ apply: async ({ id }) => {
      if (id === 'mlx') { sent.resolve(); await finish.promise; }
      else if (rejectBusy) { rejectBusy = false; throw { code: 'busy', message: 'busy before dispatch' }; }
    } });
    await reviewRuntimes(s, host, ['mlx', 'llama']);
    const confirming = confirmRuntimes(s, host);
    await sent.promise;
    if (mode !== 'busy refusal') host.idle = false;
    if (mode === 'engine restarted') engineStopped(s);
    await resumeRuntimes(s, host);
    finish.resolve();
    await confirming;
    assert.deepEqual(s.batch.completed, ['mlx'], mode);
    assert.deepEqual(s.batch.remaining.map(p => p.id), ['llama'], mode);
    assert.equal(s.error, '', mode);
    const callsBeforeResume = host.calls.length;
    await resumeRuntimes(s, host);
    if (mode !== 'busy refusal') assert.equal(host.calls.length, callsBeforeResume, 'not while unavailable');
    host.idle = true;
    if (mode === 'changed') host.plans.llama = 'llama: Available — 1.0 → 3.0';
    if (mode === 'cancel') {
      cancelRuntimeUpdate(s);
      await resumeRuntimes(s, host);
      assert.equal(host.calls.length, callsBeforeResume, 'cancel discards all remaining work');
      assert.deepEqual(s.updated, ['mlx']);
    } else if (mode !== 'busy refusal') {
      await confirmRuntimes(s, host);
      assert.equal(host.calls.length, callsBeforeResume, 'confirm cannot bypass resume');
      await resumeRuntimes(s, host);
      if (mode === 'changed' || mode === 'engine restarted') {
        assert.deepEqual(host.calls.slice(callsBeforeResume), ['review llama'], mode);
        assert.deepEqual(s.batch.approval.map(p => [planText(p.detail), p.receipt]), [[host.plans.llama, null]], mode);
        await confirmRuntimes(s, host);
      }
    }
    assert.equal(s.batch, null, mode);
    assert.equal(host.calls.filter(c => c === 'apply mlx').length, 1, mode);
    if (mode !== 'cancel') assert.equal(s.rows[1].status, 'Current', mode);
  }
});

test('a typed review conflict requires a new review, without claiming the installer failed', async () => {
  for (const [error, isConflict] of [
    [{ code: 'conflict', message: 'different engine wording' }, true],
    [{ code: 'failed', message: 'update review expired; review the update again' }, true],
    [new Error('installation or available update changed; review /setup update mlx again before confirming'), true],
    [{ code: 'refused', message: 'update review expired; review the update again' }, false],
    [new Error('project changed during brew install'), false],
  ]) {
    const s = available();
    const host = fakeHost({ apply: () => { throw error; } });
    host.explain = error => runtimeMessage(error, error.message);
    await reviewRuntimes(s, host, ['mlx']);
    await confirmRuntimes(s, host);
    assert.equal(s.rows[0].status, isConflict ? 'Available' : 'Failed');
    assert.match(s.error, isConflict ? /Review the update again/ : new RegExp(error.message));
    assert.equal(s.pending, null);
    assert.deepEqual(host.calls, ['review mlx', 'apply mlx']);
  }
});

test('a review does nothing while busy or not idle, and a scope left mid-review keeps no plan', async () => {
  const busy = { ...available(), updating: 'mlx' }, host = fakeHost();
  await reviewRuntimes(busy, host, ['llama']);
  await checkRuntimes(busy, host);
  await checkRuntimes({ ...available(), checking: true }, host);
  host.idle = false;
  await reviewRuntimes(available(), host, ['llama']);
  assert.deepEqual(host.calls, []);
  const waiting = { ...available(), pending: [{ id: 'mlx', detail: 'd', receipt: 'r' }] };
  await confirmRuntimes(waiting, host);
  assert.match(waiting.notice, /idle/);
  assert.equal(waiting.pending.length, 1, 'the plan stays for a later confirm');

  const left = available(), leaving = fakeHost({ review: (_, h) => { h.visible = false; } });
  await reviewRuntimes(left, leaving, ['mlx']);
  assert.deepEqual([left.pending, left.reviewing], [null, '']);

  const returned = available(), returning = fakeHost({ review: () => { returned.visit++; } });
  await reviewRuntimes(returned, returning, ['mlx', 'llama']);
  assert.equal(returned.pending, null, 'coming back does not resurrect the abandoned review');
  assert.deepEqual(returning.calls, ['review mlx']);

  const failed = available(), failing = fakeHost({ review: ({ id }) => { if (id === 'mlx') throw new Error('tool is not installed'); } });
  await reviewRuntimes(failed, failing, ['mlx', 'llama']);
  assert.deepEqual([failed.rows[0], failed.error, failed.pending.map(p => p.id)], [{ id: 'mlx', status: 'Failed', detail: 'tool is not installed' }, 'mlx: tool is not installed', ['llama']]);
});

test('failed check drops stale current results until retry succeeds', async () => {
  const s = { ...newRuntimeState(), rows: [{ id: 'mlx', status: 'Current', detail: '1' }] };
  await checkRuntimes(s, fakeHost({ check: () => { throw new Error('offline'); } }));
  assert.equal(s.rows, null);
  assert.equal(s.error, 'offline');
  await checkRuntimes(s, fakeHost());
  assert.equal(s.error, '');
  assert.equal(s.rows[0].status, 'Available');
});

// The real store and page against a fake snapshot. Rendering on the server runs no check, so no IPC is needed.
test('the page shows the state of the session on screen, which outlives the page until its engine stops', async t => {
  const server = await createServer({ configFile: false, plugins: [vue()], server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const { runtimeHost, runtimeState } = await server.ssrLoadModule('/src/runtimeUpdateStore.ts');
  const { default: Page } = await server.ssrLoadModule('/src/components/RuntimeUpdates.vue');
  const render = () => renderToString(createSSRApp({ render: () => h(Page) }));
  const show = async (root, sessionId, state = 'live', turnRunning = false, engineId = 1, historyLoading = false) => {
    snapshot.value = { workspace: { root }, sessionId, connection: { state }, turnRunning, engineId, historyLoading };
    await nextTick();
  };
  const a = { root: '/work', sessionId: 'A' };

  await show('/work', 'A');
  Object.assign(runtimeState(a), {
    rows: [{ id: 'mlx', status: 'Current', detail: '2' }, { id: 'llama', status: 'Available', detail: '1.0 → 1.1' }, { id: 'whisper', status: 'Available', detail: '1 → 2' }],
    updated: ['mlx'], updating: 'llama',
    progressId: 4,
    pending: [{ id: 'whisper', detail: 'whisper: Available — 1 → 2\nOnly if approved: /setup update whisper yes', receipt: 'r' }],
  });
  const other = runtimeState({ root: '/elsewhere', sessionId: 'A' });
  other.updated = ['mlx'];
  // A page opened later (a new component instance) shows the running update, the plan and the restart prompt.
  for (let opened = 0; opened < 2; opened++) {
    const html = await render();
    assert.match(html, /Updated mlx/);
    assert.match(html, /Restart engine/);
    assert.match(html, /Updating llama…/);
    assert.match(html, /<progress aria-label="Updating llama[^>]*><\/progress>/);
    assert.match(html, /whisper: Available — 1 → 2/);
    assert.ok(!html.includes('/setup update'), 'no terminal instruction in the confirmation');
  }
  assert.equal(runtimeHost(a).ready(), true);
  const phase = 'Downloading: 50% (8.5 MiB of 17.0 MiB)';
  snapshot.value = { ...snapshot.value, runtimeProgress: { id: 3, phase } };
  assert.ok(!(await render()).includes(phase), 'a previous attempt is ignored');
  snapshot.value = { ...snapshot.value, runtimeProgress: { id: 4, phase } };
  const transferring = await render();
  assert.ok(transferring.includes(phase));
  assert.match(transferring, /<progress [^>]*value="50"[^>]*max="100"/);
  snapshot.value = { ...snapshot.value, runtimeProgress: { id: 4, phase: 'Verifying…' } };
  assert.doesNotMatch(await render(), /<progress [^>]*value=/);

  // Another session has its own state; the plan reviewed in the session left is dropped, its result is not.
  await show('/work', 'B');
  assert.equal(runtimeHost(a).shown(), false);
  assert.equal(runtimeHost(a).ready(), false);
  assert.ok(!(await render()).includes('Updated mlx'));
  assert.deepEqual([runtimeState(a).pending, runtimeState(a).updated, runtimeState(a).updating], [null, ['mlx'], 'llama']);
  await show('/work', 'A', 'live', true);
  assert.match(await render(), /Updated mlx/);
  assert.equal(runtimeHost(a).ready(), false, 'not during a turn');
  const runningHost = runtimeHost(a);
  const fake = fakeHost();
  runtimeState(a).updating = '';
  const buttons = new Map(Array.from((await render()).matchAll(/<button([^>]*)>([^<]+)<\/button>/g), ([, attrs, text]) => [text, attrs]));
  assert.ok(buttons.has('Check again'));
  assert.doesNotMatch(buttons.get('Check again'), /\bdisabled\b/);
  assert.match(buttons.get('Update all'), /\bdisabled\b/);
  assert.match(buttons.get('Restart engine'), /\bdisabled\b/);
  await checkRuntimes(runtimeState(a), { ...runningHost, call: fake.call });
  assert.deepEqual(fake.calls, ['check']);
  assert.equal(runtimeState(a).rows[0].detail, 'old');

  // Opening another engine in the same project cannot clear A's result or imply a restart.
  await show('/work', 'B', 'starting', false, 2);
  await show('/work', 'B', 'failed', false, 2);
  assert.deepEqual(runtimeState(a).updated, ['mlx']);

  // Reconnect A, which can initially show the old cached conversation or no session at all.
  await show('/work', null, 'starting', false, 3, true);
  await show('/work', 'A', 'live', false, 3, true);
  assert.equal(runtimeHost(a).ready(), false, 'waiting for the restored session');
  assert.equal(runtimeHost(a).checkReady(), false, 'a check still waits for the restored session');
  await show('/work', 'A', 'live', false, 3);
  assert.equal(runningHost.checkReady(), false, 'the previous engine cannot dispatch a check');
  assert.deepEqual(runtimeState(a).updated, []);
  assert.ok(!(await render()).includes('Restart engine'));
  assert.deepEqual(other.updated, ['mlx'], "another project's engine did not restart");

  const { explain } = runtimeHost(a);
  for (const text of ['unknown RPC method', 'unknown RPC method: the engine does not serve `runtime_update` on this connection', 'the engine does not serve `runtime_update` on this connection'])
    assert.equal(explain(new Error(text)), 'Update the Dial engine to manage its runtimes here.');
  assert.equal(explain('agent busy; use steer, abort or approve'), 'Dial is busy; try again when the turn ends.');
  assert.match(explain({ code: 'conflict', message: 'opaque refusal' }), /Review the update again/);

  // Use the real snapshot readiness/scope fence but fake the engine calls. Returning before the
  // next review answers still pauses; a subsequent Resume must review again and not replay MLX.
  for (const kind of ['scope switch', 'brief loss of readiness']) {
    const c = { root: '/work', sessionId: 'C' };
    await show('/work', 'C', 'live', false, 5);
    const paused = runtimeState(c);
    let interrupt = false;
    const fake = fakeHost({ review: async ({ id }) => {
      if (!interrupt || id !== 'llama') return;
      interrupt = false;
      if (kind === 'scope switch') await show('/work', 'B', 'live', false, 4);
      else await show('/work', 'C', 'live', true, 5);
      await show('/work', 'C', 'live', false, 5);
      if (kind === 'brief loss of readiness') throw new Error('review interrupted');
    } });
    const host = { ...runtimeHost(c), call: fake.call };
    await reviewRuntimes(paused, host, ['mlx', 'llama']);
    interrupt = true;
    await confirmRuntimes(paused, host);
    assert.doesNotMatch(await render(), /<progress/);
    assert.deepEqual(fake.calls, ['review mlx', 'review llama', 'apply mlx', 'review llama'], kind);
    await show('/work', 'C', 'live', true, 5);
    assert.match(await render(), /Runtime updates paused.*Completed: mlx\. Remaining: llama\..*<button[^>]+disabled[^>]*>Resume updates/s);
    await show('/work', 'C', 'live', false, 5);
    const resumeButton = (await render()).match(/<button([^>]*)>Resume updates<\/button>/);
    assert.ok(resumeButton, 'Resume action is rendered');
    assert.doesNotMatch(resumeButton[1], /\bdisabled\b/, 'Resume is enabled when idle');
    await resumeRuntimes(paused, host);
    assert.deepEqual(fake.calls.slice(4), ['review llama', 'apply llama'], kind);
    assert.ok(!(await render()).includes('Resume updates'));
  }
});
