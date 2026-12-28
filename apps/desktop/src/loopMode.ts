// `/loop` for Desktop: repeat a prompt in one chat after each settled turn. The grammar, budget and
// ordering follow `dial-agent`'s `modes/loop_runner.rs`. In memory only: a restart ends the loop.
import { computed, shallowReactive, shallowRef, watch } from "vue";
import { engine, showToast, snapshot } from "./bridge";
import { lastPrompt, readyForFollowUp, sameSessionWorker } from "./draftInput";
import { draftFor } from "./drafts";
import { engineCall, readable } from "./engineTools";
import { activeIdentityId } from "./identities";
import { queueFor } from "./queue";
import { typeIdFor, typeSessionOnScreen } from "./savedTypes";
import { canRetry } from "./sessionActions";
import { awaitingTurn } from "./submissions";
import type { OpenSnapshot, Snapshot } from "./types";
import { ui } from "./ui";

export type LoopLimit = { count: number } | { ms: number };
export interface LoopCondition { command: string; until: boolean }
export interface LoopArgs { limit?: LoopLimit; condition?: LoopCondition; prompt?: string }

/** Pause between a settled turn and the next run, so Stop can land first. */
const NEXT_RUN_DELAY_MS = 800;
const TICK_MS = 200;
const USAGE = "Usage: /loop [status|stop|count|duration] [--while|--until '<command>'] [prompt]. Examples: /loop 10, /loop 10m, /loop 20 --until 'bun test' fix the failing tests.";

// ── Grammar ───────────────────────────────────────────────────────────────────

function splitFirst(input: string): [string, string] {
  const at = input.search(/\s/);
  return at < 0 ? [input, ""] : [input.slice(0, at), input.slice(at).trim()];
}

function unitMs(unit: string): number | undefined {
  if (/^(s|secs?|seconds?)$/.test(unit)) return 1_000;
  if (/^(m|mins?|minutes?)$/.test(unit)) return 60_000;
  if (/^(h|hrs?|hours?)$/.test(unit)) return 3_600_000;
}

function positive(text: string, message: string): number {
  const amount = Number(text);
  if (!Number.isSafeInteger(amount) || amount < 1) throw new Error(message);
  return amount;
}

function durationOf(parts: [string, number][]): LoopLimit {
  const ms = parts.reduce((total, [amount, unit]) => total + positive(amount, "Loop duration must be positive.") * unit, 0);
  if (!Number.isSafeInteger(ms)) throw new Error("Loop duration is too large.");
  return { ms };
}

function takeLimit(input: string): [LoopLimit | undefined, string] {
  const [token, rest] = splitFirst(input);
  const lower = token.toLowerCase();
  // Prose ("keep going") or a leading flag, not an attempt at a limit.
  if (!/^[+-]?\d/.test(lower)) return [undefined, input];
  if (/^\d+$/.test(lower)) {
    // A bare integer is a count unless a time unit follows ("10 minutes").
    const [word, after] = splitFirst(rest);
    const unit = unitMs(word.toLowerCase());
    if (unit) return [durationOf([[lower, unit]]), after];
    return [{ count: positive(lower, "Loop count must be a positive integer.") }, rest];
  }
  if (!/^(\d+[a-z]+)+$/.test(lower)) throw new Error(USAGE);
  return [durationOf([...lower.matchAll(/(\d+)([a-z]+)/g)].map(([, amount, name]) => {
    const unit = unitMs(name);
    if (!unit) throw new Error("Loop duration unit must be seconds, minutes, or hours.");
    return [amount, unit];
  })), rest];
}

/** One shell word with quotes and backslash escapes honored, and the text after it. */
function shellWord(input: string, flag: string): [string, string] {
  let word = "", quote = "";
  for (let i = 0; i < input.length; i++) {
    const c = input[i];
    if (c === "\\" && quote !== "'") word += input[++i] ?? "";
    else if (quote) { if (c === quote) quote = ""; else word += c; }
    else if (c === "'" || c === '"') quote = c;
    else if (/\s/.test(c)) return [word, input.slice(i).trim()];
    else word += c;
  }
  if (quote) throw new Error(`${flag} has an unterminated quote.`);
  return [word, ""];
}

