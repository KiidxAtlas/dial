import test from 'node:test';
import assert from 'node:assert/strict';
import { readingFiles } from './draftInput.ts';
import { clearSuggestion, closeQuestionDraft, questionDraft, questionOwner } from './questionDrafts.ts';

const question = { id: 'question', items: [
  { id: 'first', recommended: 0, options: [{ label: 'Suggested' }] },
  { id: 'second', recommended: null, options: [] },
] };
const owner = (sessionId, engineId = 1, root = '/a') => questionOwner({ workspace: { root }, engineId, sessionId });

test('answers and image reads follow the question across chat switches, not another destination', async t => {
  const key = owner('s');
  const keys = [key, owner('other'), owner('s', 2), owner('s', 1, '/b')];
  t.after(() => keys.forEach(k => closeQuestionDraft(k)));
  const form = questionDraft(key, question);
  assert.deepEqual(form.picks.first.selected, ['Suggested']);
  clearSuggestion(form.picks.first);
  form.picks.first.custom = 'alternative';
  form.step = 1;
  const read = readingFiles(form, async () => {
    await Promise.resolve();
    form.picks.second.attachments.push({ key: 'image' });
  });
  for (const other of keys.slice(1)) {
    const separate = questionDraft(other, question);
    assert.equal(separate.picks.first.custom, '');
    assert.equal(separate.reading, 0);
  }
  const restored = questionDraft(key, question);
  assert.equal(restored.reading, 1);
  await read;
  assert.equal(restored.reading, 0);
  assert.equal(restored.step, 1);
  assert.deepEqual(restored.picks.first.selected, []);
  assert.equal(restored.picks.first.preselected, false);
  assert.equal(restored.picks.first.custom, 'alternative');
  assert.equal(restored.picks.second.attachments[0].key, 'image');
  closeQuestionDraft(key);
  assert.equal(questionDraft(key, question).step, 0);
});

test('late acknowledgements cannot discard replacements and old forms are evicted', t => {
  const keys = Array.from({ length: 20 }, (_, i) => owner(String(i)));
  t.after(() => keys.forEach(k => closeQuestionDraft(k)));
  const old = questionDraft(keys[0], question);
  const next = { ...question, id: 'replacement' };
  const replacement = questionDraft(keys[0], next);
  replacement.step = 1;
  closeQuestionDraft(keys[0], old);
  assert.equal(questionDraft(keys[0], next).step, 1);
  for (const key of keys.slice(1)) questionDraft(key, question);
  assert.equal(questionDraft(keys[0], next).step, 0);
});
