import test from 'node:test';
import assert from 'node:assert/strict';
import { DraftStore, validRecovery } from './workspaceDrafts.ts';

test('recovery requires exact project, safe relative file identity and a bounded buffer with its original guard', () => {
  const draft = { root: '/ws', path: 'a', text: '', baseSha256: 'b'.repeat(64) };
  assert.ok(validRecovery(draft, '/ws', 'a'));
  for (const change of [{ root: '/other' }, { path: 'other' }, { text: null }, { text: 'x'.repeat(524289) },
    { baseSha256: undefined }, { baseSha256: 'z'.repeat(64) }]) {
    assert.equal(validRecovery({ ...draft, ...change }, '/ws', 'a'), false);
  }
  assert.equal(validRecovery({ ...draft, path: '../a' }, '/ws', '../a'), false);
});

test('DraftStore preserves edits and original baseSha256 across updates and cleans up when reverted', () => {
  const store = new DraftStore();
  store.update('/ws/a', 'src/main.ts', 'const x = 2;', 'const x = 1;', 'sha-orig');
  assert.equal(store.isDirty('/ws/a', 'src/main.ts'), true);
  assert.equal(store.get('/ws/a', 'src/main.ts')?.baseSha256, 'sha-orig');

  // Subsequent edits keep the original baseline text and SHA-256 even if a newer read passes different args.
  store.update('/ws/a', 'src/main.ts', 'const x = 3;', 'stale', 'sha-other');
  assert.equal(store.get('/ws/a', 'src/main.ts')?.text, 'const x = 3;');
  assert.equal(store.get('/ws/a', 'src/main.ts')?.baseText, 'const x = 1;');
  assert.equal(store.get('/ws/a', 'src/main.ts')?.baseSha256, 'sha-orig');

  // Reverting text back to original baseline drops the draft automatically.
  store.update('/ws/a', 'src/main.ts', 'const x = 1;', 'const x = 1;', 'sha-orig');
  assert.equal(store.isDirty('/ws/a', 'src/main.ts'), false);
  assert.equal(store.has('/ws/a', 'src/main.ts'), false);
});

test('DraftStore isolates workspaces and handles rename and clear', () => {
  const store = new DraftStore();
  store.update('/ws/a', 'README.md', 'edited a', 'orig a', 'sha-a');
  store.update('/ws/b', 'README.md', 'edited b', 'orig b', 'sha-b');
  assert.deepEqual(store.dirtyPaths('/ws/a'), ['README.md']);
  assert.deepEqual(store.dirtyPaths('/ws/b'), ['README.md']);
  assert.equal(store.count('/ws/a'), 1);

  store.rename('/ws/a', 'README.md', 'DOCS.md');
  assert.equal(store.has('/ws/a', 'README.md'), false);
  assert.equal(store.get('/ws/a', 'DOCS.md')?.text, 'edited a');
  assert.equal(store.get('/ws/b', 'README.md')?.text, 'edited b');

  assert.equal(store.clear('/ws/a', 'DOCS.md'), true);
  assert.equal(store.count('/ws/a'), 0);
  assert.equal(store.count('/ws/b'), 1);
});

test('save rebases later edits including undo to the old baseline', async () => {
  for (const latest of ['later', 'original', 'submitted']) {
    const store = new DraftStore();
    store.update('/ws', 'a', 'submitted', 'original', 'sha1');
    const write = Promise.withResolvers();
    const saving = store.save('/ws', 'a', snapshot => {
      assert.equal(snapshot.text, 'submitted');
      assert.equal(snapshot.baseSha256, 'sha1');
      return write.promise;
    });
    const pending = store.pendingSave('/ws', 'a');
    assert.ok(pending);
    store.update('/ws', 'a', latest, 'original', 'sha1');
    write.resolve({ text: 'submitted', sha256: 'sha2' });
    await pending;
    await saving;
    assert.equal(store.isSaving('/ws', 'a'), false);
    assert.deepEqual(store.get('/ws', 'a'), latest === 'submitted' ? undefined : {
      root: '/ws', path: 'a', text: latest, baseText: 'submitted', baseSha256: 'sha2',
    });
  }
});

test('a failed save keeps the latest draft and original conflict guard', async () => {
  const store = new DraftStore();
  store.update('/ws', 'a', 'submitted', 'original', 'sha1');
  const saving = store.save('/ws', 'a', async () => { throw new Error('conflict'); });
  store.update('/ws', 'a', 'later', 'original', 'sha1');
  await assert.rejects(saving, /conflict/);
  assert.equal(store.isSaving('/ws', 'a'), false);
  assert.equal(store.get('/ws', 'a').text, 'later');
  assert.equal(store.get('/ws', 'a').baseSha256, 'sha1');
});

test('folder rename moves only descendants, guarding pending saves and destination drafts', async () => {
  const store = new DraftStore();
  for (const path of ['src/a', 'src/sub/b', 'src2/c', 'lib/a']) store.update('/ws', path, path, '', 'sha');
  await assert.rejects(store.prepareRename('/ws', 'src', 'lib'), /lib\/a/);
  store.clear('/ws', 'lib/a');
  const write = Promise.withResolvers();
  const saving = store.save('/ws', 'src/a', () => write.promise);
  await assert.rejects(store.prepareRename('/ws', 'src', 'lib'), /finish saving/);
  write.reject(new Error('conflict'));
  await assert.rejects(saving);
  await store.prepareRename('/ws', 'src', 'lib');
  store.update('/ws', 'src/a', 'latest', '');
  store.rename('/ws', 'src', 'lib');
  assert.deepEqual(store.dirtyPaths('/ws').sort(), ['lib/a', 'lib/sub/b', 'src2/c']);
  assert.equal(store.get('/ws', 'lib/a').text, 'latest');
  assert.equal(store.get('/ws', 'lib/sub/b').baseSha256, 'sha');
});