function takeCondition(input: string): [LoopCondition | undefined, string] {
  let rest = input, condition: LoopCondition | undefined;
  while (rest.startsWith("--")) {
    const flag = /^--[a-z][a-z-]*(?=\s|=|$)/.exec(rest)?.[0];
    if (flag !== "--while" && flag !== "--until") throw new Error(`Unknown /loop flag ${flag ?? splitFirst(rest)[0]}. ${USAGE}`);
    if (condition) throw new Error("Use only one of --while or --until.");
    const value = rest.slice(flag.length).replace(/^=/, "").trimStart();
    const [word, next] = shellWord(value, flag);
    const command = word.trim();
    if (!command || value.startsWith("-")) throw new Error(`${flag} needs a shell command. Quote it when it contains spaces: /loop ${flag} 'bun test'.`);
    condition = { command, until: flag === "--until" };
    rest = next;
  }
  return [condition, rest];
}

/** Parse `/loop` arguments; throws the message to show for unusable ones. */
export function parseLoop(args: string): LoopArgs {
  const [limit, afterLimit] = takeLimit(args.trim());
  const [condition, prompt] = takeCondition(afterLimit);
  return { limit, condition, prompt: prompt || undefined };
}

// ── State ─────────────────────────────────────────────────────────────────────

type Scope = Pick<OpenSnapshot, "workspace" | "sessionId" | "engineId">;
type Phase = "prompt" | "running" | "settling" | "next" | "condition" | "paused";

interface Loop extends LoopArgs {
  scope: Scope;
  phase: Phase;
  startedAt: number;
  /** Runs left of a count limit. */
  left: number;
  dueAt: number;
  /** Why an armed run is held, or why the loop paused. */
  reason: string;
  /** The condition allowed the armed run; a held run does not ask for consent again. */
  allowed: boolean;
  /** A run this loop sent, already counted, whose turn is not shown yet. */
  submitting: boolean;
  /** Advances whenever pending work (receipt, condition, send) must no longer apply. */
  epoch: number;
}

const active = shallowRef<Loop | null>(null);
const now = shallowRef(0);
let running = false;
let seenPrompt: ReturnType<typeof lastPrompt> = null;
/** Newest settled turn already accounted for, so an old receipt cannot vouch for a new turn. */
let receipt: Promise<string | null> = Promise.resolve(null);
let release = () => {};

function plural(n: number, unit: string) { return `${n} ${unit}${n === 1 ? "" : "s"}`; }

function duration(ms: number) {
  if (ms % 3_600_000 === 0) return plural(ms / 3_600_000, "hour");
  return ms % 60_000 === 0 ? plural(ms / 60_000, "minute") : plural(ms / 1_000, "second");
}

function clock(ms: number) {
  const s = Math.max(0, Math.floor(ms / 1_000));
  const h = Math.floor(s / 3_600), m = Math.floor(s / 60) % 60;
  return h ? `${h}h ${m}m` : m ? `${m}m ${s % 60}s` : `${s}s`;
}

function budget(loop: Loop): string {
  if (!loop.limit) return "No limit";
  if ("count" in loop.limit) return `${loop.left} of ${plural(loop.limit.count, "iteration")} remaining`;
  return `${clock(loop.startedAt + loop.limit.ms - now.value)} of ${duration(loop.limit.ms)} left`;
}

function next(loop: Loop): string {
  switch (loop.phase) {
    case "prompt": return "Your next prompt will repeat";
    case "running": case "settling": return "Next run starts after this turn";
    case "condition": return "Checking its condition before the next run";
    case "paused": return `${loop.reason} Your next prompt resumes it.`;
    case "next": return loop.reason || "Next run starts in a moment";
  }
}

/** What the status near the composer shows; null while no loop is on. */
export const loopStatus = computed(() => {
  const loop = active.value;
  if (!loop) return null;
  const { phase } = loop;
  return {
    state: phase === "paused" ? "paused" : phase === "running" || phase === "settling" ? "running" : "waiting",
    budget: budget(loop),
    next: next(loop),
    condition: loop.condition ? `${loop.condition.until ? "until" : "while"} \`${loop.condition.command}\` succeeds` : "",
    prompt: loop.prompt ?? "",
  };
});

export function loopStatusText(): string {
  const status = loopStatus.value;
  if (!status) return "Loop is off. /loop [count|duration] [prompt] starts one.";
  return [`Loop ${status.state}`, status.next, status.budget, status.condition, "/loop stop ends it"].filter(Boolean).join(" · ");
}

function exhausted(loop: Loop): boolean {
  if (!loop.limit) return false;
  return "count" in loop.limit ? loop.left <= 0 : Date.now() - loop.startedAt >= loop.limit.ms;
}

