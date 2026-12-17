import test from 'node:test';
import assert from 'node:assert/strict';
import { terminalExcerpt, terminalInput } from './terminalSession.ts';

test('sharing follows the viewport unless there is a selection', () => {
  const active = { viewportY: 1, length: 6, getLine: i => ({ translateToString: () => `row${i}` }) };
  const term = { getSelection: () => '', buffer: { active }, rows: 2 };
  assert.equal(terminalExcerpt(term), 'row1\nrow2');
  active.viewportY = 4;
  assert.equal(terminalExcerpt(term), 'row4\nrow5');
  term.getSelection = () => '  selected\n';
  assert.equal(terminalExcerpt(term), '  selected');
  term.getSelection = () => ' ';
  assert.equal(terminalExcerpt(term), '');
});

test('startup input preserves typing, encoded paste and Enter in order on the original PTY', () => {
  const writes = [];
  const input = terminalInput((...args) => writes.push(args), assert.fail);
  input.data('echo ');
  input.data('\x1b[200~hello\x1b[201~');
  input.data('\r');
  assert.deepEqual(writes, []);
  input.open(7);
  input.data('x');
  input.end();
  input.data('y');
  assert.deepEqual(writes, [[7, 'echo \x1b[200~hello\x1b[201~\r'], [7, 'x']]);
});

test('an early exit or disposal cancels pending input even if open later succeeds', () => {
  const input = terminalInput(assert.fail, assert.fail);
  input.data('echo stale\r');
  input.end();
  input.open(3);
  input.data('x');
  assert.equal(input.id, null);
});

test('overflow cancels the whole startup command, not just a fragment', () => {
  const writes = [];
  let warnings = 0;
  const input = terminalInput((...args) => writes.push(args), () => warnings++);
  input.data('echo ');
  input.data('x'.repeat(65536));
  input.data('\r');
  input.open(2);
  input.data('y');
  assert.equal(warnings, 1);
  assert.deepEqual(writes, [[2, 'y']]);
});
