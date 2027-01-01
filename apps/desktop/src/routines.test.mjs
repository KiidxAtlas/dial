import test from 'node:test';
import assert from 'node:assert/strict';
import { daysLabel, lastRunLabel, nextLabel, normalizeDays, proposeTypeRoutine, replaceRequest, routineTitle, takeTypeRoutine, timeLabel, upcoming, whenLabel } from './routines.ts';
import { ui } from './ui.ts';
import { nextTick } from 'vue';
import { followModes, proposeWebRoutine } from './routines.ts';

test('following a question drafts a bounded search without silently changing project', t => {
  t.after(() => { ui.settingsOpen = false; ui.settingsTab = ''; });
  assert.equal(proposeWebRoutine([], '/work'), false);
  assert.equal(proposeWebRoutine(['release'], '/work'), true);
  assert.equal(proposeWebRoutine(['other'], '/work'), false);
  const draft = takeTypeRoutine('/work', true);
  assert.match(draft.prompt, /release/);
  assert.ok(draft.prompt.startsWith('[Dial Research: Follow]'));
  assert.match(draft.prompt, /at most one fresh public web_search/);
  assert.equal(draft.typeId, '');
  assert.equal(takeTypeRoutine('/work', true), null);
});

test('a Follow draft snapshots bounded, query-specific public evidence without other fields', t => {
  t.after(() => { ui.settingsOpen = false; ui.settingsTab = ''; });
  const rows = [
    { query: 'other', url: 'https://example.org/other', title: 'omit' },
    { url: 'http://127.0.0.1/', title: 'omit' },
    ...Array.from({ length: 6 }, (_, i) => ({ query: 'release', title: `v${i}`, notes: 'omit',
      url: `https://example.org/${i}?omit#omit`, snippet: 'Released\nhttps://localhost/omit ' + 'x'.repeat(500) })),
  ];
  assert.equal(proposeWebRoutine(['release'], '/work', rows, 'news'), true);
  rows[2].title = 'omit';
  const { typeId, prompt } = takeTypeRoutine('/work', true);
  assert.equal(typeId, 'news');
  assert.doesNotMatch(prompt, /omit|v5|x{321}/);
  assert.match(prompt, /v0/);
  assert.equal(prompt.match(/Released/g).length, 5);
});

test('each monitoring focus keeps its own prompt and the same bounded evidence', t => {
  t.after(() => { ui.settingsOpen = false; ui.settingsTab = ''; });
  const rows = [{ title: 'Guide', url: 'https://example.org', claims: ['private'], locked: 'private' }];
  const prompts = new Set();
  for (const mode of followModes) {
    assert.equal(proposeWebRoutine(['guide'], '/work', rows, 'news', mode), true);
    const { prompt } = takeTypeRoutine('/work', true);
    assert.match(prompt, /Guide/);
    assert.doesNotMatch(prompt, /private/);
    prompts.add(prompt);
    ui.settingsOpen = false;
  }
  assert.equal(prompts.size, followModes.length);
});

test('Type proposals open one project-bound draft and cannot replace an open editor', async t => {
  const reset = () => { ui.settingsOpen = false; ui.settingsTab = ''; };
  t.after(reset);
  const propose = () => proposeTypeRoutine('social', ' Draft a post ', '/work');
  assert.equal(proposeTypeRoutine('social', ' ', '/work'), false);
  assert.equal(ui.settingsOpen, false);
  assert.equal(propose(), true);
  assert.equal(ui.settingsOpen, true);
  assert.equal(ui.settingsTab, 'routines');
  await nextTick(); // Settings can mount later, after its lazy import.
  assert.equal(proposeTypeRoutine('other', 'Different prompt', '/work'), false);
  assert.equal(takeTypeRoutine('/work', true)?.prompt, 'Type social: Draft a post');
  assert.equal(takeTypeRoutine('/work', true), null);
  for (const [root, live] of [['/other', true], ['/work', false]]) {
    reset();
    assert.equal(propose(), true);
    assert.equal(takeTypeRoutine(root, live), null);
    assert.equal(takeTypeRoutine('/work', true), null);
  }
  reset();
  assert.equal(propose(), true);
  ui.settingsOpen = false;
  ui.settingsOpen = true;
  assert.equal(takeTypeRoutine('/work', true), null);
  reset();
  assert.equal(propose(), true);
  ui.settingsTab = 'general';
  ui.settingsTab = 'routines';
  assert.equal(takeTypeRoutine('/work', true), null);
});