function end(message?: string) {
  if (active.value) active.value.epoch++;
  release();
  release = () => {};
  active.value = null;
  if (message) showToast(message);
}

/** Keep the loop and its remaining limit, but wait for the user's next prompt. */
function pause(loop: Loop, reason: string) {
  Object.assign(loop, { phase: "paused", reason, prompt: undefined, submitting: false, allowed: false, epoch: loop.epoch + 1 });
}

/** End the loop. A running turn continues; a condition still waiting for consent is denied. */
export function stopLoop(): boolean {
  const loop = active.value;
  if (!loop) return false;
  const snap = snapshot.value;
  if (loop.phase === "condition" && loop.condition && sameSessionWorker(snap, loop.scope)) {
    const { command } = loop.condition;
    for (const request of snap.approvals) {
      if (request.tool === "loop condition" || (request.tool === "bash" && request.summary.includes(command))) {
        void engine.approve(snap, request.approvalId, "deny");
      }
    }
  }
  end();
  return true;
}

/** Start a loop in this chat, replacing one already on. Throws before changing anything. */
export function startLoop(snap: OpenSnapshot, args: string) {
  const parsed = parseLoop(args);
  if (ui.typeOpen && !typeSessionOnScreen()) throw new Error("Close the open type before starting a loop in this chat.");
  if (!sameSessionWorker(snapshot.value, snap)) throw new Error("The chat changed. Start the loop again.");
  stopLoop();
  now.value = Date.now();
  const loop: Loop = shallowReactive({
    ...parsed,
    scope: { workspace: snap.workspace, sessionId: snap.sessionId, engineId: snap.engineId },
    phase: parsed.prompt ? "next" : "prompt",
    startedAt: now.value,
    left: parsed.limit && "count" in parsed.limit ? parsed.limit.count : 0,
    dueAt: Infinity, reason: "", allowed: false, submitting: false, epoch: 0,
  });
  active.value = loop;
  running = snap.turnRunning;
  seenPrompt = lastPrompt(snap);
  // Synchronous: a turn may start and settle before the next render.
  const unwatch = watch(snapshot, observe, { flush: "sync" });
  const timer = setInterval(tick, TICK_MS);
  release = () => { unwatch(); clearInterval(timer); };

  const known = newestTurn(loop.scope).then(turn => turn?.id ?? null);
  receipt = known;
  const { epoch } = loop;
  known.then(() => {
    if (loop.prompt && active.value === loop && loop.epoch === epoch) void submit(loop);
  }, error => {
    if (active.value === loop) end(`Loop stopped: this chat's turn results are unavailable. ${readable(error)}`);
  });
}

// ── Turns ─────────────────────────────────────────────────────────────────────

async function newestTurn(scope: Scope): Promise<{ id: string; outcome: string } | undefined> {
  const data = await engineCall<{ session_id: string; turns: { id: string; outcome: string }[] }>(
    "evidence", { action: "turns" }, scope.workspace.root, { sessionId: scope.sessionId, engineId: scope.engineId });
  if (!Array.isArray(data?.turns) || (scope.sessionId && data.session_id !== scope.sessionId)) throw new Error("The turn result could not be read.");
  return data.turns[0];
}

function observe(snap: Snapshot | null) {
  const loop = active.value;
  if (!loop) return;
  // A new chat gets its id with its first prompt; that is still the same chat.
  if (!loop.scope.sessionId && snap?.sessionId && snap.workspace?.root === loop.scope.workspace.root && snap.engineId === loop.scope.engineId) {
    loop.scope = { ...loop.scope, sessionId: snap.sessionId };
  }
  if (!sameSessionWorker(snap, loop.scope)) return end("Loop stopped because the chat, project or engine changed.");

  const prompt = lastPrompt(snap);
  const started = snap.turnRunning && !running;
  // Snapshots are coalesced, so a short run can be over before it is ever shown running.
  const missed = loop.submitting && !snap.turnRunning && !running && prompt !== seenPrompt;
  const settled = running && !snap.turnRunning;
  if (started || missed) {
    loop.epoch++;
    loop.allowed = false;
    if (loop.submitting) loop.submitting = false;
    else if (prompt && prompt !== seenPrompt && prompt.text.trim()) {
      // The user's own prompt becomes the one to repeat and spends a run.
      loop.prompt = prompt.text;
      loop.left = Math.max(0, loop.left - 1);
      loop.phase = "running";
    }
    if (loop.phase !== "paused" && loop.prompt) Object.assign(loop, { phase: "running", reason: "" });
  }
  running = snap.turnRunning;
  seenPrompt = prompt;
  if (settled || missed) void settle(loop, snap);
}

