import assert from "node:assert/strict";
import test from "node:test";
import { checksLabel, turnSummary } from "./toolFolds.ts";
import { keepReviews, turnFilesLabel, turnReviews, verificationSummary } from "./turnReview.ts";

const tool = (key, extra = {}) =>
  ({ kind: "tool", key, label: "Edit", target: key, state: "succeeded", check: false, changedPaths: [], images: [], output: null, ...extra });
const user = { kind: "user", text: "go", images: 0 };
const answer = { kind: "assistant", text: "done", reasoning: "", streaming: false, abandoned: false };
const edit = (key, path, text) => tool(key, { changedPaths: [path], output: { caption: "result", text } });
const check = (key, state) => tool(key, { label: "Run", check: true, state });

test('turn-end proof takes priority over a successful tool receipt', () => {
  const entries = [user, check('test', 'succeeded'), answer];
  for (const [summary, outcome, incomplete, tone, label] of [
    [{}, 'completed', null, 'plain', 'No checks recorded'],
    [{ checks_passed: 1 }, 'completed', null, 'passed', '1 passed'],
    [{ checks_passed: 1 }, 'incomplete', null, 'partial', 'Turn incomplete · 1 passed'],
    [{ checks_passed: 1 }, 'completed', 'snapshot unavailable', 'partial', '1 passed'],
    [{ checks_passed: 1, checks_stale: 2, checks_not_run: 1 }, 'completed', null, 'partial', '2 stale · 1 not run · 1 passed'],
    [{ checks_passed: 1, checks_failed: 1, pre_existing_failures: 1 }, 'completed', null, 'partial', '1 pre-existing failure · 1 passed'],
    [{ checks_passed: 3, checks_reused: 2 }, 'completed', null, 'passed', '1 passed · 2 reused'],
    [{ checks_passed: 2, checks_reused: 2 }, 'completed', null, 'plain', '2 reused'],
    [{ checks_unknown: 1 }, 'completed', null, 'partial', '1 unknown'],
    [{ checks_failed: 3, regressions: 1, pre_existing_failures: 1 }, 'completed', null, 'failed', '1 regression · 1 failed · 1 pre-existing failure'],
  ]) {
    const changeset = { outcome, summary: { checks_failed: 0, regressions: 0, pre_existing_failures: 0, ...summary } };
    const [review] = turnReviews(entries, false, { 0: { paths: [], incomplete, changeset } }).get(2);
    assert.deepEqual(verificationSummary(review, turnSummary(review)), { tone, label });
  }
  // Changed files with no check say so, with or without a turn-end record.
  const edited = [user, edit('a', '/p/a.rs', 'a.rs (+3)'), answer];
  const summary = { checks_failed: 0, regressions: 0, pre_existing_failures: 0 };
  for (const receipts of [{}, { 0: { paths: ['/p/a.rs'], incomplete: null, changeset: { outcome: 'completed', summary } } }]) {
    const [review] = turnReviews(edited, false, receipts).get(2);
    assert.deepEqual(verificationSummary(review, turnSummary(review)), { tone: 'plain', label: 'Not tested' });
  }
  // An older receipt with no recorded result is not a pass.
  const [legacy] = turnReviews(entries, false).get(2);
  assert.deepEqual(verificationSummary(legacy, turnSummary(legacy)), { tone: 'partial', label: 'Tool results only · 1 check, result unknown' });
  const recorded = [user, { ...check('test', 'succeeded'), outcome: 'checkPassed' }, answer];
  const [receipt] = turnReviews(recorded, false).get(2);
  assert.deepEqual(verificationSummary(receipt, turnSummary(receipt)), { tone: 'plain', label: 'Tool results only · 1 check passed' });
});

test("a finished turn is reviewed at its last entry; a running one and a plain answer are not", () => {
  const entries = [user, answer, user, edit("a", "/p/a.rs", "a.rs (+3)"), answer, user, check("c", "running")];
  assert.deepEqual([...turnReviews(entries, true).keys()], [4]);
  assert.deepEqual([...turnReviews(entries, false).keys()], [4, 6]);
});

