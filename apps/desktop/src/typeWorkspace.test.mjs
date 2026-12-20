import assert from 'node:assert/strict';
import test from 'node:test';
import { compareSource, parseTemplate, refreshRequest, shareTemplate, starters } from './typeWorkspace.ts';

test('built-in templates round-trip without content, app code, private data or overlong fields', () => {
  for (const starter of Object.values(starters)) {
    const raw = shareTemplate({ ...starter, name: 'secret', sessions: { secret: 'secret' }, html: 'secret', items: ['secret'] });
    assert.ok(!raw.includes('secret'));
    assert.deepEqual(parseTemplate(raw), starter);
  }
  const good = JSON.parse(shareTemplate(starters.Research));
  for (const patch of [{ html: '<script>' }, { version: 2 }, { layout: 'custom' }, { fields: [] },
    { fields: [...good.fields, good.fields[0]] }, ...[{ key: '__proto__' }, { kind: 'code' }, { label: '雪'.repeat(21) }].map(p => ({ fields: [{ ...good.fields[0], ...p }] }))]) {
    assert.throws(() => parseTemplate(JSON.stringify({ ...good, ...patch })));
  }
});

test('a refresh is a single explicit source without credentials or search tokens', () => {
  assert.match(refreshRequest('https://example.org/info'), /once .*https:\/\/example.org\/info\n/);
  for (const input of ['http://example.org', 'https://a:b@example.org', 'file:///local', 'https://example.org/?token=a', 'https://example.org/#secret']) assert.throws(() => refreshRequest(input));
});

test('source comparison detects cutoff and URL prefix near miss, never counts original metadata', () => {
  const text = '# Title\nhttps://a.org/1\n## Results\nThose are the results';
  assert.deepEqual(compareSource(text, [{ source: { text }, fields: { tags: ['Title'], url: 'https://a.org/10' } }]),
    { verbatim: false, missing: ['Results','https://a.org/1'], total: 3 });
  assert.equal(compareSource(text, [{ fields: { notes: text.slice(0,-14) } }]).verbatim, false);
  assert.deepEqual(compareSource(text, [{ fields: { notes: text } }]), { verbatim: true, missing: [], total: 3 });
});