/** Only a turn known to have ended without needing the user arms the next run. */
async function settle(loop: Loop, snap: OpenSnapshot) {
  const waiting = loop.phase === "running";
  if (waiting) loop.phase = "settling";
  const epoch = ++loop.epoch;
  const before = receipt;
  const newest = newestTurn(loop.scope);
  // Keep the last known turn if this read fails.
  receipt = newest.then(turn => turn?.id ?? null).catch(() => before);
  let outcome: string | undefined;
  try {
    const [turn, known] = await Promise.all([newest, before]);
    if (turn && turn.id !== known) outcome = turn.outcome;
  } catch { /* Unknown, handled below. */ }
  if (!waiting || active.value !== loop || loop.epoch !== epoch) return;
  if (exhausted(loop)) return end("Loop limit reached. The loop is off.");
  if (canRetry(snap) || outcome === "failed") pause(loop, "The last turn failed.");
  else if (outcome === "interrupted") pause(loop, "The last turn was stopped.");
  else if (outcome === "completed" || outcome === "incomplete") {
    Object.assign(loop, { phase: "next", reason: "", dueAt: Date.now() + NEXT_RUN_DELAY_MS });
  } else if (outcome && outcome !== "unknown") pause(loop, "The last turn is waiting for you.");
  else pause(loop, "The last turn's result is unknown.");
}

/** The user's own input goes before an automatic repeat. */
function holdReason(snap: OpenSnapshot): string {
  const queue = queueFor(snap), draft = draftFor(snap);
  if (queue.items.length || queue.sending || queue.saving) return "Next run waits for your queued follow-ups";
  if (draft.text.trim() || draft.attachments.length || draft.pending || draft.reading) return "Next run waits until you send or clear your draft";
  if (queue.loading || draft.loading || draft.sending || awaitingTurn(snap) || !readyForFollowUp(snap, snap)) return "Next run waits until this chat is ready";
  return "";
}

function tick() {
  now.value = Date.now();
  const loop = active.value, snap = snapshot.value;
  if (loop?.phase !== "next" || now.value < loop.dueAt || !sameSessionWorker(snap, loop.scope)) return;
  if (exhausted(loop)) return end("Loop limit reached. The loop is off.");
  loop.reason = holdReason(snap);
  if (loop.reason) return;
  if (loop.condition && !loop.allowed) void check(loop, loop.condition);
  else void submit(loop);
}

async function check(loop: Loop, condition: LoopCondition) {
  loop.phase = "condition";
  const epoch = ++loop.epoch;
  const { scope } = loop;
  let stop = "";
  try {
    const reply = await engineCall<{ approved: boolean; exit_code?: number | null; interrupted?: boolean }>(
      "loop_condition", { command: condition.command }, scope.workspace.root, { sessionId: scope.sessionId, engineId: scope.engineId });
    if (reply?.approved !== true) stop = "its condition was not allowed to run";
    else if (reply.interrupted !== false) stop = "its condition was interrupted";
    else if (reply.exit_code !== 0 && reply.exit_code !== 1) stop = "its condition gave no usable result";
    else if ((reply.exit_code === 0) === condition.until) stop = condition.until ? "its condition is now satisfied" : "its condition no longer holds";
  } catch (error) {
    stop = `its condition could not run. ${readable(error)}`;
  }
  if (active.value !== loop || loop.epoch !== epoch) return;
  if (stop) return end(`Loop stopped: ${stop}`);
  // The user may have typed or queued something meanwhile: the next tick checks again.
  Object.assign(loop, { phase: "next", allowed: true });
}

async function submit(loop: Loop) {
  const { scope, prompt } = loop;
  if (!prompt) return;
  loop.left = Math.max(0, loop.left - 1);
  Object.assign(loop, { phase: "running", reason: "", allowed: false, submitting: true });
  const root = scope.workspace.root;
  const accepted = await engine.send(prompt, [], {
    workspaceRoot: root, sessionId: scope.sessionId, engineId: scope.engineId,
    typeId: typeIdFor(scope.sessionId), identityId: activeIdentityId(root, scope.sessionId),
  });
  if (!accepted && active.value === loop && loop.submitting) pause(loop, "The next run was not sent.");
}
