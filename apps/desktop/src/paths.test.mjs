import test from 'node:test';
import assert from 'node:assert/strict';
import { externalFileLink, isProjectRelativePath, joinPath, projectFileLink, relativeTo, separatorOf, shellQuote } from './paths.ts';

test('only normalized portable selections can be restored or linked from command output', () => {
  for (const path of ['.env.example', 'src/a file.ts', 'a'.repeat(4096)]) assert.ok(isProjectRelativePath(path), path);
  for (const path of ['', '.', '../dir', 'dir/..', 'a/./b', 'a//b', '/tmp/file', 'a/', 'C:/file', 'a\\b', 'file:stream', 'a\nb', 'a'.repeat(4097)]) {
    assert.equal(isProjectRelativePath(path), false, path);
  }
});

const cases = [
  // root, relative, absolute
  ['/Users/me/app', 'src/main.ts', '/Users/me/app/src/main.ts'],
  ['/Users/me/app/', 'src/main.ts', '/Users/me/app/src/main.ts'],
  ['/', 'etc/config', '/etc/config'],
  [String.raw`/home/a\b`, String.raw`src/a\b`, String.raw`/home/a\b/src/a\b`],
  ['/home/a\\', '\\notes', '/home/a\\/\\notes'],
  ['C:\\Users\\me\\app', 'src/main.ts', 'C:\\Users\\me\\app\\src\\main.ts'],
  ['C:\\', 'a.txt', 'C:\\a.txt'],
  ['\\\\server\\share\\app', 'x/y', '\\\\server\\share\\app\\x\\y'],
];

test('join and strip round-trip on both platforms', () => {
  for (const [root, rel, abs] of cases) {
    assert.equal(joinPath(root, rel), abs, `${root} + ${rel}`);
    assert.equal(relativeTo(root, abs), rel, `${abs} - ${root}`);
  }
});

test('windows roots compare case-insensitively with either separator', () => {
  assert.equal(separatorOf('D:/work/app'), '\\');
  assert.equal(relativeTo('C:\\Users\\Me\\App', 'c:/users/me/app/src/a.ts'), 'src/a.ts');
});

test('paths outside the root or already relative are kept', () => {
  assert.equal(relativeTo('/Users/me/app', '/Users/me/apple/a.ts'), '/Users/me/apple/a.ts');
  assert.equal(relativeTo('/Users/me/app', 'src/a.ts'), 'src/a.ts');
  assert.equal(relativeTo('/Users/me/app', '/Users/me/app/a.ts'), 'a.ts');
  assert.equal(joinPath('/r', ''), '/r');
});

test('file citations accept Windows drive paths without admitting URL schemes', () => {
  const win = 'C:\\Work\\App';
  for (const [root, href, want] of [
    [win, 'c:%5Cwork%5Capp%5Csrc%5Ca%20b.ts#L3-L5', { path: 'src/a b.ts', lines: { start: 3, end: 5 } }],
    [win, 'C:/WORK/APP/img/a.png', { path: 'img/a.png', lines: null }],
    [win, String.raw`C:\Work\App\src\a.ts`, { path: 'src/a.ts', lines: null }],
    [win, 'D:/other/a.ts', { path: 'D:/other/a.ts', lines: null }], // never rebase outside paths into the project
    ['/app', '/app/a.ts#L3', { path: 'a.ts', lines: { start: 3, end: 3 } }],
    ['/app', './a%23b.ts?view=1', { path: 'a#b.ts', lines: null }],
    ['/app', 'a%5Cb.ts', { path: 'a\\b.ts', lines: null }],
    ['/app', 'draft%3A2.md', { path: 'draft:2.md', lines: null }],
    ['/app', 'file:///app/.tmp/a%20b.png', { path: '.tmp/a b.png', lines: null }],
    ['/app', 'file://localhost/app/src/a.ts#L3-L5', { path: 'src/a.ts', lines: { start: 3, end: 5 } }],
    [win, 'file:///C:/Work/App/src/a.ts#L3', { path: 'src/a.ts', lines: { start: 3, end: 3 } }],
    ...['#anchor', 'file:///tmp/a', 'file://server/share/a.ts', 'data:text/plain,x', 'javascript:alert(1)', 'https://site', 'x://host/a', 'C:relative'].map(href => [win, href, null]),
  ]) assert.deepEqual(projectFileLink(root, href), want, href);
  assert.throws(() => projectFileLink(win, 'bad%escape'), URIError);
});

test('local file URLs outside the project decode without admitting remote hosts', () => {
  for (const [href, want] of [
    ['file:///Users/me/.gemini/research-tab-light.png', { path: '/Users/me/.gemini/research-tab-light.png', lines: null }],
    ['file://localhost/tmp/a%20b.md#L4-L9', { path: '/tmp/a b.md', lines: { start: 4, end: 9 } }],
    ['file:///C:/Users/me/notes.md#L12', { path: 'C:/Users/me/notes.md', lines: { start: 12, end: 12 } }],
    ...['file://server/share/a.ts', 'https://example.com/a.png', 'javascript:alert(1)', 'data:text/plain,x', '#anchor', '/tmp/a.png'].map(href => [href, null]),
  ]) assert.deepEqual(externalFileLink(href), want, href);
});

test('a path placed in the terminal stays one literal word', () => {
  for (const [path, windows, want] of [
    ['src/a.ts', false, 'src/a.ts'],
    ['my notes/a b.md', false, "'my notes/a b.md'"],
    ["it's.md", false, "'it'\\''s.md'"],
    ['$(whoami).txt', false, "'$(whoami).txt'"],
    ['a;b', false, "'a;b'"],
    ['-rf', false, './-rf'], // never read as an option
    ['-r f', false, "'./-r f'"],
    ['my notes/a.md', true, '"my notes/a.md"'],
  ]) assert.equal(shellQuote(path, windows), want, path);
});
