import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

test('starters lead with what the project shows: its uncommitted changes, then its code', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { projectStarters, taskRecipes } = await vite.ssrLoadModule('/src/taskRecipes.ts');
  const all = taskRecipes();
  const ids = facts => projectStarters(facts, all).map(r => r.id);
  const usual = all.map(r => r.id);

  assert.deepEqual(ids({ changed: 0, entries: null }), usual, 'an unread project keeps the usual order');
  assert.deepEqual(ids({ changed: 0, entries: [] }), usual, 'so does an empty folder');
  assert.deepEqual(ids({ changed: 0, entries: ['notes.md'] }).slice(0, 2), ['map-codebase', usual[0]]);
  assert.deepEqual(ids({ changed: 0, entries: ['src', 'Cargo.toml'] }).slice(0, 3), ['map-codebase', 'fix-test', 'add-tests']);

  const dirty = projectStarters({ changed: 2, entries: ['package.json'] }, all);
  assert.deepEqual(dirty.slice(0, 2).map(r => r.id), ['review-changes', 'map-codebase']);
  assert.equal(dirty[0].title, 'Review 2 uncommitted changes');
  assert.equal(projectStarters({ changed: 1, entries: null }, all)[0].title, 'Review 1 uncommitted change');
  assert.equal(dirty[0].prompt, all.find(r => r.id === 'review-changes').prompt, 'only the label changes');
  assert.deepEqual(dirty.map(r => r.id).sort(), [...usual].sort(), 'every recipe stays, each once');
});