test("the summary adds up each file's reported lines once per call and counts checks by outcome", () => {
  const entries = [
    user,
    edit("a", "/p/a.rs", "Created a.rs (+86)"),
    edit("b", "/p/b.rs", "b.rs (+4 -1)"),
    check("c1", "failed"),
    edit("a2", "/p/a.rs", "a.rs (+9)"),
    { ...check("c2", "succeeded"), outcome: "checkPassed" },
    check("c4", "succeeded"),
    check("c3", "unknown"),
    answer,
  ];
  const [review] = turnReviews(entries, false).get(8);
  const summary = turnSummary(review);
  assert.deepEqual(summary.files, [
    { path: "/p/a.rs", added: 95, removed: 0 },
    { path: "/p/b.rs", added: 4, removed: 1 },
  ]);
  assert.deepEqual([summary.added, summary.removed], [99, 1]);
  assert.deepEqual([summary.passed, summary.failed, summary.unknown], [1, 1, 2]);
  assert.equal(checksLabel(summary), "4 checks: 1 failed, 1 passed, 2 unknown");
});

test("the turn summary does not count a recovered failure or a tool error as a failed check", () => {
  const attempt = (key, state, outcome, retryKey) => ({ ...check(key, state), outcome, retryKey });
  const entries = [user,
    attempt("red", "failed", "checkFailed", "unit"),
    attempt("tool", "failed", "toolError"),
    attempt("green", "succeeded", "checkPassed", "unit"),
    answer,
  ];
  const [review] = turnReviews(entries, false).get(4);
  assert.equal(checksLabel(turnSummary(review)), "2 checks: 1 passed, 1 unknown");
});

test("one call that changed two files counts each file once, and unreported lines stay unknown", () => {
  const entries = [user, tool("m", { changedPaths: ["/p/a.rs", "/p/b.rs"], output: { caption: "result", text: "moved (+2)" } }), answer];
  const [review] = turnReviews(entries, false).get(2);
  const summary = turnSummary(review);
  assert.deepEqual(summary.files.map((f) => f.path), ["/p/a.rs", "/p/b.rs"]);
  assert.deepEqual([summary.added, summary.removed], [null, null]);
  assert.equal(checksLabel(summary), "No checks run");
  assert.equal(checksLabel({ passed: 1, failed: 0, unknown: 0 }), "1 check passed");
});

test("a later turn keeps the earlier turns' reviews; a changed receipt replaces its own", () => {
  const first = edit("a", "/p/a.rs", "a.rs (+3)"), second = check("c", "running");
  const before = turnReviews([user, first, answer, user, second, answer], false);
  assert.equal(keepReviews(undefined, before), before);
  const later = keepReviews(before, turnReviews([user, first, answer, user, second, answer, user, answer], false));
  assert.equal(later.get(2), before.get(2));
  assert.equal(later.get(5), before.get(5));
  const passed = { ...second, state: "succeeded" };
  const changed = keepReviews(before, turnReviews([user, first, answer, user, passed, answer], false));
  assert.equal(changed.get(2), before.get(2));
  assert.notEqual(changed.get(5), before.get(5));
  assert.equal(changed.get(5)[0].checks[0].tool, passed);
});

test("a changed non-edit tool receipt refreshes only its own turn summary", () => {
  const read = tool('read', { label: 'Read', target: 'input.txt' });
  const entries = [user, edit('a', 'a.txt', 'a.txt (+1)'), answer, user, read, check('b', 'succeeded'), answer];
  const before = turnReviews(entries, false);
  const updated = { ...read, output: { caption: 'result', text: 'contents' } };
  entries[4] = updated;
  const after = keepReviews(before, turnReviews(entries, false));
  assert.equal(after.get(2), before.get(2));
  assert.deepEqual(after.get(6)[0].calls.map(call => call.tool), [updated, entries[5]]);
});

test("settled filesystem receipts include shell-only changes and exclude reverted edits", () => {
  const entries = [user, edit("a", "/p/reverted", "reverted (+1)"), answer];
  const [review] = turnReviews(entries, false, { 0: { paths: ["nested/new"], incomplete: null } }, "/p").get(2);
  assert.equal(turnFilesLabel(review), "1 file changed");
  assert.deepEqual(turnSummary(review).files, [{ path: "nested/new", added: null, removed: null }]);
});

