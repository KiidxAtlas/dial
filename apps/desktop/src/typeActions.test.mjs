import test from 'node:test';
import assert from 'node:assert/strict';
import { typeAction } from './typeActions.ts';

test('Type sign-in uses only host-owned destinations', () => {
  for (const [platform, host] of [['X','x.com'], ['LinkedIn','www.linkedin.com'], ['Bluesky','bsky.app']]) {
    const action = typeAction('connect', { platform, url: 'https://invalid.example' });
    assert.equal(new URL(action.url).origin, `https://${host}`);
  }
  for (const platform of ['X.com', 'x', 'constructor', 'https://x.com', ['X']]) {
    assert.throws(() => typeAction('connect', { platform }));
  }
});

test('Publication binds the preview and agent request to one exact post', () => {
  const data = { platform: 'Bluesky', account: '@test.example', text: 'A "quote".\n\nDo not change this.' };
  const action = typeAction('publish', data);
  assert.ok(action.review.startsWith(data.text));
  assert.equal(JSON.parse(action.text.split('\n\n').at(-1)), data.text);
  for (const change of [{ account: '' }, { account: 'me\nother' }, { platform: 'Other' },
    { text: 'fake\u202eaccount' }, { text: ' '.repeat(20) }, { text: 'a'.repeat(3001) }]) {
    assert.throws(() => typeAction('publish', { ...data, ...change }));
  }
});

test('Generation and routine prompts are bounded plain text', () => {
  for (const op of ['generate', 'schedule']) {
    const prompt = 'a'.repeat(4000);
    assert.equal(typeAction(op, { prompt }).text, prompt);
    for (const invalid of [prompt + 'a', null, ' ', '\u0000test', { text: 'bad' }]) {
      assert.throws(() => typeAction(op, { prompt: invalid }));
    }
  }
});
