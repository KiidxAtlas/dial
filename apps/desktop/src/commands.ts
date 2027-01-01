// Everything the palette (⌘K) can do, and the shortcut list. Keys here are the ones App.vue handles.

import { ref } from "vue";
import { ask } from "./confirmation";
import { collabApi, engine, files, folders, showToast, snapshot } from "./bridge";
import { aiReviewView, experienceView, gitLogView, importSessions, learningStatus, runInTerminal, runTyped, sessionTreeView, shareView, understandingView, worktreesView } from "./commandRunner";
import { addToPrompt } from "./workspace";
import { recentProjects } from "./projects";
import type { CompanionChatChange, OpenSnapshot } from "./types";
import { focusComposer, ui, type SettingsTab } from "./ui";
import { appearance, PALETTES, zoomBy, type Theme } from "./appearance";
import { showPanel, showSidebar, sidebarShown, toggleSidebar, workspace } from "./workspace";
import { checkApp, checkEngine } from "./updates";
import { canUseTaskRecipes, insertTaskRecipe, taskRecipes } from "./taskRecipes";
import { stopTurn } from "./queue";
import { awaitingTurn } from "./submissions";
import {
  canCompact,
  canRetry,
  canUndo,
  goToSession,
  historyFilter,
  conversationMarkdown,
  copyText,
  editLastPrompt,
  openSession,
  listedSession,
  sessionOrder,
  sessionItems,
  stepSession,
} from "./sessionActions";

export interface Command {
  id: string;
  label: string;
  group: string;
  icon?: string;
  /** Shown on the right, like `⌘N`. */
  hint?: string;
  /** Extra words the filter matches. */
  keywords?: string;
  run: () => void;
}

/** The terminal's slash command for the same action, from the first `/word` in `keywords`. */
export function slashOf(command: Pick<Command, "keywords">): string | null {
  return command.keywords?.match(/(?:^|\s)(\/[a-z][a-z-]*)/)?.[1] ?? null;
}

export const conversationFindOpen = ref(false);

function openConversationFind() {
  ui.settingsOpen = false;
  conversationFindOpen.value = true;
}
export function startNewSession(snap: OpenSnapshot) {
  if (snap.connection.state !== "live") return;
  ui.settingsOpen = false;
  engine.newSession();
  focusComposer();
}

/** Show this project's selected Companion chat in the main window. */
export async function openCollabChat(root: string) {
  try {
    ui.settingsOpen = false;
    ui.typeOpen = null;
    await collabApi.openChat(root);
    return true;
  } catch (error) {
    showToast(`Could not open Companion chat: ${error}`);
    return false;
  }
}

export async function changeMainCompanionChat(root: string, change: CompanionChatChange) {
  try {
    await collabApi.changeChat(root, change);
    if ((change.action === "create" || change.action === "select") && snapshot.value?.workspace?.root === root) ui.typeOpen = null;
  } catch (error) {
    showToast(`Could not update Companion chats: ${error}`);
  }
}

/** Permanently erase the project's Companion history without switching away from the current view. */
export async function startFreshCollab(root: string) {
  const ok = await ask("Permanently delete this project's Companion transcript, saved memory, research, and delegated chat history? Other chats and project files are not affected.", { title: "Start fresh Companion chat", kind: "warning", okLabel: "Start fresh", cancelLabel: "Cancel" }).catch(() => false);
  if (!ok) return;
  try {
    await collabApi.reset(root, "all");
    showToast("Companion history cleared.");
  } catch (error) { showToast(`Could not start a fresh Companion chat: ${error}`); }
}

const THEMES: { theme: Theme; label: string; icon: string }[] = [
  { theme: "system", label: "Match the system", icon: "monitor" },
  { theme: "light", label: "Light", icon: "sun" },
  { theme: "dark", label: "Dark", icon: "moon" },
];

/** The palette can reuse its index while streaming replaces the transcript. Compare
 * availability, not message contents; the caller resolves the action afresh on Enter. */
