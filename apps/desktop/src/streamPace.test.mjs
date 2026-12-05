import assert from "node:assert/strict";
import test from "node:test";
import { paceStep } from "./streamPace.ts";

test("pacing shows whole words, keeps up with the backlog and snaps on rewrites", () => {
  const target = "The quick brown fox jumps over the lazy dog";
  // One frame with a small backlog: at least one whole word plus its space.
  assert.equal(paceStep("", target, 16, true), "The ");
  // A large backlog clears within the catch-up window.
  let shown = "";
  for (let t = 0; t < 20 && shown !== target; t++) shown = paceStep(shown, target, 16, true);
  assert.equal(shown, target);
  // Nothing behind, or a rewrite that is not an append: show the target as is.
  assert.equal(paceStep(target, target, 16, true), target);
  assert.equal(paceStep("Other text", target, 16, true), target);
  // A finished reply catches up faster than a streaming one.
  const long = "word ".repeat(400);
  assert.ok(paceStep("", long, 16, false).length > paceStep("", long, 16, true).length);
});
