import assert from "node:assert/strict";
import test from "node:test";
import { bookkeeping, compactCommand, conversationEntries, keepRuns, liveActivity, liveHeadline, namesFile, phaseOf, progressCounts, progressCountsLabel, progressFraction, routineGroups, rowOutcome, runActivity, runFiles, runHeadline, runImages, runOutcomes, runSummary, toolRuns, toolTarget } from "./toolFolds.ts";
import { findOccurrences, transcriptCandidates } from "./chatFind.ts";

const tool = (key, activity, state = "succeeded", extra = {}) =>
  ({ kind: "tool", key, activity, label: activity, target: key, state, check: activity === "verify", changedPaths: [], images: [], output: null, ...extra });

const notice = (lane = null) => ({ kind: "notice", message: "note", lane, noticeKind: null });
const received = (sender = "task-1") => ({ kind: "received", sender, text: "done", source: "live" });

test('mixed runs condense only consecutive routine successes without losing source positions', () => {
  const reads = ['a', 'b', 'c'].map(key => tool(key, 'read'));
  assert.equal(routineGroups(toolRuns(reads).get(0))[0].label, undefined);
  const entries = [...reads, tool('d', 'read', 'failed'), tool('e', 'read', 'running'),
    ...['f', 'g', 'h'].map(key => tool(key, 'run', 'succeeded', { outcome: 'commandSucceeded' })),
    tool('i', 'run', 'succeeded', { outcome: 'blocked' }), tool('j', 'run', 'succeeded', { changedPaths: ['file'] })];
  const groups = routineGroups(toolRuns(entries).get(0));
  assert.deepEqual(groups.map(g => [g.start, g.label]), [[0, 'Read 3 files'], [3, undefined], [5, 'Ran 3 commands'], [8, undefined]]);
  assert.deepEqual(groups.flatMap(g => g.items.map(item => item.entry)), entries);
});

test('only verbose successful commands without changes collapse to a receipt', () => {
  const script = tool('cmd', 'run', 'succeeded', { target: 'echo one\necho two' });
  assert.ok(compactCommand(script));
  assert.ok(compactCommand({ ...script, target: 'x'.repeat(73), activity: 'verify', outcome: 'checkPassed' }));
  assert.ok(compactCommand({ ...script, target: 'shell {"command":"test"}' }));
  for (const extra of [
    { target: 'pnpm test' }, { state: 'failed' }, { state: 'running' }, { state: 'unknown' },
    { activity: 'search' }, { changedPaths: ['a.ts'] }, { images: ['a.png'] }, { outcome: 'blocked' },
  ]) assert.equal(compactCommand({ ...script, ...extra }), false, JSON.stringify(extra));
});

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
  const omni = status('Omni · Strategy: none', null, 'omni');
  assert.ok(bookkeeping(omni));
  assert.ok(bookkeeping({ ...omni, lane: 'context' }));
  assert.ok(bookkeeping({ ...omni, lane: 'divider' }), 'the lane the engine sends');
  // Everything else still shows: other status lines, the same text in an alert or a steer, and messages.
  for (const entry of [
    { ...omni, lane: 'alert' }, { ...omni, lane: 'divider', message: 'Omni · Strategy: unavailable' }, { ...omni, speechQueued: true },
    { ...omni, message: 'Omni · Strategy: none available' }, status(omni.message),
    status("Context compacted · 42k tokens freed", "divider"),
    status("Retrying in 4 s"),
    status("About 92% of the context budget is used before automatic compaction.", "alert"),
    status("Workspace VCS: see above", "user", "steer"),
    { kind: "assistant", text: "Workspace VCS: clean", reasoning: "" },
  ]) assert.ok(!bookkeeping(entry), entry.message ?? entry.text);
  // Between two calls they neither join the run as rows nor split it; search skips them.
  const entries = [tool("a", "read"), status(hidden[1]), tool("b", "run"), status(hidden[2]), omni];
  const runs = [...toolRuns(entries).values()];
  assert.deepEqual(runs.map(({ start, end }) => [start, end]), [[0, 2]]);
  assert.deepEqual(runs[0].items.map((item) => item.index), [0, 2]);
  assert.deepEqual(findOccurrences(entries, "Client context"), []);
  assert.deepEqual(findOccurrences(entries, 'Strategy'), []);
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

