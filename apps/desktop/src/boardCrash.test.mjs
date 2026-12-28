import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { crashIdentity, crashMark, crashText } from './boardCrash.ts';
import { boardPins } from '../scripts/board-pins.mjs';

const panic = "Guru Meditation Error: Core  0 panic'ed (Load access fault).\nMEPC : 0x42000010\n";
const place = { address: '0x42000010', function: 'read_sensor', file: 'src/main.c', line: 5, in_project: true };
const report = { reason: 'Load access fault', meaning: null, places: [place], count: 1, note: null };

test('a crash mark changes with more of the crash or another crash, not with later output', () => {
  assert.equal(crashMark('temp=1\nI (30) boot: ok\n'), '');
  const whole = panic + 'x'.repeat(4000);
  assert.notEqual(crashMark(panic), crashMark(panic + 'Backtrace: 0x1:0x2\n'));
  assert.equal(crashMark(whole), crashMark(whole + 'temp=2\n'));
  assert.notEqual(crashMark(whole), crashMark(whole + '\n' + whole));
  assert.notEqual(crashMark('>>> x\nTraceback (most recent call last):\n'), '');
});
test('a repeated crash keeps its identity and a different line does not', () => {
  assert.equal(crashIdentity(report), crashIdentity({ ...report, count: 9 }));
  assert.notEqual(crashIdentity(report), crashIdentity({ ...report, places: [{ ...place, line: 6 }] }));
});
test('the prompt names the source line', () => {
  assert.match(crashText({ ...report, count: 3 }), /Seen 3 times[^]*read_sensor at src\/main\.c:5 \(project code\)/);
});
test('the agent reads the same pin facts the panel draws', () => {
  assert.equal(readFileSync(new URL('./boardPins.json', import.meta.url), 'utf8'), boardPins(), 'run node scripts/board-pins.mjs');
});
