import assert from 'node:assert/strict';
import test from 'node:test';
import { cacheHitState, formatElapsed, formatLastInference, inferenceHint, turnProgress } from './turnProgress.ts';

const active = { turnRunning: true, entries: [], approvals: [], question: null, stats: { running: 0 } };

test('background compaction complements rather than replaces active work', () => {
  const snap = { ...active, backgroundCompacting: true, modelProgress: { phase: 'generating', outputTokens: 12 } };
  const progress = turnProgress(snap);
  assert.equal(progress.label, 'Generating response…');
  assert.equal(progress.detail, '12 tokens');
  assert.equal(progress.meta, 'Compacting in background');
  assert.equal(turnProgress({ ...snap, backgroundCompacting: false }).meta, undefined);
  assert.equal(turnProgress({ ...snap, approvals: [{}] }).meta, undefined);
  assert.equal(turnProgress({ ...snap, compacting: true }).label, 'Compacting conversation…');
});

test('foreground compaction stays visible across summary requests, not after they finish', () => {
  const snap = { ...active, compacting: true };
  for (const modelProgress of [null, { phase: 'generating' }]) {
    assert.deepEqual(turnProgress({ ...snap, modelProgress }, 132), {
      label: 'Compacting conversation…', showElapsed: true, meta: '2m 12s elapsed',
    });
  }
  assert.equal(turnProgress({ ...snap, compacting: false }).label, 'Waiting for the model…');
  assert.equal(turnProgress({ ...snap, turnRunning: false }), null);
});

test('shows reported phases and token counts without inventing a total or hiding estimates', () => {
  for (const [modelProgress, label, detail] of [
    [null, 'Waiting for the model…', undefined],
    [{ phase: 'loading' }, 'Loading model…', undefined],
    [{ phase: 'processing', promptTokens: 100 }, 'Processing prompt…', undefined],
    [{ phase: 'processing', processedTokens: 0, promptTokens: 100 }, 'Processing prompt…', '0 / 100 tokens'],
    [{ phase: 'processing', processedTokens: 12 }, 'Processing prompt…', '12 tokens processed'],
    [{ phase: 'generating', outputTokens: 12, estimated: true }, 'Generating response…', '≈12 tokens'],
    [{ phase: 'generating', outputTokens: 1 }, 'Generating response…', '1 token'],
  ]) {
    const status = turnProgress({ ...active, modelProgress });
    assert.equal(status.label, label);
    assert.equal(status.detail, detail);
  }
});

test('long turns and prefill estimates use compact hours and days', () => {
  for (const [seconds, label] of [
    [undefined, ''], [NaN, ''], [-1, '0s'], [59.9, '59s'], [60, '1m 0s'],
    [3599.9, '59m 59s'], [3600, '1h 0m'], [86399, '23h 59m'], [86400, '1d 0h'], [180000, '2d 2h'],
  ]) assert.equal(formatElapsed(seconds), label);
  assert.equal(turnProgress({ ...active, modelProgress: { phase: 'processing', etaSecs: 3599.5 } }, 90000).meta,
    '1d 1h elapsed · ~1h 0m left');
});

test('elapsed time accompanies indeterminate model phases, but not output or numeric prefill', () => {
  for (const modelProgress of [null, { phase: 'loading' }, { phase: 'processing', promptTokens: 100 }]) {
    const status = turnProgress({ ...active, modelProgress }, 65.9);
    assert.equal(status.meta, '1m 5s elapsed');
    assert.equal(status.showElapsed, true);
  }
  for (const modelProgress of [{ phase: 'generating' }, { phase: 'processing', processedTokens: 12 }]) {
    assert.equal(turnProgress({ ...active, modelProgress }, 65.9).meta, undefined);
  }
});

test('a background wait supersedes stale model and tool status, but not user prompts', () => {
  const snap = { ...active, waitingForBackground: true, stats: { running: 1 }, modelProgress: { phase: 'generating' } };
  assert.deepEqual(turnProgress(snap, 65), {
    label: 'Waiting for background work…', showElapsed: true, meta: '1m 5s elapsed',
  });
  assert.equal(turnProgress({ ...snap, question: {} }).label, 'Waiting for your answer');
  assert.equal(turnProgress({ ...snap, waitingForBackground: false }).label, 'Running a tool…');
  assert.equal(turnProgress({ ...snap, turnRunning: false }), null);
});

test('recognizes streamed reasoning and answers from engines without telemetry, not history', () => {
  for (const [streaming, text, reasoning, label] of [
    [true, '', 'hmm', 'Thinking…'], [true, 'Hi', 'hmm', 'Generating response…'],
    [false, 'Hi', 'hmm', 'Waiting for the model…'],
  ]) assert.equal(turnProgress({ ...active, entries: [{ kind: 'assistant', streaming, text, reasoning }] }).label, label);
  assert.equal(turnProgress({ ...active, modelProgress: { phase: 'processing' }, entries: [{ kind: 'assistant', streaming: true, text: 'Hi' }] }).label, 'Generating response…');
});