export function commandSnapshot(snap: OpenSnapshot, previous?: OpenSnapshot): OpenSnapshot {
  if (previous && previous.sessions === snap.sessions && previous.workspace.root === snap.workspace.root
    && previous.collabSessionId === snap.collabSessionId && previous.collabSessions === snap.collabSessions
    && previous.engineId === snap.engineId && previous.sessionId === snap.sessionId && previous.startupDraftKey === snap.startupDraftKey
    && previous.connection.state === snap.connection.state && previous.voice.phase === snap.voice.phase
    && previous.turnRunning === snap.turnRunning && !!previous.entries.length === !!snap.entries.length
    && (previous.entries === snap.entries || (canUndo(previous) === canUndo(snap) && canRetry(previous) === canRetry(snap)))) {
    return previous;
  }
  return snap;
}

const chatCommandHints: Record<string, Partial<Pick<Command, 'label' | 'keywords' | 'hint'>>> = {
  rename: { label: 'Rename chat', hint: 'F2' },
  fork: { label: 'Duplicate chat' },
  copy: { label: 'Copy chat as Markdown' },
  'move-project': { keywords: 'chat' },
  'trash-chat': { keywords: 'delete chat trash' },
  'export-html': { keywords: 'export page web share standalone /export --html' },
  edit: { keywords: 'undo resend change' },
  retry: { keywords: 'again failed' },
  compact: { keywords: 'context summarize free tokens' },
};

