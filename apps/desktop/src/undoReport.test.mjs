import test from 'node:test';
import assert from 'node:assert/strict';
import { conversationRewound, undoFollowUp, undoPreviewText, undoStatus, undoText } from './undoReport.ts';

// Replies as the engine sends them: the current wire form with `outcome`, and the older form without it.
const files = (restored = [], warnings = [], unrestorable = []) => ({ restored, removed: [], warnings, unrestorable });

test('an explicit outcome from the engine is what the desktop shows', () => {
  assert.equal(undoStatus({ outcome: 'complete', dropped: 2, files: null }), 'complete');
  assert.equal(undoStatus({ outcome: 'partial', dropped: null, files: files(['a'], ['b failed']) }), 'partial');
  assert.equal(undoStatus({ outcome: 'no_change', dropped: 1, files: null }), 'no_change');
});

test('an older engine reply without outcome is read from its fields, counts as lists or numbers', () => {
  const cases = [
    ['no turn rewound, nothing restored', { dropped: 0, files: null }, 'no_change'],
    ['a warning and the conversation kept', { dropped: null, files: files(['a'], ['b failed']) }, 'partial'],
    ['a rewind failure after files', { dropped: null, rewind_error: 'disk', files: files(['a']) }, 'partial'],
    ['a cleanup failure after a rewind', { dropped: 1, cleanup_error: 'gone', files: null }, 'partial'],
    ['an oversized file kept', { dropped: 1, files: files(['a'], [], ['big.bin']) }, 'partial'],
    ['a plain rewind', { dropped: 2, files: null }, 'complete'],
    ['files restored and rewound', { dropped: 1, files: files(['a', 'b']) }, 'complete'],
    ['numeric counts, complete', { dropped: 2, files: { restored: 1, removed: 0 } }, 'complete'],
    ['numeric counts, warning kept', { dropped: null, files: { restored: 1, removed: 0, warnings: 1, unrestorable: 0 } }, 'partial'],
  ];
  for (const [name, reply, status] of cases) assert.equal(undoStatus(reply), status, name);
});

test('dropped counts messages: any dropped means the conversation was rewound, and it is never a turn count', () => {
  assert.equal(conversationRewound({ dropped: 5 }), true);
  assert.equal(conversationRewound({ dropped: 0 }), false);
  assert.equal(conversationRewound({ dropped: null }), false);
  // A complete undo of two turns that dropped 5 messages reports turns.
  assert.equal(undoText({ outcome: 'complete', turns: 2, dropped: 5, files: null }), 'Undid 2 turns.');
});

test('the panel text states whether the conversation was rewound or kept, and never hides warnings', () => {
  assert.equal(undoText({ outcome: 'no_change', turns: 1, dropped: 0, files: null }), 'Nothing to undo.');
  assert.equal(
    undoText({ outcome: 'no_change', turns: 1, dropped: null, files: files([], ['b failed']) }),
    'Undo changed nothing; the chat was kept.\nb failed',
  );
  assert.equal(
    undoText({ outcome: 'partial', turns: 1, dropped: null, files: files(['a'], ['b failed']) }),
    'Undo did not finish. The chat was kept.\nRestored 1 file.\nb failed',
  );
  assert.equal(
    undoText({ outcome: 'partial', turns: 1, dropped: 1, cleanup_error: 'gone', files: null, note: 'Summary kept.' }),
    'Undo did not finish. The chat was rewound.\ngone\nSummary kept.',
  );
});

test('the confirmation names the files an undo would change', () => {
  const preview = (over) => ({ messages: 2, files: { restored: [], removed: [], unrestorable: [], edited_since: [], ...over } });
  assert.equal(
    undoPreviewText(preview({ restored: ['a', 'b'], removed: ['c'], edited_since: ['a'] })),
    'Removes 2 messages from the chat.\nRestores: a, b\nDeletes: c\nDiscards later edits to: a',
  );
  assert.equal(undoPreviewText({ ...preview({ restored: ['1', '2', '3', '4', '5', '6,7', '8\nDeletes: 9'] }), prompt: 'Fix login' }),
    'Removes 2 messages from the chat.\nStarting with: "Fix login"\nRestores: 1, 2, 3, 4, 5, "6,7", "8\\nDeletes: 9"');
  assert.equal(undoPreviewText({ messages: 1, files: null }), 'Removes 1 message from the chat.\nNo files change.');
});

// Edit and regenerate act on the undo's result: a partial undo that kept the conversation must change
// nothing in the draft, and only a complete undo may send the prompt again.
test('follow-up after an undo: edit restores only a rewound conversation, regenerate resends only a complete undo', () => {
  const cases = [
    ['complete rewind', { outcome: 'complete', dropped: 1, files: files(['a']) }, { restore: true, resend: true }],
    ['partial, conversation kept', { outcome: 'partial', dropped: null, files: files(['a'], ['b failed']) }, { restore: false, resend: false }],
    ['partial, rewound then cleanup failed', { outcome: 'partial', dropped: 1, cleanup_error: 'gone', files: null }, { restore: true, resend: false }],
    ['nothing changed', { outcome: 'no_change', dropped: 0, files: null }, { restore: false, resend: false }],
    ['older engine, numeric partial kept', { dropped: null, files: { restored: 1, removed: 0, warnings: 1, unrestorable: 0 } }, { restore: false, resend: false }],
  ];
  for (const [name, reply, expected] of cases) assert.deepEqual(undoFollowUp(reply), expected, name);
});
