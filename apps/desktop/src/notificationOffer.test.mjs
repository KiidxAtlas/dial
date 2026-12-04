import assert from "node:assert/strict";
import test from "node:test";
import { LONG_TURN_MS, notificationOffer } from "./notificationOffer.ts";

const state = (extra = {}) => ({ enabled: false, offered: false, runningMs: null, missedRequest: false, ...extra });

test("notifications are offered for a long turn or a request missed in the background, never twice", () => {
  assert.equal(notificationOffer(state()), null);
  assert.equal(notificationOffer(state({ runningMs: LONG_TURN_MS - 1 })), null);
  assert.match(notificationOffer(state({ runningMs: LONG_TURN_MS })), /taking a while/);
  assert.match(notificationOffer(state({ missedRequest: true })), /while you were away/);
  assert.match(notificationOffer(state({ missedRequest: true, runningMs: LONG_TURN_MS })), /while you were away/, "the missed request is the stronger reason");
  for (const quiet of [{ enabled: true }, { offered: true }]) {
    assert.equal(notificationOffer(state({ ...quiet, runningMs: LONG_TURN_MS * 5, missedRequest: true })), null);
  }
});