test('settlement replaces repeated edits, includes shell-only counts and excludes conflicts and binaries', () => {
  const entries = [user, edit('1', '/p/a', 'a (+8)'), edit('2', '/p/a', 'a (-7)'), edit('3', '/p/b', 'b (+20)'), answer];
  const receipt = { paths: ['a', 'b', 'shell', 'image'], incomplete: null };
  const lineCounts = [{ path: 'a', added: 1, removed: 0 }, { path: 'b', overlap: 'conflict' },
    { path: 'shell', added: 3, removed: 1 }, { path: 'image', binary: true }];
  const before = turnReviews(entries, false, { 0: receipt }, '/p');
  const after = keepReviews(before, turnReviews(entries, false, { 0: { ...receipt, lineCounts } }, '/p'));
  const summary = turnSummary(after.get(4)[0]);
  assert.deepEqual([summary.added, summary.removed], [4, 1]);
  assert.equal(summary.files[1].overlap, 'conflict');
  assert.equal(summary.files[3].binary, true);
});

test("only complete coverage permits saying no files changed", () => {
  const entries = [user, check("c", "succeeded"), answer];
  const label = (tracking) => turnFilesLabel(turnReviews(entries, false, tracking && { 0: tracking }).get(2)[0]);
  assert.equal(label(), "File changes not recorded");
  assert.equal(label({ paths: [], incomplete: "budget" }), "File tracking incomplete");
  assert.equal(label({ paths: [], incomplete: null }), "No files changed");
});

test("the file count says how many files no longer differ, matching the Changes panel", () => {
  const entries = [user, edit("a", "/p/a", "a (+1)"), edit("b", "/p/b", "b (+1)"), answer];
  const [review] = turnReviews(entries, false, { 0: { paths: ["a", "b"], incomplete: null } }, "/p").get(3);
  assert.equal(turnFilesLabel(review, 1), "2 files changed · 1 no longer differs");
  assert.equal(turnFilesLabel(review, 2), "2 files changed · none still differ");
  const [receipts] = turnReviews(entries, false).get(3);
  assert.equal(turnFilesLabel(receipts, 1), "2 file changes recorded · 1 no longer differs · tool results only");
});

for (const [platform, root, sep] of [
  ['macOS', '/Users/Test/日本語 project', '/'],
  ['Linux', '/home/test/日本語 project', '/'],
  ['Windows', 'C:\\Users\\Test\\日本語 project', '\\'],
  ['Windows UNC', '\\\\host\\share\\日本語 project', '\\'],
]) {
  test(`${platform}: tracked review attaches only in-workspace tool receipts`, () => {
    const suffix = `${sep}nested${sep}notes.txt`;
    const inside = tool('inside', { changedPaths: [root + suffix], output: { caption: 'result', text: 'notes.txt (+2 -1)' } });
    const outside = edit('outside', `${root}-old${suffix}`, 'notes.txt (+80)');
    const tracking = { 0: { paths: ['nested/notes.txt', 'nested/notes.txt', 'new.txt'], incomplete: null } };
    const [review] = turnReviews([user, inside, outside, answer], false, tracking, root + sep).get(3);
    assert.deepEqual(review.files.map(({ path, calls }) => [path, calls.map(({ tool }) => tool.key)]), [
      ['nested/notes.txt', ['inside']], ['new.txt', []],
    ]);
    assert.deepEqual(turnSummary(review).files, [
      { path: 'nested/notes.txt', added: 2, removed: 1 }, { path: 'new.txt', added: null, removed: null },
    ]);
  });
}

test('identical file rows with a replaced checkpoint invalidate the prior review', () => {
  const entries = [user, edit('edit', '/p/note.txt', 'note.txt (+1)'), answer];
  const review = changeset => turnReviews(entries, false, { 0: { paths: ['note.txt'], incomplete: null, changeset } }, '/p');
  const old = review('old-checkpoint');
  assert.equal(keepReviews(old, review('old-checkpoint')).get(2), old.get(2));
  const updated = keepReviews(old, review('replacement')).get(2);
  assert.notEqual(updated, old.get(2));
  assert.equal(updated[0].tracking.changeset, 'replacement');
});
