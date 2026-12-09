import assert from "node:assert/strict";
import test from "node:test";
import { bookkeeping, keepRuns, keepSpoken, spokenLines, namesFile, phaseOf, progressCounts, progressCountsLabel, progressFraction, rowOutcome, runActivity, runFiles, runHeadline, runImages, runOutcomes, runSummary, toolRuns } from "./toolFolds.ts";
import { findOccurrences } from "./chatFind.ts";

const tool = (key, activity, state = "succeeded", extra = {}) =>
  ({ kind: "tool", key, activity, label: activity, target: key, state, check: activity === "verify", changedPaths: [], images: [], output: null, ...extra });

const notice = (lane = null) => ({ kind: "notice", message: "note", lane, noticeKind: null });
const received = (sender = "task-1") => ({ kind: "received", sender, text: "done", source: "live" });

test("one run per burst of calls; dividers, alerts and questions to the user break it, reasoning-only rows do not", () => {
  const entries = [
    tool("a", "read"), tool("b", "search"), tool("c", "edit"), tool("d", "run"), tool("e", "image"),
    { kind: "assistant", text: "", reasoning: "Check the result." }, tool("f", "web"),
    notice("divider"), tool("g", "read"), tool("h", "ask", "running", { label: "Request folder" }), tool("i", "read"),
    notice("alert"), tool("j", "read"),
  ];
  assert.deepEqual([...toolRuns(entries).values()].map(({ start, end }) => [start, end]), [
    [0, 6], [8, 8], [9, 9], [10, 10], [12, 12],
  ]);
});

test("received messages and the status lines between a burst's rows fold into it", () => {
  const entries = [
    notice(), tool("a", "read"), received(), notice(), tool("b", "run"), notice("context"), received("peer"),
    notice(), { kind: "error" }, received(), received(), { kind: "user" }, received(), notice(), tool("c", "ask"),
  ];
  const runs = [...toolRuns(entries, "s1").values()];
  // Status lines before a burst (0), after it (7) or next to a question (13) stay in view.
  assert.deepEqual(runs.map(({ start, end }) => [start, end]), [[1, 6], [9, 10], [12, 12], [14, 14]]);
  assert.deepEqual(runs[0].items.map((item) => item.index), [1, 2, 3, 4, 5, 6]);
  assert.deepEqual(runs[0].tools.map((t) => t.key), ["a", "b"]);
  assert.equal(runSummary(runs[0]), "Read 1 file, received 2 messages, ran 1 command");
  assert.equal(runs[0].key, "fold:a");
  assert.equal(runSummary(runs[1]), "Received 2 messages");
  assert.equal(runs[1].key, "fold:s1:received:9");
  assert.deepEqual(runActivity(runs[1]), { current: undefined, running: false, failed: 0, unknown: 0 });
});

test("engine bookkeeping lines are hidden: never shown, folded or found", () => {
  const status = (message, lane = null, noticeKind = null) => ({ kind: "notice", message, lane, noticeKind });
  const hidden = [
    "Active runtime limits: model=openrouter/x, context_window=200000, max_output_tokens=32000.",
    'Workspace VCS: [{"branch":"main","repo":"dial-desktop","tracked_dirty":121}]',
    "Client context: voice=false, panel=true, file=false, browser=true",
    "1 other Dial session(s) active in this checkout. /peers lists scopes and messaging ids.",
    "No other Dial sessions are active in this checkout.",
    "About 92% of the context budget is used before automatic compaction.",
  ];
  for (const message of hidden) assert.ok(bookkeeping(status(message)), message);
  // Everything else still shows: other status lines, the same text in an alert or a steer, and messages.
  for (const entry of [
    status("Context compacted · 42k tokens freed", "divider"),
    status("Retrying in 4 s"),
    status("About 92% of the context budget is used before automatic compaction.", "alert"),
    status("Workspace VCS: see above", "user", "steer"),
    { kind: "assistant", text: "Workspace VCS: clean", reasoning: "" },
  ]) assert.ok(!bookkeeping(entry), entry.message ?? entry.text);
  // Between two calls they neither join the run as rows nor split it; search skips them.
  const entries = [tool("a", "read"), status(hidden[1]), tool("b", "run"), status(hidden[2])];
  const runs = [...toolRuns(entries).values()];
  assert.deepEqual(runs.map(({ start, end }) => [start, end]), [[0, 2]]);
  assert.deepEqual(runs[0].items.map((item) => item.index), [0, 2]);
  assert.deepEqual(findOccurrences(entries, "Client context"), []);
  assert.equal(findOccurrences([status("Retrying in 4 s")], "Retrying").length, 1);
});

