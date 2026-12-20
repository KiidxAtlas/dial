import test from 'node:test';
import assert from 'node:assert/strict';
import { summarizeActivity } from './awaySummary.ts';

const base = (overrides = {}) => ({
  connectionState: 'live',
  turnRunning: false,
  waitingForBackground: false,
  approvals: 0,
  hasQuestion: false,
  planCompleted: 0,
  planTotal: 0,
  toolRunning: 0,
  toolSucceeded: 0,
  toolFailed: 0,
  ...overrides,
});

test('away summary never represents a disconnected session as still running', () => {
  const summary = summarizeActivity(base({ connectionState: 'ended', turnRunning: true, toolRunning: 2, toolSucceeded: 3 }));
  assert.equal(summary.state, 'paused');
  assert.equal(summary.needsAttention, true);
  assert.doesNotMatch(summary.detail, /running/);
});

test('away summary prioritizes approvals and questions ahead of background work', () => {
  const approval = summarizeActivity(base({ turnRunning: true, approvals: 2, planCompleted: 1, planTotal: 3 }));
  assert.equal(approval.state, 'needs-attention');
  assert.match(approval.headline, /2 approvals/);
  assert.match(approval.detail, /1 of 3 steps complete/);

  const question = summarizeActivity(base({ turnRunning: true, hasQuestion: true }));
  assert.equal(question.state, 'needs-attention');
  assert.match(question.headline, /answer/);
});

test('away summary distinguishes working, failed review, completed and idle states', () => {
  assert.equal(summarizeActivity(base({ turnRunning: true, waitingForBackground: true })).state, 'working');
  assert.equal(summarizeActivity(base({ toolFailed: 1, planCompleted: 1, planTotal: 3 })).state, 'failed');
  assert.equal(summarizeActivity(base({ planCompleted: 3, planTotal: 3, toolSucceeded: 4 })).state, 'completed');
  assert.equal(summarizeActivity(base()).state, 'idle');
});
