import test from 'node:test';
import assert from 'node:assert/strict';
import { patchEntries, sharesPrefix } from './entryPages.ts';

test('streaming frames retain old rows and share unchanged pages across skipped updates', () => {
  const source = Array.from({length: 10000}, (_, id) => ({id}));
  const a = patchEntries([], 0, source);
  const b = patchEntries(a, undefined, [], [[9999, {id: 10_000}]]);
  const c = patchEntries(b, 9999, [{id: 10_001}]);
  assert.equal(a.at(-1).id, 9999);
  assert.equal(b.at(-1).id, 10_000);
  assert.equal(c.at(-1).id, 10_001);
  assert.ok(sharesPrefix(a, c, 9999));
  assert.ok(!sharesPrefix(a, c, 10000));
  assert.equal(c[100], source[100]);
  assert.throws(() => { c[100] = {}; }, TypeError);
});

test('simultaneous prefix changes and tail replacement match dense array behavior', () => {
  const original = Array.from({length: 410}, (_, i) => i);
  const a = patchEntries(original, 255, [800, 801, 802], [[127, -1], [255, -2]]);
  const expected = original.slice(0, 255).concat(-2, 801, 802);
  expected[127] = -1;
  assert.ok(!sharesPrefix(original, a, 128));
  assert.deepEqual([...a], expected);
  assert.deepEqual(a.slice(), expected);
  assert.deepEqual(a.slice(-4), expected.slice(-4));
  assert.deepEqual(a.map(n => n), expected);
  assert.deepEqual(Object.keys(a), Object.keys(expected));
  assert.equal(JSON.stringify(a), JSON.stringify(expected));
  assert.deepEqual([...patchEntries(a, 128)], expected.slice(0,128));
  assert.deepEqual([...patchEntries(a, 0)], []);
});
