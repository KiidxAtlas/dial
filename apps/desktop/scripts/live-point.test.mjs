import assert from 'node:assert/strict';
import { test } from 'node:test';
import { draftPoint, parseLivePoint, withoutLivePoint } from '../src/features/companion/livePoint.ts';

const line = '[[live-point:1000,0]]\r\n';
const example = '[[point:1,2]]\nHere';
const long = 'x'.repeat(100000);
const earlier = '[[point:1,2]]\ninvalid\n';

// Unrecognized hints leave the entire reply visible and produce no point.
for (const [label, reply, point = null, visible = reply, draft = ''] of [
  ['complete leading marker', line + 'Look here', { x: 1000, y: 0 }, 'Look here', line],
  ['final corrects draft', `${line}Here\n[[point:0,1]]`, { x: 0, y: 1 }, 'Here', line],
  ['incomplete line', line.trim()],
  ['embedded streaming example', `Example\n${line}Look here`],
  ['streaming overflow', '[[live-point:1001,0]]\nLook'],
  ['streaming suffix', '[[live-point:1,2]]more\n'],
  ['standalone marker', '[[point:0,1000]]', { x: 0, y: 1000 }, ''],
  ['final marker wins', `${example}\n[[point:450,320]]\n`, { x: 450, y: 320 }, example],
  ['trim CRLF separator', `${example}\r\n\r\n[[point:450,320]]\r\n`, { x: 450, y: 320 }, example],
  ['long reply', `${long}\r\n[[point:1000,1000]]\r\n`, { x: 1000, y: 1000 }, long],
  ['Markdown break', 'Here  \n'],
  ['inline example', 'See [[point:1,2]]'],
  ['overflow', 'Here\n[[point:1001,0]]'],
  ['fenced example', '```\n[[point:1,2]]\n```'],
  ...[
    ['empty tail', ''], ['x overflow', '[[point:1001,0]]'], ['y overflow', '[[point:0,1001]]'],
    ['negative', '[[point:-1,0]]'], ['fraction', '[[point:0,0.5]]'], ['space', '[[point:1, 2]]'],
    ['HTML suffix', '[[point:1,2]]<img>'], ['more text', '[[point:1,2]]\nmore'],
    ['blank line', '[[point:1,2]]\n\n'], ['long inline example', `${long}[[point:1000,1000]]\r\n`],
    ['oversized coordinate', `[[point:${'0'.repeat(100000)},2]]`],
  ].map(([name, tail]) => [`no fallback after ${name}`, earlier + tail]),
]) {
  test(`Live point: ${label}`, () => {
    assert.equal(draftPoint(reply), draft);
    assert.deepEqual(parseLivePoint(reply), point);
    assert.equal(withoutLivePoint(reply), visible);
  });
}