test("looking up tools is described as what it does, not as a call to 'Tools'", () => {
  const lookup = tool("a", "other", "running", { label: "Tools", target: "" });
  assert.equal(liveActivity(lookup), "Finding tools…");
  assert.equal(runHeadline(toolRuns([{ ...lookup, state: "succeeded" }]).get(0)), "1 tool lookup");
  // Another tool of the same kind keeps its own name.
  assert.equal(liveActivity({ ...lookup, label: "Weather" }), "Using Weather…");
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
  assert.equal(liveHeadline(run, second), 'Searching · b… · 1 more running');
  first.state = 'succeeded';
  assert.equal(liveHeadline(run, second), 'Searching · b…');
  second.state = 'succeeded';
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
  assert.equal(runSummary(run), "Read 2 files, 1 search, edited 1 file, 1 check call, 1 job action, 1 check plan review");
  assert.equal(runHeadline(run), "Edited 1 file, 1 check call · 6 more");
  assert.equal(runHeadline(run, 9), "Edited 1 file, 1 check call, 1 search, read 2 files, 1 job action, 1 check plan review");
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

test('replay recovers only matching multi-file headers and never treats shell output as counts', () => {
  const text = `[src/a.ts#1234]\n[Source raw SHA256:${'a'.repeat(64)}]\nupdated (+4 -0 lines)\n5: note (+22)\n[b.ts#BEEF]\nupdated (+0 -2 lines)`;
  const run = toolRuns([
    tool('edit', 'edit', 'succeeded', { changedPaths: ['src/a.ts', 'b.ts', 'a.ts'], output: { caption: 'result', text } }),
    tool('shell', 'run', 'succeeded', { changedPaths: ['other'], output: { caption: 'result', text } }),
  ]).get(0);
  assert.deepEqual(runFiles(run), [
    { path: 'src/a.ts', added: 4, removed: 0 }, { path: 'b.ts', added: 0, removed: 2 },
    { path: 'a.ts', added: null, removed: null }, { path: 'other', added: null, removed: null },
  ]);
});

test('turn totals fill a single owner but are not repeated across runs or turns', () => {
  const user = { kind: 'user', text: 'edit' };
  const change = key => tool(key, 'edit', 'succeeded', { changedPaths: ['a'], lineCounts: [{ path: 'a', added: 3, removed: 2 }] });
  const entries = [user, change('1'), change('2'), user, change('3'), { kind: 'assistant', text: 'Continue' }, change('4')];
  const receipt = { paths: ['a'], incomplete: null, lineCounts: [{ path: 'a', added: 1, removed: 0 }] };
  const initial = toolRuns(entries);
  const runs = keepRuns(initial, toolRuns(entries, 'chat', { 0: receipt, 3: receipt }));
  assert.deepEqual(runFiles(runs.get(1)), [{ path: 'a', added: 1, removed: 0, net: true }]);
  for (const index of [4, 6]) assert.deepEqual(runFiles(runs.get(index)), [{ path: 'a', added: 3, removed: 2 }]);
});

test('live activities name the work without showing argument payloads or changing the evidence', () => {
  for (const [activity, target, subject, live] of [
    ['read', 'src/main.ts', 'src/main.ts', 'Reading · src/main.ts…'],
    ['read', '{"paths":["a","b"]}', '2 paths', 'Reading · 2 paths…'],
    ['search', 'search {"pattern":"test","path":"src"}', 'test', 'Searching · test…'],
    ['verify', '{"command":"cargo test"}', 'cargo test', 'Verifying · cargo test…'],
    ['run', 'cat <<EOF\nbody\nEOF', 'cat <<EOF\nbody\nEOF', 'Running commands…'],
    ['verify', 'a'.repeat(73), 'a'.repeat(73), 'Verifying…'],
    ['edit', '{"input":"clipped…', '', 'Editing…'],
    ['search', '[abc]', '[abc]', 'Searching · [abc]…'],
    ['verify', '[1/5] lint', '[1/5] lint', 'Verifying · [1/5] lint…'],
    ['other', '[1,2]', '', 'Using Git…'],
    ['other', '[{"content":"payload"}]', '', 'Using Git…'],
  ]) {
    const entry = tool('id', activity, 'running', { label: 'Git', target });
    assert.equal(toolTarget(entry), subject);
    assert.equal(liveActivity(entry), live);
    assert.equal(entry.target, target);
  }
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

test("aborted and cancelled calls are counted together as stopped", () => {
  const ended = ["aborted", "cancelled"].map(outcome => tool(outcome, "run", "failed", { outcome }));
  assert.deepEqual(runOutcomes(toolRuns(ended).get(0)).map(o => o.label), ["2 stopped"]);
  for (const call of ended) assert.equal(rowOutcome(call, false).label, "Stopped");
});

const speak = (spoken, state = "succeeded") => tool("voice", "other", state, { label: "Speak", spoken });
const answer = (text) => ({ kind: "assistant", text, reasoning: "Checked.", streaming: false, abandoned: false });
const ack = { ...notice(), noticeKind: "companion_ack", speechQueued: true, message: "Checking now." };

test("speech is a searchable message between runs regardless of playback state", () => {
  for (const [state, voiceState] of [["running", "speaking"], ["succeeded", "spoken"], ["failed", "unavailable"], ["unknown", "unavailable"]]) {
    const raw = [tool("a", "read"), speak(ack.message, state), tool("b", "edit")];
    const rows = conversationEntries(raw);
    assert.equal(rows[1].kind, "assistant");
    assert.equal(rows[1].voiceState, voiceState);
    for (const entries of [raw, rows]) {
      assert.deepEqual([...toolRuns(entries).values()].map(({ start, end }) => [start, end]), [[0, 0], [2, 2]]);
      assert.deepEqual(findOccurrences(entries, ack.message).map(m => [m.entry, m.field]), [[1, "text"]]);
      assert.deepEqual(findOccurrences(entries, "Speak"), []);
    }
  }
  assert.equal(conversationEntries([ack])[0].voiceState, "queued");
  assert.equal(conversationEntries([{ ...speak('Stopped'), outcome: 'aborted' }])[0].voiceState, 'interrupted');
  assert.equal(conversationEntries([{ ...answer("Ready"), speechQueued: true }])[0].voiceState, "queued");
});

test("queued notice, speech and written reply coalesce at the first index across intervening work", () => {
  const receipt = speak(ack.message), reply = answer(ack.message);
  for (const [first, second, last] of [[ack, receipt, reply], [receipt, ack, reply], [reply, ack, receipt]]) {
    const raw = [first, tool("read", "read"), second, tool("run", "run"), last];
    const rows = conversationEntries(raw);
    assert.equal(rows.length, raw.length);
    assert.deepEqual(rows[0], { ...reply, voiceState: "spoken" });
    assert.ok(bookkeeping(rows[2]) && bookkeeping(rows[4]));
    assert.deepEqual([...toolRuns(rows).values()].map(run => run.items.map(item => item.index)), [[1, 3]]);
    assert.deepEqual(findOccurrences(raw, ack.message).map(m => [m.entry, m.field]), [[0, "text"]]);
    assert.deepEqual(transcriptCandidates(raw, { role: "assistant", preview: ack.message }), [0]);
  }
});

test("a richer answer, another utterance and a new turn are not speech receipts", () => {
  const richer = answer("Checking now.\n\n```mermaid\nflowchart LR\nCapture --> Model\n```");
  const raw = [ack, speak("Starting."), speak(ack.message), richer, speak(ack.message), { kind: "user", text: "Again" }, answer(ack.message)];
  const rows = conversationEntries(raw);
  assert.equal(rows[1].text, "Starting.");
  assert.equal(rows[3], richer);
  assert.deepEqual(findOccurrences(raw, ack.message).map(m => m.entry), [0, 3, 4, 6]);
});

test('grouped calls only claim completed work backed by receipts', () => {
  for (const [activity, noun, receipt, result] of [
    ['image', 'image', { images: ['out.png'] }, 'Generated 1 image'],
    ['edit', 'edit', { changedPaths: ['out.txt'] }, 'Edited 1 file'],
    ['write', 'edit', { changedPaths: ['out.txt'] }, 'Edited 1 file'],
  ]) {
    const confirmed = tool('a', activity, 'succeeded', receipt);
    for (const [state, extra] of [['failed', receipt], ['unknown', receipt], ['running', receipt], ['succeeded', {}], ['succeeded', { ...receipt, outcome: 'skipped' }]]) {
      const attempt = tool('b', activity, state, extra);
      const mixed = toolRuns([confirmed, attempt]).get(0);
      assert.equal(runHeadline(mixed), `2 ${noun} calls`, `${activity}: ${state}`);
      assert.equal(runSummary(mixed), `2 ${noun} calls`);
    }
    assert.equal(runHeadline(toolRuns([confirmed]).get(0)), result);
  }
});
