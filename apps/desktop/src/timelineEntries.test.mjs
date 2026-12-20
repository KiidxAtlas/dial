import assert from 'node:assert/strict';
import test from 'node:test';
import { earlierCopies, lastAnswerIndex, reportedAnswer, timelineEntries } from './timelineEntries.ts';
import { timelineFinder, findOccurrences } from './chatFind.ts';

const reply = (text, streaming = true) => ({ kind: 'assistant', text, reasoning: '', streaming, abandoned: false });

test('last-answer actions never migrate to a prior attempt, note or prompt', () => {
  const user = { kind: 'user' }, answer = reply('Done', false);
  const entries = [user, answer, user, reply('Working', false)];
  for (const end of [user, { kind: 'error' }, reply('Partial'), { ...answer, abandoned: true }]) {
    assert.equal(lastAnswerIndex({ entries: [...entries, end], turnRunning: false }), -1);
  }
  entries.push(answer, { kind: 'notice' });
  assert.equal(lastAnswerIndex({ entries, turnRunning: true }), -1);
  assert.equal(lastAnswerIndex({ entries, turnRunning: false }), 4);
});

test('only fold matching completed copies; preserve the report, check and distinct versions', () => {
  const answer = reply('First paragraph.\n\nSecond.', false);
  const warning = 'Incomplete: Current edits still lack passing evidence for: test.';
  const report = reply(`${warning}\n\n${answer.text}`, false);
  const check = { kind: 'tool', check: true };
  assert.deepEqual(reportedAnswer(report.text), { warning, body: answer.text });
  assert.deepEqual([...earlierCopies([answer, check, report])], [0]);
  assert.deepEqual([...earlierCopies([answer, answer])], [0]);
  for (const change of [{ streaming: true }, { voiceState: 'spoken' }, { abandoned: true }, { text: 'First paragraph.' }]) {
    assert.equal(earlierCopies([{ ...answer, ...change }, report]).size, 0);
  }
  for (const boundary of [{ kind: 'user' }, { kind: 'notice', noticeKind: 'steer' }, { kind: 'tool', check: false }]) {
    assert.equal(earlierCopies([answer, boundary, report]).size, 0);
  }
});

test('streaming find retains history hits without reading old text again and invalidates on edits', () => {
  let reads = 0;
  const prompt = { kind: 'user', get text() { reads++; return 'İ [x]'; } };
  const find = timelineFinder();
  let previous;
  function update(entries, query = '[x]') {
    previous = timelineEntries(entries, previous);
    const hits = find(previous.rows, previous.tail, query);
    return Array.from({ length: hits.length }, (_, i) => hits.get(i));
  }
  const initial = update([prompt, reply('[x')]);
  const before = reads;
  const more = update([prompt, reply('[x] [X]')]);
  assert.equal(reads, before);
  assert.equal(more[0], initial[0]);
  assert.deepEqual(more.map(m => [m.entry, m.start]), [[0, 2], [1, 0], [1, 4]]);
  const edit = [{ kind: 'user', text: 'other' }, reply('[x]')];
  for (const [rows, query] of [[edit, '[x]'], [edit, 'other'], [edit.slice(0, 1), '[x]'], [[], 'other']]) {
    assert.deepEqual(update(rows, query), findOccurrences(rows, query));
  }
});

test('live hints are hidden on deltas and completion restores voice deduplication', () => {
  const queued = { kind: 'notice', message: 'Hello', speechQueued: true };
  const start = timelineEntries([queued, reply('Hello')]);
  const delta = timelineEntries([queued, reply('[[live-point:3,4]]\nHello!')], start);
  assert.equal(delta.tail.text, 'Hello!');
  const done = timelineEntries([queued, reply('Hello', false)], delta);
  assert.equal(done.rows[0].voiceState, 'queued');
  assert.equal(done.tail.noticeKind, 'voice_duplicate');
});