test('days are worded the way people say them', () => {
  for (const [days, label] of [
    [[], 'Every day'],
    [['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'], 'Every day'],
    [['fri', 'mon', 'tue', 'wed', 'thu'], 'Weekdays'],
    [['sun', 'sat'], 'Weekends'],
    [['wed', 'mon'], 'Mon, Wed'],
    [['mon', 'tue', 'wed', 'thu'], 'Mon, Tue, Wed, Thu'],
  ]) assert.equal(daysLabel(days), label, JSON.stringify(days));
  assert.deepEqual(normalizeDays(['sun', 'mon', 'bogus']), ['mon', 'sun']);
});

test('saved schedules get one readable line', () => {
  assert.equal(timeLabel('08:00', 'en-US'), '8:00 AM');
  assert.equal(timeLabel('18:30', 'en-US'), '6:30 PM');
  assert.equal(whenLabel({ id: 'a', prompt: 'p', at: ['08:00'], days: ['mon', 'tue', 'wed', 'thu', 'fri'] }, 'en-US'), 'Weekdays at 8:00 AM');
  assert.equal(whenLabel({ id: 'a', prompt: 'p', every_secs: 3600 }), 'Every hour');
  assert.equal(whenLabel({ id: 'a', prompt: 'p', every_secs: 7200 }), 'Every 2 hours');
  assert.equal(whenLabel({ id: 'a', prompt: 'p', every_secs: 45 }), 'Every 45 seconds');
  assert.equal(whenLabel({ id: 'a', prompt: 'p', watch: ['*.md'] }), 'When *.md change');
});

test('the preview lists the next local run times, skipping excluded days', () => {
  // Thursday 2026-12-17 09:00 local: today's 08:00 has passed, Saturday and Sunday are skipped.
  const from = new Date(2026, 11, 17, 9, 0);
  const runs = upcoming(['08:00'], ['mon', 'tue', 'wed', 'thu', 'fri'], from);
  assert.deepEqual(runs.map(d => [d.getDate(), d.getHours()]), [[18, 8], [21, 8], [22, 8]]);
  // Two times a day: today's later one comes first.
  assert.deepEqual(upcoming(['08:00', '18:00'], [], from, 2).map(d => [d.getDate(), d.getHours()]), [[17, 18], [18, 8]]);
  assert.deepEqual(upcoming([], [], from), []);
});

test('next and last run labels', () => {
  const now = Date.UTC(2026, 11, 17, 12);
  const secs = now / 1000;
  assert.equal(nextLabel(null, now), '');
  assert.equal(nextLabel(secs - 60, now), 'due now');
  assert.equal(nextLabel(secs + 300, now), 'in 5m');
  assert.equal(nextLabel(secs + 3 * 3600, now), 'in 3h');
  assert.equal(lastRunLabel(null, now), 'Never run');
  assert.equal(lastRunLabel(secs - 20, now), 'Ran just now');
  assert.equal(lastRunLabel(secs - 7200, now), 'Ran 2h ago');
  assert.equal(lastRunLabel(secs - 3 * 86400, now), 'Ran 3d ago');
});

test('titles come from the first sentence', () => {
  assert.equal(routineTitle('Read my email. Then the news.'), 'Read my email.');
  assert.ok(routineTitle('x'.repeat(100)).endsWith('…'));
});

test('pausing or editing a routine keeps every trigger and permission it does not change', () => {
  const clock = { id: 'brief', prompt: 'Brief me', at: ['08:00', '18:00'], days: ['mon'], allow: ['bash'], approval: 'readonly' };
  assert.deepEqual(replaceRequest(clock, { paused: true }),
    { id: 'brief', prompt: 'Brief me', at: ['08:00', '18:00'], days: ['mon'], allow: ['bash'], paused: true, replace: true, confirm: true });
  // Resuming drops `paused`; clearing days means every day.
  assert.deepEqual(replaceRequest({ ...clock, paused: true }, { paused: false, days: [], prompt: 'New', approve_all: true }),
    { id: 'brief', prompt: 'New', at: ['08:00', '18:00'], allow: ['bash'], approve_all: true, replace: true, confirm: true });
  // Interval and watch schedules made elsewhere keep their triggers and full approval.
  assert.deepEqual(replaceRequest({ id: 'w', prompt: 'p', every_secs: 3600, watch: ['*.rs'], approval: 'auto' }, { paused: true }),
    { id: 'w', prompt: 'p', every: '3600', watch: ['*.rs'], approve_all: true, paused: true, replace: true, confirm: true });
});
