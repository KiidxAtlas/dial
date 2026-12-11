import assert from "node:assert/strict";
import test from "node:test";
import { sidebarView } from "./sidebarView.ts";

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
