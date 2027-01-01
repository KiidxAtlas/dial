import assert from "node:assert/strict";
import test from "node:test";
import { connectorsRow, modelRow, skillsRow, webSearchRow } from "./setupHome.ts";

const ok = value => ({ value }), bad = { error: "engine stopped" };

test("the model row leads only when nothing is connected", () => {
  for (const [name, row, status, action, primary] of [
    ["working chat", modelRow("Opus", false, ok(["Claude"]), true), "Ready", "Manage"],
    ["local model, no account", modelRow("Qwen", false, ok([]), true), "Ready", "Manage"],
    ["connected, no model", modelRow("", true, ok(["Groq"]), true), "Connected", "Manage"],
    ["connected, no project", modelRow("", false, ok(["Groq"]), false), "Connected", "Manage"],
    ["connected and chosen, no project", modelRow("", false, ok(["Groq"]), false, "GPT"), "Ready", "Manage"],
    ["selected but unreachable", modelRow("Opus", true, ok([]), true), "Not set up", "Connect a model", true],
    ["nothing", modelRow("", false, ok([]), false), "Not set up", "Connect a model", true],
    ["checking", modelRow("", false, null, false), undefined, undefined],
    ["failed check", modelRow("", false, bad, false), "Could not check", "Open"],
  ]) assert.deepEqual([row.status?.text, row.action, row.primary], [status, action, primary], name);
  assert.match(modelRow("", false, ok(["A", "B", "C", "D", "E"]), false).detail, /A, B, C and 2 more/);
});

test("connectors and skills count what is on, and never claim to be empty when unread", () => {
  const app = (id, state, origin = "installed") => ({ id, state, origin });
  assert.equal(connectorsRow(ok([app("a", "enabled"), app("b", "disabled"), app("c", "available", "curated")])).status.text, "1 on");
  assert.equal(connectorsRow(ok([app("c", "available", "curated")])).action, "Add a connector");
  assert.match(connectorsRow(ok([app("b", "disabled")])).detail, /turned off/);
  assert.equal(skillsRow(ok([{ on: true }, { on: false }])).status.text, "1 on");
  assert.equal(skillsRow(ok([])).action, "Add a skill");
  for (const row of [connectorsRow, skillsRow]) {
    assert.equal(row(bad).status.text, "Could not check");
    assert.equal(row(null).status, undefined);
  }
});

test("web search says when a chosen service has no key", () => {
  const key = (service, over) => ({ service, name: service, key_saved: false, in_environment: false, ...over });
  const status = (...args) => webSearchRow(...args).status?.text;
  assert.equal(status(ok([key("exa")]), "auto"), "No key needed");
  assert.equal(status(ok([key("exa", { in_environment: true })]), "auto"), "Key added");
  assert.equal(status(ok([key("exa"), key("kagi", { key_saved: true })]), "exa"), "Needs a key");
  assert.equal(webSearchRow(ok([key("exa"), key("kagi", { key_saved: true })]), "kagi").detail, "Uses kagi.");
  assert.equal(webSearchRow(ok(null)).action, "Open", "an engine without search keys");
  assert.match(webSearchRow(null, "auto", "https://search.example").detail, /own search URL/);
  assert.equal(status(bad), "Could not check");
});