export function commands(snap: OpenSnapshot, sessionLimit = Infinity): Command[] {
  const live = snap.connection.state === "live";
  const session = openSession(snap);
  const list: Command[] = [];
  const add = (command: Command, when = true) => when && list.push(command);

  add({ id: "new", group: "Chat", label: "New chat", icon: "plus", hint: "⌘N", keywords: "session", run: () => startNewSession(snap) }, live);
  add({ id: "stop", group: "Chat", label: "Stop the turn", icon: "stop", hint: "Esc", run: () => stopTurn(snap) }, snap.turnRunning || awaitingTurn(snap));
  add({ id: "collab-open", group: "Chat", label: "Open Companion chat", icon: "chat", keywords: "collab companion widget", run: () => void openCollabChat(snap.workspace.root) }, live);
  add({ id: "collab-reset", group: "Chat", label: "Start fresh Companion chat…", icon: "refresh", keywords: "collab companion reset delete memory research", run: () => void startFreshCollab(snap.workspace.root) }, live);
  add(
    snap.voice.phase === "off"
      ? { id: "voice", group: "Chat", label: "Talk to Dial (voice mode)", icon: "mic", hint: "⇧⌘V", keywords: "voice speak talk microphone", run: () => void engine.voiceStart() }
      : { id: "voice-end", group: "Chat", label: "End voice mode", icon: "mic", keywords: "voice stop", run: () => void engine.voiceStop() },
    live,
  );
  if (session) {
    for (const item of sessionItems(snap, session, 'title')) {
      if ('divider' in item || item.disabled || !item.id) continue;
      const { id, icon } = item;
      const label = id === 'pin' ? session.pinned ? 'Unpin chat' : 'Pin chat' : item.label;
      add({ id, group: 'Chat', icon, label, ...chatCommandHints[id], run: 'run' in item && item.run ? item.run : (() => {
        // ContextMenu enters a single prompt directly; a folder submenu opens at its choices.
        ui.menu = { x: window.innerWidth / 2 - 120, y: window.innerHeight / 3,
          items: item.submenu ?? [item], title: item.submenu ? label : undefined };
      }) });
    }
  } else {
    // A new chat can have visible turns before its sidebar row arrives.
    add({ id: 'copy', group: 'Chat', label: 'Copy chat as Markdown', icon: 'copy', run: () => copyText(conversationMarkdown(snap), 'Chat copied as Markdown') }, snap.entries.length > 0);
    add({ id: 'edit', group: 'Chat', label: 'Edit last prompt', icon: 'pencil', ...chatCommandHints.edit, run: () => editLastPrompt(snap) }, live && canUndo(snap));
    add({ id: 'undo', group: 'Chat', label: 'Undo last turn', icon: 'undo', run: () => engine.undoTurn(snap) }, live && canUndo(snap));
    add({ id: 'retry', group: 'Chat', label: 'Retry last prompt', icon: 'refresh', ...chatCommandHints.retry, run: () => engine.retryTurn(snap) }, canRetry(snap));
    add({ id: 'compact', group: 'Chat', label: 'Compact chat', icon: 'compress', ...chatCommandHints.compact, run: () => engine.compact(snap) }, canCompact(snap));
  }
  add({ id: "find", group: "Chat", label: "Find in chat", icon: "search", hint: "⌘F", run: openConversationFind }, snap.entries.length > 0);
  add({ id: "focus-composer", group: "Chat", label: "Focus the message box", icon: "chat", hint: "⌘L", keywords: "type prompt input", run: () => { ui.settingsOpen = false; focusComposer(); } });
  const canStep = sessionOrder(snap).length > 1;
  add({ id: "next-session", group: "Chat", label: "Next chat", icon: "arrowDown", hint: "⇧⌘]", keywords: "switch down", run: () => stepSession(snap, 1) }, canStep);
  add({ id: "prev-session", group: "Chat", label: "Previous chat", icon: "arrowUp", hint: "⇧⌘[", keywords: "switch up", run: () => stepSession(snap, -1) }, canStep);
  add({ id: "chat-inbox", group: "Chat", label: "Open chat inbox", icon: "list", keywords: "waiting failed finished completed", run: () => {
    showSidebar();
    historyFilter.value = 'Inbox';
    ui.focusSearch++;
  } });
  add({ id: "search-sessions", group: "Chat", label: "Search chats", icon: "search", hint: "⇧⌘F", keywords: "filter find sidebar", run: () => { showSidebar(); ui.focusSearch++; } });

  if (canUseTaskRecipes(snap)) {
    for (const recipe of taskRecipes()) {
      add({
        id: `recipe-${recipe.id}`,
        group: "Task recipes",
        label: recipe.title,
        icon: "pencil",
        keywords: recipe.detail,
        run: () => insertTaskRecipe(recipe.prompt),
      });
    }
  }

  add({
    id: "model",
    group: "Model",
    label: "Change model…",
    icon: "sparkle",
    hint: "⇧⌘M",
    keywords: "provider",
    run: () => {
      ui.settingsOpen = false;
      ui.modelPickerOpen = true;
    },
  });

  add({ id: "sidebar", group: "View", label: sidebarShown() ? "Hide sidebar" : "Show sidebar", icon: "panelLeft", hint: "⌘B", run: toggleSidebar });
  add({
    id: "inspector",
    group: "View",
    label: ui.inspectorOpen ? "Hide plan and changes" : "Show plan and changes",
    icon: "sidebar",
    hint: "⌥⌘I",
    keywords: "inspector diff",
    run: () => (ui.inspectorOpen = !ui.inspectorOpen),
  });
  add({ id: "browser", group: "View", label: "Open the browser", icon: "globe", hint: "⇧⌘B", keywords: "web page preview localhost url", run: () => showPanel("browser") });
  add({ id: "research", group: "View", label: "Open Research", icon: "book", keywords: "sources map graph web citations investigation project", run: () => showPanel("research") });
  add({ id: "boards", group: "View", label: "Open Boards", icon: "chip", keywords: "hardware serial USB Arduino ESP32 monitor capture", run: () => showPanel("boards") });
  add({ id: "files", group: "View", label: "Browse files", icon: "folder", hint: "⇧⌘E", keywords: "explorer tree project open file", run: () => showPanel("files") });
  add({ id: "quick-open", group: "View", label: "Quick-open project file", icon: "file", hint: "⌘P", run: () => { ui.filePalette = true; ui.paletteOpen = true; } });
  add({ id: "terminal", group: "View", label: "Open the terminal", icon: "terminal", hint: "⌃`", keywords: "shell console commands run", run: () => showPanel("terminal") });
  add({ id: "changes", group: "View", label: "Show changed files", icon: "diff", keywords: "diff review edits", run: () => showPanel("changes") });
  add({ id: "activity", group: "View", label: "Open Work", icon: "activity", keywords: "activity watch jobs tool calls /watch", run: () => showPanel("activity") });
  add({ id: "workers", group: "View", label: "Open Workers", icon: "workers", keywords: "session tasks messages", run: () => showPanel("workers") });
  add({ id: "peers", group: "View", label: "Open Peers", icon: "chat", keywords: "project sessions messages", run: () => showPanel("peers") });
  add({
    id: "auto-previews",
    group: "View",
    label: workspace.autoOpenPreviews ? "Stop opening dev servers in the browser" : "Open dev servers in the browser automatically",
    icon: "globe",
    keywords: "preview localhost auto open",
    run: () => (workspace.autoOpenPreviews = !workspace.autoOpenPreviews),
  });
  for (const t of THEMES)
    add(
      { id: `theme-${t.theme}`, group: "View", label: `Theme: ${t.label}`, icon: t.icon, keywords: "appearance color mode", run: () => (appearance.theme = t.theme) },
      appearance.theme !== t.theme,
    );
  for (const p of PALETTES)
    add(
      { id: `palette-${p.id}`, group: "View", label: `Color theme: ${p.name}`, icon: "sparkle", keywords: "appearance colour palette accent", run: () => (appearance.palette = p.id) },
      appearance.palette !== p.id,
    );
  add({ id: "zoom-in", group: "View", label: "Zoom in", icon: "plus", hint: "⌘+", keywords: "bigger text size", run: () => zoomBy(1) });
  add({ id: "zoom-out", group: "View", label: "Zoom out", icon: "minus", hint: "⌘−", keywords: "smaller text size", run: () => zoomBy(-1) });
  add({ id: "zoom-reset", group: "View", label: "Actual size", hint: "⌘0", keywords: "zoom reset", run: () => zoomBy(0) }, appearance.zoom !== 1);

  add({ id: "settings", group: "App", label: "Settings", icon: "gear", hint: "⌘,", keywords: "preferences background /settings", run: () => (ui.settingsOpen = true) });
  const page = (tab: SettingsTab) => () => { ui.settingsTab = tab; ui.settingsOpen = true; };
  // Labels match the Settings menu, and each names its terminal command, so one name works in both.
  add({ id: "roles", group: "Project", label: "Roles & presets", icon: "gear", keywords: "/models roles presets small task coach tester memory /modelpreset", run: page("roles") }, live);
  add({ id: "library", group: "App", label: "Local models", icon: "gear", keywords: "model library /models download local language image models diffusion mlx gguf hugging face delete", run: page("library") });
  add({ id: "providers", group: "App", label: "Providers", icon: "gear", keywords: "login account api key provider settings sign-in /providers", run: page("providers") });
  add({ id: "websearch", group: "App", label: "Web search", icon: "search", keywords: "internet search provider api key exa brave tavily /settings", run: page("websearch") });
  add({ id: "images", group: "App", label: "Image generation", icon: "gear", keywords: "image model picture flux /images", run: page("images") });
  add({ id: "appearance", group: "App", label: "Appearance", icon: "gear", keywords: "theme background zoom cards diagrams /theme", run: page("appearance") });
  add({ id: "usage", group: "Project", label: "Usage & stats", icon: "gear", keywords: "usage cost tokens stats limits context /stats /usage /cost", run: page("usage") }, live);
  add({ id: "memory", group: "Project", label: "Memory", icon: "gear", keywords: "what dial remembers memory facts remember forget /memory", run: page("memory") }, live);
  add({ id: "skills", group: "Project", label: "Skills", icon: "gear", keywords: "skills install enable /skills", run: page("skills") }, live);
  add({ id: "extensions", group: "Project", label: "Extensions", icon: "gear", keywords: "mcp servers extensions plugins /extensions", run: page("extensions") }, live);
  add({ id: "checks", group: "Project", label: "Checks", icon: "gear", keywords: "checks after edits tests lint verify /checks", run: page("checks") }, live);
  add({ id: "folders", group: "Project", label: "Extra folders", icon: "gear", keywords: "dirs add-dir directories folders /dirs", run: page("folders") }, live);
  add({ id: "schedules", group: "Project", label: "Routines and schedules", icon: "gear", keywords: "schedule cron recurring timer /schedule", run: page("schedules") }, live);
  add({ id: "permissions", group: "Project", label: "Permissions", icon: "gear", keywords: "permission rules allow deny approval always never /permissions", run: page("permissions") }, live);
  // Commands that take a task: start them in the message box for the user to finish.
  const startTyping = (text: string) => () => { ui.settingsOpen = false; addToPrompt(text); };
  // The engine serves these only in its own terminal UI. Their labels say that they open it.
  const inTerminal = (command: string) => () => runInTerminal(command);
  add({ id: "ai-commit", group: "Git", label: "Write a commit message with AI", icon: "diff", keywords: "commit message generate git dry run /commit", run: () => { showPanel("changes"); showToast("Stage files, then choose Write with AI above the message box"); } }, live);
  add({ id: "ai-commit-push", group: "Git", label: "Commit and push…", icon: "diff", keywords: "commit push sync automatic ai git /commit --push", run: () => { ui.settingsOpen = false; showPanel("changes"); showToast("Stage files and commit, then use Sync to push"); } }, live);
  add({ id: "ai-review-base", group: "Git", label: "Review changes since a branch…", icon: "diff", keywords: "review base branch pull request diff /review", run: () => { ui.settingsOpen = false; addToPrompt("/review base "); } }, live);
  add({ id: "ai-review", group: "Git", label: "Review uncommitted changes with AI", icon: "diff", keywords: "review code diff git /review", run: () => void aiReviewView() }, live);
  add({ id: "worktrees", group: "Git", label: "Worktrees", icon: "folder", keywords: "worktree branch git create switch remove /wt", run: () => { ui.settingsOpen = false; void worktreesView(); } }, live);
  add({ id: "git-log", group: "Git", label: "Git log", icon: "list", keywords: "history commits log git /git", run: () => void gitLogView() }, live);
  add({ id: "import-claude", group: "Chat", label: "Import a Claude Code chat…", icon: "download", keywords: "import claude code transcript history migrate --from-claude", run: () => { ui.settingsOpen = false; void importSessions("claude"); } }, live);
  add({ id: "import-codex", group: "Chat", label: "Import a Codex chat…", icon: "download", keywords: "import codex openai transcript history migrate --from-codex", run: () => { ui.settingsOpen = false; void importSessions("codex"); } }, live);
  add({ id: "session-tree", group: "Chat", label: "Browse chat branches", icon: "list", keywords: "tree forks branches labels /tree", run: () => { ui.settingsOpen = false; void sessionTreeView(); } }, live);
  add({ id: "share-link", group: "Chat", label: "Share this chat…", icon: "external", keywords: "share upload link gist export /share", run: () => void shareView() }, live);
  add({ id: "anonymize", group: "Chat", label: "Write an anonymized copy", icon: "shield", keywords: "anonymize redact private copy /anonymize", run: () => runTyped(snap, "anonymize", "", []) }, live);
  add({ id: "shake", group: "Chat", label: "Drop heavy content from context", icon: "compress", keywords: "shake context tool results images thinking trim /shake", run: () => runTyped(snap, "shake", "", []) }, live);
  add({ id: "fresh", group: "Chat", label: "Reset the provider connection", icon: "refresh", keywords: "fresh stream state cache reset /fresh", run: () => runTyped(snap, "fresh", "", []) }, live);
  add({ id: "ssh-hosts", group: "Integrations", label: "SSH hosts", icon: "globe", keywords: "ssh remote host add remove list /ssh", run: page("integrations") }, live);
  add({ id: "hooks", group: "Integrations", label: "Lifecycle hooks", icon: "list", keywords: "hooks lifecycle scripts events /hooks", run: page("integrations") }, live);
  add({ id: "relay-status", group: "Integrations", label: "Collaboration relay status", icon: "chat", keywords: "relay collab local server status /relay", run: page("integrations") }, live);
  add({ id: "relay-start", group: "Integrations", label: "Start the collaboration relay", icon: "chat", keywords: "relay collab local server start /relay", run: page("integrations") }, live);
  add({ id: "relay-stop", group: "Integrations", label: "Stop the collaboration relay", icon: "stop", keywords: "relay collab local server stop /relay", run: page("integrations") }, live);
  add({ id: "profile", group: "Integrations", label: "Choose a model profile", icon: "shield", keywords: "model profile capability tools restrict /profile", run: page("roles") }, live);
  add({ id: "security-scans", group: "Git", label: "Security scans", icon: "shield", keywords: "security scan findings vulnerabilities report /security", run: () => { ui.settingsOpen = false; runTyped(snap, "security", "", []); } }, live);
  add({ id: "security", group: "Git", label: "Ask for a security review…", icon: "shield", keywords: "security scan plan review audit /security", run: startTyping("Review this project for security problems. Do not change any files. Focus on: ") }, live);
  add({ id: "plan-review", group: "Autonomy", label: "Re-open the submitted plan", icon: "list", keywords: "plan review approve /plan-review", run: () => runTyped(snap, "plan-review", "", []) }, live);
  add({ id: "computer-status", group: "Autonomy", label: "Computer use: check status and permissions", icon: "monitor", keywords: "computer use desktop control screenshots input permission /computer", run: page("computer") }, live);
  add({ id: "computer-on", group: "Autonomy", label: "Computer use: turn on", icon: "monitor", keywords: "computer use desktop control enable /computer", run: page("computer") }, live);
  add({ id: "computer-off", group: "Autonomy", label: "Computer use: turn off", icon: "monitor", keywords: "computer use desktop control disable /computer", run: page("computer") }, live);
  add({ id: "lora-training", group: "Learning", label: "Train a LoRA adapter", icon: "activity", keywords: "learn train fine tune mlx gguf examples base model", run: page("training") }, live);
  add({ id: "learn-status", group: "Learning", label: "Learning status", icon: "activity", keywords: "learn train self improvement versions rollback status jobs cycle panel /learn", run: () => { ui.settingsOpen = false; void learningStatus(); } }, live);
  add({ id: "understanding", group: "Learning", label: "How this project fits together", icon: "brain", keywords: "understanding architecture components map /understanding", run: () => void understandingView() }, live);
  add({ id: "project-index", group: "Project", label: "Project index", icon: "brain", keywords: "index source map symbols files codebase understanding freshness", run: () => { ui.memoryView = "understanding"; page("memory")(); } }, live);
  add({ id: "understanding-build", group: "Learning", label: "Build the project understanding (opens Terminal)", icon: "brain", keywords: "understanding build index notes /understanding", run: inTerminal("/understanding build") }, live);
  add({ id: "experience", group: "Learning", label: "Learned recipes and failures", icon: "list", keywords: "experience ledger recipes failures /experience", run: () => void experienceView() }, live);
  add({ id: "autoresearch", group: "Learning", label: "Benchmark experiments (opens Terminal)", icon: "activity", keywords: "autoresearch experiments branch benchmark /autoresearch", run: inTerminal("/autoresearch status") }, live);
  add({ id: "learn-candidates", group: "Learning", label: "Learned versions and candidates to evaluate", icon: "activity", keywords: "learn research candidate evaluate promote version held-out", run: () => { ui.settingsOpen = false; void learningStatus(); } }, live);
  add({ id: "workers-list", group: "Autonomy", label: "Workers: status and stop", icon: "workers", keywords: "workers agents subagents tasks cancel stop /workers /cancel", run: () => { ui.settingsOpen = false; runTyped(snap, "workers", "", []); } }, live);
  add({ id: "worker-start", group: "Autonomy", label: "Start a worker…", icon: "workers", keywords: "worker spawn delegate parallel task /worker", run: startTyping("/worker ") }, live);
  add({ id: "benchmark-open", group: "Learning", label: "Open Benchmarks", icon: "activity", keywords: "benchmark suite agents compare results /benchmark", run: () => runTyped(snap, "benchmark", "open", []) }, live);
  add({ id: "benchmark-status", group: "Learning", label: "Benchmark status", icon: "activity", keywords: "benchmark status running /benchmark", run: () => runTyped(snap, "benchmark", "status", []) }, live);
  add({ id: "benchmark-stop", group: "Learning", label: "Stop the benchmark", icon: "stop", keywords: "benchmark stop cancel /benchmark", run: () => runTyped(snap, "benchmark", "stop", []) }, live);
  add({ id: "health", group: "App", label: "Health & setup", icon: "shield", keywords: "doctor setup install capability language server voice path terminal /doctor /setup", run: page("health") });
  add({ id: "maintenance", group: "App", label: "Storage & running processes", icon: "files", keywords: "storage disk clean gc cache images purge processes ps stop compute rules /gc /images /compute", run: page("maintenance") });
  add({
    id: "updates",
    group: "App",
    label: "Check for updates",
    icon: "download",
    keywords: "upgrade version engine dial desktop /update",
    run: () => {
      ui.settingsTab = "updates";
      ui.settingsOpen = true;
      void Promise.all([checkApp(), checkEngine()]);
    },
  });
  add({ id: "shortcuts", group: "App", label: "Keyboard shortcuts", icon: "keyboard", hint: "⌘/", keywords: "help keys", run: () => (ui.shortcutsOpen = true) });
  add({ id: "project-window", group: "App", label: "Open project in new window…", icon: "folder", run: () => folders.choose(true) });
  add({ id: "folder", group: "App", label: "Open folder…", icon: "folder", keywords: "project workspace", run: () => folders.choose() });
  add({ id: "reconnect", group: "App", label: "Reconnect the engine", icon: "refresh", run: () => engine.reconnect() }, !live && snap.connection.state !== "preview");

  // The open project, and switching to a recent one.
  add({ id: "reveal-project", group: "Project", label: "Reveal project in Finder", icon: "folder", keywords: "show explorer folder", run: () => void files.reveal(snap.workspace.root) });
  add({ id: "copy-project-path", group: "Project", label: "Copy project path", icon: "copy", keywords: "folder directory", run: () => void copyText(snap.workspace.root, "Project path copied") });
  for (const w of recentProjects.value)
    if (w.root !== snap.workspace.root)
      add({ id: `project-${w.root}`, group: "Switch project", label: w.name, icon: "folder", keywords: `${w.display} project open recent`, run: () => void folders.open(w.root) });

  // Switching sessions, most recent first.
  for (const s of snap.sessions) {
    if (sessionLimit <= 0) break;
    if (!s.selected && listedSession(s, snap)) {
      sessionLimit--;
      list.push({
        id: `session-${s.id}`,
        group: "Go to chat",
        label: s.title,
        icon: s.pinned ? "pin" : "chat",
        keywords: s.meta,
        hint: s.openElsewhere ? 'Attach in terminal' : undefined,
        run: () => void goToSession(s),
      });
    }
  }
  return list;
}

