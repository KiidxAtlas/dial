// Project the conversation before grouping the activity between visible messages.
import type { Review } from "./turnReview";
import type { Entry, ToolActivity, ToolEntry, TranscriptOutcome, TurnFiles, TurnLineCount } from "./types";
import { relativeTo } from './paths.ts';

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

/** Some engine cards fall back to a serialized (sometimes clipped) argument list.
 * Keep that evidence in the disclosure, never as a live announcement. */
export function structuredSummary(text: string): boolean {
  const payload = text.trimStart().replace(/^[\w.:-]+\s+/, '');
  if (payload.startsWith('[')) return /^\[\s*(?:["{\[\]]|(?:-?\d+(?:\.\d+)?|true|false|null)\s*[,\]]|$)/.test(payload);
  return /^\{\s*(?:"|\}|$)/.test(payload);
}

export function toolTarget(tool: ToolEntry): string {
  const target = tool.target.trim();
  if (!structuredSummary(target)) return target;
  if (target.length <= 4096) {
    try {
      const args = JSON.parse(target.slice(target.search(/\{|\[/)));
      for (const field of ['command', 'query', 'pattern', 'path', 'url', 'name', 'action']) {
        const value = args[field];
        if (typeof value === 'string' && value.trim() && !structuredSummary(value)) return value.trim();
      }
      if (Array.isArray(args.paths) && args.paths.length) return plural(args.paths.length, 'path');
    } catch { /* A clipped summary isn't necessarily complete JSON. */ }
  }
  return tool.changedPaths.join(', ');
}

function verboseCommand(target: string): boolean {
  return target.length > 72 || /[\r\n]/.test(target);
}

/** Keep short commands identifiable. Scripts and argument dumps belong in the receipt,
 * but never replace a failure, pending outcome or evidence of changed files. */
export function compactCommand(tool: ToolEntry): boolean {
  if (tool.activity !== "run" && tool.activity !== "verify") return false;
  if (tool.state !== "succeeded" || tool.images.length || tool.changedPaths.length) return false;
  if (tool.outcome && tool.outcome !== "commandSucceeded" && tool.outcome !== "checkPassed") return false;
  return verboseCommand(tool.target) || structuredSummary(tool.target);
}

/** A call that only watches a background job; its progress line starts with that job's status. */
export function waitsForJob(tool: Pick<ToolEntry, 'activity' | 'label'>): boolean {
  return tool.activity === 'jobs' && tool.label === 'Wait for';
}

export function liveActivity(tool: ToolEntry): string {
  const waiting = waitsForJob(tool);
  const phase = waiting ? 'Waiting for' : tool.label === 'Tools' ? 'Finding tools' : tool.activity === 'other' ? `Using ${tool.label}` : phaseOf(tool);
  const subject = toolTarget(tool);
  // A generated name says nothing; the progress line under it says what runs.
  if (waiting && /^(bg\d+|background job)$/.test(subject)) return 'Waiting for a background command…';
  // A running script can contain entire file bodies. Keep the command in its receipt.
  if ((tool.activity === 'run' || tool.activity === 'verify') && verboseCommand(subject)) return `${phase}…`;
  const target = subject.replace(/\s+/g, ' ');
  if (!target || target === tool.label) return `${phase}…`;
  return `${phase}${waiting ? ' ' : ' · '}${target.slice(0, 80)}…`;
}

/** The newest live call owns the progress meter. Count only its still-active peers. */
export function liveHeadline(run: ToolRun, current: ToolEntry): string {
  const label = current.editPreview ? 'Drafting changes…' : liveActivity(current);
  const others = run.tools.reduce((n, tool) => n + Number(tool.state === 'running' && tool !== current), 0);
  return others ? `${label} · ${others} more running` : label;
}

/** Calls that operate on a file can offer a link when the target is a single project path. */
export function namesFile(tool: Pick<ToolEntry, "activity">): boolean {
  return tool.activity === "read" || tool.activity === "edit" || tool.activity === "write";
}

/** A run can include reasoning-only assistant rows, never visible replies. */
export interface RunItem {
  index: number;
  entry: ToolEntry | ReceivedEntry | NoticeEntry | AssistantEntry;
}

export interface ToolRun {
  /** First and last indices, possibly spanning hidden bookkeeping. */
  start: number;
  end: number;
  /** Key the run's open state is stored under in `ui.expanded`; kept while the run grows. */
  key: string;
  tools: ToolEntry[];
  /** Net receipts only for files changed in a single run of this turn. */
  net?: Map<string, TurnLineCount>;
  /** The calls, received messages and status lines of the run, in transcript order. */
  items: RunItem[];
  reruns: Set<string>;
  recovered: Set<string>;
}

/** Status lines that are part of the work around them. Alerts, dividers (a compaction, a
 * context reset) and the notes you send mid-turn always stay in view. */
function incidental(entry: NoticeEntry) {
  return !entry.speechQueued && entry.noticeKind !== "steer" && (entry.lane === null || entry.lane === "context");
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

const duplicate: NoticeEntry = { kind: "notice", lane: null, noticeKind: "voice_duplicate", message: "" };

/** Hidden engine bookkeeping and placeholders for merged voice rows. */
export function bookkeeping(entry: Entry): boolean {
  if (entry.kind !== "notice") return false;
  // The engine sends decision-model activity in the divider lane; a decision to do nothing is not news.
  if (entry.noticeKind === "omni") return !entry.speechQueued && entry.lane !== "alert" && entry.message === "Omni · Strategy: none";
  return entry.lane === null && (entry.noticeKind === duplicate.noticeKind
    || (entry.noticeKind === null && !entry.speechQueued && BOOKKEEPING.some((line) => line.test(entry.message))));
}

/** A queued notice, a speech call and the written reply can arrive in any order. Match
 * one of each by exact text within a turn, never by a substring of a richer answer.
 * Keep the first position and all source indices for navigation and search. */
export function conversationEntries(entries: readonly Entry[]): Entry[] {
  const rows = entries.slice();
  const pending = new Map<string, { index: number; sources: Set<Entry["kind"]> }>();
  entries.forEach((entry, index) => {
    if (entry.kind === "user") pending.clear();
    let message: AssistantEntry;
    if (entry.kind === "assistant") {
      message = entry.speechQueued && !entry.voiceState ? { ...entry, voiceState: "queued" } : entry;
    } else if (entry.kind === "tool" && entry.spoken?.trim()) {
      const voiceState = entry.outcome === 'aborted' ? 'interrupted' : entry.state === 'running' ? 'speaking' : entry.state === 'succeeded' ? 'spoken' : 'unavailable';
      message = { kind: "assistant", text: entry.spoken, reasoning: "", streaming: false, abandoned: false, voiceState };
    } else if (entry.kind === "notice" && entry.speechQueued && entry.message.trim()) {
      message = { kind: "assistant", text: entry.message, reasoning: "", streaming: false, abandoned: false, voiceState: "queued" };
    } else return;

    rows[index] = message;
    const words = message.text.trim();
    if (!words || message.streaming || message.abandoned) return;
    const match = pending.get(words);
    if (!match || match.sources.has(entry.kind)) {
      pending.set(words, { index, sources: new Set([entry.kind]) });
      return;
    }
    const first = rows[match.index];
    if (first.kind !== "assistant") return;
    // Preserve the written reply's reasoning and prefer actual playback over queue state.
    rows[match.index] = {
      ...(entry.kind === "assistant" ? message : first),
      voiceState: entry.kind === "tool" ? message.voiceState : first.voiceState ?? message.voiceState,
    };
    match.sources.add(entry.kind);
    rows[index] = duplicate;
  });
  return rows;
}

/**
 * Consecutive calls and received messages form one run. Status lines between them join it;
 * ones before or after it stay in view. Reasoning-only rows can join once a call follows,
 * but assistant messages with visible text (including speech, diagrams and cards) always break the run.
 * Prompts, errors, alerts, dividers and calls that ask the user also break a run. `session`
 * scopes the key of a run that opens with a message or a reasoning-only row.
 */
export function toolRuns(entries: readonly Entry[], session: string | null = null, tracking?: Record<number, TurnFiles>, root = ''): Map<number, ToolRun> {
  const out = new Map<number, ToolRun>();
  let previous: ToolRun | undefined;
  /** Reasoning-only rows and status lines since the last call or message, held until another call follows. */
  let held: RunItem[] = [];
  const failures = new Map<string, { run: ToolRun; key: string }[]>();
  let asked = false;
  let receipt: TurnFiles | undefined;
  const owners = new Map<string, ToolRun | null>();
  function settle() {
    for (const count of receipt?.lineCounts ?? []) {
      const path = relativeTo(root, count.path);
      const run = owners.get(path);
      if (run) (run.net ??= new Map()).set(path, count);
    }
    owners.clear();
  }
  entries.forEach((entry, index) => {
    if (entry.kind === "user") {
      failures.clear();
      settle();
      receipt = tracking?.[index];
    }
    if (bookkeeping(entry)) return;
    if (entry.kind === "notice" && incidental(entry)) {
      if (previous || held.length) held.push({ index, entry });
      return;
    }
    if (entry.kind === "assistant" && !entry.text.trim()) {
      held.push({ index, entry });
      return;
    }
    if (entry.kind !== "received" && (entry.kind !== "tool" || entry.spoken?.trim())) {
      previous = undefined;
      held = [];
      return;
    }
    // Calls that wait on the user, or have a card, stand on their own instead of joining a burst.
    const asks = entry.kind === "tool" && (entry.activity === "ask" || !!entry.board);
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
      if (receipt?.lineCounts?.length) {
        for (const path of entry.changedPaths) {
          const key = relativeTo(root, path);
          owners.set(key, owners.has(key) && owners.get(key) !== previous ? null : previous);
        }
      }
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
  settle();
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
      && old.net?.size === run.net?.size && (!run.net || [...run.net].every(([path, count]) => old.net?.get(path) === count))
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
  invalidInvocation: { label: "Invalid call", plural: "invalid calls", tone: "failed" },
  unsupportedOperation: { label: "Unsupported operation", plural: "unsupported operations", tone: "failed" },
  providerUnavailable: { label: "Provider unavailable", plural: "calls with provider unavailable", tone: "neutral" },
  cancelled: { label: "Stopped", plural: "stopped", tone: "neutral" },
  expectedExit: { label: "Expected exit", plural: "expected exits", tone: "neutral" },
  commandFailed: { label: "Command failed", plural: "commands failed", tone: "failed" },
  checkFailed: { label: "Check failed", plural: "check runs failed", tone: "failed" },
  timedOut: { label: "Timed out", plural: "timed out", tone: "failed" },
  aborted: { label: "Stopped", plural: "stopped", tone: "neutral" },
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
  // Both mean someone ended the call, as in the terminal, so a run counts them together.
  if (tool.outcome === "aborted") return "cancelled";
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

/** `calls`: how many calls or messages the text stands for. */
type Part = { kind: Kind | "message"; text: string; calls: number };
const SUBJECT: Partial<Record<ToolActivity, string>> = {
  inspect: 'inspection', jobs: 'job action', verifyPlan: 'check plan review', plan: 'planning step', workers: 'worker action', ask: 'question',
};

function summaryParts(run: Pick<ToolRun, 'items'>): Part[] {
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
  return order.flatMap<Part>((k) => {
    if (k === "message") return { kind: k, text: `received ${plural(messages, "message")}`, calls: messages };
    const list = calls.get(k)!;
    if (k === 'other') {
      const counts = new Map<string, number>();
      for (const tool of list) {
        const subject = SUBJECT[tool.activity] ?? (tool.label === 'Tools' ? 'tool lookup' : `${tool.label} call`);
        counts.set(subject, (counts.get(subject) ?? 0) + 1);
      }
      return [...counts].map(([subject, n]) => ({ kind: k, text: plural(n, subject), calls: n }));
    }
    // Count attempts rather than claiming a result not borne out by every call.
    const completed = list.every(tool => tool.state === 'succeeded' && (!tool.outcome || OUTCOMES[tool.outcome]?.tone === 'passed'));
    const text = (() => {
      switch (k) {
        case "read": return !completed || list.some(tool => structuredSummary(tool.target) || !tool.target.trim()) ? plural(list.length, "read call") : `read ${plural(distinct(list.map((t) => t.target)) || list.length, "file")}`;
        case "search": return plural(list.length, "search", "searches");
        case "edit": {
          if (!completed || list.some(tool => !tool.changedPaths.length)) return plural(list.length, "edit call");
          return `edited ${plural(distinct(list.flatMap(tool => tool.changedPaths)), "file")}`;
        }
        case "run": return !completed ? plural(list.length, "command call") : `ran ${plural(list.length, "command")}`;
        case "check": return plural(list.length, "check call");
        case "web": return plural(list.length, "web lookup");
        case "image": {
          if (!completed || list.some(tool => !tool.images.length)) return plural(list.length, "image call");
          return `generated ${plural(distinct(list.flatMap(tool => tool.images)), "image")}`;
        }
      }
    })();
    return { kind: k, text, calls: list.length };
  });
}

const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** "Read 3 files, 2 searches, edited 2 files, ran 1 command, received 1 message", in the order the work happened. */
export function runSummary(run: Pick<ToolRun, 'items'>): string {
  return capital(summaryParts(run).map((p) => p.text).join(", "));
}

/** Inside mixed runs, tuck repeated routine successes behind one disclosure. Never
 * make the reader open a second identical summary for a homogeneous run. */
export function routineGroups(run: ToolRun) {
  const groups: { start: number; items: RunItem[]; label?: string }[] = [];
  const routine = ({ entry }: RunItem) => {
    if (entry.kind !== 'tool' || entry.state !== 'succeeded' || entry.images.length || entry.changedPaths.length
        || rowOutcome(entry, run.reruns.has(entry.key))) return;
    const k = kind(entry);
    if (k === 'read' || k === 'search' || k === 'run' || k === 'web') return k;
  };
  const { items } = run;
  let start = 0;
  for (let i = 0; i < items.length;) {
    const k = routine(items[i]);
    let end = i + 1;
    while (k && end < items.length && routine(items[end]) === k) end++;
    if (end - i >= 3 && end - i < items.length) {
      if (start < i) groups.push({ start, items: items.slice(start, i) });
      const calls = items.slice(i, end);
      groups.push({ start: i, items: calls, label: runSummary({ items: calls }) });
      start = end;
    }
    i = end;
  }
  if (start < items.length) groups.push({ start, items: start ? items.slice(start) : items });
  return groups;
}

/** A call that only moved the plan along. The steps themselves show what it did. */
export const planUpdate = (entry: Entry) => entry.kind === 'tool' && entry.activity === 'plan' && entry.state === 'succeeded' && !entry.images.length;

/** What you replied to a question, from its receipt: the choices and any text of your own. */
export function askReply(tool: ToolEntry): string | null {
  const text = tool.output?.text ?? '';
  if (text.startsWith('User skipped')) return 'You skipped the question';
  if (!text.startsWith('User answers:')) return null;
  const replies = text.split('\n').slice(1).flatMap(line => {
    try {
      const answer = JSON.parse(line);
      const chosen = Array.isArray(answer?.selectedOptions) ? answer.selectedOptions : [];
      return [...chosen, answer?.customInput].filter((part): part is string => typeof part === 'string' && !!part.trim());
    } catch { return []; }
  });
  return replies.length ? `You answered “${replies.join(', ')}”` : null;
}

/** One finished call in plain words, for the opened work. Its command or pattern is one click away. */
export function plainLabel(tool: ToolEntry): string {
  const name = toolTarget(tool).split(/[\\/]/).pop() ?? '';
  if (tool.state === 'running') return `${phaseOf(tool)}…`;
  if (tool.activity === 'ask') return askReply(tool) ?? 'Asked you a question';
  if (isCheck(tool)) {
    const tests = testsPassed(tool);
    if (tests) return `${plural(tests, 'test')} passed`;
    const named = tool.activity === 'verify' && tool.target.trim() && !verboseCommand(tool.target) && !structuredSummary(tool.target);
    const passed = tool.outcome === 'checkPassed' || tool.outcome === 'commandSucceeded';
    return `${passed ? 'Check passed' : 'Ran a check'}${named ? `: ${tool.target.trim()}` : ''}`;
  }
  switch (kind(tool)) {
    case 'run': return 'Ran a command';
    case 'search': return 'Searched the code';
    case 'web': return tool.activity === 'webSearch' ? 'Searched the web' : 'Opened a web page';
    case 'read': return name && tool.target.trim() && !structuredSummary(tool.target) ? `Read ${name}` : 'Read files';
    case 'edit': return tool.changedPaths.length > 1 ? plural(tool.changedPaths.length, 'file') : name || 'Edited a file';
    default: return tool.label;
  }
}

/** Opened work shows results first: checks, images, messages, reasoning, calls still running and, when the
 *  turn never answered, whatever stopped it. Everything routine shares one line after them. */
export function plainSections(run: Pick<ToolRun, 'items' | 'reruns' | 'recovered'>, answered: boolean) {
  const notable = ({ entry }: RunItem) => {
    if (entry.kind === 'received' || (entry.kind === 'assistant' && entry.reasoning)) return true;
    if (entry.kind !== 'tool') return false;
    return isCheck(entry) || entry.state === 'running' || !!resultImages(entry).length || !!entry.board || entry.activity === 'ask'
      || (!answered && (entry.state !== 'succeeded' || !!rowOutcome(entry, run.reruns.has(entry.key))));
  };
  const shown = run.items.filter(notable), rest = run.items.filter(item => !notable(item));
  const sections: { items: RunItem[]; label?: string }[] = shown.length ? [{ items: shown }] : [];
  if (rest.length === 1) sections.push({ items: rest });
  else if (rest.length) {
    const tools = rest.flatMap(({ entry }) => entry.kind === 'tool' ? [entry] : []);
    const failed = tools.filter(tool => !run.recovered.has(tool.key) && rowOutcome(tool, false)?.tone === 'failed').length;
    // The files are already named above it.
    const edits = tools.every(tool => kind(tool) === 'edit');
    sections.push({ items: rest, label: [(!edits && doneSummary(tools)) || 'Details', failed && `${failed} did not work`].filter(Boolean).join(' · ') });
  }
  return sections;
}

/** What a run changed, then what it looked at, then planning and other coordination. */
const WEIGHT: Record<Kind | "message", number> = { edit: 0, image: 1, check: 2, run: 3, web: 4, search: 5, read: 6, other: 7, message: 8 };

/** The run's headline: its weightiest `max` parts, then how many calls the rest made.
 *  "Edited 2 files, generated 1 image · 2 more". The full line is `runSummary`. */
export function runHeadline(run: ToolRun, max = 2): string {
  const parts = summaryParts(run).sort((a, b) => WEIGHT[a.kind] - WEIGHT[b.kind]);
  const head = capital(parts.slice(0, max).map((p) => p.text).join(", "));
  const rest = parts.slice(max).reduce((n, p) => n + p.calls, 0);
  return rest ? `${head} · ${rest} more` : head;
}

/** A call whose result says whether the work holds up, unlike an exploratory command. */
export const isCheck = (tool: ToolEntry) => tool.check || tool.activity === 'verify';

/** How many tests a passing check reported. `null` when its output does not say, was cut short,
 *  or mentions a failure. */
export function testsPassed(tool: ToolEntry): number | null {
  if (!isCheck(tool) || (tool.outcome !== 'checkPassed' && tool.outcome !== 'commandSucceeded')) return null;
  const text = tool.output?.text ?? '';
  if (text.length > 128 * 1024 || /\b(?:bytes|lines|output)\b[^\n]{0,40}\b(?:omitted|truncated)\b|\btruncated at\b/i.test(text)) return null;
  let total: number | null = null;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.replace(/\x1b\[[0-9;]*m/g, '').trim();
    if (!/^(?:test result: |Tests:?\s|[#ℹ] (?:pass|fail) \d|(?:=+ )?\d+ (?:passed|failed)\b)/.test(line)) continue;
    if (/\b[1-9]\d* failed\b|^[#ℹ] fail [1-9]/.test(line)) return null;
    const count = /(\d+) passed\b/.exec(line) ?? /^[#ℹ] pass (\d+)/.exec(line);
    if (count) total = (total ?? 0) + Number(count[1]);
  }
  return total || null;
}

/** What finished calls did, in plain words: "Read 4 files, searched the code". Calls that never
 *  ran are left out, and planning or coordination is not worth naming. */
export function doneSummary(tools: readonly ToolEntry[], max = Infinity): string {
  const calls = new Map<Kind, ToolEntry[]>();
  for (const tool of tools) {
    const ran = tool.state === 'succeeded' || tool.outcome === 'commandFailed' || tool.outcome === 'checkFailed';
    if (ran) calls.set(kind(tool), [...calls.get(kind(tool)) ?? [], tool]);
  }
  const n = (k: Kind) => calls.get(k)?.length ?? 0;
  const reads = calls.get('read') ?? [];
  const parts = [
    n('image') && `made ${plural(n('image'), 'image')}`,
    n('edit') && plural(n('edit'), 'edit'),
    n('web') && 'searched the web',
    n('read') && (reads.some(tool => !tool.target.trim() || structuredSummary(tool.target)) ? 'read files'
      : `read ${plural(new Set(reads.map(tool => tool.target)).size, 'file')}`),
    n('search') && 'searched the code',
    n('run') && `ran ${plural(n('run'), 'command')}`,
    n('check') && `ran ${plural(n('check'), 'check')}`,
  ].filter(part => typeof part === 'string');
  return capital(parts.slice(0, max).join(', '));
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
  binary?: boolean;
  overlap?: string | null;
  net?: boolean;
}

/** Line counts one call reports for its single changed file: a diff, or "(+4 -1)" in its receipt. */
function lineCounts(tool: ToolEntry): [number, number] | null {
  const out = tool.output;
  if (!out || (tool.activity && kind(tool) !== 'edit')) return null;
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

// Older journals retained hashline receipts but not their structured per-file data.
// Match a complete receipt header, not incidental numbers in the displayed source.
function recordedEdits(tool: ToolEntry, root: string) {
  const counts = new Map<string, [number, number]>();
  if (tool.activity !== 'edit' || tool.output?.caption !== 'result') return counts;
  const header = /^\[([^\r\n]+)#[\da-f]{4}\]\r?\n(?:\[Source raw SHA256:[\da-f]{64}\]\r?\n)?(?:\[Notebook cell-source projection\]\r?\n)?updated \(\+(\d+) -(\d+) lines\)\r?$/gim;
  for (const [, path, added, removed] of tool.output.text.matchAll(header)) {
    counts.set(relativeTo(root, path), [Number(added), Number(removed)]);
  }
  return counts;
}

function netFile(path: string, count: TurnLineCount): FileChange {
  if ('added' in count) return { path, added: count.added, removed: count.removed, net: true };
  return { ...count, path, added: null, removed: null };
}

/** Files the run changed, in first-change order, with the line counts its calls reported. */
export function runFiles(run: ToolRun, root = ''): FileChange[] {
  const files = toolFiles(run.tools, root);
  if (!run.net) return files;
  return files.map(file => {
    const count = run.net?.get(file.path);
    return count ? netFile(file.path, count) : file;
  });
}

/** Files `tools` changed, in first-change order, with the line counts the calls reported: the
 *  engine's per-file totals when it sent them, else what a single-file call's result shows. */
export function toolFiles(tools: ToolEntry[], root = ''): FileChange[] {
  const files = new Map<string, FileChange>();
  for (const tool of tools) {
    const reported = new Map(tool.lineCounts?.map(count => [relativeTo(root, count.path), count]));
    const paths = new Set(tool.changedPaths.map(path => relativeTo(root, path)));
    const legacy = paths.size > reported.size && paths.size > 1 ? recordedEdits(tool, root) : null;
    const guessed = paths.size === 1 && !reported.size ? lineCounts(tool) : null;
    for (const path of paths) {
      const file = files.get(path) ?? { path, added: null, removed: null };
      const known = reported.get(path);
      const counts: [number, number] | null = known ? [known.added, known.removed] : legacy?.get(path) ?? guessed;
      if (!counts) {
        file.added = file.removed = null;
      } else if (!files.has(path) || file.added !== null) {
        file.added = (file.added ?? 0) + counts[0];
        file.removed = (file.removed ?? 0) + counts[1];
      }
      files.set(path, file);
    }
  }
  return [...files.values()];
}

/** Images a call made for you. Ones it only looked at, such as its own screenshots, are not results. */
export function resultImages(tool: ToolEntry): string[] {
  if (tool.activity === 'image') return tool.images;
  return tool.changedPaths.length ? tool.images.filter(path => !path.startsWith('artifact://')) : [];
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
  const root = review.tracking ? review.root ?? '' : '';
  const calls = new Map<number, ToolEntry>();
  for (const file of review.files) for (const call of file.calls) calls.set(call.index, call.tool);
  const recorded = new Map(toolFiles([...calls].sort(([a], [b]) => a - b).map(([, tool]) => tool), root).map(file => [file.path, file]));
  const net = new Map(review.tracking?.lineCounts?.map(count => [relativeTo(root, count.path), count]));
  const files = review.files.map(({ path }) => {
    const count = net.get(path);
    if (count) return netFile(path, count);
    return recorded.get(path) ?? { path, added: null, removed: null };
  });
  const total = (pick: (file: FileChange) => number | null) =>
    files.some((f) => pick(f) !== null) ? files.reduce((n, f) => n + (pick(f) ?? 0), 0) : null;
  let passed = 0, failed = 0, unknown = 0;
  for (const run of toolRuns(review.checks.map(({ tool }) => tool)).values()) {
    for (const tool of run.tools) {
      if (run.recovered.has(tool.key)) continue;
      if (tool.outcome === "checkPassed" || tool.outcome === "commandSucceeded") passed++;
      else if (tool.outcome === "checkFailed" || tool.outcome === "commandFailed") failed++;
      // A call that finished without a recorded result (older transcripts) proved nothing either
      // way; ToolRow labels it "Finished, result not recorded", so it must not count as passed.
      else if (tool.outcome || tool.state === "running" || tool.state === "unknown" || tool.state === "succeeded") unknown++;
      else failed++;
    }
  }
  return { files, added: total((f) => f.added), removed: total((f) => f.removed), passed, failed, unknown };
}

/** "1 check passed", "3 checks: 1 failed, 2 passed", or that the turn ran no verification call at all. */
export function checksLabel({ passed, failed, unknown }: Pick<TurnSummary, "passed" | "failed" | "unknown">): string {
  const parts = [failed && `${failed} failed`, passed && `${passed} passed`, unknown && `${unknown} unknown`].filter(Boolean);
  if (!parts.length) return "No checks run";
  const total = plural(passed + failed + unknown, "check");
  if (parts.length === 1) return unknown ? `${total}, result unknown` : `${total} ${failed ? "failed" : "passed"}`;
  return `${total}: ${parts.join(", ")}`;
}
