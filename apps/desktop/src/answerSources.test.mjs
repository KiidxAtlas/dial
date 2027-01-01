import test from 'node:test';
import assert from 'node:assert/strict';
import { answerEvidence, answerSources, citedClaim, citedSource } from './answerSources.ts';

test('inline evidence only uses earlier web searches in this turn and keeps the nearest matching passage', () => {
  const request = { kind: 'user' }, answer = { kind: 'assistant' };
  const search = (snippet, url = 'https://EXAMPLE.org/path#section') => ({
    kind: 'tool', activity: 'webSearch', target: 'guide', state: 'succeeded',
    search: { provider: 'exa', results: [{ url, title: 'Guide', snippet }] },
  });
  const entries = [request, search('other turn', 'https://other.org'), answer, request, answer,
    search('older'), search('[2026-02-15] Newer'), answer, search('later')];
  assert.equal(answerSources(answerEvidence(entries, 4)), undefined);
  const sources = answerSources(answerEvidence(entries, 7));
  assert.deepEqual([...sources.keys()], ['https://example.org/path#section']);
  assert.equal(sources.get('https://example.org/path#section').snippet, '[2026-02-15] Newer');
});

test('section links prefer exact results and fall back only to the same page', () => {
  const page = 'https://example.org/doc';
  const sources = new Map([[page, 'page'], [page + '#one', 'first']]);
  assert.equal(citedSource(sources, page + '#one'), 'first');
  assert.equal(citedSource(sources, page + '#two'), 'page');
  assert.equal(citedSource(sources, page + '?v=2#one'), undefined);
  sources.delete(page);
  assert.equal(citedSource(sources, page + '#two'), undefined);
});

test('claim checks isolate nearby answer text, not unrelated sentences or standalone sources', () => {
  for (const [before, link, after, expected] of [
    ['Unrelated. In v2, ', 'options', ' are required. More here.', 'In v2, options are required.'],
    ['Unrelated. Options are required. ', '1', '.', 'Options are required.'],
    ['', 'Guide', '', ''],
    ['a'.repeat(610), 'Guide', '.', ''],
  ]) assert.equal(citedClaim(before, link, after), expected);
});
