// Typed slash commands with their arguments (`/goal set …`, `/effort high`, `/skills install …`),
// run the way the terminal runs them: each one calls the engine method `get_available_commands`
// names for it, and the answer shows in the command panel. Commands only the terminal serves run
// for real in the Terminal panel (`dial '/cmd args'` opens the terminal UI and runs it there).

import { markRaw, ref } from "vue";
import { sameSessionWorker } from "./draftInput";
import { draftFor } from "./drafts";
import { branchStart, type BranchTree, type BranchView } from "./sessionBranches";
import { ask } from "./confirmation";
import { checkpointPreview } from "./diff";
import { dismissToast, engine, folders, openExternal, sessionToolsApi, setupApi, showToast, snapshot, undoPreview, type TerminalTask } from "./bridge";
import { workspaceGitApi, type ReviewTarget } from "./workspaceGitApi";
import { clearChat, newChat } from "./freshChat";
import { copyText } from "./sessionActions";
import { addToPrompt } from "./workspace";
import { applySaved, engineCall, engineTooOld, fastStatus, isRetiredBuiltin, loadModes, noteGoal, readable, changeSession, setMode, setPlanMode, type EngineCommand, type SessionScope } from "./engineTools";
import { canCompact, canRetry, canUndo, chatAvailability, moveChatToProject, openSession, startRename } from "./sessionActions";
import { editQueued, queueFor, removeQueued } from "./queue";
import { loopStatus, loopStatusText, startLoop, stopLoop } from "./loopMode";
import { showPanel, showSidebar } from "./workspace";
import { ui, type SettingsTab } from "./ui";
import { saveSchedule, typedSchedule } from "./schedules";
import { collabView, contextView, costView, projectRow, statusView } from "./commandViews";
import type { OpenSnapshot } from "./types";
import type { ProjectUnderstandingReport } from "./projectUnderstanding";
import { undoPreviewText, undoText } from "./undoReport";
import { workerDraftDetail, workerStatus } from "./activityWatch";

// ── The command panel ─────────────────────────────────────────────────────────

export interface ResultAction { label: string; run: () => void; danger?: boolean }
export interface ResultRow { title: string; detail?: string; actions?: ResultAction[] }
export interface CommandResult {
  title: string;
  /** Running; the panel shows a spinner. */
  busy?: boolean;
  error?: string;
  text?: string;
  rows?: ResultRow[];
  branches?: BranchView;
  /** The raw reply, for "Show raw". */
  data?: unknown;
}

export const commandResult = ref<CommandResult | null>(null);

function showResult(result: CommandResult) {
  commandResult.value = result;
}

function sessionScope(snap: OpenSnapshot): SessionScope {
  return { sessionId: snap.sessionId, engineId: snap.engineId };
}

/** Only the operation that still owns the sheet may replace its contents. */
async function sheet<T>(title: string, work: () => Promise<T>, render: (value: T) => Partial<CommandResult> | null) {
  showResult({ title, busy: true });
  const operation = commandResult.value;
  try {
    const value = await work();
    if (commandResult.value === operation) {
      const shown = render(value);
      commandResult.value = shown === null ? null : { title, data: value, ...shown };
    }
    return value;
  } catch (error) {
    if (commandResult.value === operation) showResult({ title, error: readable(error) });
    return null;
  }
}

/** Call `method`, showing progress, then the reply (`render` picks what to show). */
function call(
  title: string,
  method: string,
  params: Record<string, unknown> = {},
  render: (reply: any) => Partial<CommandResult> | null = reply => ({ text: describe(reply) }),
  root?: string,
  scope?: SessionScope,
) {
  return sheet(title, () => engineCall<any>(method, params, root, scope), render);
}

export function openScheduleLog(root: string, id: string) {
  return call(`Schedule log · ${id}`, "schedule_log", { id }, (reply) => ({
    text: !reply.found ? `No runs logged for ${id}.`
      : [reply.truncated ? "Showing the latest saved output.\n" : "", reply.text || "The log is empty."].join(""),
  }), root);
}

function compact(snap: OpenSnapshot, method?: string, instructions?: string) {
  return sheet(method === "handoff" ? "Handoff" : "Compact",
    () => engine.compactWithOptions(snap, method, instructions),
    reply => ({ text: reply?.context_reset ? "Started a fresh context with a handoff summary."
      : reply?.compacted ? "The chat was compacted." : textOf(reply?.outcome ?? reply) }));
}

/** A reply as readable text: `key: value` lines, nested by indentation, long lists cut. */
export function describe(value: unknown, depth = 0): string {
  const pad = "  ".repeat(depth);
  if (value == null) return `${pad}—`;
  if (typeof value === "string") return value.length > 4000 ? `${value.slice(0, 4000)}…` : value;
  if (typeof value !== "object") return String(value);
  if (Array.isArray(value)) {
    if (!value.length) return `${pad}(none)`;
    const shown = value.slice(0, 60).map((item) =>
      item && typeof item === "object" ? `${pad}-\n${describe(item, depth + 1)}` : `${pad}- ${describe(item)}`,
    );
    if (value.length > 60) shown.push(`${pad}… ${value.length - 60} more`);
    return shown.join("\n");
  }
  const entries = Object.entries(value as Record<string, unknown>);
  if (!entries.length) return `${pad}(empty)`;
  return entries
    .map(([key, v]) => {
      const label = key.replace(/_/g, " ");
      if (v && typeof v === "object" && (Array.isArray(v) ? v.length : Object.keys(v).length))
        return `${pad}${label}:\n${describe(v, depth + 1)}`;
      const text = describe(v);
      return text.includes("\n") ? `${pad}${label}:\n${text.replace(/^/gm, pad + "  ")}` : `${pad}${label}: ${text}`;
    })
    .join("\n");
}

/** The engine's human text when a reply carries one, else the whole reply described. */
function textOf(reply: any): string {
  for (const key of ["text", "message", "output", "report", "summary", "answer"]) {
    if (typeof reply?.[key] === "string" && reply[key].trim()) return reply[key];
  }
  return describe(reply);
}

// ── The Terminal panel ────────────────────────────────────────────────────────

/** A slash command for a dedicated engine PTY, never input to the user's shell. */
export const terminalRequest = ref<{ task: TerminalTask; root: string } | null>(null);
/** A server `/mcp login <server>` named; the Extensions page signs in to it and clears this. */
export const mcpLoginRequest = ref("");

export function openTaskTerminal(task: TerminalTask, root: string) {
  if (terminalRequest.value) return showToast("A command is already opening");
  terminalRequest.value = { task, root };
  ui.settingsOpen = false;
  ui.inspectorOpen = true;
  showPanel("terminal");
}

const PROJECT_TERMINAL_COMMANDS = new Set(["/git", "/wt", "/changes", "/commit", "/setup", "/update", "/providers", "/peers", "/security", "/schedule", "/learn", "/weights", "/autoresearch", "/understanding", "/usage", "/code-history", "/gc", "/marketplace", "/changelog"]);

export function terminalBlocker(name: string) {
  return PROJECT_TERMINAL_COMMANDS.has(name) ? "" : `${name} cannot run against this chat from a separate terminal. Run it in the owning chat instead.`;
}

export function runInTerminal(command: string) {
  const root = snapshot.value?.workspace?.root;
  if (!root) return showToast("Open a project first");
  // This launcher starts an independent engine. Only project/global commands may use it;
  // never let a missing method (including on an older engine) silently change the target chat.
  const name = command.trim().split(/\s+/, 1)[0];
  const reason = terminalBlocker(name);
  if (reason) return showToast(reason);
  openTaskTerminal({ kind: "slash", command: command.trim() }, root);
}

// ── Arguments ─────────────────────────────────────────────────────────────────

