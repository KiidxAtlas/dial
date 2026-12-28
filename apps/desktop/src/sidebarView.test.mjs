import assert from "node:assert/strict";
import test from "node:test";
import { chatName, historyPage, sidebarTitle, sidebarView } from "./sidebarView.ts";
import { displayChatTitle, liveModes, pointHint, streamingHint } from "./features/companion/liveInstructions.ts";

const snap = () => ({
  sessions: [{ id: "a" }], workspace: { root: "/p" }, connection: { state: "live" }, model: null,
  sessionId: "a", collabSessionId: null, collabChats: null, collabSessions: [], approvals: [], question: null, plan: [], entries: [], turnRunning: true, title: "T",
});

test("the sidebar's view holds only its parts and survives a streamed frame unchanged", () => {
  const first = snap();
  const view = sidebarView(first);
  assert.deepEqual(Object.keys(view).sort(), ["approvals", "collabChats", "collabSessionId", "collabSessions", "connection", "model", "plan", "question", "sessionId", "sessions", "workspace"]);
  // A frame of streamed text: a new snapshot whose sidebar parts are the same objects.
  assert.equal(sidebarView({ ...first, entries: [{ kind: "assistant" }], title: "Other" }, view), view);
  // Without a previous view there is nothing to keep: an equal one is built.
  assert.notEqual(sidebarView(first, null), view);
  assert.deepEqual(sidebarView(first, null), view);
});

test("a change to any part the sidebar draws makes a new view", () => {
  const first = snap();
  const view = sidebarView(first);
  for (const change of [{ sessions: [{ id: "b" }] }, { plan: [{ text: "x", status: "in_progress" }] }, { question: { id: "q" } }, { sessionId: "b" }, { collabSessionId: "c" }, { collabChats: { selected: "c", chats: [] } }, { collabSessions: ["w"] }, { connection: { state: "failed" } }]) {
    const next = sidebarView({ ...first, ...change }, view);
    assert.notEqual(next, view);
    const [key] = Object.keys(change);
    assert.equal(next[key], change[key]);
  }
});

test('paging history keeps folders, work and the current chat in order', () => {
  const id = (id, extra = {}) => ({ id, ...extra });
  const rows = [id('recent'), id('older'), id('active', { selected: true }), id('work', { running: true }),
    id('draft'), id('pinned', { pinned: true }), id('queued', { activity: 'queued' })];
  const groups = [{ folder: {}, sessions: [] }, { folder: {}, sessions: [id('filed')] }, { sessions: rows }, { sessions: [id('last')] }];
  const page = historyPage(groups, 1, s => s.id === 'draft');
  assert.equal(page.remaining, 2);
  assert.deepEqual(page.visible.map(g => g.sessions.map(s => s.id)), [[], ['filed'], ['recent', 'active', 'work', 'draft', 'pinned', 'queued']]);
  assert.deepEqual(historyPage(groups, 10, () => false), { visible: groups, remaining: 0 });
});

test("long links and clipped prompts get readable labels without rewriting ordinary names", () => {
  const name = "Quarterly project review — notes and decisions from the planning meeting";
  for (const [title, label] of [
    [name, name],
    ["https://example.com/docs", "https://example.com/docs"],
    ["https://www.example.com/articles/getting-started?ref=abc#top", "example.com · getting started"],
    ["https://www.example.com/articles/Getting%20Started?ref=abc#top", "example.com · Getting Started"],
    ["Please review the latest proposed changes to the sidebar and explain what needs …", "Review the latest proposed changes to the sidebar…"],
    ["https://example.com/posts/123?tracking=abc Summarize this", "Summarize this · example.com"],
    ["https://:invalid/a-long-but-not-valid-url", "https://:invalid/a-long-but-not-valid-url"],
    [`${name}…`, `${name}…`],
    ["Review the latest proposed changes to the sidebar and explain what needs improv…", "Review the latest proposed changes to the sidebar…"],
  ]) assert.equal(sidebarTitle(title), label);
});

test("a chat name drops the opening of a request, keeps chosen names, and has one wording for no name", () => {
  const clip = text => `${Array.from(text).slice(0, 79).join('')}…`;
  for (const [title, label] of [
    ["can you fix the login bug", "Fix the login bug"],
    ["please just run the tests", "Run the tests"],
    ["I want you to add a dark mode", "Add a dark mode"],
    // Near misses: a name that only resembles a request opening stays as written.
    ["Canada trip", "Canada trip"],
    ["muse", "muse"],
    ["i want coffee", "i want coffee"],
    [clip("can you load the settings page, then tell me what is slow about it and why that is so"), "Load the settings page"],
    [clip("ok. now make every list in the sidebar scroll smoothly while a turn is running please"), "Ok. now make every list in the sidebar scroll…"],
  ]) assert.equal(sidebarTitle(title), label);
  assert.equal(chatName("", true), "New chat");
  assert.equal(chatName("Untitled session", true), "New chat");
  assert.equal(chatName("Untitled session"), "Untitled chat");
  assert.equal(chatName("please fix it", true), "Fix it");
});

test("Live titles show the authored prompt before and after storage and Desktop clipping", () => {
  const instructions = [pointHint, streamingHint].flatMap(hint => [hint, ...Object.values(liveModes).map(mode => `${mode} ${hint}`)]);
  for (const instruction of instructions) {
    for (const prompt of ["hello", "🔎 What should I change about the UI?"]) {
      const title = `${prompt} ${instruction}`;
      for (const raw of [`${prompt}\n\n${instruction}`, ...[79, 80].map(n => Array.from(title).slice(0, n).join("") + "…")]) {
        assert.equal(displayChatTitle(raw), prompt);
      }
    }
  }
  for (const name of ["Explain the next step…", "Work step by step with me. Ask before changing direction.", "For visual guidance, end with a diagram", "Project notes…"]) {
    assert.equal(displayChatTitle(name), name);
  }
});
