import test from 'node:test';
import assert from 'node:assert/strict';
import { promptParts } from './promptMentions.ts';

const paths = text => promptParts(text).filter(p => p.path).map(p => p.path);

test('sent file mentions are found; other code is left as typed', () => {
  assert.deepEqual(promptParts('Fix `src/a.ts` please'), [{ text: 'Fix ' }, { text: 'src/a.ts', path: 'src/a.ts' }, { text: ' please' }]);
  assert.deepEqual(paths('`README.md` and `apps/x/.env.local`'), ['README.md', 'apps/x/.env.local']);
  for (const code of ['`snap.changes`', '`v1.2`', '`origin/main`', '`npm test src/a.ts`', '`../secret.ts`', '`/etc/hosts.txt`', '`https://x.dev/a.js`', '``src/a.ts``'])
    assert.deepEqual(promptParts(code), [{ text: code }], code);
});

test('fenced blocks keep their backticks, and mentions after them still work', () => {
  assert.deepEqual(paths('```md\nsee `src/a.ts`\n```\nthen `src/b.ts`'), ['src/b.ts']);
  assert.deepEqual(paths('````\n```\n`src/a.ts`\n```\n````'), []);
  assert.deepEqual(promptParts(''), [{ text: '' }]);
});

test('web addresses in a sent prompt are links, without the punctuation after them', () => {
  assert.deepEqual(promptParts('See https://x.dev/a?b=1, then (https://y.dev/c).'), [
    { text: 'See ' }, { text: 'https://x.dev/a?b=1', url: 'https://x.dev/a?b=1' }, { text: ', then (' },
    { text: 'https://y.dev/c', url: 'https://y.dev/c' }, { text: ').' }]);
  assert.deepEqual(promptParts('```\nhttps://x.dev\n```'), [{ text: '```\nhttps://x.dev\n```' }]);
});
