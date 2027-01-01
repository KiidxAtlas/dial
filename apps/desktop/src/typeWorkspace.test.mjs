import assert from 'node:assert/strict';
import test from 'node:test';
import { compareSource, parseTemplate, refreshRequest, shareTemplate, starters, webBaseline, webChanges, webLayout, webOrigin, webReceipt, webRequest } from './typeWorkspace.ts';
import { changedManifest, reviewHints, webFollowUp, webReview } from './typeWorkspace.ts';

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

test('web refresh compares captured evidence in this workspace, preserving edits and missing links', () => {
  const original = { url: 'https://example.org/', title: 'One', snippet: 'old excerpt' };
  const item = { fields: { title: 'My edits', notes: 'mine' }, source: { workspace: '/a', text: webOrigin('test', original) } };
  const full = { def: webLayout, items: [item] };
  assert.equal(webBaseline(full, '/b'), undefined);
  const { originals } = webBaseline(full, '/a');
  const changed = { ...original, snippet: 'new excerpt' };
  const added = { ...original, url: 'https://example.org/new' };
  assert.deepEqual(webChanges(originals, [added]), [{ row: added, before: undefined }]);
  assert.deepEqual(webChanges(originals, [{ ...original, provider: 'other', snippet: ' old  excerpt ' }]), []);
  assert.deepEqual(webChanges(originals, [changed, changed, { ...added, url: 'data:bad' }]), [{ row: changed, before: original }]);
  assert.equal(item.fields.notes, 'mine');
});

test('refresh ignores attribution and typography but retains changed claims and URL parameters', () => {
  const original = { url: 'https://example.org/?v=2&utm_source=mail', title: '“Beta”', snippet: 'Cost: $50…' };
  const items = [original, { ...original, query: 'other', snippet: 'Other excerpt' }]
    .map(row => ({ source: { workspace: '/work', text: webOrigin('pricing', row) } }));
  const { originals } = webBaseline({ def: webLayout, items }, '/work', 'pricing');
  const row = { url: 'https://example.org/?v=2&fbclid=abc', title: '"Beta"', snippet: 'Cost: $50...' };
  for (const snippet of [row.snippet, '', undefined]) assert.deepEqual(webChanges(originals, [{ ...row, snippet }]), []);
  const changed = { ...row, snippet: 'Cost: $5...' };
  const added = { ...row, url: 'https://example.org/?v=3' };
  assert.deepEqual(webChanges(originals, [changed, added]), [{ row: changed, before: original }, { row: added, before: undefined }]);
});

test('grouped research refreshes individual original queries, never the collection name', () => {
  const items = ['one', 'two', 'one'].map((query, i) => ({ source: { workspace: '/a',
    text: webOrigin('one · two', { query, title: 'Guide', url: `https://example.org/${i}` }) } }));
  assert.deepEqual(webBaseline({ def: webLayout, items }, '/a').queries, ['one', 'two']);
});

test('review keeps cited claims and latest captured source separate from edits and other projects', () => {
  const row = { title: 'Doc', snippet: 'Original', url: 'https://example.org', claims: ['Not verified'], locked: 'util 1.2.3 · npm' };
  const source = { workspace: '/a', text: webOrigin('docs', row) };
  const item = { source, created: 2, fields: { snippet: 'Changed', decision: 'Reject', notes: 'Private' } };
  const full = { def: webLayout, items: [item, { source, created: 1 }, { ...item, created: 3, source: { ...source, workspace: '/b' } }] };
  const result = webBaseline(full, '/a');
  assert.equal(result.editable, true);
  assert.deepEqual(result.sources, [{ item, row }]);
  assert.equal(webReview(item).decision, 'Reject');
  const followUp = webFollowUp('Why?', result.sources[0].row);
  assert.match(followUp, /Why\?/);
  assert.match(followUp, /Original/);
  assert.doesNotMatch(followUp, /Private|Changed|Not verified|1\.2\.3/);
  const legacy = webBaseline({ ...full, def: { fields: webLayout.fields.slice(0, 6) } }, '/a');
  assert.equal(legacy.editable, false);
  assert.deepEqual(legacy.originals, result.originals);
});

test('verification age and applicability use the explicit review, not the date saved', () => {
  const now = Date.parse('2026-01-31');
  for (const [fields, version, hints] of [
    [{ saved: '2026-01-31' }, '', ['No verification date']],
    [{ verified: '2026-01-02' }, '1.2.3', []],
    [{ verified: '2026-01-01' }, '2.0.0', ['Verified 30+ days ago', 'Version differs']],
    [{ verified: '2026-01-02', applies: '2.0.0' }, '2.0.0', []],
    [{ verified: '2026-02-01' }, '', ['No verification date']],
  ]) assert.deepEqual(reviewHints({ fields }, version, now, 'util 1.2.3 · npm'), hints);
  for (const path of ['Cargo.lock', 'web/package.json', 'app\\uv.lock', 'go.mod']) assert.ok(changedManifest(path));
  for (const path of ['notCargo.lock', 'package.json.md', 'README']) assert.ok(!changedManifest(path));
});

test('web review requires an unambiguous matching result from the latest refresh', () => {
  const user = { kind: 'user', text: webRequest('topic') };
  const tool = { kind: 'tool', key: 'first', activity: 'webSearch', state: 'succeeded', target: 'topic', search: { results: [{ title: 'Guide', url: 'https://example.org' }] } };
  assert.equal(webReceipt([user, tool], 'topic').key, 'first');
  for (const entries of [[user, tool, user], [user, tool, tool], [user, { ...tool, state: 'failed' }], [user, { ...tool, input: { caption: 'arguments', text: '{"query":"other"}' } }]]) {
    assert.equal(webReceipt(entries, 'topic'), null);
  }
  assert.equal(webReceipt([user, tool, { kind: 'user', text: 'other' }], 'topic'), undefined);
});