test("assistant prose, diagrams and cards stay in the transcript when more tools run", () => {
  const note = (text) => ({ kind: "assistant", text, reasoning: "Check the result." });
  for (const text of [
    "The request body has the image bytes.",
    "The capture goes to the model.\n\n```mermaid\nflowchart LR\nCapture --> Model\n```",
    '```dial-app\n{"title":"Steps","kind":"guide","steps":[{"title":"Capture","text":"Take a screenshot."}]}\n```',
  ]) {
    const entries = [tool("a", "read"), note(text), notice(), tool("b", "edit"), note("Done.")];
    const runs = [...toolRuns(entries, "s1").values()];
    assert.deepEqual(runs.map(({ start, end }) => [start, end]), [[0, 0], [3, 3]]);
    assert.deepEqual(runs.flatMap(({ items }) => items.map(({ index }) => index)), [0, 3]);
    assert.equal(toolRuns(entries.slice(1)).has(0), false, "a message before the first call stays visible too");
  }
});

test("reasoning without assistant text can still fold, except before a question", () => {
  const thought = { kind: "assistant", text: " \n", reasoning: "Check the result." };
  const entries = [thought, tool("a", "read"), thought, notice(), tool("b", "edit"), thought, tool("q", "ask")];
  const runs = [...toolRuns(entries, "s1").values()];
  assert.deepEqual(runs.map(({ start, end }) => [start, end]), [[0, 4], [6, 6]]);
  assert.equal(runs[0].key, "fold:s1:note:0");
});

test("a live row keeps its identity, shows the newest active call, and retains failures", () => {
  const first = tool("a", "read", "running");
  const second = tool("b", "search", "running");
  const failed = tool("c", "search", "failed");
  const unknown = tool("d", "read", "unknown");
  const singleton = toolRuns([first]).get(0);
  const run = toolRuns([first, second, failed, unknown]).get(0);
  assert.equal(run.key, singleton.key);
  assert.deepEqual(runActivity(run), { current: second, running: true, failed: 1, unknown: 1 });
  first.state = second.state = "succeeded";
  assert.deepEqual(runActivity(run), { current: unknown, running: false, failed: 1, unknown: 1 });
});

test("the summary counts distinct files and calls in the order the work happened", () => {
  const run = toolRuns([
    tool("src/a.rs", "read"), tool("src/b.rs", "read"), tool("src/a.rs", "read"), tool("x", "search"),
    tool("e1", "edit", "succeeded", { changedPaths: ["src/a.rs"] }),
    tool("e2", "write", "succeeded", { changedPaths: ["src/a.rs"] }),
    tool("cargo test", "verify", "failed", { label: "Shell" }), tool("m", "jobs", "succeeded", { label: "Run" }),
    tool("v", "verifyPlan", "succeeded", { label: "Verify" }),
  ]).get(0);
  assert.equal(runSummary(run), "Read 2 files, 1 search, edited 1 file, 1 check call, used 2 tools");
  assert.equal(runHeadline(run), "Edited 1 file, 1 check call · 3 more");
  assert.equal(runHeadline(run, 9), "Edited 1 file, 1 check call, used 2 tools, 1 search, read 2 files");
});

test("progress lines that state a count read as a fraction", () => {
  assert.equal(progressFraction("8 of 12 tests passed"), 8 / 12);
  assert.equal(progressFraction("step 3/10"), 0.3);
  assert.equal(progressFraction("Compiling server"), null);
  assert.equal(progressFraction("5 of 0"), null);
  assert.equal(progressFraction(null), null);
});

