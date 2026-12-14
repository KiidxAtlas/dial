// Which answers an Identity shaped, and what each drew on. Pure: no Vue or Tauri, so it is
// testable in node. Storage and recording live in identities.ts.

import type { Entry } from "./types";

/** One resource a turn carried (mirrors `TurnSource` in src-tauri/src/identities.rs). */
export interface TurnSource {
  kind: "agents" | "file" | "link" | "doc";
  label: string;
  path: string | null;
  /** Its text sat in the model's context for the turn; otherwise (a PDF, a big file) it counts once read. */
  inContext: boolean;
}

/** A prompt sent with an Identity on, and what that Identity carried at the time. */
export interface IdentityTurn {
  id: string;
  name: string;
  icon: string;
  accent: string;
  /** The prompt as sent, normalized by `promptKey`, to find its turn in the transcript. */
  prompt: string;
  sources: TurnSource[];
}

/** What to draw at one assistant entry: the Identity's name above it, and/or "Drew on" below it. */
export interface TurnMark {
  turn: IdentityTurn;
  label: boolean;
  drewOn: TurnSource[] | null;
}

export function promptKey(text: string): string {
  return text.replace(/\s+/g, " ").trim().slice(0, 400);
}

function baseName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/** Whether a tool call in the turn touched `path` (a `read` of an attached PDF, say). */
function touched(path: string, calls: string[]): boolean {
  const name = baseName(path);
  return calls.some((text) => text.includes(path) || (name.length > 4 && text.includes(name)));
}

/**
 * Pair each user prompt with the Identity record it was sent with (in order, by prompt text) and
 * mark the turn's answer: the first answer text gets the Identity's name, the last one, once the
 * turn is over, gets the resources it drew on: everything that was in context plus files it read.
 */
export function identityMarks(entries: readonly Entry[], records: readonly IdentityTurn[], running: boolean): Map<number, TurnMark> {
  const marks = new Map<number, TurnMark>();
  let next = 0;
  let turn: IdentityTurn | null = null;
  let first = -1;
  let last = -1;
  let calls: string[] = [];

  const close = (finished: boolean) => {
    if (!turn || first < 0) return;
    marks.set(first, { turn, label: true, drewOn: null });
    if (!finished) return;
    const drewOn = turn.sources.filter((s) => s.inContext || (s.path !== null && touched(s.path, calls)));
    if (!drewOn.length) return;
    const at = marks.get(last);
    if (at) at.drewOn = drewOn;
    else marks.set(last, { turn, label: false, drewOn });
  };

  for (const [index, entry] of entries.entries()) {
    if (entry.kind === "user") {
      close(true);
      const key = promptKey(entry.text);
      const found = records.findIndex((r, i) => i >= next && r.prompt === key
        && (entry.identityName == null || entry.identityName === r.name));
      turn = records[found] ?? null;
      if (found >= 0) next = found + 1;
      first = -1;
      last = -1;
      calls = [];
    } else if (entry.kind === "assistant" && entry.text.trim() && !entry.abandoned) {
      if (first < 0) first = index;
      last = index;
    } else if (entry.kind === "tool") {
      calls.push(`${entry.target}\n${entry.input?.text ?? ""}`);
    }
  }
  close(!running);
  return marks;
}

/** The speaker comes from the submitted turn, not the currently selected Identity. */
export function identityNames(entries: readonly Entry[]): Map<number, string> {
  const names = new Map<number, string>();
  let name: string | undefined = 'Dial';
  for (const [index, entry] of entries.entries()) {
    if (entry.kind === 'user') name = entry.identityName || 'Dial';
    else if (entry.kind === 'assistant' && name && entry.text.trim() && !entry.abandoned) {
      names.set(index, name);
      name = undefined;
    }
  }
  return names;
}
