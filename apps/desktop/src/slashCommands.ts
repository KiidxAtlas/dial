// The composer's slash menu: the terminal's commands, run the desktop way.
//
// The engine lists every slash command with where a client finds it (`get_available_commands`).
// Commands with a desktop control run it; custom commands and skills go into the box so the
// task can be typed after them (sending expands them as in the terminal); terminal-only commands
// stay discoverable and say why, except compatibility commands that users must type explicitly.

import { engine, folders } from "./bridge";
import { copyText, conversationMarkdown, openSession, startRename } from "./sessionActions";
import { isRetiredBuiltin, type EngineCommand } from "./engineTools";
import { commandBlocker, commandTiming, hasHandler, runInTerminal, runTyped, terminalBlocker, typedCommand, usesTerminal } from "./commandRunner";
import { clearChat } from "./freshChat";
import { showPanel, showSidebar } from "./workspace";
import type { OpenSnapshot } from "./types";
import { ui, type SettingsTab } from "./ui";

export interface SlashCommand {
  name: string;
  detail: string;
  /** Arguments hint, like `<message>`. */
  usage?: string;
  kind: "desktop" | "custom" | "skill" | "terminal";
  /** Where it runs (terminal-only), or why it cannot run now when there is no `run`. */
  reason?: string;
  /** Put `name ` in the box for the user to finish, instead of running. */
  insert?: boolean;
  run?: () => void;
}

export interface SlashContext {
  snap: OpenSnapshot;
  showApprovals: () => void;
  showModes: () => void;
}

function settingsAt(tab: SettingsTab) {
  ui.settingsTab = tab;
  ui.settingsOpen = true;
}

/** Desktop actions for engine command names: a string says why it cannot run now and what to do;
 *  `null` hides the command (nothing to show here). */
function desktopAction(name: string, c: SlashContext): (() => void) | string | null | undefined {
  const { snap } = c;
  const session = openSession(snap);
  const reason = commandBlocker(snap, name);
  if (reason) return reason;
  const map: Record<string, (() => void) | string | null> = {
    model: () => (ui.modelPickerOpen = true),
    switch: () => (ui.modelPickerOpen = true),
    effort: () => (ui.modelPickerOpen = true),
    new: () => void engine.newSession(),
    fork: session && (() => void engine.forkSession(session.id, snap.workspace.root)),
    rename: session && (() => startRename(session.id, "title")),
    export: session && (() => void engine.exportSession(snap, session.title)),
    compact: () => void engine.compact(snap),
    undo: () => void engine.undoTurn(snap),
    retry: () => void engine.retryTurn(snap),
    approval: c.showApprovals,
    mode: c.showModes,
    settings: () => settingsAt(""),
    set: () => settingsAt(""),
    sessions: () => { showSidebar(); ui.focusSearch++; },
    search: () => { showSidebar(); ui.focusSearch++; },
    delete: session && (() => void engine.deleteSessions([session])),
    pin: session && (() => void engine.pinSession(session.id, !session.pinned)),
    cost: () => settingsAt("usage"),
    modelpreset: () => settingsAt("roles"),
    usage: () => settingsAt("usage"),
    stats: () => settingsAt("usage"),
    processes: () => showPanel("activity"),
    activity: () => showPanel("activity"),
    checks: () => settingsAt("checks"),
    skills: () => settingsAt("skills"),
    extensions: () => settingsAt("extensions"),
    mcp: () => settingsAt("extensions"),
    memory: () => settingsAt("memory"),
    dirs: () => settingsAt("folders"),
    "add-dir": () => settingsAt("folders"),
    "remove-dir": () => settingsAt("folders"),
    schedule: () => settingsAt("schedules"),
    help: () => (ui.shortcutsOpen = true),
    hotkeys: () => (ui.shortcutsOpen = true),
    controls: () => (ui.shortcutsOpen = true),
    theme: () => settingsAt("appearance"),
    copy: () => void copyText(conversationMarkdown(snap), "Chat copied as Markdown"),
    restart: () => void engine.reconnect(),
    // The desktop does these its own way already, without a command.
    queue: null, draft: null, attachments: null, exit: null, commands: null, session: null, tools: null, reload: null,
  };
  return Object.hasOwn(map, name) ? map[name] : undefined;
}

/** Commands the desktop always has, even before the engine lists its own. */
function localCommands(c: SlashContext): SlashCommand[] {
  const { snap } = c;
  const companion = !!snap.collabSessionId && snap.sessionId === snap.collabSessionId;
  const list: SlashCommand[] = [
    { name: "/clear", usage: "[prompt]", detail: companion ? "Clear the Companion transcript and keep its memory and research" : "Move this chat to Recently Deleted and start fresh with the same setup", kind: "desktop", run: () => void clearChat(snap) },
    { name: "/open", detail: "Open another project folder", kind: "desktop", run: () => void folders.choose() },
    { name: "/watch", detail: "Open Work: tool calls, background jobs and workers", kind: "desktop", run: () => showPanel("activity") },
    { name: "/think", detail: "Model and reasoning level", kind: "desktop", run: () => (ui.modelPickerOpen = true) },
    { name: "/voice", detail: "Talk to Dial using the microphone (⇧⌘V)", kind: "desktop", run: () => void engine.voiceStart() },
  ];
  return list;
}

/** Fallback when the engine list is not loaded: the core terminal commands. */
const CORE = ["model", "new", "compact", "undo", "mode", "retry", "fork", "plan", "usage", "skills", "memory", "checks"];
const CORE_DESCRIPTIONS: Record<string, string> = {
  model: "Switch model for this chat",
  new: "Start a new chat",
  compact: "Summarize older turns to free context",
  undo: "Undo the last turn",
  mode: "Change how Dial works in this chat",
  retry: "Retry the last turn",
  fork: "Duplicate this chat",
  plan: "View or update the plan",
  usage: "Inspect token usage and limits",
  skills: "Browse available skills",
  memory: "Inspect saved memory",
  checks: "Show verification checks",
};

