import test from "node:test";
import assert from "node:assert/strict";
import { classifyFailure, turnFailure, localFailure, lastRequestLabel, needsModelSetup, setupAnswers, verifiedAlternatives, welcomeSteps } from "./setupState.ts";

const model = (overrides) => ({ provider: "anthropic", modelId: "m", label: "M", configured: false, local: false, listed: false, ...overrides });

test("welcome checklist follows the engine check", () => {
  const cases = [
    [null, ["checking", "later", "later"]],
    [{ state: "missing", error: "x" }, ["next", "later", "later"]],
    [{ state: "unlaunchable", error: "os error 193" }, ["next", "later", "later"]],
    [{ state: "failed", error: "boom" }, ["problem", "next", "later"]],
    [{ state: "unsupported", detail: "" }, ["done", "next", "later"]],
    [{ state: "checked", status: { current: "1.2.3" } }, ["done", "next", "later"]],
  ];
  for (const [engine, states] of cases) {
    assert.deepEqual(welcomeSteps(engine).map((s) => s.state), states, JSON.stringify(engine));
  }
  assert.match(welcomeSteps({ state: "checked", status: { current: "1.2.3" } })[0].detail, /1\.2\.3/);
});

test("finish-setup card only for a live session without a usable model", () => {
  const cases = [
    [false, false, [], false],
    [true, false, [], true],
    [true, true, [], false],
    [true, true, [model({ catalogOnly: true })], true],
    [true, true, [model({ configured: true })], false],
    [true, true, [model({ local: true })], false],
    [true, true, [model({ listed: true })], false],
  ];
  for (const [live, has, models, expected] of cases) {
    assert.equal(needsModelSetup(live, has ? model({}) : null, models), expected, JSON.stringify([live, has, models]));
  }
  assert.equal(needsModelSetup(true, model({}), [model({}), model({ provider: 'other', listed: true }), model({ modelId: 'other', configured: true })]), true);
  assert.equal(needsModelSetup(true, model({ provider: '' }), [model({})]), false);
});

test('request evidence only describes the exact route that ran', () => {
  const request = { provider: 'anthropic', model: 'm', succeeded: true };
  assert.match(lastRequestLabel(model({}), request), /succeeded/);
  assert.match(lastRequestLabel(model({}), { ...request, succeeded: false }), /did not complete/);
  for (const choice of [null, model({provider: 'other'}), model({modelId: 'other'})]) assert.match(lastRequestLabel(choice, request), /No matching/);
});

test('local failures separate memory, context, loading and server causes', () => {
  for (const [message, expected] of [
    ['Failed to load model "big". Error: out of memory', 'memory'],
    ['[METAL] Command buffer execution failed: Insufficient Memory', 'memory'],
    ['kIOGPUCommandBufferCallbackErrorOutOfMemory', 'memory'],
    ['context length exceeded', 'context'],
    ['prompt (9000 tokens) + max tokens (100) exceeds the context (8192)', 'context'],
    ['model server exited while loading the model', 'load'],
    ['missing llama-server', 'load'],
    ['managed model server exited during the request', 'server'],
    ['connection refused', 'server'],
    // Near misses: these words alone are not a cause.
    ['Metal device found; tool call exceeded 30 seconds', null],
    ['lost the context of this request', null],
    ['no room for this', null],
  ]) assert.equal(localFailure(message), expected, message);
  assert.equal(classifyFailure('connection refused', false).kind, 'unavailable');
});

test('local diagnostics drop stale session and route evidence and prioritize user decisions', () => {
  const snap = { connection: { state: 'live' }, sessionId: 'one', model: model({}), models: [model({ listed: true })],
    approvals: [], localLoadFailure: { sessionId: 'one', provider: 'anthropic', modelId: 'm', error: 'private' },
    context: { tokens: 10, window: 40 }, canSend: true };
  assert.match(setupAnswers(snap)[0].answer, /failed to load/);
  assert.match(setupAnswers(snap)[1].answer, /Listed by provider/);
  assert.match(setupAnswers(snap)[2].answer, /25%/);
  for (const different of [{ sessionId: 'two' }, { model: model({ provider: 'other' }) }]) {
    assert.doesNotMatch(setupAnswers({ ...snap, ...different })[0].answer, /failed/);
  }
  assert.match(setupAnswers({ ...snap, approvals: [{}], turnRunning: true })[0].answer, /approval/);
  assert.doesNotMatch(JSON.stringify(setupAnswers(snap)), /private/);
  assert.equal(setupAnswers({ ...snap, historyLoading: true }).length, 1);
  assert.equal(setupAnswers({ ...snap, connection: { state: 'ended' } }).length, 1);
});

test('failure diagnosis classifies common provider and local errors without echoing raw text', () => {
  const cases = [
    ['HTTP 401 unauthorized token sk-secret-123', false, 'auth'],
    ['HTTP 404 model_not_found: bad-model', false, 'not-found'],
    ['429 usage_limit_reached retry later', false, 'rate-limit'],
    ['Metal out of memory loading model', true, 'local-oom'],
    ['503 temporarily unavailable', false, 'unavailable'],
    ['400 invalid config base_url', false, 'config'],
    ['mystery error', false, 'unknown'],
  ];
  for (const [message, local, expected] of cases) {
    const diag = classifyFailure(message, local);
    assert.equal(diag.kind, expected, message);
    assert.doesNotMatch(diag.summary, /sk-secret-123/);
    assert.ok(diag.action.length > 0);
  }
});

test('verified alternatives stay within the local boundary and skip unconfigured models', () => {
  const localCurrent = model({ provider: 'mlx', modelId: 'big-local', local: true });
  const localSmall = model({ provider: 'mlx', modelId: 'small-local', local: true });
  const cloudListed = model({ provider: 'anthropic', modelId: 'claude', listed: true });
  const unconfigured = model({ provider: 'openai', modelId: 'unconfigured' });
  const all = [localCurrent, localSmall, cloudListed, unconfigured];

  assert.deepEqual(verifiedAlternatives(localCurrent, all).map(m => m.modelId), ['small-local']);
  assert.deepEqual(verifiedAlternatives(cloudListed, all).map(m => m.modelId), ['big-local', 'small-local']);
});

test('a failed turn names only causes its message states', () => {
  const title = (message, local) => turnFailure(message, local).title;
  assert.equal(title('HTTP 401 unauthorized'), 'The provider rejected your sign-in');
  assert.equal(title('429 usage_limit_reached'), 'The provider’s usage limit was reached');
  assert.equal(title('Provider offline: connection refused'), 'The model can’t be reached right now');
  assert.equal(title('Metal out of memory', true), 'The local model ran out of memory');
  // A missing file or session is not a missing model.
  for (const message of ['session not found', 'mystery error']) assert.deepEqual(turnFailure(message), { title: 'Dial couldn’t finish this answer' });
});
