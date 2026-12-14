// A turn's work (tool calls, the notes between them, status lines) folds under one
// "Worked for 12s" line above its answer. While the turn runs, everything but the latest piece
// of work folds under "Working for 12s", so the live step stays in view.

import { reactive } from 'vue';
import type { Entry } from './types';

export interface WorkFold {
  /** The prompt the work answers. */
  user: number;
  /** First and last folded row. */
  start: number;
  end: number;
  /** Folded rows; the user's notes, alerts and errors stay in view. */
  rows: number[];
  tools: number;
  /** The turn is still running. */
  running: boolean;
}

type Span = { start: number; end: number };

const staysInView = (e: Entry) => e.kind === 'user' || e.kind === 'error' ||
  (e.kind === 'notice' && (e.noticeKind === 'steer' || e.noticeKind === 'omni' || e.lane === 'alert'));

/** Folds keyed by their first row. `closing` holds each finished turn's answer. */
export function workFolds(entries: readonly Entry[], closing: ReadonlySet<number>, running: boolean, runs: Iterable<Span>): Map<number, WorkFold> {
  const runStart = new Map<number, number>();
  for (const r of runs) for (let i = r.start; i <= r.end; i++) runStart.set(i, r.start);
  const folds = new Map<number, WorkFold>();
  for (let user = 0; user < entries.length; user++) {
    if (entries[user].kind !== 'user') continue;
    let next = user + 1;
    while (next < entries.length && entries[next].kind !== 'user') next++;
    const live = running && next === entries.length;
    let limit = next;
    if (live) {
      // Keep the latest call (with its whole run) and the answer being written in view.
      let last = -1;
      for (let i = next - 1; i > user && last < 0; i--) {
        const kind = entries[i].kind;
        if (kind === 'tool' || kind === 'received' || runStart.has(i)) last = i;
      }
      if (last < 0) continue;
      limit = runStart.get(last) ?? last;
    } else {
      for (let i = user + 1; i < next; i++) if (closing.has(i)) limit = i;
    }
    const rows: number[] = [];
    let tools = 0;
    for (let i = user + 1; i < limit; i++) {
      const entry = entries[i];
      if (staysInView(entry)) continue;
      rows.push(i);
      if (entry.kind === 'tool') tools++;
    }
    if (!rows.length) continue;
    folds.set(rows[0], { user, start: rows[0], end: rows[rows.length - 1], rows, tools, running: live });
  }
  return folds;
}

/** How long turns took, measured while this app watched them; unknown for older turns. */
const durations = reactive(new Map<string, number>());
export const turnDuration = (key: string) => durations.get(key);
export function recordTurnDuration(key: string, seconds: number) {
  durations.set(key, seconds);
}

export function formatDuration(seconds: number) {
  const s = Math.max(1, Math.round(seconds));
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`;
}

/** "Worked for 12s · 5 tool calls" */
export function workLabel(fold: WorkFold, seconds: number | undefined) {
  const verb = fold.running ? 'Working' : 'Worked';
  const time = seconds === undefined ? verb : `${verb} for ${formatDuration(seconds)}`;
  const count = fold.tools ? `${fold.tools} tool call${fold.tools === 1 ? '' : 's'}` : `${fold.rows.length} step${fold.rows.length === 1 ? '' : 's'}`;
  return `${time} · ${count}`;
}