/** Split arguments on spaces, keeping "quoted text" and 'quoted text' together. */
export function words(text: string): string[] {
  const out: string[] = [];
  const re = /"((?:[^"\\]|\\.)*)"|'([^']*)'|(\S+)/g;
  for (let m: RegExpExecArray | null; (m = re.exec(text)); ) {
    // Backslashes are path separators, including a UNC prefix. Only a run before a quote
    // escapes it (or itself); the final closing quote is outside capture group 1.
    out.push(m[1] !== undefined
      ? m[1].replace(/\\+(?="|$)/g, slashes => "\\".repeat(Math.floor(slashes.length / 2)))
      : m[2] ?? m[3]);
  }
  return out;
}

/** Text after the first `n` words, as typed. */
function after(text: string, n: number) {
  let rest = text.trim();
  for (let i = 0; i < n; i++) rest = rest.replace(/^("(?:[^"\\]|\\.)*"|'[^']*'|\S+)\s*/, "");
  return rest;
}

const ON = ["on", "enable", "enabled", "true", "yes"];
const OFF = ["off", "disable", "disabled", "false", "no"];

function onOff(word: string | undefined): boolean | null {
  const w = (word ?? "").toLowerCase();
  return ON.includes(w) ? true : OFF.includes(w) ? false : null;
}

async function confirm(message: string, title: string, okLabel = "Continue") {
  return ask(message, { title, kind: "warning", okLabel, cancelLabel: "Cancel" }).catch(() => false);
}

function settingsAt(tab: SettingsTab) {
  ui.settingsTab = tab;
  ui.settingsOpen = true;
}

function usage(name: string, text: string) {
  showToast(`Usage: /${name} ${text}`);
}

// ── Commands ──────────────────────────────────────────────────────────────────

export interface RunContext {
  snap: OpenSnapshot;
  name: string;
  /** Everything typed after the command name. */
  rest: string;
  args: string[];
  rpc?: EngineCommand["rpc"];
}

type Handler = (c: RunContext) => unknown;

/** Queue a folder change behind a running turn; `null` when the session is idle. */
function folderAfterTurn(method: "add_dir" | "remove_dir", path: string) {
  const snap = snapshot.value as OpenSnapshot | null;
  if (!snap?.turnRunning) return null;
  const [did, what] = method === "add_dir" ? ["Adding", "Could not add the folder"] : ["Removing", "Could not remove the folder"];
  showToast(`${did} ${path} after this turn`);
  return changeSession(snap, method, { path }, what);
}

const TOGGLES: Record<string, { mode: string; label: string }> = {
  slow: { mode: "slow", label: "Slow mode" },
  "extended-context": { mode: "extended_context", label: "Extended context" },
  drafter: { mode: "drafter", label: "Prompt drafting" },
  "external-thinking": { mode: "external_thinking", label: "Private thinking" },
};

async function modeStatus(title: string, pick: (m: any) => unknown) {
  const m = await loadModes();
  if (m) showResult({ title, text: describe(pick(m)), data: m });
}

// Resolve to an explicit target: the native queue replaces earlier changes to the same mode.
async function toggleMode(snap: OpenSnapshot, name: string) {
  const root = snap.workspace.root, { sessionId, engineId } = sessionScope(snap);
  const m = await loadModes();
  if (!m || snapshot.value?.workspace?.root !== root || snapshot.value.sessionId !== sessionId || snapshot.value.engineId !== engineId) {
    showToast(`Could not check /${name} for this chat. Try again.`);
    return;
  }
  if (name === "plan") return setPlanMode(!m.plan, `Plan mode ${m.plan ? "off" : "on"}`);
  if (name === "fast") {
    const state = fastStatus(m) === "off" ? "on" : "off";
    return setMode({ mode: "fast", state }, `Fast mode ${state}`);
  }
  const { mode, label } = TOGGLES[name];
  const enabled = !(mode === "slow" ? m.settings.slow_mode : mode === "drafter" ? m.settings.turn_optimizer : m.settings.extended_context);
  return setMode({ mode, enabled }, `${label} ${enabled ? "on" : "off"}`);
}

function toggle(name: string): Handler {
  const { mode, label } = TOGGLES[name];
  return async ({ snap, args }) => {
    const action = args[0]?.toLowerCase();
    if (mode !== "external_thinking" && (!args.length || action === "toggle")) {
      await toggleMode(snap, name);
      return;
    }
    if (mode === 'slow' && action === 'status')
      return modeStatus(label, m => m.settings.slow_mode ? 'Slow mode is on (flex tier).' : 'Slow mode is off.');
    if (mode === 'extended_context' && action === 'status')
      return modeStatus(label, m => `Extended context is ${m.settings.extended_context ? 'on' : 'off'}.`);
    if (mode === 'drafter' && action === 'status')
      return modeStatus(label, m => m.settings.turn_optimizer
        ? 'On: each drafted instruction is shown for acceptance before sending. /drafter off sends your original messages directly.'
        : 'Off: your original messages go directly to the agent. /drafter on enables drafting and review.');
    if (!args.length || action === "status")
      return modeStatus(label, (m) => ({ [label]: m.modes?.[mode] ?? m.settings?.[mode] ?? m[mode] }));
    const enabled = onOff(args[0]);
    if (enabled === null) return usage(name, "[on|off|status]");
    await setMode({ mode, enabled }, `${label} ${enabled ? "on" : "off"}`);
  };
}

async function sessionByPrefix(prefix: string, root: string) {
  try {
    return await engineCall<{ session_id: string }>("resolve_session", { prefix }, root);
  } catch (error) {
    if (!engineTooOld(error) && !/does not support.*resolve_session/i.test(String(error))) throw error;
    // Older engines can prove uniqueness only if a single reply covers the whole project.
    const page = await engineCall<{ sessions: { session_id: string }[]; total: number; next_offset?: number | null }>("list_sessions", { limit: 500, include_empty: true }, root);
    if (page.next_offset != null || page.sessions.length !== page.total) throw new Error("Update the engine to open a chat by prefix in this project, or select it in the sidebar.");
    const found = page.sessions.filter(s => s.session_id.startsWith(prefix));
    if (found.length !== 1) throw new Error(found.length ? "Chat id prefix is ambiguous; use a longer id" : `No chat starts with ${prefix}`);
    return found[0];
  }
}

/** The side answer one `/btw` run follows. Engine thread ids restart at "1" in every session, so the
 *  identity is the workspace and session that asked, plus the thread id, the exchange slot it will be
 *  saved at, its question, and the thread's anchor (the session branch it was asked from). */
interface SideTarget { root: string; session: string | null; thread: string; index: number; question: string; anchor: string | null }
interface SideListReply {
  threads?: { id: string; anchor?: string | null; exchanges?: { question: string; answer: string; outcome: string }[] }[];
  streaming?: { thread_id: string; question: string; answer: string } | null;
}

/** Bumped by each accepted `/btw`; a poller stops once a newer one has started. */
let sideRun = 0;

/** The target of an accepted `ask`, from its reply's projection; null when the reply names none. */
function sideTarget(snap: OpenSnapshot, reply: any): SideTarget | null {
  const live = reply?.state?.streaming as SideListReply["streaming"];
  if (typeof live?.thread_id !== "string" || typeof live?.question !== "string") return null;
  const thread = (reply.state.threads as SideListReply["threads"])?.find((t) => t.id === live.thread_id);
  if (!Array.isArray(thread?.exchanges)) return null;
  return {
    root: snap.workspace.root,
    session: snap.sessionId ?? null,
    thread: live.thread_id,
    index: thread.exchanges.length,
    question: live.question,
    anchor: thread.anchor ?? null,
  };
}

/** Whether `session` in `root` is still the one shown. */
function sideShown(root: string, session: string | null) {
  const now = snapshot.value;
  return now?.workspace?.root === root && (now.sessionId ?? null) === session;
}

/** Whether the session that asked is still the one shown. */
function sideIsCurrent(target: SideTarget) {
  return sideShown(target.root, target.session);
}

/** How a saved exchange reads in the panel; the engine's own wording for non-answers. */
const SIDE_OUTCOME_TEXT: Record<string, (answer: string) => string> = {
  answered: (answer) => answer,
  cancelled: (answer) => `cancelled; partial answer:\n${answer}`,
  interrupted: (answer) => `interrupted; partial answer:\n${answer}`,
  failed: (answer) => `error: ${answer}`,
};

/** Follows one `/btw` until its own exchange is saved. There is no poll cap: a long answer keeps
 *  streaming, and the run ends on its saved exchange, a dropped job, a failed poll, or a newer
 *  run/another session, which says so in the panel instead of leaving it busy. */
async function sideAnswer(title: string, run: number, target: SideTarget) {
  const live = () => sideRun === run && commandResult.value?.title === title;
  const leave = () => {
    if (live()) showResult({ title, text: "Switched to another chat. This side answer stays with the chat that asked; open that chat to see it." });
  };
  let unseen = 0;
  for (;;) {
    await new Promise((r) => setTimeout(r, 1000));
    if (!live()) return;
    if (!sideIsCurrent(target)) return leave();
    try {
      const state = await engineCall<SideListReply>("side_thread", { action: "list" }, target.root, { sessionId: target.session });
      if (!live()) return;
      if (!sideIsCurrent(target)) return leave();
      const thread = state.threads?.find((t) => t.id === target.thread);
      if (!thread) return showResult({ title, error: "This side question is no longer in the chat that asked; ask again." });
      if ((thread.anchor ?? null) !== target.anchor) return showResult({ title, error: "This side question belongs to another chat; ask again." });
      const exchange = thread.exchanges?.[target.index];
      if (exchange) {
        if (exchange.question !== target.question) return showResult({ title, error: "The saved side answer does not match this question." });
        return showResult({ title, text: SIDE_OUTCOME_TEXT[exchange.outcome]?.(exchange.answer) ?? exchange.answer, data: exchange });
      }
      const streaming = state.streaming;
      const mine = streaming?.thread_id === target.thread && streaming?.question === target.question;
      // The job can finish between polls before its exchange is drained; a few misses mean it was dropped.
      unseen = mine ? 0 : unseen + 1;
      if (unseen >= 5) return showResult({ title, error: "The side answer ended without being saved. /btw threads lists what was kept." });
      showResult({ title, busy: true, text: mine && streaming?.answer ? streaming.answer : "Thinking…", data: state });
    } catch (error) {
      if (!live()) return;
      if (!sideIsCurrent(target)) return leave();
      return showResult({ title, error: readable(error) });
    }
  }
}

/** Side questions as rows; an answered one can become its own session. */
function sideThreads(snap: OpenSnapshot) {
  const title = "Side questions";
  return call(title, "side_thread", { action: "list" }, (r) => {
    const threads: any[] = r.threads ?? [];
    if (!threads.length) return { text: "No side questions yet. Ask one with /btw <question>. It sees this chat, but its answer is not added to it." };
    return {
      rows: threads.map((t) => {
        const last = t.exchanges?.[t.exchanges.length - 1];
        const promoted = typeof t.promoted_session === "string" ? t.promoted_session : "";
        return {
          title: t.title || t.id,
          detail: typeof last?.answer === "string" ? last.answer.slice(0, 160) : undefined,
          actions: [promoted
            ? { label: "Open chat", run: () => { commandResult.value = null; engine.resume(promoted); } }
            : { label: "Open as chat", run: () => void promoteSide(t.id) }],
        };
      }),
    };
  }, snap.workspace.root, { sessionId: snap.sessionId ?? null });
}

async function promoteSide(threadId: string) {
  try {
    const reply = await engineCall<{ session_id: string }>("side_promote", { thread_id: threadId });
    commandResult.value = null;
    engine.resume(reply.session_id);
  } catch (error) {
    showToast(`Could not open it as a chat: ${readable(error)}`);
  }
}

/** Claude Code or Codex transcripts for this project; one becomes a new Dial session. */
export function importSessions(source: "claude" | "codex") {
  const label = source === "claude" ? "Claude Code" : "Codex";
  const title = `Import from ${label}`;
  return call(title, "import_candidates", { source }, (r) => {
    const found: any[] = r.candidates ?? [];
    if (!found.length) return { text: `No ${label} chats were recorded for this project.` };
    return {
      rows: found.map((c) => ({
        title: c.title || c.id,
        detail: [c.modified ? new Date(c.modified * 1000).toLocaleString() : "", c.id].filter(Boolean).join(" · "),
        actions: [{ label: "Import", run: () => void importOne(source, c.path, title) }],
      })),
    };
  });
}

async function importOne(source: "claude" | "codex", path: string, title: string) {
  showResult({ title, busy: true, text: "Importing…" });
  try {
    const reply = await engineCall<{ session_id: string; skipped?: string }>("import_session", { source, path });
    commandResult.value = null;
    engine.resume(reply.session_id);
    showToast(reply.skipped ? `Imported. Not carried over: ${reply.skipped}` : "Imported as a new chat");
  } catch (error) {
    showResult({ title, error: `Could not import it: ${readable(error)}` });
  }
}

interface Worktree { path: string; branch?: string | null; head?: string; primary: boolean; current: boolean; bare: boolean; detached: boolean; locked: boolean }

function openWorktree(path: string) {
  commandResult.value = null;
  void folders.open(path);
}

/** The repository's worktrees; another one opens as its own project. */
export function worktreesView() {
  const root = snapshot.value?.workspace?.root;
  if (!root) return showToast("Open a project first");
  return call("Worktrees", "list_worktrees", {}, (r) => {
    if (!r.repository) return { text: "This project is not in a git repository." };
    const trees: Worktree[] = r.worktrees ?? [];
    return {
      rows: [
        ...trees.map((t) => ({
          title: `${t.branch ?? (t.detached ? "detached HEAD" : "(no branch)")}${t.current ? " · this project" : ""}`,
          detail: [t.path, String(t.head ?? "").slice(0, 8), t.primary ? "main checkout" : "", t.locked ? "locked" : ""].filter(Boolean).join(" · "),
          actions: t.current || t.bare ? [] : [
            { label: "Open", run: () => openWorktree(t.path) },
            ...(t.primary || t.locked ? [] : [{ label: "Remove…", danger: true, run: () => void removeWorktree(root, t) }]),
          ],
        })),
        {
          title: "New worktree",
          detail: "A new branch in its own folder next to this repository. To name the branch, type /wt create and a name.",
          actions: [
            { label: "From last commit", run: () => void createWorktree(root, "", false) },
            { label: "Copy my changes too", run: () => void createWorktree(root, "", true) },
          ],
        },
      ],
    };
  }, root);
}

function createWorktree(root: string, branch: string, carry: boolean) {
  return call("New worktree", "create_worktree", { ...(branch ? { branch } : {}), carry_changes: carry, confirm: true }, (made) => ({
    text: `Created branch ${made.branch}${made.carried_changes ? " with a copy of your uncommitted changes" : " from the last commit"}. This chat and its files stay here.`,
    rows: [{ title: made.branch, detail: made.path, actions: [{ label: "Open", run: () => openWorktree(made.path) }] }],
  }), root);
}

async function removeWorktree(root: string, tree: Worktree) {
  const kept = tree.branch ? ` The branch ${tree.branch} is kept.` : "";
  if (!(await confirm(`Delete this folder?\n\n${tree.path}\n\n${kept.trim()} Dial refuses if it holds changed, untracked or ignored files.`, "Remove worktree", "Remove"))) return;
  return call("Remove worktree", "remove_worktree", { path: tree.path, confirm: true }, () => ({ text: `Removed ${tree.path}.${kept}` }), root);
}

/** `/wt create|switch|remove`: a target is a branch name or a full path. */
async function worktreeCommand(root: string, args: string[], rest: string) {
  const [action, target = ""] = args;
  if (!action || action === "list") return worktreesView();
  if (action === "create" && args.length <= 2) return createWorktree(root, target, true);
  if (action === "remove" && args.includes("--force")) return runInTerminal(`/wt ${rest}`);
  if ((action !== "switch" && action !== "remove") || !target || args.length > 2)
    return usage("wt", "[list|create [branch]|switch <path|branch>|remove <path|branch>]");
  try {
    const { worktrees = [] } = await engineCall<{ worktrees?: Worktree[] }>("list_worktrees", {}, root);
    const tree = worktrees.find((t) => t.branch === target) ?? worktrees.find((t) => t.path === target);
    if (!tree) return showToast(`No worktree matches ${target}`);
    if (tree.current) return showToast(action === "switch" ? "This project is already open" : "Open another project before removing this worktree");
    return action === "switch" ? openWorktree(tree.path) : await removeWorktree(root, tree);
  } catch (error) {
    showToast(`Worktrees: ${readable(error)}`);
  }
}

// ── Git, session and learning sheets ─────────────────────────────────────────

function reviewLabel(target: ReviewTarget) {
  if (target.kind === "uncommitted") return "uncommitted changes";
  return target.kind === "base" ? `changes since ${target.value}` : `commit ${target.value.slice(0, 8)}`;
}

/** `dial review`, read-only: the engine reads the diff with the current model and reports. */
export async function aiReviewView(target: ReviewTarget = { kind: "uncommitted" }, focus = "") {
  const root = snapshot.value?.workspace?.root;
  if (!root) return showToast("Open a project first");
  const what = reviewLabel(target);
  if (!(await confirm(`Review the ${what} with the current model? It reads the diff and reports; nothing is changed. This uses the model like a turn does.`, "AI review", "Review"))) return;
  ui.settingsOpen = false;
  return sheet(`AI review · ${what}`, () => workspaceGitApi.aiReview(root, target, focus), (text) => ({
    text,
    rows: [{ title: "Discuss this review", detail: "Puts the report in the message box", actions: [{ label: "Add to message", run: () => { commandResult.value = null; addToPrompt(`Review of the ${what}:\n\n${text}`); } }] }],
  }));
}

/** The current branch's newest commits; any one can be reviewed. */
export function gitLogView() {
  const root = snapshot.value?.workspace?.root;
  if (!root) return showToast("Open a project first");
  ui.settingsOpen = false;
  return sheet("Git history", () => workspaceGitApi.log(root, 100), (log) => {
    if (!log.length) return { text: "No commits yet." };
    return {
      rows: log.map((c) => ({
        title: c.subject || "(no message)",
        detail: [c.sha.slice(0, 8), c.author, new Date(c.date).toLocaleString(), c.refs].filter(Boolean).join(" · "),
        actions: [
          { label: "Copy hash", run: () => void copyText(c.sha, "Commit hash copied") },
          { label: "Review", run: () => void aiReviewView({ kind: "commit", value: c.sha }) },
        ],
      })),
    };
  });
}

/** Only format the visible page. The complete, immutable tree remains searchable. */
export function sessionTreeView(prompt?: string) {
  const snap = snapshot.value;
  if (!snap?.workspace || !snap.sessionId) return showToast("Open a saved chat first");
  const scope = { sessionId: snap.sessionId, engineId: snap.engineId };
  const owner = { workspace: snap.workspace, ...scope };
  ui.settingsOpen = false;
  return sheet("Chat branches", () => engineCall<BranchTree>("session_tree", {}, owner.workspace.root, scope), reply => {
    if (!sameSessionWorker(snapshot.value, owner) || reply.session_id !== owner.sessionId) return null;
    if (!reply.nodes?.length) return { text: "Nothing to navigate yet: send a message first." };
    return { branches: { owner, nodes: markRaw(reply.nodes), start: branchStart(reply.nodes, prompt) } };
  });
}

/** A result sheet can outlive its chat. Never retarget its buttons to a new session. */
function chatAction(snap: OpenSnapshot, label: string, run: (current: OpenSnapshot) => void): ResultAction {
  const owner = { workspace: snap.workspace, ...sessionScope(snap) };
  return { label, run: () => {
    const current = snapshot.value;
    if (!sameSessionWorker(current, owner)) return showToast("The chat changed. Reopen this command in the original chat.");
    run(current);
  } };
}

function contextChoices(snap: OpenSnapshot): ResultRow[] {
  if (!canCompact(snap)) return [{ title: "Context cleanup", detail: snap.turnRunning ? "Wait for this turn to finish or stop it first." : "Send a message first." }];
  const option = (name: string, label: string, detail: string): ResultRow => ({
    title: `/${name}`, detail, actions: [chatAction(snap, label, current => {
      if (!canCompact(current)) return showToast("Reopen /context when the chat is idle and connected.");
      commandResult.value = null;
      runTyped(current, name, "", []);
    })],
  });
  return [
    option("compact", "Compact", "Summarize earlier messages to free space for this task."),
    option("handoff", "Handoff", "Write a handoff and continue from that summary."),
    option("shake", "Shake", "Drop heavy content such as tool results without writing a summary."),
    option("fresh", "Reset connection", "Reset the provider stream. The chat stays intact and no context is freed."),
  ];
}

/** Share this session as an encrypted link (or a secret gist), after saying what leaves the machine. */
export function shareView() {
  const current = snapshot.value;
  if (!current?.workspace || !current.sessionId) return showToast("Open a saved chat first");
  const sessionId = current.sessionId, root = current.workspace.root;
  const snap = { ...current, workspace: current.workspace };
  const local = (label: string, name: string) => chatAction(snap, label, current => runTyped(current, name, "", []));
  const save = (label: string, format: "markdown" | "html") => chatAction(snap, label, current => {
    commandResult.value = null;
    void engine.exportSession(current, openSession(current)?.title || "Chat", format);
  });
  ui.settingsOpen = false;
  const create = async (gist: boolean) => {
    if (!(await confirm(gist
      ? "Upload this chat's current path, encrypted, as a secret GitHub gist with the gh command? Anyone with the full link can read it."
      : "Upload this chat's current path, encrypted, to the configured share server? Anyone with the full link can read it.", "Share chat", "Share"))) return;
    if (!sameSessionWorker(snapshot.value, snap)) return showToast("The chat changed. Nothing was shared.");
    void sheet("Share link", () => sessionToolsApi.share(root, sessionId, gist), (link) => ({
      text: [link.url, ...link.notes].join("\n"),
      rows: [{ title: link.url, detail: "The key is only in the part after #; keep the whole link private.", actions: [
        { label: "Copy link", run: () => void copyText(link.url, "Share link copied") },
        { label: "Open", run: () => openExternal(link.url) },
      ] }],
    }));
  };
  showResult({
    title: "Share this chat",
    text: "Only links and gists upload the chat. Anyone with the full link can read the current branch. Large images and outputs may be trimmed.",
    rows: [
      { title: "Save a transcript", detail: "Choose where to save a readable copy.", actions: [save("Markdown", "markdown"), save("HTML", "html")] },
      { title: "Prepare a copy for review", detail: "Check the anonymized copy for private details before sending it.", actions: [local("Anonymize", "anonymize")] },
      { title: "Move or inspect this chat", detail: "Pack includes workers and artifacts. Dump writes the transcript. Trace opens the dashboard.", actions: [local("Pack", "pack"), local("Dump", "dump"), local("Trace", "trace")] },
      { title: "Encrypted link", detail: "Through the share server in your settings (share.server_url).", actions: [{ label: "Create link", run: () => void create(false) }] },
      { title: "Secret GitHub gist", detail: "Through the gh command, signed in to your GitHub account.", actions: [{ label: "Create gist", run: () => void create(true) }] },
    ],
  });
}

/** Saved project understanding (`dial understanding`): architecture, findings and gaps; no model runs. */
export function understandingView(query = "", root?: string) {
  ui.settingsOpen = false;
  const work = root
    ? () => engineCall<ProjectUnderstandingReport>("project_understanding", query ? { query } : {}, root)
    : () => setupApi.report<ProjectUnderstandingReport | string>("understanding", { target: query || undefined });
  return sheet(query ? `Understanding · ${query}` : "How this project fits together", work, (r) => {
    if (typeof r === "string") return { text: r };
    const a = r.architecture;
    const lines = [a?.summary, `${r.indexed_files} files indexed · ${r.saved_findings} saved findings${r.coverage_partial ? " · partial" : ""}`].filter(Boolean);
    const term = query.trim().toLowerCase();
    const sourcePaths = (entry: { sources?: { path: string }[] }) => (entry.sources ?? []).map(s => s.path).join(", ");
    const detail = (...parts: (string | null | undefined)[]) => parts.filter(Boolean).join(" · ");
    const sections = r.synthesis?.sections ?? [];
    const rows: ResultRow[] = [
      ...sections.filter(s => !term || term === "architecture" || `${s.title} ${s.summary} ${sourcePaths(s)}`.toLowerCase().includes(term))
        .slice(0, 40).map(s => ({ title: s.title, detail: detail(s.status, sourcePaths(s), s.summary, s.invalidation_reason) })),
      ...(r.findings ?? []).slice(0, 40).map(f => ({ title: f.topic, detail: detail(f.status, sourcePaths(f), f.summary) })),
      ...(a?.components ?? []).slice(0, 40).map(c => ({ title: c.area, detail: detail(c.status, c.representative_files.join(", ")) })),
      ...(a?.gaps ?? []).map(g => ({ title: "Not known yet", detail: g })),
    ];
    if (r.synthesis?.status === "missing") rows.push({ title: "Build the understanding", detail: "Dial reads the project and records how it fits together. This runs the model.", actions: [{ label: "Build", run: () => { commandResult.value = null; runInTerminal("/understanding build"); } }] });
    return { text: lines.join("\n"), rows };
  });
}

/** Learned recipes and observed tool outcomes (`dial experience`); no model runs. */
export function experienceView(root?: string) {
  ui.settingsOpen = false;
  const work = root
    ? () => engineCall<any>("project_experience", {}, root)
    : () => setupApi.report<any>("experience");
  return sheet("Learned recipes and outcomes", work, (r) => {
    if (typeof r === "string") return { text: r };
    const entries: any[] = r.entries ?? [], outcomes: any[] = r.tool_outcomes ?? [];
    if (!entries.length && !outcomes.length) return { text: `Nothing learned for this project yet. Dial records recipes and failures as it works.\n\n${r.scope ?? ""}`.trim() };
    return {
      text: r.scope,
      rows: [
        ...entries.slice(0, 80).map((e) => ({ title: e.title ?? e.summary ?? e.kind ?? "Entry", detail: [e.kind, e.detail ?? e.text, e.uses != null ? `used ${e.uses}×` : ""].filter((x) => typeof x === "string" && x).join(" · ") || undefined })),
        ...outcomes.slice(0, 40).map((o) => ({ title: o.tool ?? o.name ?? "Tool", detail: describe(o).replace(/\n/g, " · ").slice(0, 200) })),
      ],
    };
  });
}

function skills(): Handler {
  return async ({ args, rest }) => {
    if (!args.length) return settingsAt("skills");
    const [action = "list", ...more] = args;
    const target = after(rest, 1);
    if (["list", "sources", "installed"].includes(action)) return call(`Skills · ${action}`, "list_skills", { action }, (r) => ({ text: textOf(r) }));
    if (action === "search") return target ? call(`Skills matching “${target}”`, "list_skills", { action, query: target }, (r) => ({ text: textOf(r) })) : usage("skills", "search <words>");
    if (!["install", "update", "remove", "enable", "disable", "import"].includes(action)) return usage("skills", "list|sources|installed|search|install|update|remove|enable|disable|import");
    if (!target && action !== "update") return usage("skills", `${action} <${action === "install" ? "source" : action === "import" ? "folder" : "name"}>`);
    const params: Record<string, unknown> = { action, confirm: true };
    if (action === "install") params.spec = target;
    else if (action === "import") params.path = target;
    else if (target) params.name = more[0];
    // Turning a skill on or off is undone by the opposite command, so it does not ask, as in Settings.
    const label = `${action[0].toUpperCase()}${action.slice(1)}`;
    if (!["enable", "disable"].includes(action) && !(await confirm(`${label} ${target || "every installed skill"}?`, `${label} skills`, label))) return;
    if (await call(`Skills · ${action}`, "skill_action", params, (r) => ({ text: textOf(r) }))) await applySaved();
  };
}

const CHECK_STATUS: Record<string, string> = {
  passed: "Passed", code_failed: "Failed", failed: "Failed", failed_unknown_cause: "Failed, cause unknown",
  environment_unavailable: "Environment unavailable", permission_denied: "Permission denied",
  timed_out: "Timed out", not_run: "Not run", not_observed: "Not run", stale: "Out of date",
};

interface RecordedCheck { name?: string; status?: string; reused?: boolean; evidence_ref?: string }

/** The checks recorded for the last turn. Only an explicit verdict reads as one. */
export function recordedChecks(reply: { checks_current?: boolean | null; recorded_checks?: RecordedCheck[] }, open: (name: string) => unknown): Partial<CommandResult> {
  const checks = reply.recorded_checks ?? [];
  if (!checks.length) return { text: "No checks were recorded for the last turn. Viewing this list does not run any." };
  return {
    text: reply.checks_current
      ? "These results covered the final edits when they were recorded. Files may have changed since; nothing is rerun here."
      : reply.checks_current === false ? "These results may not cover the final edits. Nothing is rerun here."
      : "It is unknown whether these results cover the final edits. Nothing is rerun here.",
    rows: checks.map(({ name, status, reused, evidence_ref }) => ({
      title: name || "Unnamed check",
      detail: [CHECK_STATUS[status ?? ""] ?? "Unknown", reused && "reused, not rerun", !evidence_ref && "log not saved"].filter(Boolean).join(" · "),
      actions: name && evidence_ref ? [{ label: "Open log", run: () => void open(name) }] : [],
    })),
  };
}

export interface ProjectCheck { name: string; command: string; file_extensions?: string[]; timeout_secs?: number }

/** `<name> [--ext rs,py] [--timeout secs] [-- <command>]`, or null when it does not parse.
 *  Only the first ` -- ` separates: the command may contain its own. */
export function checkFields(text: string): { name: string; fields: Partial<Omit<ProjectCheck, "name">> } | null {
  const split = text.search(/\s--\s/);
  const command = split < 0 ? "" : text.slice(split + 4).trim();
  if (split >= 0 && !command) return null;
  const [name, ...flags] = words(split < 0 ? text : text.slice(0, split));
  if (!name || name.startsWith("--") || flags.length % 2) return null;
  const fields: Partial<Omit<ProjectCheck, "name">> = command ? { command } : {};
  for (let i = 0; i < flags.length; i += 2) {
    const value = flags[i + 1];
    if (flags[i] === "--ext") fields.file_extensions = value.split(",").map((x) => x.trim()).filter(Boolean);
    else if (flags[i] === "--timeout" && /^\d+$/.test(value)) fields.timeout_secs = Number(value);
    else return null;
  }
  return { name, fields };
}

/** Run a check once in the chat it was asked from. The engine asks for approval in the composer,
 *  so nothing may cover it; the output stays out of the conversation. */
export async function testCheck(snap: OpenSnapshot, check: ProjectCheck) {
  const title = `Test check · ${check.name}`;
  ui.settingsOpen = false;
  commandResult.value = null;
  showToast(`Testing ${check.name}…`);
  try {
    const reply = await engineCall<{ approved: boolean; text: string; is_error: boolean; interrupted: boolean }>("run_shell",
      { command: check.command, include_in_context: false, timeout_secs: Math.min(check.timeout_secs || 600, 600) },
      snap.workspace.root, sessionScope(snap));
    const outcome = !reply.approved ? "Not run: permission was not given."
      : reply.interrupted ? "Stopped before it finished." : reply.is_error ? "Failed." : "Finished without an error.";
    showResult({ title, text: [outcome, `$ ${check.command}`, reply.text].filter(Boolean).join("\n\n") });
  } catch (error) {
    showResult({ title, error: readable(error) });
  }
}

/** `/image generate|gif|edit`: one `image_gen` call in the chat it was typed in. Approval appears
 *  in the composer and the picture in the timeline, so nothing may cover them. */
async function generateImage(snap: OpenSnapshot, action: string, args: string[], rest: string) {
  const edit = action === "edit";
  const params = { action, prompt: after(rest, edit ? 2 : 1), ...(edit ? { source: args[1] } : {}) };
  const draft = draftFor(snap);
  ui.settingsOpen = false;
  commandResult.value = null;
  // This is not a chat turn, so Stop has to live here until the reply arrives.
  const progress = showToast(edit ? "Editing the image…" : "Generating the image…", {
    ms: 3_600_000, action: { label: "Stop", run: () => void engine.abort(snap) },
  });
  const report = (title: string, error: string) => sameSessionWorker(snapshot.value, snap)
    ? showResult({ title, error }) : showToast(`${title}: ${error}`);
  try {
    const reply = await engineCall<{ output: string; text: string; is_error: boolean; interrupted: boolean }>(
      "generate_image", params, snap.workspace.root, sessionScope(snap));
    if (!reply.is_error) showToast(`Saved ${reply.output}`);
    else if (reply.interrupted) showToast("Image generation stopped");
    else report("Image generation failed", reply.text);
  } catch (error) {
    // These codes mean nothing ran. Anything else may follow a request that was already sent, so
    // it does not offer the same command again.
    const code = error && typeof error === "object" && "code" in error ? String(error.code) : "";
    const refused = ["busy", "invalid_params", "refused", "scope_changed", "unknown_method"].includes(code);
    if (refused && !draft.text && !draft.attachments.length) draft.text = `/image ${rest}`;
    report("Image was not generated", refused ? readable(error)
      : `${readable(error)}\n\nThe image may still have been created. Check the project before trying again.`);
  } finally {
    dismissToast(progress);
  }
}

async function addCheck(name: string, fields: Partial<ProjectCheck>) {
  if (!(await confirm(`Run \`${fields.command}\` as the check ${name} after edits in this project?`, "Add check", "Add"))) return;
  if (await call("Checks · add", "add_check", { name, ...fields, confirm: true }, () => ({ text: `Added ${name}. Try it with /checks test ${name}.` }))) await applySaved();
}

async function removeCheck(name: string) {
  if (!(await confirm(`Remove the check ${name} from this project?`, "Remove check", "Remove"))) return;
  if (await call("Checks · remove", "remove_check", { name, confirm: true }, () => ({ text: `Removed ${name}.` }))) await applySaved();
}

function checks(): Handler {
  return async ({ snap, args, rest }) => {
    const [action = "list"] = args;
    if (action === "list") return call("Checks", "list_checks", {}, (r) => {
      const detail = (c: ProjectCheck) => [c.command, c.file_extensions?.length ? `files: ${c.file_extensions.join(", ")}` : ""].filter(Boolean).join(" · ");
      const test = (c: ProjectCheck) => ({ label: "Test", run: () => void testCheck(snap, c) });
      const rows: ResultRow[] = [
        ...(r.configured ?? []).map((c: ProjectCheck) => ({ title: c.name, detail: detail(c), actions: [test(c), { label: "Remove", danger: true, run: () => void removeCheck(c.name) }] })),
        ...(r.automatic ?? []).map((c: ProjectCheck) => ({ title: `${c.name} · automatic for the current changes`, detail: c.command })),
        ...(r.suggested ?? []).map((c: ProjectCheck) => ({ title: `${c.name} · suggested, not running yet`, detail: detail(c), actions: [test(c), { label: "Add", run: () => void addCheck(c.name, { command: c.command }) }] })),
      ];
      const off = r.enabled === false ? "Checks after edits are turned off in Settings." : undefined;
      return rows.length ? { rows, text: off } : { text: [off, "No checks yet. Add one with /checks add <name> -- <command>."].filter(Boolean).join("\n") };
    }, snap.workspace.root);
    if (action === "test") {
      if (!args[1]) return usage("checks", "test <name>");
      const listed = await engineCall<{ configured?: ProjectCheck[]; suggested?: ProjectCheck[] }>("list_checks", {}, snap.workspace.root);
      const check = [...(listed.configured ?? []), ...(listed.suggested ?? [])].find((c) => c.name === args[1]);
      return check ? testCheck(snap, check) : showToast(`No check named ${args[1]}. Use /checks to see the names.`);
    }
    if (action === "remove") return args[1] ? removeCheck(args[1]) : usage("checks", "remove <name>");
    if (action === "add") {
      const typed = checkFields(after(rest, 1));
      if (!typed?.fields.command) return usage("checks", "add <name> [--ext rs,py] [--timeout secs] -- <command>");
      return addCheck(typed.name, typed.fields);
    }
    if (action === "edit") {
      const typed = checkFields(after(rest, 1));
      if (!typed || !Object.keys(typed.fields).length) return usage("checks", "edit <name> [--ext rs,py] [--timeout secs] [-- <command>]");
      const { name, fields } = typed;
      if (!(await confirm(fields.command ? `Run \`${fields.command}\` as the check ${name} after edits in this project?` : `Change when the check ${name} runs or how long it may take?`, "Edit check", "Save"))) return;
      if (await call("Checks · edit", "edit_check", { name, ...fields, confirm: true }, () => ({ text: `Updated ${name}. Try it with /checks test ${name}.` }))) await applySaved();
      return;
    }
    settingsAt("checks");
  };
}

/** This session's workers as rows; a running one can be cancelled. */
function workerRows(snap: OpenSnapshot, id?: string) {
  const root = snap.workspace.root, scope = sessionScope(snap);
  return call("Workers", "task_status", id ? { id } : {}, (r) => {
    if (!sameSessionWorker(snapshot.value, { workspace: snap.workspace, ...scope })) return null;
    if (id) return { text: textOf(r) };
    const list: any[] = Array.isArray(r) ? r : [];
    const guide = "During a turn, use /worker <task> to delegate. Open Workers to send a message or use /message <id> <text>. Stop a worker with /cancel <id>.";
    if (!list.length) return { text: `No workers in this chat. ${guide}` };
    return {
      text: guide,
      rows: list.map((w) => ({
        title: `${w.name || w.id} · ${workerStatus({ ...w, status: w.status ?? "unknown" })}`,
        detail: [w.id, w.role || w.agent, w.model, workerDraftDetail(w), typeof w.result === "string" && w.result ? w.result.slice(0, 240) : typeof w.task === "string" ? w.task.slice(0, 140) : ""].filter(Boolean).join(" · "),
        actions: w.id && (w.status === "running" || w.status === "queued")
          ? [{
              label: "Stop",
              danger: true,
              run: async () => {
                if (!(await confirm(`Stop the worker ${w.name || w.id}? Its unfinished work is dropped.`, "Stop worker", "Stop worker"))) return;
                const owner = { workspace: snap.workspace, ...scope };
                if (!sameSessionWorker(snapshot.value, owner)) return showToast("The chat changed. No worker was stopped.");
                const sheet = commandResult.value;
                try { await engineCall("task_cancel", { id: w.id }, root, scope); } catch (error) { return showToast(`Could not stop it: ${readable(error)}`); }
                if (sheet === commandResult.value && sameSessionWorker(snapshot.value, owner)) void workerRows(snap);
              },
            }, chatAction(snap, "Open Workers", () => { commandResult.value = null; showPanel("workers"); })]
          : undefined,
      })),
    };
  }, root, scope);
}

/** Learned versions (`/learn status`); a pending candidate can be evaluated, which may activate it. */
export function learningStatus() {
  return call("Learning", "research_status", {}, (r) => {
    const learning = r.learning ?? {};
    const candidates: any[] = (Array.isArray(learning.versions) ? learning.versions : []).filter((v: any) => v?.status === "candidate" && v.id > 0);
    const text = describe({ model: r.model, initialized: learning.initialized, active: learning.active, session_version: r.session_version });
    if (!candidates.length) return { text: `${text}\n\nNo candidate is waiting for evaluation.` };
    return {
      text,
      rows: candidates.map((v) => ({
        title: `Candidate ${v.id}`,
        detail: [v.kind, v.note, v.created_at].filter((x) => typeof x === "string" && x).join(" · ") || undefined,
        actions: [{
          label: "Evaluate",
          run: async () => {
            if (!(await confirm(`Evaluate candidate ${v.id}? Dial unloads the running model, runs the held-out checks, and makes the candidate the active version if it passes. This can take a long time.`, "Evaluate candidate", "Evaluate"))) return;
            void call(`Learning · evaluate candidate ${v.id}`, "research_action", { action: "evaluate", candidate: v.id, confirm: true }, (reply) => ({ text: textOf(reply) }));
          },
        }],
      })),
    };
  });
}

function extension(snap: OpenSnapshot, op: string, id: string, extra: Record<string, unknown> = {}) {
  if (!sameSessionWorker(snapshot.value, snap)) return showToast("Chat changed. Run the command again.");
  const root = snap.workspace.root, scope = sessionScope(snap);
  return sheet(`MCP · ${op.replace(/_mcp$/, "")} ${id}`, async () => {
    const reply = await engineCall<{ ok: boolean; message: string; apply_settings: boolean }>(
      "extension_action", { intent: { op, id, ...extra }, confirm: true }, root, scope);
    if (!reply.ok) return { error: reply.message || "MCP request failed" };
    if (!reply.apply_settings) return { text: reply.message };
    if (!sameSessionWorker(snapshot.value, snap)) return { text: `${reply.message}\nChat changed. Reload settings in the original chat.` };
    try {
      await applySaved(root, scope);
      return { text: `${reply.message}\nSettings reload scheduled.` };
    } catch (error) {
      return { error: `${reply.message}\nCould not schedule settings reload: ${readable(error)}` };
    }
  }, result => result);
}

function mcp(): Handler {
  return async ({ snap, args, rest }) => {
    const action = args[0]?.toLowerCase() ?? "list";
    const id = args[1];
    if (["list", "add", "help"].includes(action)) return settingsAt("extensions");
    if (["prompt", "prompts", "resources", "notifications"].includes(action)) {
      const prompt = action === "prompt";
      const intent = prompt ? { op: "mcp_prompt", request: after(rest, 1) } : { op: `mcp_${action}` };
      const message = prompt
        ? `Connect to MCP server ${id}, even if disabled, and send the prompt name and arguments? Review the result before using it. Nothing goes to the model.`
        : `Connect to all enabled MCP servers to list ${action === "notifications" ? "notification capabilities" : action}? This can start local server processes.`;
      if (!(await confirm(message, "Connect to MCP", "Connect"))) return;
      if (!sameSessionWorker(snapshot.value, snap)) return showToast("Chat changed. Run the command again.");
      return call(prompt ? "MCP prompt · Review before using" : `MCP · ${action}`, "extension_action", { intent, confirm: true },
        r => r.ok ? { text: r.message } : { error: r.message || "MCP request failed" }, snap.workspace.root, sessionScope(snap));
    }
    if (action === "smithery-install") return settingsAt("extensions");
    if (action === "reload" || action === "reconnect") return call("MCP · reconnect", "apply_settings", { reconnect: true }, (r) => ({ text: r.reconnected ? "Every MCP server reconnected." : describe(r) }));
    if (action === "login") {
      if (!id) return usage("mcp", "login <server>");
      mcpLoginRequest.value = id;
      return settingsAt("extensions");
    }
    if (!id) return usage("mcp", `${action} <server>`);
    if (action === "logout" || action === "unauth") return call(`MCP · sign out of ${id}`, "mcp_logout", { server: id });
    if (action === "test") return extension(snap, "test_mcp", id);
    if (action === "enable" || action === "disable") {
      if (action === "disable" && !(await confirm(`Turn off the MCP server ${id}?`, "Disable MCP server", "Disable"))) return;
      return extension(snap, "toggle_mcp", id, { enable: action === "enable" });
    }
    if (action === "remove") {
      if (!(await confirm(`Remove the MCP server ${id} from your settings?`, "Remove MCP server", "Remove"))) return;
      return extension(snap, "remove_mcp", id);
    }
    usage("mcp", "[list|add|enable|disable|remove|test|login|logout|reload|help] <server>");
  };
}

/** Parse a typed setting value: JSON when it reads as JSON (numbers, true, lists), else text. */
function settingValue(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}

interface CodeVersion { id: number; session: string; turn: number; branch?: string | null; label: string; path: string; change: string; added: number; removed: number; binary: boolean; truncated: boolean; created: number }

function versionDetail(v: CodeVersion) {
  return [
    `${v.change} ${v.binary ? "binary file" : `+${v.added} -${v.removed}`}`,
    new Date(v.created * 1000).toLocaleString(), v.branch, `turn ${v.turn}`, v.label ? `“${v.label}”` : "",
  ].filter(Boolean).join(" · ");
}

/** Opens the chat that made a recorded change. History outlives chats, so check that it still exists. */
async function openVersionChat(root: string, v: CodeVersion) {
  try {
    const { session_id } = await sessionByPrefix(v.session, root);
    commandResult.value = null;
    await engine.resume(session_id, root);
  } catch (error) {
    showToast(`Could not open the chat that made this change: ${readable(error)}`);
  }
}

function showVersion(root: string, id: number | string) {
  return call(`Code history · ${id}`, "code_history", { action: "show", id }, (r: { version: CodeVersion; diff: string }) => ({
    text: r.version.binary ? "Binary or non-UTF-8 content; no diff was stored."
      : `${r.version.truncated ? "Partial diff · the change was too large to store in full\n" : ""}${r.diff || "No difference."}`,
    rows: [{ title: r.version.path, detail: versionDetail(r.version), actions: [{ label: "Open chat", run: () => void openVersionChat(root, r.version) }] }],
  }), root);
}

function codeHistory(): Handler {
  return async ({ snap, args, rest }) => {
    const root = snap.workspace.root;
    if (args[0] === "clear") return runInTerminal("/code-history clear");
    if (args[0] === "show") {
      if (!args[1]) return usage("code-history", "show <id>");
      return showVersion(root, /^\d+$/.test(args[1]) ? Number(args[1]) : args[1]);
    }
    const params: Record<string, unknown> = { action: "search" };
    const query: string[] = [];
    for (const w of words(rest)) {
      if (w.startsWith("path:")) params.path = w.slice(5);
      else if (w.startsWith("branch:")) params.branch = w.slice(7);
      else query.push(w);
    }
    if (query.length) params.query = query.join(" ");
    return call("Code history", "code_history", params, (r: { versions?: CodeVersion[] }) => ({
      rows: (r.versions ?? []).map((v) => ({
        title: v.path,
        detail: versionDetail(v),
        actions: [
          { label: "Show diff", run: () => void showVersion(root, v.id) },
          { label: "Open chat", run: () => void openVersionChat(root, v) },
        ],
      })),
      text: r.versions?.length ? undefined : "No recorded versions match.",
    }), root);
  };
}

type Disposition = "open" | "false_positive" | "accepted_risk" | "fixed" | "wont_fix";
interface SecurityScan { id: string; status: string; interrupted: boolean; target: string; created_at: string; findings: number; open: number; not_reviewed: number }
interface SecurityFinding { id: string; title: string; severity: string; confidence: string; disposition: Disposition; description?: string | null; validation?: string | null; locations: { path: string; project_path: string | null; line: number | null }[] }
interface SecurityReport { scan: SecurityScan; findings: SecurityFinding[]; not_reviewed: string[] }

const SCAN_STATUS: Record<string, string> = { planned: "Not started", running: "Running", completed: "Done", partial: "Finished with gaps", cancelled: "Stopped", failed: "Failed" };
const SCAN_TARGET: Record<string, string> = { repository: "whole repository", scoped_path: "selected paths", ref_diff: "changes between commits", working_tree: "uncommitted changes", imported: "imported report" };
const DISPOSITION: Record<Disposition, string> = { open: "Open", false_positive: "Not a problem", accepted_risk: "Risk accepted", fixed: "Marked fixed", wont_fix: "Won’t fix" };

function plural(count: number, noun: string) { return `${count} ${noun}${count === 1 ? "" : "s"}`; }
function scanStatus(scan: SecurityScan) { return scan.interrupted ? "Interrupted" : SCAN_STATUS[scan.status] ?? scan.status; }

/** Stored scans of this repository, and the way to start one. */
export function securityView(snap: OpenSnapshot) {
  const root = snap.workspace.root;
  return call("Security scans", "security_report", {}, (r: { scans?: SecurityScan[] }) => ({
    rows: [
      {
        title: "New scan",
        detail: "Reviewers read the code and report possible problems; nothing is changed. To scan only what a branch changed, type /security scan base=main.",
        actions: [{ label: "Scan repository…", run: () => void securityScan(snap) }],
      },
      ...(r.scans ?? []).map((scan) => ({
        title: `${scanStatus(scan)} · ${plural(scan.findings, "finding")}, ${scan.open} open`,
        detail: [new Date(scan.created_at).toLocaleString(), SCAN_TARGET[scan.target] ?? scan.target, scan.not_reviewed ? `${scan.not_reviewed} not reviewed` : ""].filter(Boolean).join(" · "),
        actions: [{ label: "Open", run: () => void securityReport(snap, scan.id) }],
      })),
    ],
  }), root);
}

function securityReport(snap: OpenSnapshot, id: string) {
  return call("Security scan", "security_report", { scan: id }, (r: SecurityReport) => renderSecurity(snap, r), snap.workspace.root);
}

function renderSecurity(snap: OpenSnapshot, report: SecurityReport): Partial<CommandResult> {
  const root = snap.workspace.root;
  const { scan } = report;
  const decide = (finding: SecurityFinding, status: Disposition) => () => void call("Security scan", "security_disposition", { scan: scan.id, finding: finding.id, status }, (r: SecurityReport) => renderSecurity(snap, r), root);
  const complete = scan.status === "completed" && !report.not_reviewed.length;
  return {
    text: [
      `${scanStatus(scan)} · ${new Date(scan.created_at).toLocaleString()} · ${SCAN_TARGET[scan.target] ?? scan.target}`,
      report.findings.length ? "Findings are a model’s reading of the code. Check each one before acting on it."
        : complete ? "No problems reported. This does not prove the code is secure."
        : "No problems reported, but the scan did not cover everything.",
      ...(report.not_reviewed.length ? [`\nNot reviewed (${report.not_reviewed.length}):`, ...report.not_reviewed.map((item) => `  ${item}`)] : []),
    ].join("\n"),
    rows: report.findings.map((finding) => {
      const at = finding.locations[0];
      const file = at?.project_path;
      const place = at ? `${at.path}${at.line ? `:${at.line}` : ""}` : "";
      return {
        title: `${capitalize(finding.severity)} · ${finding.title}`,
        detail: [DISPOSITION[finding.disposition], `${finding.confidence} confidence`, finding.validation ? finding.validation.replace(/_/g, " ") : "not validated", place, finding.description].filter(Boolean).join(" · "),
        actions: [
          ...(file ? [{ label: "Open file", run: () => void workspaceGitApi.open(file, root, at.line ?? undefined).catch((error) => showToast(readable(error))) }] : []),
          ...(finding.disposition === "open" ? [
            { label: "Ask Dial to fix", run: () => { commandResult.value = null; addToPrompt(`Check this security finding, and fix it if it is real:\n\n${finding.title}${place ? ` (${place})` : ""}\n${finding.description ?? ""}`); } },
            { label: "Mark fixed", run: decide(finding, "fixed") },
            { label: "Not a problem", run: decide(finding, "false_positive") },
          ] : [{ label: "Reopen", run: decide(finding, "open") }]),
        ],
      };
    }),
  };
}

function capitalize(text: string) { return text.charAt(0).toUpperCase() + text.slice(1); }

async function securityScan(snap: OpenSnapshot, base?: string) {
  const what = base ? `the changes from ${base} to the last commit` : "the whole repository";
  if (!(await confirm(`Scan ${what} for security problems?\n\nThis runs several reviewer tasks, which can take a while and use your model allowance. It needs a signed-in ChatGPT account. This chat stays busy until the scan ends; no files are changed.`, "Security scan", "Scan"))) return;
  ui.settingsOpen = false;
  const done = call("Security scan", "security_scan", { ...(base ? { base } : {}), confirm: true }, (r: SecurityReport) => renderSecurity(snap, r), snap.workspace.root, sessionScope(snap));
  // The sheet is already on screen; a scan is not a chat turn, so Stop has to live here.
  if (commandResult.value?.busy) commandResult.value.rows = [{ title: "Scanning…", detail: "You can close this. The result is kept under Security scans.", actions: [{ label: "Stop", danger: true, run: () => void engine.abort(snap) }] }];
  return done;
}

function goalCommand(): Handler {
  return async ({ snap, args, rest }) => {
    const [action = "show"] = args;
    const text = after(rest, 1);
    const show = (r: any) => (noteGoal(r), { text: textOf(r.goal ?? r) });
    switch (action.toLowerCase()) {
      case "show":
      case "get":
        return call("Goal", "goal", { action: "get" }, show);
      case "set":
        if (!text) return usage("goal", "set <objective>");
        return call("Goal", "goal", { action: "set", objective: text }, show);
      case "pause":
      case "resume":
      case "drop":
        return call("Goal", "goal", { action: action.toLowerCase() }, show);
      case "guided":
        if (!text) return usage("goal", "guided <idea>");
        return call("Goal", "goal", { action: "guided", idea: text }, show, snap.workspace.root, sessionScope(snap));
      case "contract":
        if (!text) return usage("goal", "contract <task>");
        return call("Contract", "contract", { task: text }, undefined, snap.workspace.root, sessionScope(snap));
      case "budget": {
        const n = args[1] === "off" ? null : Number(args[1]);
        if (n !== null && !(n > 0)) return usage("goal", "budget <tokens|off>");
        return call("Goal", "goal", { action: "budget", token_budget: n }, show);
      }
      default:
        // `/goal <objective>` sets it, as typing an objective does in the terminal.
        return call("Goal", "goal", { action: "set", objective: rest.trim() }, show);
    }
  };
}

function collab(): Handler {
  return async ({ args }) => {
    const [action = "status", link] = args;
    if (["status", "view", "list"].includes(action)) return call("Collaboration", "collaboration_status", {}, collabView);
    if (action === "start") {
      if (!(await confirm("Host this chat in an encrypted room? Guests can read it (read-only).", "Share this chat", "Start"))) return;
      return call("Collaboration", "collaboration_start", { confirm: true, read_only: true });
    }
    if (action === "stop" || action === "abort") return call("Collaboration", "collaboration_stop");
    if (action === "leave") return call("Collaboration", "collaboration_leave");
    if (action === "join") return link ? joinRoom(link) : usage("collab", "join <link>");
    if (action === "invite" || action === "link") {
      if (!(await confirm("Show the invite link? Anyone who has it can enter this room.", "Invite link", "Show link"))) return;
      return call("Collaboration · invite link", "collaboration_invite", { confirm: true }, (r) => ({ text: `${r.link}\n\n${r.read_only ? "Guests can read only." : "Guests can steer, within your approval settings."} Use Copy above to share it.` }));
    }
    if (action === "answer") {
      const option = Number(link);
      if (!Number.isInteger(option) || option < 1) return usage("collab", "answer <option number>");
      return call("Collaboration · answer", "collaboration_answer", { option }, () => ({ text: `Sent option ${option} to the host.` }));
    }
    usage("collab", "[start|status|invite|stop|join <link>|answer <n>|leave]");
  };
}

async function joinRoom(link: string) {
  if (!(await confirm("Join the shared chat behind this link?", "Join chat", "Join"))) return;
  return call("Collaboration", "collaboration_join", { link, confirm: true });
}

function openChanges() { ui.diffPath = null; showPanel("changes"); }

function reviewFiles(snap: OpenSnapshot, args: string[]) {
  const turn = Number(args[0]);
  if (!(turn >= 0) || !args[1]) return openChanges();
  return call(`Turn ${turn} · ${args[1]}`, "checkpoint_diff", { turn, path: args[1] }, (r) => {
    const { diff, truncated } = checkpointPreview(r.diff ?? "", r.truncated);
    return { text: truncated ? `Partial preview · large diff\n${diff}` : diff || "No difference." };
  }, snap.workspace.root, sessionScope(snap));
}

const HANDLERS: Record<string, Handler> = {
  loop: ({ snap, rest }) => {
    const action = rest.trim() || (loopStatus.value ? "stop" : "");
    if (action === "status") return void showToast(loopStatusText());
    if (action !== "stop" && action !== "off") return startLoop(snap, action);
    const running = snap.turnRunning;
    showToast(!stopLoop() ? "Loop is already off." : running ? "Loop stopped. The turn already running continues." : "Loop stopped.");
  },
  // Fresh chats, optionally with their first prompt.
  clear: ({ snap, rest }) => clearChat(snap, rest),
  new: ({ snap, rest }) => newChat(snap, rest.trim()),

  // Models, modes and approval.
  model: ({ args, rest, snap }) => {
    if (!args.length) return (ui.modelPickerOpen = true);
    if (["local", "backups"].includes(args[0])) return settingsAt("library");
    if (["settings", "defaults"].includes(args[0])) return settingsAt("roles");
    const [provider, ...id] = rest.trim().split("/");
    if (!id.length) return usage("model", "<provider>/<model>");
    void engine.setModel(snap, provider, id.join("/"));
  },
  effort: ({ args, snap }) => {
    if (!args.length) return (ui.modelPickerOpen = true);
    if (args.length > 1) return settingsAt("roles");
    void engine.setThinking(snap, args[0] === "auto" ? "default" : args[0]);
  },
  approval: ({ args, snap }) => {
    const mode = args[0] as "ask" | "write" | "auto" | "readonly";
    if (!["ask", "write", "auto", "readonly"].includes(mode)) return usage("approval", "ask|write|auto|readonly");
    void engine.setApproval(snap, mode);
  },
  plan: async ({ snap, args }) => {
    if (!args.length) { await toggleMode(snap, "plan"); return; }
    const on = onOff(args[0]);
    if (on === null) return usage("plan", "[on|off]");
    await setPlanMode(on, `Plan mode ${on ? "on" : "off"}`);
  },
  fast: async ({ snap, args }) => {
    const action = args[0]?.toLowerCase();
    if (!args.length || action === "toggle") { await toggleMode(snap, "fast"); return; }
    const state = action === "ultrafast" ? "ultra" : action;
    if (state === "status") return modeStatus("Fast mode", m => `Fast mode is ${fastStatus(m)}.`);
    if (!["on", "ultra", "off"].includes(state)) return usage("fast", "[on|ultra|off|status]");
    await setMode({ mode: "fast", state }, `Fast mode ${state}`);
  },
  advisor: async ({ args }) => {
    const state = (args[0] ?? "status").toLowerCase();
    if (state === "status") return modeStatus("Advisor", (m) => m.advisor);
    if (!["on", "completion", "off"].includes(state)) return usage("advisor", "on|completion|off|status");
    await setMode({ mode: "advisor", state }, `Advisor ${state}`);
  },
  ...Object.fromEntries(Object.keys(TOGGLES).map((name) => [name, toggle(name)])),

  // This session.
  rename: ({ snap, rest }) => {
    const session = openSession(snap);
    if (!session) return;
    if (!rest.trim()) return startRename(session.id, "title");
    void engine.renameSession(session.id, rest.trim());
  },
  label: ({ snap, rest }) => call("Label", "label_session", { label: rest.trim(), session_id: snap.sessionId }, (r) => (showToast(rest.trim() ? `Labeled “${rest.trim()}”` : "Label cleared"), r && null), snap.workspace.root, sessionScope(snap)),
  export: ({ snap, args }) => {
    const html = args.includes("--html");
    const path = args.find((a) => a !== "--html");
    return call("Export", "export", { format: html ? "html" : "markdown", ...(path ? { path } : {}) }, (r) => ({ text: `Saved to ${r.path}` }), snap.workspace.root, sessionScope(snap));
  },
  compact: ({ snap, args, rest }) => {
    const methods = ["soft", "remote", "snapcompact", "handoff", "shake"];
    const method = methods.includes(args[0]) ? args[0] : undefined;
    const focus = method ? after(rest, 1) : rest.trim();
    return compact(snap, method, focus || undefined);
  },
  handoff: ({ snap, rest }) => compact(snap, "handoff", rest.trim() || undefined),
  shake: ({ snap }) => compact(snap, "shake"),
  fresh: async ({ snap }) => {
    const reply = await engineCall<{ reset: boolean }>("reset_provider_stream", {}, snap.workspace.root, sessionScope(snap));
    showToast(reply.reset ? "Provider connection reset. The chat is unchanged." : "Nothing to reset; no model is connected yet.");
  },
  // The plan opens as its usual approval card, so no result sheet may cover it.
  "plan-review": async ({ snap }) => {
    ui.settingsOpen = false;
    await engineCall("review_plan", {}, snap.workspace.root, sessionScope(snap));
  },
  undo: async ({ snap, args }) => {
    if (args[0]?.toLowerCase() === "files") {
      return showResult({ title: "Undo files only", text: "To restore a file without rewinding the chat, open Details under an answer, then Recorded results & checkpoints. Choose a recorded turn and file under Checkpoint review, then use Restore file if offered. Undo files under an answer restores everything that turn changed. To restore a turn’s files together, use /undo files [n] in the owning terminal session." });
    }
    const turns = Number(args[0] ?? 1);
    if (!(turns >= 1)) return usage("undo", "[n|files]");
    const preview = await undoPreview(snap, turns);
    if (preview?.blocked) return showResult({ title: "Undo", text: `Nothing was undone: ${preview.blocked}` });
    const detail = preview ? `\n\n${undoPreviewText(preview)}` : "";
    if (!(await confirm(`Restore the files the last ${turns === 1 ? "turn" : `${turns} turns`} changed and drop ${turns === 1 ? "it" : "them"} from the chat?${detail}`, "Undo", "Undo"))) return;
    return call("Undo", "undo", { turns }, (r) => ({ text: undoText(r) }), snap.workspace.root, sessionScope(snap));
  },
  branch: async ({ snap, args }) => {
    const turns = Number(args[0] ?? 1);
    if (!(turns >= 1)) return usage("branch", "[n]");
    if (!(await confirm(`Rewind the chat by ${turns} turn${turns === 1 ? "" : "s"}? Files stay as they are.`, "Branch", "Rewind"))) return;
    return call("Branch", "branch_session", { turns, confirm: true }, () => ({ text: "Chat rewound; files unchanged." }), snap.workspace.root, sessionScope(snap));
  },
  move: ({ snap, rest }) => {
    if (!rest.trim()) return usage("move", "<dir>");
    const session = openSession(snap);
    if (session) return moveChatToProject(snap.workspace.root, session, rest.trim());
  },
  pack: ({ snap, rest }) => call("Pack chat", "pack_session", { session_id: snap.sessionId, ...(rest.trim() ? { path: rest.trim() } : {}) }, (r) => ({ text: r.path ? `Packed to ${r.path}` : describe(r) }), snap.workspace.root, sessionScope(snap)),
  archive: ({ args, rest }) => {
    const view = ["projects", "sessions", "prompts"].includes(args[0]) ? args[0] : "projects";
    const query = view === args[0] ? after(rest, 1) : rest.trim();
    return call(`Archive · ${view}`, "archive", { view, ...(query ? { query } : {}) });
  },
  sessions: async ({ snap, args, rest }) => {
    if (!args.length) { showSidebar(); ui.focusSearch++; return; }
    const [what] = args;
    if (what === "this") return HANDLERS.session({ snap, name: "session", rest: "info", args: ["info"] });
    if (what === "fork") {
      const session = openSession(snap);
      if (!session) return showToast("This chat isn't saved yet. Send a message first");
      const { forkBlocker } = chatAvailability(snap, session);
      if (forkBlocker) return showToast(forkBlocker);
      void engine.forkSession(session.id, snap.workspace.root);
      return;
    }
    if (what === "branch") return HANDLERS.branch({ snap, name: "branch", rest: after(rest, 1), args: args.slice(1) });
    if (what === "label") return HANDLERS.label({ snap, name: "label", rest: after(rest, 1), args: args.slice(1) });
    try {
      const s = await sessionByPrefix(what, snap.workspace.root);
      void engine.resume(s.session_id, snap.workspace.root);
    } catch (error) {
      showToast(readable(error));
    }
  },
  session: ({ snap, args }) => {
    const s = openSession(snap);
    if (args[0] === "delete" && s) return void engine.deleteSessions([s]);
    if (args[0] === "pin" && s) return void engine.pinSession(s.id, !s.pinned);
    return call("Chat", "get_session_stats");
  },
  search: ({ snap, rest }) => {
    const query = rest.trim();
    if (!query || ["results", "back"].includes(query)) { showSidebar(); ui.focusSearch++; return; }
    return call(`Chats mentioning “${query}”`, "search_sessions", { query, limit: 50 }, (r) => ({
      text: r.hits?.length ? undefined : "No matches.",
      rows: (r.hits ?? []).map((h: any) => ({
        title: h.title || h.session_id.slice(0, 8),
        detail: [h.when, h.role, h.snippet ?? h.preview].filter(Boolean).join(" · "),
        actions: [{ label: "Open", run: () => { commandResult.value = null; void engine.resume(h.session_id, snap.workspace.root); } }],
      })),
    }));
  },
  cost: () => call("Cost", "get_session_stats", {}, costView),
  context: ({ snap }) => call("Context", "get_session_stats", {}, (r) => ({
    rows: [...(contextView(r, snap.context).rows ?? []), ...contextChoices(snap)],
  }), snap.workspace.root, sessionScope(snap)),
  tools: () => call("Tools", "state", {}, (r) => ({ text: describe(r.tools ?? r) })),
  status: () => call("Status", "state", {}, statusView),

  // Workers and side questions.
  worker: ({ snap, rest }) => {
    const task = rest.trim();
    if (!task) return usage("worker", "<message>");
    if (!snap.turnRunning) return void engine.send(task, [], { workspaceRoot: snap.workspace.root, sessionId: snap.sessionId, engineId: snap.engineId });
    return call("Worker", "task_start", { task, agent: "worker", name: task.slice(0, 48), solution_space: "Free: any approach that completes the assignment." }, (r) => ({ text: textOf(r) }), snap.workspace.root, sessionScope(snap));
  },
  workers: ({ snap, args }) => workerRows(snap, args[0]),
  agents: ({ snap, args }) => workerRows(snap, args[0]),
  message: ({ snap, args, rest }) => {
    const text = after(rest, 1);
    if (!args[0] || !text) return usage("message", "<id> <text>");
    return call("Message worker", "task_message", { id: args[0], text }, () => ({ text: `Sent to ${args[0]}.` }), snap.workspace.root, sessionScope(snap));
  },
  cancel: ({ snap, args }) => (args[0] ? call("Stop worker", "task_cancel", { id: args[0] }, () => ({ text: `Stopping ${args[0]}.` }), snap.workspace.root, sessionScope(snap)) : usage("cancel", "<id>")),
  btw: async ({ snap, rest }) => {
    const question = rest.trim();
    if (!question) return sideThreads(snap);
    const title = `By the way: ${question.slice(0, 60)}`;
    // Asked for the session on screen now, and sent only while it is still the one shown.
    const scope = { sessionId: snap.sessionId ?? null };
    if (!sideShown(snap.workspace.root, scope.sessionId)) {
      return showResult({ title, text: "Switched to another chat before this question was sent; nothing was asked. Ask it again in that chat." });
    }
    const reply = await call(title, "side_thread", { action: "ask", question }, () => ({ busy: true, text: "Thinking…" }), snap.workspace.root, scope);
    if (!reply) return;
    const target = sideTarget(snap, reply);
    if (!target) return showResult({ title, error: "Dial did not say which side question this answer belongs to; update Dial to follow it." });
    await sideAnswer(title, ++sideRun, target);
  },
  permissions: () => settingsAt("permissions"),
  goal: goalCommand(),

  // Project tools.
  skills: skills(),
  checks: checks(),
  mcp: mcp(),
  memory: ({ snap, rest }) => (rest.trim() ? call("Memory", "memory", { command: rest.trim() }, (r) => ({ text: textOf(r) }), snap.workspace.root, sessionScope(snap)) : settingsAt("memory")),
  dirs: ({ args, rest }) => {
    if (args[0] === "add" || args[0] === "remove") return HANDLERS[`${args[0]}-dir`]({ snap: null as never, name: "", rest: after(rest, 1), args: args.slice(1) });
    if (args[0] === "list") return call("Folders", "list_dirs", {}, r => ({ rows: [projectRow(r)] }));
    settingsAt("folders");
  },
  "add-dir": ({ rest }) => (rest.trim() ? folderAfterTurn("add_dir", rest.trim()) ?? call("Add folder", "add_dir", { path: rest.trim() }, (r) => ({ text: r.changed ? `Added ${r.path}.` : `${r.path} was already in this chat.` })) : settingsAt("folders")),
  "remove-dir": ({ rest }) => (rest.trim() ? folderAfterTurn("remove_dir", rest.trim()) ?? call("Remove folder", "remove_dir", { path: rest.trim() }, (r) => ({ text: r.changed ? `Removed ${r.path}.` : `${r.path} was not added.` })) : settingsAt("folders")),
  schedule: async ({ snap, args }) => {
    const [action = "list", id] = args;
    if (action === "list" && args.length <= 1) return call("Schedules", "list_schedules", {}, undefined, snap.workspace.root);
    if (action === "status" && args.length === 1) return call("Scheduler", "schedule_status", {}, undefined, snap.workspace.root);
    if (action === "log") return id && args.length === 2
      ? openScheduleLog(snap.workspace.root, id) : usage("schedule", "log <id>");
    if (action === "remove") {
      if (!id || args.length !== 2) return usage("schedule", "remove <id>");
      if (!(await confirm(`Remove the schedule ${id}?`, "Remove schedule", "Remove"))) return;
      return call("Schedules", "remove_schedule", { id, confirm: true }, () => ({ text: `Removed ${id}.` }), snap.workspace.root);
    }
    if (action === "add" && args.length === 1) return settingsAt("schedules");
    if (action === "add") {
      const saved = await saveSchedule(typedSchedule(args.slice(1)), snap.workspace.root,
        summary => confirm(summary, "Save schedule", "Save"),
        request => engineCall("add_schedule", request, snap.workspace.root));
      if (saved) { settingsAt("schedules"); showToast("Schedule saved"); }
      return;
    }
    if (action === "run" && (args.length === 1 || (args.length === 2 && id === "--once"))) {
      const root = snap.workspace.root;
      if (await confirm(`Run due schedules in ${root} with their saved tool approvals?`, "Run schedules", "Run")) {
        openTaskTerminal({ kind: "scheduler", once: id === "--once" }, root);
      }
      return;
    }
    usage("schedule", "list | status | log <id> | add … | remove <id> | run [--once]");
  },
  activity: ({ snap, args }) => {
    const root = snap.workspace.root;
    if (args.length === 1 && ["processes", "jobs", "bg"].includes(args[0])) return showPanel("activity");
    if (args.length === 1 && (args[0] === "compute" || args[0] === "waits")) return call("Compute", "compute_status", {}, undefined, root);
    if (args.length === 1 && args[0] === "schedule") return settingsAt("schedules");
    if (args.length === 2 && args[0] === "schedule" && args[1] === "status") return call("Scheduler", "schedule_status", {}, undefined, root);
    if (args.length === 3 && args[0] === "schedule" && args[1] === "log") return openScheduleLog(root, args[2]);
    if (!args.length) return showPanel("activity");
    usage("activity", "processes | compute | schedule [status|log <id>]");
  },
  extensions: ({ args, name }) => {
    const tabs: Record<string, SettingsTab> = { mcp: "extensions", skills: "skills", tools: "tools", hooks: "integrations" };
    if (!args.length) return settingsAt("extensions");
    if (args.length === 1 && Object.hasOwn(tabs, args[0])) return settingsAt(tabs[args[0]]);
    usage(name, "[mcp|skills|tools|hooks]");
  },
  marketplace: context => HANDLERS.extensions(context),
  learn: ({ snap, args, rest, name }) => {
    const [action = "settings"] = args;
    if (action === "laya") return showResult({ title: "Learning", text: "Laya is retired. In Settings → Roles & presets, choose Omni for the Decision role. No settings changed." });
    if (action === "weights") {
      // Promotion switches the model of the session that runs it, so a separate terminal session
      // would leave this chat on the old one.
      if (["promote", "revert"].includes(args[1]?.toLowerCase())) return showResult({ title: "Learning · Weights", text: "Promoting or reverting an edit switches the model of the terminal session that runs it, not this chat. Use /weights status to review saved edits, then promote from a Dial terminal session. Nothing was changed." });
      showToast("Weight commands use the project’s model, which can differ from this chat’s");
      return runInTerminal(`/weights ${after(rest, name === "weights" ? 0 : 1) || "status"}`);
    }
    if (args.length <= 1) {
      if (action === "status") return learningStatus();
      if (["jobs", "versions", "tasks", "steering"].includes(action)) return call(`Learning · ${action}`, "learning_status", { view: action }, r => ({ text: textOf(r) }), snap.workspace.root, sessionScope(snap));
      if (action === "models") return settingsAt("roles");
      if (action === "train") return settingsAt("training");
      if (action === "settings" || action === "panel") return settingsAt("learning");
    }
    showToast(`Desktop can’t run this /${name} action. Open /learn for settings or run the command in the Dial terminal.`);
  },
  improve: context => HANDLERS.learn(context),
  steering: context => HANDLERS.learn({ ...context, args: ["steering", ...context.args] }),
  weights: context => HANDLERS.learn({ ...context, args: ["weights", ...context.args] }),
  laya: context => HANDLERS.learn({ ...context, args: ["laya", ...context.args] }),
  debug: context => {
    switch (context.rest.trim()) {
      case "report": return call("Redacted diagnostics", "diagnostic_report", {}, r => ({ text: r.text }));
      case "dump": return HANDLERS.dump({ ...context, args: ["all"], rest: "all" });
      case "transcript": return HANDLERS.export({ ...context, args: [], rest: "" });
      case "memory": return HANDLERS.memory({ ...context, args: ["diagnose"], rest: "diagnose" });
    }
    showResult({ title: "Diagnostics", text: "Use /debug report, dump, transcript or memory. A report is redacted; a dump or transcript contains this chat’s content. Other /debug actions describe the terminal itself and run only there." });
  },

  // Reports.
  changelog: ({ snap, rest }) => call("Engine changelog", "changelog", { args: rest.trim() }, (r) => ({
    text: (r.entries as { markdown: string }[]).map((entry) => entry.markdown).join("\n\n"),
  }), snap.workspace.root),
  dump: ({ snap, rest }) => {
    const kind = rest.trim();
    if (kind && kind !== "all" && kind !== "anon") return usage("dump", "[all|anon]");
    return call("Chat dump", "session_diagnostic", { session_id: snap.sessionId, action: kind ? `dump_${kind}` : "dump" }, r => ({ text: r.message }), snap.workspace.root);
  },
  anonymize: ({ snap, rest }) => rest.trim() ? usage("anonymize", "") : call("Anonymize this chat", "session_diagnostic", { session_id: snap.sessionId, action: "anonymize" }, r => ({ text: r.message }), snap.workspace.root),
  trace: ({ snap, rest }) => rest.trim() ? usage("trace", "") : call("Chat trace", "session_diagnostic", { session_id: snap.sessionId, action: "trace" }, r => ({ rows: [{ title: "This chat’s trace", actions: [{ label: "Open trace", run: () => openExternal(r.url) }] }] }), snap.workspace.root),
  usage: ({ args }) => (args[0] === "reset" ? runInTerminal(`/usage ${args.join(" ")}`) : settingsAt("usage")),
  stats: ({ args }) => (args[0] && !args[0].startsWith("--") ? call(`Stats · ${args[0]}`, "stats", { range: args[0] }, (r) => ({ text: describe({ overall: r.report?.overall, by_model: r.report?.by_model }) })) : settingsAt("usage")),
  policy: () => call("Request policy", "policy", {}, (r) => ({ text: textOf(r) })),
  reliability: () => call("Tool reliability", "reliability", {}, (r) => ({ text: textOf(r) })),
  "code-history": codeHistory(),
  evidence: ({ snap, args, rest }) => {
    const [action = "checks"] = args;
    const openCheck = (name: string) => call(`Evidence · ${name}`, "evidence", { action: "check", name }, (r) => ({ text: textOf(r) }), snap.workspace.root, sessionScope(snap));
    if (action === "checks") return call("Evidence · checks", "evidence", { action }, (r) => recordedChecks(r, openCheck), snap.workspace.root, sessionScope(snap));
    // Check names may contain spaces, so the name is everything after the action.
    const checkName = action === "check" ? after(rest, 1).replace(/^(["'])(.*)\1$/, "$2") : "";
    if (checkName) return openCheck(checkName);
    if (action === "inspect" && args[1]) return call(`Evidence · ${args[1]}`, "evidence", { action, reference: args[1] }, (r) => ({ text: textOf(r) }));
    if (action === "lineage" && args[1]) return call("Evidence · lineage", "evidence", { action, references: args.slice(1) }, (r) => ({ text: textOf(r) }));
    if (action === "compare" && args[2]) return call("Evidence · compare", "evidence_compare", { reference: args[1], other: args[2] }, (r) => ({ text: textOf(r) }));
    if (action === "correct" && args[1] && after(rest, 2)) return call("Evidence · correction", "evidence_correct", { reference: args[1], correction: after(rest, 2) }, () => ({ text: "Correction recorded." }));
    usage("evidence", "checks | check <name> | inspect <citation> | lineage <citation>… | compare <a> <b> | correct <citation> <text>");
  },
  benchmark: ({ args }) => {
    const action = args[0] ?? "open";
    if (!["open", "status", "stop"].includes(action)) return usage("benchmark", "[open|status|stop]");
    return call("Benchmarks", "benchmark", { action }, (r) => ({ text: textOf(r) }));
  },
  commands: () => sheet("Commands", async () => {
    const { commands } = await engineCall<{ commands: EngineCommand[] }>("get_available_commands");
    return { commands: (commands ?? []).filter((command) => !isRetiredBuiltin(command)) };
  }, ({ commands }) => ({
    rows: commands.map((c) => ({ title: `/${c.name} ${c.usage}`.trim(), detail: c.description })),
  })),

  // Settings and accounts.
  set: ({ args, rest }) => {
    const project = args.includes("--project");
    const parts = words(rest.replace(/(^|\s)--project(\s|$)/, " "));
    const key = parts[0];
    if (!key) return settingsAt("");
    const valueText = after(rest.replace(/(^|\s)--project(\s|$)/, " "), 1);
    if (!valueText) return call(key, "get_settings", { key }, (r) => ({ text: describe(r.value) }));
    return (async () => {
      if (await call(key, "set_setting", { key, value: settingValue(valueText), scope: project ? "project" : "global" }, () => ({ text: `Saved ${key}${project ? " for this project" : ""}.` }))) await applySaved();
    })();
  },
  reload: () => applySaved().then(() => showToast("Settings reload scheduled")).catch((e) => showToast(readable(e))),
  login: () => settingsAt("providers"),
  logout: async ({ args }) => {
    if (!args[0]) return usage("logout", "<provider>");
    if (!(await confirm(`Sign out of ${args[0]}?`, "Sign out", "Sign out"))) return;
    return call("Sign out", "logout", { provider: args[0] }, (r) => ({ text: textOf(r) }));
  },
  collab: collab(),
  join: ({ args }) => (args[0] ? joinRoom(args[0]) : usage("join", "<link>")),
  leave: () => call("Collaboration", "collaboration_leave"),
  modelpreset: async ({ snap, args }) => {
    if (args[0] !== "apply" || !args[1]) return settingsAt("roles");
    const { readSettings, presetsIn, applyPreset } = await import("./roles");
    const preset = presetsIn(await readSettings()).find((p) => p.name === args[1]);
    if (!preset) return showToast(`No preset named ${args[1]}`);
    if (snap.sessionId && snap.engineId != null) await applyPreset(preset, snap.workspace.root, snap.sessionId, snap.engineId);
  },

  // The desktop's own views.
  watch: () => showPanel("activity"),
  queue: ({ snap, args }) => {
    const item = queueFor(snap).items[Number(args[1]) - 1];
    if (!item) return showToast(args.length ? "No queued prompt with that number" : "Queued prompts show above the message box");
    if (args[0] === "remove") return void removeQueued(snap, item.id);
    if (args[0] === "edit") return void editQueued(snap, item.id);
  },
  theme: () => settingsAt("appearance"),
  changes: openChanges,
  // Terminal-only in the engine; Desktop draws them as Settings pages.
  doctor: () => settingsAt("health"),
  image: ({ snap, args, rest }) => {
    const action = args[0]?.toLowerCase();
    return action && action !== "settings" ? generateImage(snap, action, args, rest) : settingsAt("images");
  },
  relay: async ({ args }) => {
    const [action = "status", bind] = args;
    if (action !== "start" && action !== "stop" && action !== "status") return;
    if (action === "start" && bind && !/^(?:127(?:\.\d{1,3}){3}|localhost|\[::1\]):\d+$/.test(bind)
      && !(await confirm(`Listen on ${bind}? Other machines on that network can reach the relay. Rooms still need their invite.`, "Start Desktop relay", "Start"))) return;
    if (action === "stop" && !(await confirm("Stop the Desktop relay? Connected collaborators may lose their connection.", "Stop Desktop relay", "Stop"))) return;
    return sheet("Desktop relay", () => sessionToolsApi.relay(action, bind), result => ({
      text: result.bind ? `Running on ${result.bind}.` : "Stopped.",
    }));
  },
  setup: () => settingsAt("health"),
  update: async ({ args, rest }) => {
    // Desktop installs only the latest release; a chosen version or a flag needs the CLI.
    if (args.length) return runInTerminal(`/update ${rest}`);
    settingsAt("updates");
    const { checkApp, checkEngine } = await import("./updates");
    await Promise.all([checkApp(), checkEngine()]);
  },
  gc: () => settingsAt("maintenance"),
  images: () => settingsAt("maintenance"),
  compute: () => settingsAt("maintenance"),
  rules: () => settingsAt("maintenance"),
  // Served by `list_hooks`/`ssh_hosts`; an engine without them still sends these to the terminal.
  hooks: () => settingsAt("integrations"),
  ssh: () => settingsAt("integrations"),
  tree: () => sessionTreeView(),
  share: ({ args }) => (args.length ? runInTerminal(`/share ${args.join(" ")}`) : shareView()),
  security: ({ snap, args, rest, rpc }) => {
    // An older engine, and the forms without a Desktop view, run in the terminal.
    if (rpc?.surface === "terminal") return runInTerminal(`/security ${rest}`.trim());
    const [action, value] = args;
    if (!action || (action === "scans" && args.length === 1)) return securityView(snap);
    if (action === "show" && value && args.length === 2) return securityReport(snap, value);
    if (action === "scan" && args.length === 1) return securityScan(snap);
    if (action === "scan" && args.length === 2 && /^base=./.test(value)) return securityScan(snap, value.slice(5));
    return runInTerminal(`/security ${rest}`);
  },
  review: ({ snap, args, rest }) => {
    if (args[0]?.toLowerCase() === "files") return reviewFiles(snap, args.slice(1));
    if (!args.length || args[0] === "uncommitted") return aiReviewView({ kind: "uncommitted" }, args.slice(1).join(" "));
    if ((args[0] === "base" || args[0] === "commit") && args[1]) return aiReviewView({ kind: args[0], value: args[1] }, args.slice(2).join(" "));
    return aiReviewView({ kind: "uncommitted" }, rest);
  },
  understanding: ({ snap, args, rest, rpc }) => (args[0] === "build"
    ? runInTerminal(`/understanding ${rest}`)
    : understandingView(rest.trim(), rpc?.surface === "method" && rpc.method === "project_understanding" ? snap.workspace.root : undefined)),
  experience: ({ snap, args, rpc }) => (args[0] === "ledger"
    ? runInTerminal("/experience ledger")
    : experienceView(rpc?.surface === "method" && rpc.method === "project_experience" ? snap.workspace.root : undefined)),
  // Only the explicit force form still requires the terminal.
  wt: ({ snap, args, rest }) => worktreeCommand(snap.workspace.root, args, rest),
};

/** Desktop-only names the engine lists as terminal-only but the desktop shows its own way. */
// `/tree` is served by `session_tree` on engines that have it; older ones report it terminal-only.
const DESKTOP_TERMINAL = new Set(["changes", "wt", "share", "review", "understanding", "experience", "watch", "modelpreset", "login", "schedule", "doctor", "setup", "update", "gc", "image", "images", "relay", "compute", "rules", "debug", "weights", "marketplace", "extensions", "learn", "improve", "laya"]);

export function usesTerminal(name: string, rpc: EngineCommand["rpc"] | undefined) {
  return rpc?.surface === "terminal" && !(hasHandler(name) && DESKTOP_TERMINAL.has(name));
}

/** Whether `name` has an argument-aware desktop handler. */
export function hasHandler(name: string) {
  return Object.hasOwn(HANDLERS, name);
}

/** The surface the engine reports for a builtin, or a sentinel for non-dispatchable commands. */
function surfaceOf(name: string, list: EngineCommand[]) {
  const cmd = list.find((c) => c.name === name);
  if (cmd && isRetiredBuiltin(cmd)) return "retired";
  return cmd?.kind === "builtin" ? cmd.rpc.surface : cmd ? "prompt" : undefined;
}

/**
 * A typed `/name args` the desktop runs itself: builtin commands with a handler, and terminal-only
 * ones (run in the Terminal panel). Custom commands and skills return `null`: sending expands them.
 */
export function typedCommand(text: string, list: EngineCommand[]): { name: string; rest: string } | null {
  const m = /^\/([a-z][\w-]*)(?:\s+([\s\S]*))?$/i.exec(text.trim());
  if (!m) return null;
  const name = m[1].toLowerCase();
  const surface = surfaceOf(name, list);
  if (surface === "prompt" || surface === "retired") return null;
  if (hasHandler(name) || surface === "terminal" || (surface && list.length)) return { name, rest: m[2] ?? "" };
  return null;
}

/** Shared preflight for menu actions and typed variants. Local navigation stays usable offline. */
export function commandBlocker(snap: OpenSnapshot, name: string, args: string[] = []): string {
  const sub = args[0]?.toLowerCase();
  if (args.length > 1 && (Object.hasOwn(TOGGLES, name) || name === "fast" || name === "plan")) {
    return `Use /${name} ${name === "fast" ? "[on|ultra|off|status]" : name === "plan" ? "[on|off]" : "[on|off|status]"}`;
  }
  if (name === "undo" && sub === "files") return "";
  if (name === "review" && sub === "files" && args.length === 1) return "";
  const offline = snap.connection.state === "live" ? "" : "Dial isn't connected. Reconnect first";
  const waiting = snap.turnRunning ? "Wait for this turn to finish, or stop it first" : "";
  const unsaved = "This chat isn't saved yet. Send a message first";
  const empty = "This chat has no messages yet. Send a message first";
  switch (name) {
    case "compact": case "handoff": case "shake": return offline || waiting || (canCompact(snap) ? "" : empty);
    case "undo": return offline || waiting || (canUndo(snap) ? "" : "There is no turn to undo yet. Send a message first");
    case "retry": return offline || waiting || (canRetry(snap) ? "" : "Only a failed turn can be retried. Send a new message instead");
    case "fresh": case "branch": return offline || waiting;
    case "restart": return waiting;
    // Status and Stop work during a turn and offline; a bare /loop turns a running loop off.
    case "loop": return (args.length === 1 && ["status", "stop", "off"].includes(args[0])) || (!args.length && loopStatus.value) ? "" : offline || waiting;
    case "goal": return offline || (sub === "guided" || sub === "contract" ? waiting : "");
    case "rename": case "pin": case "delete": case "fork": case "move": {
      const session = openSession(snap);
      if (!session) return (name === "fork" && (offline || waiting)) || unsaved;
      const availability = chatAvailability(snap, session);
      if (name === "fork" || name === "move") return availability.forkBlocker || (name === "move" && session.openElsewhere ? "Close this chat in the other window first" : "");
      return name === "delete" ? availability.busy : "";
    }
    case "export": return offline || (!openSession(snap) ? unsaved : snap.entries.length ? "" : empty);
    case "copy": return snap.entries.length ? "" : empty;
    case "voice": return offline || (snap.voice.phase === "off" ? "" : "Voice is active. Stop voice before starting again");
    case "extensions": case "marketplace": case "weights": case "laya": case "watch": case "changes":
    case "theme": case "doctor": case "setup": case "update": case "gc": case "images": case "compute": case "rules":
    case "permissions": case "hooks": case "ssh": case "login": case "queue": return "";
    case "learn": case "improve": return sub && ["status", "versions", "jobs", "tasks", "steering"].includes(sub) ? offline : "";
    case "image":
      if (!sub || (sub === "settings" && args.length === 1)) return "";
      if (sub === "edit" ? args.length > 2 : (sub === "generate" || sub === "gif") && args.length > 1) return offline || waiting;
      return "Use /image generate <prompt>, /image gif <prompt>, /image edit <file> <prompt> or /image settings";
    case "relay": return !args.length || (args.length === 1 && ["status", "stop"].includes(args[0])) || (args[0] === "start" && args.length <= 2 && args[1] !== "")
      ? "" : "Use /relay start [ADDR], /relay stop or /relay status";
    case "mcp":
      if (!sub) return "";
      if (sub === "prompt") return args.length >= 3 && /^[\w.-]+$/.test(args[1]) && args[2]
        ? offline : "Use /mcp prompt <server> <name> [key=value…]";
      if (["login", "logout", "unauth", "test", "enable", "disable", "remove"].includes(sub)) {
        return args.length === 2 && args[1] ? offline : `Use /mcp ${sub} <server>`;
      }
      if (["add", "smithery-install"].includes(sub) && args.length > 1) return "Use /mcp to configure the server in Extensions, or run the full command in the terminal.";
      if (["list", "add", "smithery-install", "help", "prompts", "resources", "notifications", "reload", "reconnect"].includes(sub)) {
        if (args.length !== 1) return `Use /mcp ${sub} without arguments`;
        return ["list", "add", "help"].includes(sub) ? "" : offline;
      }
      return "Unknown MCP action. Use /mcp to open Extensions.";
    case "model": case "effort": case "approval": case "skills": case "dirs": case "add-dir": case "remove-dir":
    case "schedule": case "activity": case "memory": case "checks": case "set": case "search": case "sessions":
    case "stats": case "usage": case "modelpreset": return args.length ? offline : "";
    case "new": case "clear": case "plan": case "fast": case "slow": case "extended-context": case "drafter": return offline;
    default: return hasHandler(name) ? offline : "";
  }
}

/** Timing describes the action selected, not what a later choice in a picker might do. */
export function commandTiming(snap: OpenSnapshot, name: string, args: string[] = []) {
  const sub = args[0]?.toLowerCase();
  if (name === "clear" && snap.sessionId && snap.sessionId !== snap.collabSessionId) return "Asks to stop this turn";
  if (sub !== "status" && (Object.hasOwn(TOGGLES, name) || ["plan", "fast", "advisor"].includes(name))) return "After this turn";
  if ((name === "model" && args[0]?.includes("/")) || (name === "effort" && args.length === 1)
      || (["add-dir", "remove-dir"].includes(name) && args.length) || (name === "dirs" && (sub === "add" || sub === "remove") && args.length > 1)) return "After this turn";
  return "Now";
}

/** Resolve aliases before checking availability so the hint and Enter use the same destination. */
export function typedAction(snap: OpenSnapshot, name: string, rest: string, list: EngineCommand[], fallback?: () => void) {
  let args = words(rest);
  if ((name === "extensions" || name === "marketplace") && args.length > 1 && (args[0] === "skills" || args[0] === "mcp")) {
    name = args[0];
    args = args.slice(1);
    rest = after(rest, 1);
  }
  const rpc = list.find(c => c.kind === "builtin" && c.name === name)?.rpc;
  const terminal = usesTerminal(name, rpc) && !(name === "undo" && args[0]?.toLowerCase() === "files");
  const timing = terminal ? "Separate terminal now" : commandTiming(snap, name, args);
  let reason = terminal ? terminalBlocker(`/${name}`) : commandBlocker(snap, name, args);
  // An engine that lists /image as terminal-only has settings to show but no direct generation.
  if (!reason && name === "image" && args.length && args[0].toLowerCase() !== "settings" && rpc?.surface === "terminal") {
    reason = "This engine can’t generate images from Desktop. Update Dial, or ask for the image in this chat.";
  }
  if (!reason && !terminal && !hasHandler(name)) {
    if (!fallback) reason = `Desktop has no /${name} action. Run it in the owning Dial terminal.`;
    else if (args.length) reason = `Desktop doesn’t accept arguments for /${name}. Run /${name} without arguments.`;
  }
  return { name, args, rest, rpc, terminal, timing, reason };
}

/** False means preflight refused the action; leave the draft in the composer for correction. */
export function runTyped(snap: OpenSnapshot, name: string, rest: string, list: EngineCommand[], fallback?: () => void) {
  if (surfaceOf(name, list) === "retired") return false;
  try {
    const action = typedAction(snap, name, rest, list, fallback);
    if (action.reason) {
      showToast(`/${name}: ${action.reason}`);
      return false;
    }
    if (action.terminal) runInTerminal(`/${action.name} ${action.rest}`);
    else if (hasHandler(action.name)) void Promise.resolve(HANDLERS[action.name]({ snap, ...action })).catch(e => showToast(readable(e)));
    else fallback?.();
    return true;
  } catch (error) {
    showToast(readable(error));
    return false;
  }
}
