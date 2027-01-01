import test from 'node:test';
import assert from 'node:assert/strict';
import { codeAddress, fileHref, fileReference, findFileReferences } from './fileReferences.ts';
import { projectFileLink } from './paths.ts';

test('inline code that names a file is read with its lines; other code is not', () => {
  for (const [text, want] of [
    ['src/app.ts', { path: 'src/app.ts' }],
    ['./src/app.ts:12', { path: 'src/app.ts', start: 12, end: 12 }],
    ['src/app.ts:12:5', { path: 'src/app.ts', start: 12, end: 12 }],
    ['src/app.ts:12-20', { path: 'src/app.ts', start: 12, end: 20 }],
    ['src/app.ts#L4-L9', { path: 'src/app.ts', start: 4, end: 9 }],
    ['Cargo.toml', { path: 'Cargo.toml' }],
    ['/Users/me/app/src/a.rs:3', { path: '/Users/me/app/src/a.rs', start: 3, end: 3 }],
    ['C:\\work\\app\\a.ts:3', { path: 'C:\\work\\app\\a.ts', start: 3, end: 3 }],
  ]) assert.deepEqual(fileReference(text), want, text);
  for (const text of ['npm run build', 'foo.bar()', 'and/or', 'v1.2', 'snap.changes', '*.ts', 'src/**/*.ts', '../a.ts',
    'https://x.dev/a.js', '/data.json', '$HOME/a.ts', '']) assert.equal(fileReference(text), null, text);
});

test('a file link opens the same path and lines it was made from', () => {
  for (const [root, text, want] of [
    ['/Users/me/app', 'src/a#b.ts:4-6', { path: 'src/a#b.ts', lines: { start: 4, end: 6 } }],
    ['/Users/me/app', '/Users/me/app/src/a.rs:3', { path: 'src/a.rs', lines: { start: 3, end: 3 } }],
    ['C:\\work\\app', 'C:\\work\\app\\src\\a.ts', { path: 'src/a.ts', lines: null }],
  ]) assert.deepEqual(projectFileLink(root, fileHref(fileReference(text))), want, text);
});

test('prose links known file types, not product names or the punctuation around them', () => {
  const named = text => findFileReferences(text).map(f => text.slice(f.start, f.end));
  assert.deepEqual(named('See src/app.ts:12, (README.md) and main.rs.'), ['src/app.ts:12', 'README.md', 'main.rs']);
  assert.deepEqual(named('Node.js and Vue.js, e.g. and/or v1.2 at example.com'), []);
});

test('addresses in code open only when they are the whole code', () => {
  assert.equal(codeAddress('https://example.org/a?b=1'), 'https://example.org/a?b=1');
  assert.equal(codeAddress('localhost:5173/dev'), 'http://localhost:5173/dev');
  for (const code of ['curl https://example.org', 'https://{host}/a', 'localhost', 'javascript:alert(1)']) assert.equal(codeAddress(code), null, code);
});
