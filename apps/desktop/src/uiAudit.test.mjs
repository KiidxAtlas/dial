import assert from 'node:assert/strict';
import { test } from 'node:test';
import { inventory, reconcile } from '../scripts/ui-audit-inventory.mjs';

test('Desktop audit scope matches source registries and component owners', () => {
  const rows = inventory();
  const byId = new Map(rows.map(row => [row.id, row]));
  assert.equal(byId.size, rows.length);
  assert.equal(byId.get('Settings:overview').pass, 24);
  assert.equal(byId.get('Entry:assistant').pass, 16);
  assert.deepEqual(byId.get('listen:capture-privacy').paths, ['src/bridge.ts']);
  assert.ok(byId.get('vue:components/QuestionCard.vue').sites.some(site =>
    site.tag === 'button' && site.cues.includes('@click="clearChoice"')));
});

test('audit rejects additions, same-count replacements, removals and duplicate IDs', () => {
  const expected = ['a', 'b'];
  reconcile('example', ['b', 'a'], expected);
  assert.throws(() => reconcile('example', ['a', 'b', 'c'], expected), /unclassified \[c\]/);
  assert.throws(() => reconcile('example', ['a', 'c'], expected), /unclassified \[c\], stale \[b\]/);
  assert.throws(() => reconcile('example', ['a'], expected), /stale \[b\]/);
  assert.throws(() => reconcile('example', ['a', 'a'], expected), /duplicate declaration/);
  assert.throws(() => reconcile('example', expected, ['a', 'a']), /duplicate classification/);
});