test("test progress separates passed, failed and remaining", () => {
  assert.deepEqual(progressCounts("8 of 12 tests passed"), { total: 12, passed: 8, skipped: 0, failed: 0, remaining: 4 });
  assert.deepEqual(progressCounts("10/12 done, 1 failed"), { total: 12, passed: 9, skipped: 0, failed: 1, remaining: 2 });
  assert.deepEqual(progressCounts("7 passed, 2 failed (9 of 12)"), { total: 12, passed: 7, skipped: 0, failed: 2, remaining: 3 });
  assert.deepEqual(progressCounts("3 of 5 failed"), { total: 5, passed: 0, skipped: 0, failed: 3, remaining: 2 });
  assert.equal(progressCounts("step 3/10"), null);
  assert.equal(progressCounts("9 passed of 0"), null);
  assert.equal(progressCountsLabel(progressCounts("10/12 done, 1 failed")), "9 passed · 1 failed · 2 remaining");
  assert.equal(progressCountsLabel(progressCounts("12 of 12 tests passed")), "12 passed");
});

test("skipped tests are completed, not passed or remaining", () => {
  for (const line of ["10/12 done, 2 skipped, 1 failed", "7 passed, 2 skipped, 1 failed (10 of 12)"]) {
    assert.equal(progressCountsLabel(progressCounts(line)), "7 passed · 2 skipped · 1 failed · 2 remaining");
  }
  assert.equal(progressCountsLabel(progressCounts("3 of 3 tests skipped")), "0 passed · 3 skipped");
});

test("changed files carry the line counts their calls reported", () => {
  const diff = "--- a/r.rs\n+++ b/r.rs\n@@ -1 +1,2 @@\n-old\n+new\n+more";
  const run = toolRuns([
    tool("e1", "edit", "succeeded", { changedPaths: ["l.rs"], output: { caption: "result", text: "Created l.rs (+86)" } }),
    tool("e2", "edit", "succeeded", { changedPaths: ["r.rs"], output: { caption: "diff", text: diff } }),
    tool("e3", "edit", "succeeded", { changedPaths: ["l.rs"], output: { caption: "result", text: "l.rs (+9 -2)" } }),
    tool("e4", "run", "succeeded", { changedPaths: ["x", "y"], output: { caption: "result", text: "(+1)" } }),
    tool("g", "image", "succeeded", { images: ["/p/a.png"] }),
    tool("v", "read", "succeeded", { images: ["/p/a.png", "/p/b.png"] }),
  ]).get(0);
  assert.deepEqual(runFiles(run), [
    { path: "l.rs", added: 95, removed: 2 },
    { path: "r.rs", added: 2, removed: 1 },
    { path: "x", added: null, removed: null },
    { path: "y", added: null, removed: null },
  ]);
  assert.deepEqual(runImages(run), ["/p/a.png", "/p/b.png"]);
});

test("the engine's per-file totals win, including whole-file writes and multi-file calls", () => {
  const run = toolRuns([
    tool("w1", "edit", "succeeded", { changedPaths: ["new.ts"], output: { caption: "result", text: "created 3319 supplied bytes (81 lines) to new.ts" },
      lineCounts: [{ path: "new.ts", added: 81, removed: 0 }] }),
    tool("e1", "edit", "succeeded", { changedPaths: ["a.ts", "b.ts"], output: { caption: "result", text: "two files" },
      lineCounts: [{ path: "a.ts", added: 3, removed: 1 }, { path: "b.ts", added: 0, removed: 4 }] }),
    // A diff cut short undercounts; the reported totals do not.
    tool("e2", "edit", "succeeded", { changedPaths: ["big.ts"], output: { caption: "diff", text: "@@ -1 +1,2 @@\n+x\n+y" },
      lineCounts: [{ path: "big.ts", added: 300, removed: 0 }] }),
    tool("e3", "edit", "succeeded", { changedPaths: ["old.ts"], output: { caption: "result", text: "[old.ts#AB12]\nupdated (+4 -2 lines)" } }),
  ]).get(0);
  assert.deepEqual(runFiles(run), [
    { path: "new.ts", added: 81, removed: 0 },
    { path: "a.ts", added: 3, removed: 1 },
    { path: "b.ts", added: 0, removed: 4 },
    { path: "big.ts", added: 300, removed: 0 },
    { path: "old.ts", added: 4, removed: 2 },
  ]);
});

