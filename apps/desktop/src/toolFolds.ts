// Keep a burst of related activity (the tool calls between two messages, with the coordination
// messages and status lines that arrive among them) on one line, including while it runs. The
// line summarizes the burst; its rows open beneath it.
import type { Review } from "./turnReview";
import type { Entry, ToolActivity, ToolEntry, TranscriptOutcome } from "./types";

type ReceivedEntry = Extract<Entry, { kind: "received" }>;
type AssistantEntry = Extract<Entry, { kind: "assistant" }>;
type NoticeEntry = Extract<Entry, { kind: "notice" }>;

type Kind = "read" | "search" | "edit" | "run" | "check" | "web" | "image" | "other";

function kind(tool: ToolEntry): Kind {
  switch (tool.activity) {
    case "read": case "search": case "edit": case "run": case "web": case "image":
      return tool.activity;
    case "write": return "edit";
    case "verify": return "check";
    case "webSearch": return "web";
    default: return "other";
  }
}

const PHASE: Record<ToolActivity, string> = {
  read: "Reading", inspect: "Inspecting", search: "Searching", write: "Writing", edit: "Editing",
  run: "Running commands", jobs: "Managing jobs", verify: "Verifying", verifyPlan: "Reviewing the check plan",
  web: "Browsing the web", webSearch: "Searching the web", image: "Generating an image",
  plan: "Making the plan", workers: "Coordinating workers", ask: "Asking you", other: "Working",
};

/** What a call is doing, independent of the card label. */
export function phaseOf(tool: Pick<ToolEntry, "activity">): string {
  return PHASE[tool.activity];
}

/** Calls that operate on a file can offer a link when the target is a single project path. */
export function namesFile(tool: Pick<ToolEntry, "activity">): boolean {
  return tool.activity === "read" || tool.activity === "edit" || tool.activity === "write";
}

/** One transcript row a run folds away, with its index in the conversation. An assistant entry
 * here is a working note Dial wrote between calls, not the turn's answer. */
export interface RunItem {
  index: number;
  entry: ToolEntry | ReceivedEntry | NoticeEntry | AssistantEntry;
}

export interface ToolRun {
  /** Index of the first and last entry of the run; every entry between them is one of `items`. */
  start: number;
  end: number;
  /** Key the run's open state is stored under in `ui.expanded`; kept while the run grows. */
  key: string;
  tools: ToolEntry[];
  /** The calls, received messages and status lines of the run, in transcript order. */
  items: RunItem[];
  reruns: Set<string>;
  recovered: Set<string>;
}

/** Status lines that are part of the work around them. Alerts and dividers (a compaction, a
 * context reset) always stay in view. */
function incidental(entry: NoticeEntry) {
  return !entry.speechQueued && (entry.lane === null || entry.lane === "context");
}

/** Lines an engine prints for its own bookkeeping at the start of a turn: the model route and
 * limits, raw VCS state, the client's panels, peer counts and context use. The model gets them;
 * the sidebar, title bar and context meter already show what a person needs. */
const BOOKKEEPING = [
  /^Active runtime limits: /,
  /^Workspace VCS: /,
  /^Client context: /,
  /^\d+ other Dial session\(s\) active in this checkout\./,
  /^No other Dial sessions are active in this checkout\.$/,
  /^About \d+% of the context budget is used before automatic compaction\.$/,
];

/** A plain status line (no lane, no kind) that is engine bookkeeping, not shown in the transcript. */
export function bookkeeping(entry: Entry): boolean {
  return entry.kind === "notice" && entry.lane === null && entry.noticeKind === null && BOOKKEEPING.some((line) => line.test(entry.message));
}