test('user input, tool execution and turn settlement supersede request telemetry', () => {
  const generating = { ...active, modelProgress: { phase: 'generating' } };
  assert.equal(turnProgress({ ...generating, stats: { running: 1 } }).label, 'Running a tool…');
  assert.equal(turnProgress({ ...generating, approvals: [{}], stats: { running: 1 } }).label, 'Waiting for your approval');
  assert.equal(turnProgress({ ...generating, question: {} }).label, 'Waiting for your answer');
  assert.equal(turnProgress({ ...generating, question: {} }).waiting, true);
  assert.equal(turnProgress({ ...generating, stats: { running: 1 } }).waiting, undefined);
  const live = { kind: 'tool', label: 'Edit', state: 'running' };
  assert.equal(turnProgress({ ...generating, stats: { running: 1 }, entries: [{ kind: 'tool', state: 'succeeded' }, live] }).tool, live);
  assert.equal(turnProgress({ ...generating, turnRunning: false, entries: [{ kind: 'error', message: 'Could not start server' }] }), null);
});

test('surfaces prefill progress fraction, cache hit rate, tok/s and ETA telemetry', () => {
  const prefill = turnProgress({
    ...active,
    modelProgress: { phase: 'processing', processedTokens: 6000, promptTokens: 12000, cachedTokens: 9000, tokensPerSecond: 420, rateSource: 'observed', etaSecs: 14.2 },
  });
  assert.equal(prefill.fraction, 0.5);
  assert.equal(prefill.meta, '75% cached · 420 tok/s observed prefill · ~15s left');

  const gen = turnProgress({
    ...active,
    modelProgress: { phase: 'generating', outputTokens: 84, tokensPerSecond: 34.7, rateSource: 'estimated', cachedTokens: 8000, promptTokens: 10000 },
  });
  assert.equal(gen.meta, '35 tok/s estimated decode · 80% cached');
  assert.equal(formatLastInference({ phase: 'generating', tokensPerSecond: 8.4, cachedTokens: 5000, promptTokens: 10000 }), '8.4 tok/s');
  assert.equal(formatLastInference(null), '');
});

test('classifies KV cache hit bands and marks active thinking steps for wrap-up steering', () => {
  assert.equal(cacheHitState(9000, 10000), 'high');
  assert.equal(cacheHitState(4500, 10000), 'mid');
  assert.equal(cacheHitState(500, 10000), 'low');
  assert.equal(cacheHitState(0, 4096), 'low');
  assert.equal(cacheHitState(0, 512), undefined);

  const cold = turnProgress({
    ...active,
    modelProgress: { phase: 'processing', processedTokens: 1024, promptTokens: 8192, cachedTokens: 0, tokensPerSecond: 300 },
  });
  assert.equal(cold.cacheState, 'low');
  assert.equal(cold.meta, '0% cached · 300 tok/s prefill');

  const thinking = turnProgress({
    ...active,
    entries: [{ kind: 'assistant', streaming: true, text: '', reasoning: 'Evaluating options…' }],
  });
  assert.equal(thinking.label, 'Thinking…');
  assert.equal(thinking.thinking, true);

  const answering = turnProgress({
    ...active,
    entries: [{ kind: 'assistant', streaming: true, text: 'Here is the fix.', reasoning: 'Done.' }],
  });
  assert.equal(answering.thinking, false);
});


test('last answer shows final call speed and output tokens for the whole request', () => {
  const generation = { phase: 'generating', tokensPerSecond: 50, rateSource: 'native', promptTokens: 800, outputTokens: 40, cachedTokens: 500,
    firstOutputMs: 250, loadSecs: 0.1, prefillTokensPerSecond: 400, requestTokensPerSecond: 20, requestSecs: 2 };
  assert.equal(formatLastInference(generation, 1840), '50 tok/s · 1,840 output tokens');
  assert.equal(formatLastInference(generation), '50 tok/s');
  assert.equal(formatLastInference(null, 1840), '1,840 output tokens');
  assert.equal(formatLastInference(generation, 0), '50 tok/s');
  assert.equal(inferenceHint(generation), 'Speed of the last model call · Output tokens for the whole request · 50 tok/s native decode · 63% cached · first output 250 ms · load 100 ms · 400 tok/s native prefill · 20 tok/s end-to-end · request 2.0s');
  assert.equal(formatLastInference({ ...generation, tokensPerSecond: null }, 1), '1 output token');
  assert.equal(formatLastInference({ ...generation, promptTokens: null }), '50 tok/s');
  assert.equal(formatLastInference({ ...generation, phase: 'processing' }), '');
  assert.equal(formatLastInference({phase: 'generating', tokensPerSecond: 20, rateSource: 'request', requestTokensPerSecond: 20}),
    '20 tok/s');
  assert.equal(formatLastInference({phase: 'generating', tokensPerSecond: 0, firstOutputMs: -1, loadSecs: NaN}), '');
  const stale = turnProgress({ ...active, modelProgress: { phase: 'processing', tokensPerSecond: 400 },
    entries: [{kind: 'assistant', streaming: true, text: 'Hi'}] });
  assert.equal(stale.meta, undefined);
});
