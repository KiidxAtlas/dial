// One automatic reconnect after the engine of a live session goes away unexpectedly.

import type { Connection } from "./types";

/** Seconds the banner counts down before reconnecting on its own. */
export const AUTO_RECONNECT_SECONDS = 3;

/** How long a session must stay connected before a later outage earns another automatic try.
 * An engine that connects and then fails again on the same session (while reopening it, or on its
 * first request) would otherwise be restarted every few seconds forever. */
export const STABLE_LIVE_MS = 30_000;

export interface ReconnectState {
  /** The session (project + id) last seen connected. */
  liveKey: string | null;
  /** The automatic attempt for this outage was made (or cancelled); no second one. */
  tried: boolean;
  /** When the current connection became live, in ms; null while not live. */
  liveSince: number | null;
}

export const initialReconnect: ReconnectState = { liveKey: null, tried: false, liveSince: null };

/** A countdown must also stop if the diagnosis changes to a non-retryable failure. */
export function retryableOutage(connection: Connection): boolean {
  return connection.state === "ended" || (connection.state === "failed" && connection.problem === "other");
}

/**
 * The next state after `connection` is seen for session `key`, and whether to start the countdown.
 * Only a session seen live that then ended or failed for an ordinary reason reconnects: not one that
 * never started, not a missing or incompatible engine (reconnecting cannot fix those), and not
 * another session opened onto an engine that had already stopped. After an automatic try, the next
 * one waits until the session has stayed live for `STABLE_LIVE_MS`; until then Reconnect is manual.
 */
export function nextReconnect(state: ReconnectState, key: string | null, connection: Connection, now = Date.now()): { state: ReconnectState; start: boolean } {
  switch (connection.state) {
    case "live":
      if (key !== state.liveKey) return { state: { liveKey: key, tried: false, liveSince: now }, start: false };
      return { state: { ...state, liveSince: state.liveSince ?? now }, start: false };
    case "starting":
      return { state: { ...state, liveSince: null }, start: false };
    case "ended":
    case "failed": {
      const stable = state.liveSince !== null && now - state.liveSince >= STABLE_LIVE_MS;
      const tried = state.tried && !stable;
      if (!retryableOutage(connection)) return { state: { ...state, tried: true, liveSince: null }, start: false };
      const start = !tried && key !== null && state.liveKey === key;
      return { state: { ...state, tried: tried || start, liveSince: null }, start };
    }
    default:
      return { state: initialReconnect, start: false };
  }
}