/** Rank `commands` by how well they match `query`: label start, word start, then anywhere; else dropped. */
export function filterCommands(list: Command[], query: string): Command[] {
  const q = query.trim().toLowerCase();
  if (!q) return list;
  const scored: { command: Command; score: number; at: number }[] = [];
  list.forEach((command, at) => {
    const label = command.label.toLowerCase();
    const extra = `${command.group} ${command.keywords ?? ""}`.toLowerCase();
    let score = -1;
    if (label.startsWith(q)) score = 0;
    else if (label.split(/[^a-z0-9]+/).some((word) => word.startsWith(q))) score = 1;
    else if (label.includes(q)) score = 2;
    else if (extra.includes(q)) score = 3;
    else if (q.split(/\s+/).every((part) => label.includes(part) || extra.includes(part))) score = 4;
    else if (subsequence(label, q.replace(/\s+/g, "")) !== null) score = 5;
    if (score >= 0) scored.push({ command, score, at });
  });
  // Don't put a destructive reset ahead of an equally good everyday match.
  const reset = (c: Command) => Number(c.id === "collab-reset");
  return scored.sort((a, b) => a.score - b.score || reset(a.command) - reset(b.command) || a.at - b.at).map(s => s.command);
}

/** Positions of `q`'s characters in order within `text` (both lower case), or `null`. */
function subsequence(text: string, q: string): number[] | null {
  const at: number[] = [];
  let from = 0;
  for (const ch of q) {
    const i = text.indexOf(ch, from);
    if (i < 0) return null;
    at.push(i);
    from = i + 1;
  }
  return at;
}

