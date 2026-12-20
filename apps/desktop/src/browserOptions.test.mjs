import test from 'node:test';
import assert from 'node:assert/strict';
import { captureTabs, readSavedTabs, TAB_LIMIT, HISTORY_LIMIT, isSearchTemplate, pushHistory, searchTemplate } from './browserOptions.ts';

test('search templates need http(s) and %s, like the backend', () => {
  for (const [template, ok] of [
    ['https://kagi.com/search?q=%s', true],
    ['http://localhost:8888/?q=%s', true],
    ['https://example.com/?q=', false],
    ['javascript:%s', false],
    ['not a url %s', false],
  ]) assert.equal(isSearchTemplate(template), ok, template);
  assert.equal(searchTemplate({ engine: 'duckduckgo', custom: '' }), null);
  assert.equal(searchTemplate({ engine: 'google', custom: '' }), 'https://www.google.com/search?q=%s');
  assert.equal(searchTemplate({ engine: 'custom', custom: ' https://s.example/?q=%s ' }), 'https://s.example/?q=%s');
  assert.equal(searchTemplate({ engine: 'custom', custom: 'bad' }), null);
});

test('history keeps recent pages newest first, once each, capped', () => {
  let list = pushHistory([], 'about:blank', '');
  assert.deepEqual(list, []);
  list = pushHistory(list, 'https://a/', 'A');
  list = pushHistory(list, 'https://b/', '');
  list = pushHistory(list, 'https://a/', '');
  assert.deepEqual(list, [{ url: 'https://a/', title: 'A' }, { url: 'https://b/', title: '' }]);
  for (let i = 0; i < HISTORY_LIMIT + 5; i++) list = pushHistory(list, `https://p${i}/`, '');
  assert.equal(list.length, HISTORY_LIMIT);
  assert.equal(list[0].url, `https://p${HISTORY_LIMIT + 4}/`);
});

test('saved tabs omit sensitive addresses and titles, retain order and select by position, not native id', () => {
  const urls = ['https://example.test/', 'http://localhost:3000/docs', 'https://example.test/'];
  const omitted = ['about:blank', 'file:///tmp/index.html', 'javascript:alert(1)', 'https://me:pw@example.test/',
    'https://example.test/?search=private', 'https://example.test/#fragment', 'http://127.0.0.1:8070/token/file.html',
    'http://127.1:8070/token/file.html', 'https://example.test/' + 'a'.repeat(2048), null];
  const tabs = [...omitted, ...urls].map((url, i) => ({ id: 42 + i, url, title: 'private' }));
  const snapshot = captureTabs({ tabs, activeTab: tabs.at(-1).id });
  assert.deepEqual(snapshot, { urls, selected: 2 });
  assert.deepEqual(readSavedTabs(snapshot), snapshot);
  assert.deepEqual(captureTabs({ tabs, activeTab: 42 }), { urls, selected: 0 });
  for (const bad of omitted) assert.equal(readSavedTabs({ urls: [...urls, bad], selected: 0 }), null, String(bad));
  for (const selected of [null, -1, 0.5, 3]) assert.equal(readSavedTabs({ urls, selected }), null);
  assert.equal(readSavedTabs({ urls: Array(TAB_LIMIT + 1).fill(urls[0]), selected: 0 }), null);
});
