import test from "node:test";
import assert from "node:assert/strict";
import { linkFollower } from "./links.ts";

function harness(links, { yes = true, project = true } = {}) {
  const log = [];
  let asking = 0;
  const follow = linkFollower({
    take: async () => links.splice(0),
    ready: async () => {},
    ask: async (message) => {
      assert.equal(++asking, 1, "one question at a time");
      await new Promise(setImmediate);
      asking--;
      log.push(["ask", message]);
      return yes;
    },
    hasProject: () => project,
    open: (path) => log.push(["open", path]),
    addToPrompt: (text) => log.push(["prompt", text]),
    toast: (text) => log.push(["toast", text]),
  });
  return { log, follow };
}
const links = () => [{ kind: "show" }, { kind: "open", path: "/work/app" }, { kind: "prompt", text: "Fix it" }];

test("each link shows exactly what it will do, then does it", async () => {
  const { log, follow } = harness(links());
  await Promise.all([follow(), follow()]);
  assert.deepEqual(log.map(([kind]) => kind), ["ask", "open", "ask", "prompt"]);
  assert.match(log[0][1], /\/work\/app/);
  assert.match(log[2][1], /Nothing is sent[^]*Fix it/);
});

test("declining a link does nothing", async () => {
  const { log, follow } = harness(links(), { yes: false });
  await follow();
  assert.deepEqual(log.map(([kind]) => kind), ["ask", "ask"]);
});

test("a refused link, or text with no project open, explains itself without asking", async () => {
  const { log, follow } = harness([{ kind: "invalid", reason: "it has no text" }, { kind: "prompt", text: "x" }], { project: false });
  await follow();
  assert.deepEqual(log.map(([kind]) => kind), ["toast", "toast"]);
  assert.match(log[1][1], /Open a project/);
});

test("a failure does not block later links", async () => {
  const queue = [{ kind: "open", path: "/a" }];
  const { log, follow } = harness(queue);
  const original = queue.splice;
  queue.splice = () => { queue.splice = original; throw new Error("offline"); };
  await follow();
  await follow();
  assert.deepEqual(log.map(([kind]) => kind), ["toast", "ask", "open"]);
});
