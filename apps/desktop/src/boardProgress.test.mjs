import test from 'node:test';
import assert from 'node:assert/strict';
import { boardProgress, wiredMessage } from './boardProgress.ts';
import { toolRuns } from './toolFolds.ts';

const plan = { board: 'pico', title: 'Sensor', wires: [], steps: [], warnings: [] };
const tool = (key, board) => ({ kind: 'tool', key, label: key, activity: 'other', target: '', state: 'succeeded', changedPaths: [], images: [], facts: [], ...(board && { board }) });
const wiring = tool('w', { kind: 'wiring', plan });
const firmware = state => tool('f', { kind: 'firmware', state, text: '' });
const user = text => ({ kind: 'user', text, images: 0 });
const at = entries => { const p = boardProgress(entries); return p && [p.index, p.stage, p.wired]; };

test('a board project moves on only when the user says it is wired', () => {
  assert.equal(at([user('hi'), tool('read')]), null);
  assert.deepEqual(at([wiring]), [0, 'wire', false]);
  assert.deepEqual(at([wiring, user('which way round does it go?')]), [0, 'wire', false]);
  assert.deepEqual(at([wiring, user(wiredMessage(plan))]), [0, 'upload', true]);
  assert.deepEqual(at([user(wiredMessage(plan)), wiring]), [1, 'wire', false]);
  for (const [state, stage] of [['working', 'upload'], ['pending', 'upload'], ['failed', 'upload'], ['crashed', 'run'], ['unverified', 'run'], ['verified', 'run'], ['running', 'run']])
    assert.deepEqual(at([wiring, firmware(state)]), [1, stage, true], state);
});

test('board cards never join a fold', () => {
  const runs = toolRuns([tool('a'), tool('b'), wiring, tool('c'), tool('d')]);
  assert.deepEqual([...runs.values()].map(r => r.tools.map(t => t.key)), [['a', 'b'], ['w'], ['c', 'd']]);
});