test("activity, not the card title, controls the live phase and whether the target is a file", () => {
  for (const [activity, phase, file] of [
    ["read", "Reading", true], ["inspect", "Inspecting", false], ["search", "Searching", false],
    ["edit", "Editing", true], ["write", "Writing", true], ["webSearch", "Searching the web", false],
    ["verify", "Verifying", false], ["verifyPlan", "Reviewing the check plan", false], ["other", "Working", false],
  ]) {
    const entry = tool("src/lib.rs", activity, "running", { label: "Read" });
    assert.equal(phaseOf(entry), phase);
    assert.equal(namesFile(entry), file);
  }
});

test("a new entry keeps the runs that did not change, and replaces one that grew or whose call changed", () => {
  const a = tool("a", "read"), b = tool("b", "run", "running"), c = tool("c", "read");
  const before = toolRuns([a, { kind: "user" }, b]);
  assert.equal(keepRuns(undefined, before), before);
  // An answer after the last run: both runs are the same objects.
  const answered = keepRuns(before, toolRuns([a, { kind: "user" }, b, { kind: "assistant", text: "Done." }]));
  assert.equal(answered.get(0), before.get(0));
  assert.equal(answered.get(2), before.get(2));
  // The last run grows: it is new, the first is kept.
  const grown = keepRuns(before, toolRuns([a, { kind: "user" }, b, c]));
  assert.equal(grown.get(0), before.get(0));
  assert.notEqual(grown.get(2), before.get(2));
  assert.deepEqual(grown.get(2).tools, [b, c]);
  // A call that finished is a new entry object, so its run is new.
  const done = { ...b, state: "succeeded" };
  const finished = keepRuns(before, toolRuns([a, { kind: "user" }, done]));
  assert.equal(finished.get(0), before.get(0));
  assert.equal(finished.get(2).tools[0], done);
  // Another session's run at the same place is not this one.
  const r = received();
  assert.notEqual(keepRuns(toolRuns([r], "s1"), toolRuns([r], "s2")).get(0).key, "fold:s1:received:0");
});

test("only a confirmed matching rerun in the same turn recovers a failed attempt", () => {
  const failed = tool("a", "verify", "failed", { outcome: "checkFailed", retryKey: "unit" });
  const note = { kind: "assistant", text: "Fixed the assertion." };
  const other = tool("b", "verify", "succeeded", { outcome: "checkPassed", retryKey: "lint" });
  const reused = tool("c", "verify", "succeeded", { outcome: "checkReused", retryKey: "unit" });
  const passed = tool("d", "verify", "succeeded", { outcome: "checkPassed", retryKey: "unit" });
  const before = toolRuns([failed, note, other, reused]);
  assert.deepEqual(runOutcomes(before.get(0)).map(o => o.label), ["Check failed"]);
  const after = keepRuns(before, toolRuns([failed, note, other, reused, passed]));
  assert.deepEqual(runOutcomes(after.get(0)), [], "the earlier fold drops its recovered failure count");
  assert.deepEqual(runOutcomes(after.get(2)).map(o => o.label), ["Check passed", "Prior pass reused", "Passed on rerun"]);
  assert.equal(rowOutcome(failed, false).label, "Check failed", "the historical row stays unchanged");
  assert.deepEqual(runOutcomes(toolRuns([failed, { kind: "user" }, passed]).get(2)).map(o => o.label), ["Check passed"]);
  const command = { retryKey: "fmt" };
  const cmdFailed = tool("f", "run", "failed", { ...command, outcome: "commandFailed" });
  const cmdPassed = tool("p", "run", "succeeded", { ...command, outcome: "commandSucceeded" });
  assert.equal(rowOutcome(cmdPassed, false), undefined, "ordinary command successes stay quiet");
  assert.deepEqual(runOutcomes(toolRuns([cmdFailed, cmdPassed]).get(0)).map(o => o.label), ["Command succeeded on rerun"]);
});