// Presentation only: keep engine discovery intact for typed dispatch and explicit /commands help.
const MANUAL_BUILTINS = new Set([
  "loop", "cleanse", "advisor", "external-thinking", "laya",
]);

/** An exact manual command must run as typed, even if a suggested name contains it. */
export function isManualSlash(text: string, engineList: EngineCommand[]): boolean {
  return MANUAL_BUILTINS.has(text.slice(1).toLowerCase()) && typedCommand(text, engineList) !== null;
}

/** Suggested slash commands, desktop-runnable first, then custom and skills, then terminal-only,
 *  then those that cannot run right now. */
export function slashCommands(c: SlashContext, engineList: EngineCommand[]): SlashCommand[] {
  const out: SlashCommand[] = [];
  const unavailable: SlashCommand[] = [];
  for (const item of localCommands(c)) {
    const reason = commandBlocker(c.snap, item.name.slice(1));
    if (reason) unavailable.push({ ...item, detail: reason, reason, run: undefined });
    else out.push(item);
  }
  out.push(
    { name: "/review files", detail: "Inspect changed files", usage: "[turn path]", kind: "desktop", run: () => runTyped(c.snap, "review", "files", engineList) },
    { name: "/undo files", detail: "Find out how to restore files without rewinding the chat", kind: "desktop", run: () => runTyped(c.snap, "undo", "files", engineList) },
  );
  if (engineList.some((cmd) =>
    cmd.name === "goal" && cmd.kind === "builtin" && cmd.rpc.surface === "method" && cmd.rpc.method === "goal")) {
    for (const [sub, detail, usage] of [
      ["guided", "Have Dial help shape an ongoing goal in chat", "<idea>"],
      ["contract", "Define deliverables and verification for a task", "<task>"],
    ]) {
      const reason = commandBlocker(c.snap, "goal", [sub]);
      const name = `/goal ${sub}`;
      if (reason) unavailable.push({ name, detail: reason, reason, usage, kind: "desktop" });
      else out.push({ name, detail, usage, kind: "desktop", insert: true });
    }
  }
  const seen = new Set([...out, ...unavailable].map((x) => x.name));
  const terminal: SlashCommand[] = [];
  const source: EngineCommand[] = engineList.length
    ? engineList
    : CORE.map((name) => ({ name, usage: "", description: "", kind: "builtin", rpc: { surface: "method", method: "" } }));
  for (const cmd of source) {
    if (isRetiredBuiltin(cmd)) continue;
    const name = `/${cmd.name}`;
    if (seen.has(name)) continue;
    seen.add(name);
    if (cmd.kind === "custom" || cmd.kind === "skill") {
      out.push({ name, detail: cmd.description || (cmd.kind === "skill" ? "Use this skill" : "Custom command"), usage: cmd.usage, kind: cmd.kind, insert: true });
      continue;
    }
    if (MANUAL_BUILTINS.has(cmd.name)) continue;
    const action = desktopAction(cmd.name, c);
    if (action === null) continue;
    if (typeof action === "string") unavailable.push({ name, detail: action, reason: action, usage: cmd.usage, kind: "desktop" });
    else if (action) out.push({ name, detail: capital(cmd.description) || CORE_DESCRIPTIONS[cmd.name] || "", usage: cmd.usage, kind: "desktop", run: action });
    else if (usesTerminal(cmd.name, cmd.rpc)) {
      const reason = terminalBlocker(name);
      if (reason) unavailable.push({ name, detail: reason, reason, usage: cmd.usage, kind: "terminal" });
      else terminal.push({
        name, detail: capital(cmd.description), usage: cmd.usage, kind: "terminal",
        reason: "Runs in the terminal panel",
        run: cmd.usage ? undefined : () => runInTerminal(name),
        insert: !!cmd.usage,
      });
    } else if (hasHandler(cmd.name))
      out.push({
        name, detail: capital(cmd.description) || CORE_DESCRIPTIONS[cmd.name] || "", usage: cmd.usage, kind: "desktop",
        run: () => runTyped(c.snap, cmd.name, "", engineList),
        // Commands that need their arguments go into the box to finish.
        insert: /^</.test(cmd.usage.trim()),
      });
    else {
      const reason = "No Desktop action. Run this command in the owning Dial terminal.";
      unavailable.push({ name, detail: reason, reason, usage: cmd.usage, kind: "desktop" });
    }
  }
  if (c.snap.turnRunning) {
    for (const command of [...out, ...terminal]) {
      const name = command.name.slice(1);
      const timing = command.kind === "terminal" ? "Separate terminal now"
        : command.kind !== "desktop" ? "Insert prompt now"
        : commandTiming(c.snap, name);
      command.detail = `${timing} · ${command.detail}`;
    }
  }
  return [...out, ...terminal, ...unavailable];
}

/** Commands matching what is typed after `/`: name starts first, then name contains. */
export function matchSlash(list: SlashCommand[], typed: string): SlashCommand[] {
  const q = typed.toLowerCase();
  const matches = list.filter((x) => x.name.toLowerCase().startsWith(q));
  const exact = matches.find((x) => x.name.toLowerCase() === q);
  const starts = exact ? [exact, ...matches.filter((x) => x !== exact)] : matches;
  if (q.length < 2) return starts.filter((x) => x.kind !== "terminal");
  const inside = list.filter((x) => !starts.includes(x) && x.name.toLowerCase().includes(q.slice(1)));
  return [...starts, ...inside];
}

function capital(text: string) {
  return text ? text[0].toUpperCase() + text.slice(1) : text;
}