/** `label` split into runs, marking what `query` matched: a substring if there is one, else its letters in order. */
export function highlightMatch(label: string, query: string): { text: string; hit: boolean }[] {
  const q = query.trim().toLowerCase();
  if (!q) return [{ text: label, hit: false }];
  const lower = label.toLowerCase();
  const marked = new Array<boolean>(label.length).fill(false);
  const start = lower.indexOf(q);
  if (start >= 0) marked.fill(true, start, start + q.length);
  else {
    const words = q.split(/\s+/).filter(Boolean);
    let any = false;
    for (const word of words) {
      const i = lower.indexOf(word);
      if (i >= 0) { marked.fill(true, i, i + word.length); any = true; }
    }
    if (!any) for (const i of subsequence(lower, q.replace(/\s+/g, "")) ?? []) marked[i] = true;
  }
  const out: { text: string; hit: boolean }[] = [];
  for (let i = 0; i < label.length; i++) {
    const last = out.at(-1);
    if (last && last.hit === marked[i]) last.text += label[i];
    else out.push({ text: label[i], hit: marked[i] });
  }
  return out;
}

/** The shortcuts sheet: keys, a short label, and the fine print shown on hover. */
export const SHORTCUTS: { group: string; keys: [keys: string, what: string, detail?: string][] }[] = [
  {
    group: "General",
    keys: [
      ["⌘K", "Command palette"],
      ["⌘P", "Open a project file"],
      ["⌘N", "New chat"],
      ["⌘,", "Settings"],
      ["⌘/", "Keyboard shortcuts"],
      ["⌘B", "Sidebar"],
      ["⌥⌘I", "Plan and changes"],
      ["⇧⌘B", "Browser"],
      ["⇧⌘E", "Files"],
      ["⌃`", "Terminal"],
      ["⌘+  ⌘−  ⌘0", "Zoom", "Zoom in, zoom out, actual size"],
      ["⌘L", "Focus the message box"],
    ],
  },
  {
    group: "Chat",
    keys: [
      ["Enter", "Send", "While Dial works, Enter adds a note to the running turn"],
      ["⇧Enter", "New line"],
      ["⌘Enter", "Queue a follow-up", "During a turn: sent once the turn ends"],
      ["⌥⌘↑ / ⌥⌘↓", "Previous / next prompt"],
      ["↑  ↓", "Earlier prompts", "In an empty message box"],
      ["@", "Mention a file", "Find and insert a project file path"],
      ["/", "Slash commands"],
      ["⌘F", "Find in chat"],
      ["Esc", "Stop the turn", "An open menu closes first. Not from the terminal or other text fields"],
      ["⇧⌘M", "Change model"],
      ["⇧⌘V", "Voice", "Start talking, stop recording, or interrupt a spoken reply"],
      ["Enter  ⌘⌫", "Allow / deny", "On an approval card: Enter allows once while Allow has focus; ⌘⌫ denies"],
    ],
  },
  {
    group: "Chats",
    keys: [
      ["⌘1 … ⌘9", "Open by position", "Hold ⌘ to see the numbers"],
      ["⇧⌘[  ⇧⌘]", "Previous / next chat"],
      ["⌃⇧Tab  ⌃Tab", "Cycle chats"],
      ["⇧⌘F", "Search chats", "Esc clears the search"],
      ["F2  double-click", "Rename"],
      ["⌘-click  ⇧-click", "Select several"],
      ["⌘A", "Select all", "In the chat list, once something is selected"],
      ["⌫", "Delete selected", "Moves them to Recently Deleted"],
      ["Right-click", "Chat actions"],
    ],
  },
];

/** Run a native menu item (`COMMANDS` in `window.rs`). A dialog keeps the keys it was given. */
export function runMenuCommand(id: string) {
  if (ui.paletteOpen || document.querySelector('[aria-modal="true"]')) return;
  const snap = snapshot.value;
  if (!snap?.workspace) {
    if (id === "settings") ui.settingsOpen = true;
    else if (id === "folder") folders.choose();
    else if (!id.startsWith("zoom-")) showToast("Open a project first.");
    return;
  }
  if (id === "palette") {
    ui.menu = null;
    ui.filePalette = false;
    ui.paletteOpen = true;
    return;
  }
  const command = commands({ ...snap, workspace: snap.workspace }).find((item) => item.id === id);
  if (command) command.run();
  else if (id !== "zoom-reset") showToast("That isn’t available in this chat right now.");
}