/** Text compared loosely: Markdown marks, case and spacing aside. */
const plainWords = (text: string) => text.replace(/[*_`#>~[\]()]/g, "").replace(/\s+/g, " ").trim().toLowerCase();

/**
 * Speech calls whose words stand in the transcript as Dial's own message. Fold the receipt
 * instead when a Companion acknowledgment already displays that clip, or when a later
 * assistant message in the same turn repeats its words.
 */
export function spokenLines(entries: readonly Entry[]): Set<number> {
  const out = new Set<number>();
  let pending: { index: number; words: string }[] = [];
  let acknowledgment: string | undefined;
  const settle = () => {
    for (const { index } of pending) out.add(index);
    pending = [];
    acknowledgment = undefined;
  };
  entries.forEach((entry, index) => {
    if (entry.kind === "user") settle();
    else if (entry.kind === "notice" && entry.noticeKind === "companion_ack" && entry.speechQueued) {
      const words = plainWords(entry.message);
      // Streaming providers can create the tool row before the engine publishes the notice.
      const earlier = words ? pending.findIndex(line => line.words === words) : -1;
      if (earlier >= 0) pending.splice(earlier, 1);
      else acknowledgment = words;
    } else if (entry.kind === "tool" && entry.spoken?.trim()) {
      const words = plainWords(entry.spoken);
      // Other calls can appear before the speech receipt. Consume the acknowledgment only
      // for the matching call, so distinct speech and any later repetition stay visible.
      if (words && words === acknowledgment) acknowledgment = undefined;
      else pending.push({ index, words });
    } else if (entry.kind === "assistant" && entry.text.trim()) {
      acknowledgment = undefined;
      if (pending.length) {
        const said = plainWords(entry.text);
        pending = pending.filter(({ words }) => !said.includes(words));
      }
    }
  });
  settle();
  return out;
}

/** `spokenLines`, keeping `previous` while it holds the same rows. */
export function keepSpoken(previous: Set<number> | undefined, next: Set<number>): Set<number> {
  return previous?.size === next.size && [...next].every((i) => previous.has(i)) ? previous : next;
}

/**
 * Consecutive calls and received messages form one run. Status lines between them join it;
 * ones before or after it stay in view. Reasoning-only rows can join once a call follows,
 * but assistant messages with visible text (including diagrams and cards) always break the run,
 * and so do the speech calls in `spoken` (by default `spokenLines`), which show as messages.
 * Prompts, errors, alerts, dividers and calls that ask the user also break a run. `session`
 * scopes the key of a run that opens with a message or a reasoning-only row.
 */
export function toolRuns(entries: readonly Entry[], session: string | null = null, spoken: ReadonlySet<number> = spokenLines(entries)): Map<number, ToolRun> {
  const out = new Map<number, ToolRun>();
  let previous: ToolRun | undefined;
  /** Reasoning-only rows and status lines since the last call or message, held until another call follows. */
  let held: RunItem[] = [];
  const failures = new Map<string, { run: ToolRun; key: string }[]>();
  let asked = false;
  entries.forEach((entry, index) => {
    if (entry.kind === "user") failures.clear();
    if (bookkeeping(entry)) return;
    if (spoken.has(index)) {
      previous = undefined;
      held = [];
      return;
    }
    if (entry.kind === "notice" && incidental(entry)) {
      if (previous || held.length) held.push({ index, entry });
      return;
    }
    if (entry.kind === "assistant" && !entry.text.trim()) {
      held.push({ index, entry });
      return;
    }
    if (entry.kind !== "tool" && entry.kind !== "received") {
      previous = undefined;
      held = [];
      return;
    }
    // Calls that wait on the user stand on their own instead of joining a burst.
    const asks = entry.kind === "tool" && entry.activity === "ask";
    if (previous && !asks && !asked) {
      previous.items.push(...held, { index, entry });
      previous.end = index;
    } else if (!asks && held[0]?.entry.kind === "assistant") {
      const start = held[0].index;
      previous = { start, end: index, key: `fold:${session ?? "new"}:note:${start}`, tools: [], items: [...held, { index, entry }], reruns: new Set(), recovered: new Set() };
      out.set(start, previous);
    } else {
      const key = entry.kind === "tool" ? entry.key : `${session ?? "new"}:received:${index}`;
      previous = { start: index, end: index, key: `fold:${key}`, tools: [], items: [{ index, entry }], reruns: new Set(), recovered: new Set() };
      out.set(index, previous);
    }
    if (entry.kind === "tool") {
      previous.tools.push(entry);
      if (entry.retryKey) {
        const prior = failures.get(entry.retryKey) ?? [];
        if (entry.outcome === "checkFailed" || entry.outcome === "commandFailed") {
          prior.push({ run: previous, key: entry.key });
          failures.set(entry.retryKey, prior);
        } else if (prior.length && (entry.outcome === "checkPassed" || entry.outcome === "commandSucceeded")) {
          previous.reruns.add(entry.key);
          for (const { run, key } of prior) run.recovered.add(key);
          failures.delete(entry.retryKey);
        }
      }
    }
    held = [];
    asked = asks;
  });
  return out;
}

/**
 * `next`, keeping each run of `previous` that still folds the same rows. A new entry rebuilds
 * every run; without this each one is a new object, and its line is redrawn, although only the
 * last can have changed.
 */
export function keepRuns(previous: Map<number, ToolRun> | undefined, next: Map<number, ToolRun>): Map<number, ToolRun> {
  if (!previous) return next;
  const sameKeys = (a: Set<string>, b: Set<string>) => a.size === b.size && [...a].every(key => b.has(key));
  for (const [start, run] of next) {
    const old = previous.get(start);
    const same = old && old.key === run.key && old.end === run.end && old.items.length === run.items.length
      && sameKeys(old.reruns, run.reruns) && sameKeys(old.recovered, run.recovered)
      && old.items.every((item, i) => item.index === run.items[i].index && item.entry === run.items[i].entry);
    if (same) next.set(start, old);
  }
  return next;
}

export function runActivity(run: ToolRun) {
  let active: ToolEntry | undefined;
  let failed = 0;
  let unknown = 0;
  for (const tool of run.tools) {
    if (tool.state === "running") active = tool;
    else if (tool.state === "failed") failed++;
    else if (tool.state === "unknown") unknown++;
  }
  return { current: active ?? run.tools[run.tools.length - 1], running: !!active, failed, unknown };
}

type VisibleOutcome = TranscriptOutcome | "rerunPassed" | "rerunSucceeded";
const OUTCOMES: Record<VisibleOutcome, { label: string; plural: string; tone: "failed" | "passed" | "neutral" }> = {
  toolError: { label: "Tool error", plural: "tool errors", tone: "failed" },
  commandFailed: { label: "Command failed", plural: "commands failed", tone: "failed" },
  checkFailed: { label: "Check failed", plural: "check runs failed", tone: "failed" },
  timedOut: { label: "Timed out", plural: "timed out", tone: "failed" },
  aborted: { label: "Aborted", plural: "aborted", tone: "neutral" },
  blocked: { label: "Blocked", plural: "blocked", tone: "neutral" },
  skipped: { label: "Skipped", plural: "skipped", tone: "neutral" },
  checkIncomplete: { label: "Check not verified", plural: "check runs not verified", tone: "neutral" },
  checkReused: { label: "Prior pass reused", plural: "prior passes reused", tone: "neutral" },
  checkPassed: { label: "Check passed", plural: "check runs passed", tone: "passed" },
  commandSucceeded: { label: "Command succeeded", plural: "commands succeeded", tone: "passed" },
  rerunPassed: { label: "Passed on rerun", plural: "check runs passed on rerun", tone: "passed" },
  rerunSucceeded: { label: "Command succeeded on rerun", plural: "commands succeeded on rerun", tone: "passed" },
};

function visibleOutcome(tool: ToolEntry, rerun: boolean): VisibleOutcome | undefined {
  if (tool.outcome === "commandSucceeded") return rerun ? "rerunSucceeded" : undefined;
  if (tool.outcome === "checkPassed" && rerun) return "rerunPassed";
  return tool.outcome ?? (tool.state === "failed" ? "toolError" : undefined);
}

export function rowOutcome(tool: ToolEntry, rerun: boolean) {
  const kind = visibleOutcome(tool, rerun);
  return kind ? OUTCOMES[kind] : undefined;
}

/** The folded line shows current outcomes; the expanded rows retain the original attempts. */
export function runOutcomes(run: ToolRun) {
  const counts = new Map<VisibleOutcome, number>();
  for (const tool of run.tools) {
    if (run.recovered.has(tool.key)) continue;
    const kind = visibleOutcome(tool, run.reruns.has(tool.key));
    if (kind) counts.set(kind, (counts.get(kind) ?? 0) + 1);
  }
  return [...counts].map(([kind, n]) => ({ kind, tone: OUTCOMES[kind].tone, label: n === 1 ? OUTCOMES[kind].label : `${n} ${OUTCOMES[kind].plural}` }));
}

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

type Part = { kind: Kind | "message"; text: string };

function summaryParts(run: ToolRun): Part[] {
  const order: (Kind | "message")[] = [];
  const calls = new Map<Kind, ToolEntry[]>();
  let messages = 0;
  for (const { entry } of run.items) {
    if (entry.kind === "received") {
      if (!messages++) order.push("message");
      continue;
    }
    if (entry.kind !== "tool") continue;
    const k = kind(entry);
    if (!calls.has(k)) { order.push(k); calls.set(k, []); }
    calls.get(k)!.push(entry);
  }
  const distinct = (values: string[]) => new Set(values.filter(Boolean)).size;
  return order.map((k) => {
    if (k === "message") return { kind: k, text: `received ${plural(messages, "message")}` };
    const list = calls.get(k)!;
    const text = (() => {
      switch (k) {
        case "read": return `read ${plural(distinct(list.map((t) => t.target)) || list.length, "file")}`;
        case "search": return plural(list.length, "search", "searches");
        case "edit": {
          const files = distinct(list.flatMap((t) => (t.changedPaths.length ? t.changedPaths : [t.target])));
          return `edited ${plural(files || list.length, "file")}`;
        }
        case "run": return `ran ${plural(list.length, "command")}`;
        case "check": return plural(list.length, "check call");
        case "web": return plural(list.length, "web lookup");
        case "image": return `generated ${plural(list.reduce((n, t) => n + Math.max(1, t.images.length), 0), "image")}`;
        case "other": return `used ${plural(list.length, "tool")}`;
      }
    })();
    return { kind: k, text };
  });
}

const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** "Read 3 files, 2 searches, edited 2 files, ran 1 command, received 1 message", in the order the work happened. */
export function runSummary(run: ToolRun): string {
  return capital(summaryParts(run).map((p) => p.text).join(", "));
}

/** What a run changed, before what it looked at. */
const WEIGHT: Record<Kind | "message", number> = { edit: 0, image: 1, check: 2, run: 3, other: 4, web: 5, search: 6, read: 7, message: 8 };

/** The run's headline: its weightiest `max` parts, the rest as a count.
 *  "Edited 2 files, generated 1 image · 2 more". The full line is `runSummary`. */
export function runHeadline(run: ToolRun, max = 2): string {
  const parts = summaryParts(run).sort((a, b) => WEIGHT[a.kind] - WEIGHT[b.kind]);
  const head = capital(parts.slice(0, max).map((p) => p.text).join(", "));
  return parts.length > max ? `${head} · ${parts.length - max} more` : head;
}

/** "8 of 12 tests passed", "3/10" → 0.67, 0.3: a progress line's fraction, if it states one. */
export function progressFraction(text: string | null | undefined): number | null {
  const m = /(\d+)\s*(?:of|\/)\s*(\d+)/.exec(text ?? "");
  if (!m) return null;
  const [done, total] = [Number(m[1]), Number(m[2])];
  return total > 0 && done <= total ? done / total : null;
}

/** Test results for the progress bar; remaining tests haven't finished yet. */
export interface ProgressCounts { total: number; passed: number; skipped: number; failed: number; remaining: number }

/** A plain fraction is not a result. It either qualifies a result ("3 of 5 skipped")
 *  or counts all completed tests ("10/12 done, 2 skipped, 1 failed"). */
export function progressCounts(text: string | null | undefined): ProgressCounts | null {
  const line = text ?? "";
  const of = /(\d+)\s*(?:of|\/)\s*(\d+)(\s+(?:[a-z]+\s+)?(passed|failed|skipped)\b)?/i.exec(line);
  if (!of) return null;
  const [done, total] = [Number(of[1]), Number(of[2])];
  if (!(total > 0 && done <= total)) return null;
  const rest = line.slice(0, of.index) + line.slice(of.index + of[0].length);
  const count = (word: string) => {
    if (of[4]?.toLowerCase() === word) return done;
    const m = new RegExp(`(\\d+)\\s+(?:[a-z]+\\s+)?${word}`, "i").exec(rest);
    return m ? Number(m[1]) : null;
  };
  const passCount = count("passed"), failCount = count("failed"), skipCount = count("skipped");
  if (passCount === null && failCount === null && skipCount === null) return null;
  const failed = failCount ?? 0, skipped = skipCount ?? 0;
  const passed = passCount ?? (of[4] ? 0 : done - failed - skipped);
  const reported = passed + failed + skipped;
  if (passed < 0 || reported > total) return null;
  return { total, passed, skipped, failed, remaining: total - Math.max(done, reported) };
}

/** "8 passed · 1 failed · 3 remaining". */
export function progressCountsLabel({ passed, skipped, failed, remaining }: ProgressCounts): string {
  return [`${passed} passed`, skipped && `${skipped} skipped`, failed && `${failed} failed`, remaining && `${remaining} remaining`].filter(Boolean).join(" · ");
}

export interface FileChange {
  path: string;
  /** Lines added and removed, when the calls reported them. */
  added: number | null;
  removed: number | null;
  /** The counts are git's against the last commit, because no call reported them. */
  sinceCommit?: boolean;
}

/** Line counts one call reports for its single changed file: a diff, or "(+4 -1)" in its receipt. */
function lineCounts(tool: ToolEntry): [number, number] | null {
  const out = tool.output;
  if (!out) return null;
  if (out.caption === "diff") {
    let added = 0, removed = 0;
    for (const line of out.text.split("\n")) {
      if (line.startsWith("+") && !line.startsWith("+++")) added++;
      else if (line.startsWith("-") && !line.startsWith("---")) removed++;
    }
    return [added, removed];
  }
  // "(+4 -1)", "(-3)", and the engine's own "(+4 -1 lines)".
  const m = /\(\+(\d+)(?:\s*[-−](\d+))?(?: lines?)?\)|\([-−](\d+)(?: lines?)?\)/.exec(out.text);
  if (!m) return null;
  return [Number(m[1] ?? 0), Number(m[2] ?? m[3] ?? 0)];
}

const samePath = (a: string, b: string) => {
  const x = a.replace(/\\/g, "/"), y = b.replace(/\\/g, "/");
  return x === y || x.endsWith(`/${y}`) || y.endsWith(`/${x}`);
};

/** Files the run changed, in first-change order, with the line counts its calls reported. */
export function runFiles(run: ToolRun): FileChange[] {
  return toolFiles(run.tools);
}

/** Files `tools` changed, in first-change order, with the line counts the calls reported: the
 *  engine's per-file totals when it sent them, else what a single-file call's result shows. */
export function toolFiles(tools: ToolEntry[]): FileChange[] {
  const files = new Map<string, FileChange>();
  for (const tool of tools) {
    const reported = tool.lineCounts ?? [];
    const guessed = !reported.length && tool.changedPaths.length === 1 ? lineCounts(tool) : null;
    for (const path of tool.changedPaths) {
      const file = files.get(path) ?? { path, added: null, removed: null };
      const known = reported.find((c) => samePath(c.path, path));
      const counts: [number, number] | null = known ? [known.added, known.removed] : guessed;
      if (counts) {
        file.added = (file.added ?? 0) + counts[0];
        file.removed = (file.removed ?? 0) + counts[1];
      }
      files.set(path, file);
    }
  }
  return [...files.values()];
}

/** Images the run's calls wrote or viewed, each once. */
export function runImages(run: ToolRun): string[] {
  return [...new Set(run.tools.flatMap((t) => t.images))];
}

// ── A finished turn ──

export interface TurnSummary {
  /** Files the turn changed, in first-change order, with the line counts its calls reported. */
  files: FileChange[];
  /** Lines added and removed across those files; `null` when no call reported any. */
  added: number | null;
  removed: number | null;
  /** Verification attempts, excluding failures followed by a confirmed matching rerun. */
  passed: number;
  failed: number;
  unknown: number;
}

/** What a finished turn's receipts add up to, for the line that heads its summary. */
export function turnSummary(review: Review): TurnSummary {
  const calls = new Map<number, ToolEntry>();
  for (const file of review.files) for (const call of file.calls) calls.set(call.index, call.tool);
  const recorded = new Map(toolFiles([...calls].sort(([a], [b]) => a - b).map(([, tool]) => tool)).map(file => [file.path, file]));
  const files = review.files.map(({ path, calls: receipts }) => {
    const source = receipts.flatMap(({ tool }) => tool.changedPaths).find(p => p === path || p.replace(/\\/g, '/').endsWith(`/${path}`));
    return { added: null, removed: null, ...recorded.get(source ?? path), path };
  });
  const total = (pick: (file: FileChange) => number | null) =>
    files.some((f) => pick(f) !== null) ? files.reduce((n, f) => n + (pick(f) ?? 0), 0) : null;
  let passed = 0, failed = 0, unknown = 0;
  for (const run of toolRuns(review.checks.map(({ tool }) => tool)).values()) {
    for (const tool of run.tools) {
      if (run.recovered.has(tool.key)) continue;
      if (tool.outcome === "checkPassed" || tool.outcome === "commandSucceeded") passed++;
      else if (tool.outcome === "checkFailed" || tool.outcome === "commandFailed") failed++;
      else if (tool.outcome || tool.state === "running" || tool.state === "unknown") unknown++;
      else if (tool.state === "succeeded") passed++;
      else failed++;
    }
  }
  return { files, added: total((f) => f.added), removed: total((f) => f.removed), passed, failed, unknown };
}

/** "2 passed, 1 failed", or that the turn ran no verification call at all. */
export function checksLabel({ passed, failed, unknown }: Pick<TurnSummary, "passed" | "failed" | "unknown">): string {
  const parts = [failed && `${failed} failed`, passed && `${passed} passed`, unknown && `${unknown} unknown`].filter(Boolean);
  if (!parts.length) return "No checks run";
  return `${plural(passed + failed + unknown, "check")}: ${parts.join(", ")}`;
}