test("a played speech call stands in the transcript as a message, in order; a failed one folds quietly", () => {
  const speak = (key, text, state = "succeeded") => tool(key, "other", state, { label: "Speak", spoken: state === "failed" ? null : text });
  const answer = (text) => ({ kind: "assistant", text, reasoning: "", streaming: false, abandoned: false });
  const entries = [
    { kind: "user", text: "go" }, tool("a", "read"), speak("s1", "Adding the limiter now."), tool("b", "edit"),
    speak("s2", "Checking once more.", "failed"), tool("c", "run"), answer("Done: the limiter is in."),
  ];
  assert.deepEqual([...spokenLines(entries)], [2]);
  const runs = [...toolRuns(entries).values()];
  // The spoken line splits the burst; the failed call stays a row of the run after it.
  assert.deepEqual(runs.map(({ start, end }) => [start, end]), [[1, 1], [3, 5]]);
  assert.ok(runs.every((run) => run.items.every((item) => item.index !== 2)));
  assert.equal(runSummary(runs[1]), "Edited 1 file, used 1 tool, ran 1 command");
  // Find matches the spoken words as the message's text, not the call's arguments.
  assert.deepEqual(findOccurrences(entries, "limiter now").map((m) => [m.entry, m.field]), [[2, "text"]]);
});

test("a spoken line the turn's answer repeats folds with the calls instead of showing twice", () => {
  const speak = (key, text) => tool(key, "other", "succeeded", { label: "Speak", spoken: text });
  const answer = (text, streaming = false) => ({ kind: "assistant", text, reasoning: "", streaming, abandoned: false });
  const entries = [
    { kind: "user", text: "go" }, speak("s1", "The build is green."), tool("a", "run"),
    answer("**The build is green.**  All 12 tests pass."),
    { kind: "user", text: "again" }, speak("s2", "The build is green."), answer("Pushed."),
  ];
  // Repeated in the first turn (Markdown and spacing aside); the second turn's answer differs.
  assert.deepEqual([...spokenLines(entries)], [5]);
  assert.deepEqual([...toolRuns(entries).values()].map(({ start, end }) => [start, end]), [[1, 2]]);
  const kept = spokenLines(entries);
  assert.equal(keepSpoken(kept, new Set([5])), kept);
  assert.notEqual(keepSpoken(kept, new Set([1, 5])), kept);
});

test("a streamed speech row can precede its acknowledgment notice", () => {
  const speak = (key, spoken) => tool(key, "other", "succeeded", { spoken });
  const entries = [
    { kind: "user", text: "go" },
    speak("opening", "Checking now."),
    { kind: "notice", noticeKind: "companion_ack", lane: "assistant", speechQueued: true, message: "Checking now." },
    speak("progress", "Still running."),
    speak("later", "Checking now."),
  ];
  assert.deepEqual([...spokenLines(entries)], [3, 4]);
});

test("a queued Companion acknowledgment matches across other tool rows in the same turn", () => {
  const ack = { kind: "notice", noticeKind: "companion_ack", lane: null, speechQueued: true, message: "Checking now." };
  const opening = tool("opening", "other", "succeeded", { label: "Speak", spoken: "Checking now." });
  const progress = tool("progress", "other", "succeeded", { label: "Speak", spoken: "Still running." });
  const user = { kind: "user", text: "Check the build." };
  const entries = [user, ack, tool("read", "read"), opening, progress, user, opening];
  assert.deepEqual([...spokenLines(entries)], [4, 6]);
  assert.deepEqual(findOccurrences(entries, "Checking now.").map(({ entry, field }) => [entry, field]), [[1, "message"], [6, "text"]]);

  // The RPC notice has no lane. It must still stand on its own between calls.
  const streamed = [user, opening, ack, tool("read", "read"), progress];
  assert.deepEqual([...toolRuns(streamed).values()].map(({ start, end }) => [start, end]), [[1, 1], [3, 3]]);
});
