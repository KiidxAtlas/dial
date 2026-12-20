import assert from 'node:assert/strict';
import test from 'node:test';
import { commandLens } from './commandLens.ts';

function lens(text, target = 'cargo test', root = '/project', extra = {}) {
  return commandLens({ target, activity: 'run', state: 'failed', output: { caption: 'result', text }, ...extra }, root);
}

test('test receipts separate failing cases from summary lines without deriving an outcome', () => {
  for (const [command, failure, summary] of [
    ['cargo test', 'test suite::case ... FAILED', 'test result: FAILED. 2 passed; 1 failed;'],
    ['python -m pytest', 'FAILED foo.py::bar - assert False', '===== 1 failed, 2 passed in 0.02s ====='],
    ['node --test', 'not ok 3 - regression', '# fail 1'],
    ['npm test', 'FAIL src/foo.test.ts', 'Tests: 1 failed, 2 passed'],
  ]) {
    assert.deepEqual(lens(`noise\r\n${failure}\n${summary}`, command).rows, [
      { kind: 'Failed tests', text: failure }, { kind: 'Tests', text: summary },
    ], command);
  }
});

test('diagnostic and search links name the source line, never the column', () => {
  for (const [target, text, root, kind] of [
    ['cargo check', '\x1b[31merror[E0425]\x1b[0m: missing value\n --> src/a.rs:12:8', '/project', 'Errors'],
    ['tsc', 'C:\\Project\\src\\a.rs(12,8): error TS2304: missing', 'c:\\project', 'Errors'],
    ['tsc', 'src/a.rs:12:8 - error TS2304: missing', '/project', 'Errors'],
    ['clang', '/project/src/a.rs:12:8: warning: unused', '/project', 'Warnings'],
    ['rg -n unused', './src/a.rs:12:8: error: unused', '/project', 'Matches'],
  ]) {
    const [row] = lens(text, target, root).rows;
    assert.equal(row.kind, kind, text);
    assert.deepEqual(row.file, { path: 'src/a.rs', line: 12 }, text);
  }
  for (const path of ['../private', '/project2/a', 'C:\\temp\\a', 'src/../a', '\\\\host\\a']) {
    assert.equal(lens(`${path}:12:8: error: missing`).rows[0].file, undefined, path);
  }
});

test('unrecognized output remains raw; partial highlights stay bounded and marked', () => {
  const failure = 'test example ... FAILED';
  for (const extra of [{ activity: 'read' }, { state: 'running' }, { output: { caption: 'diff', text: failure } }]) {
    assert.equal(lens(failure, undefined, undefined, extra), null);
  }
  assert.equal(lens('unstructured receipt'), null);
  assert.equal(lens(failure, 'echo something'), null);
  const many = lens(`${failure}\n`.repeat(5000));
  assert.ok(many.clipped && many.rows.length < 100);
  assert.ok(lens(`${failure}\n${'x'.repeat(200000)}`).clipped);
});

test('a page of warnings does not displace later errors and failed cases', () => {
  const { rows, clipped } = lens('warning: unused\n'.repeat(80) + 'error: missing\ntest case ... FAILED');
  assert.ok(clipped);
  assert.equal(rows.length, 80);
  assert.deepEqual(rows.slice(0, 3).map(row => row.kind), ['Errors', 'Failed tests', 'Warnings']);
});
