// The workspace panels' shared state: panel widths, the dev servers Dial started (previews), and
// handing things to the composer. Panel components keep their own details.

import { nextTick, reactive, shallowRef, watch } from "vue";
import type { Entry, OpenSnapshot } from "./types";
import type { Review } from "./turnReview";
import { currentLayout, focusComposer, inspectorShown, parseLayout, ui, type InspectorTab, type Layout, type LineRange } from "./ui";
import { isProjectRelativePath, joinPath } from './paths';
import { isAbsolutePath } from './imageViewer';
import { appRevealRequest, appRunnerApi } from "./appRunner";
import { listen } from "@tauri-apps/api/event";
import { browserApi, files, showToast, snapshot, workspaceFiles } from "./bridge";
import { draftFor } from "./drafts";
import { SIDEBAR_DOCK_MIN, MIN_WIDTH, clampSidebarWidth, defaultSidebarWidth, maxInspectorWidth, maxSidebarWidth, sidebarFits } from "./layoutRoom";
import { DraftStore } from "./workspaceDrafts";
import { workspacePreference } from "./workspacePrefs";
import { exploreSource } from './browserOptions';
import { sourceLink } from './webSearch';

export { MIN_WIDTH };
/** Workspace-level inline file editor drafts, preserved across file and panel switches. */
export const workspaceDrafts = reactive(new DraftStore());

/** Panels that need room: the inspector widens while they show (Files only with a file open). */
const WIDE: InspectorTab[] = ["terminal", "browser", "research", "app", "boards"];

const { narrowWidth, wideWidth, sidebarWidth: savedSidebarWidth, previewAutoOpenOptIn } = workspacePreference.read();

export const workspace = reactive({
  narrowWidth,
  wideWidth,
  sidebarWidth: savedSidebarWidth,
  /** Open a dev server Dial starts only after the user opts in. */
  autoOpenPreviews: previewAutoOpenOptIn,
  /** Local addresses seen in this session's tool output, oldest first. */
  previews: [] as string[],
  /** An address the browser panel should open when it next shows. */
  pendingUrl: null as string | null,
  /** Public excerpt kept for webviews that cannot scroll to text fragments. */
  passage: null as { url: string; text: string } | null,
  /** What the agent is doing in the browser right now (its MCP tools), or null. */
  agentActivity: null as string | null,
  /** The agent used the browser while its panel was out of sight; cleared once the user looks. */
  agentBrowserUnseen: false,
});

/** Whether the Browser panel is on screen. */
function browserShown(): boolean {
  return inspectorShown() && (ui.inspectorTab === "browser" || ui.dockedPanel === "browser");
}
watch(browserShown, (shown) => { if (shown) workspace.agentBrowserUnseen = false; });

watch(() => ({
  narrowWidth: workspace.narrowWidth,
  wideWidth: workspace.wideWidth,
  sidebarWidth: workspace.sidebarWidth,
  previewAutoOpenOptIn: workspace.autoOpenPreviews,
}), workspacePreference.write);

/** Projects whose panel state is kept; older ones are dropped first. */
const PROJECT_PREFS_CAP = 30;

/** Panel state for project `root` saved under `dial.files.<name>`, if any. */
export function projectPref<T>(name: string, root: string): T | undefined {
  try {
    const all = JSON.parse(localStorage.getItem(`dial.files.${name}`) ?? "{}");
    return all && typeof all === "object" && root in all ? (all[root] as T) : undefined;
  } catch {
    return undefined;
  }
}

/** Keep panel state `value` for project `root` under `dial.files.<name>`, for the most recently
 *  saved projects only. */
export function setProjectPref(name: string, root: string, value: unknown) {
  const key = `dial.files.${name}`;
  try {
    let all: Record<string, unknown> = {};
    try {
      const parsed = JSON.parse(localStorage.getItem(key) ?? "{}");
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) all = parsed;
    } catch {
      // A damaged entry starts over.
    }
    delete all[root];
    all[root] = value;
    const roots = Object.keys(all);
    for (const old of roots.slice(0, Math.max(0, roots.length - PROJECT_PREFS_CAP))) delete all[old];
    localStorage.setItem(key, JSON.stringify(all));
  } catch {
    // Storage may be unavailable; the state still holds for this run.
  }
}

/** Either visible panel can need the wide inspector. */
function isWide(): boolean {
  return (
    WIDE.includes(ui.inspectorTab) ||
    (ui.dockedPanel !== null && WIDE.includes(ui.dockedPanel)) ||
    ((ui.inspectorTab === "files" || ui.dockedPanel === "files") && (!!ui.filePath || !!ui.fileLines)) ||
    (ui.inspectorTab === "changes" && !!ui.diffPath)
  );
}

/** The window's width in CSS pixels, kept current so the inspector's width follows a resize. */
export const viewport = reactive({ width: typeof window === "undefined" ? 1200 : window.innerWidth });
if (typeof window !== "undefined") window.addEventListener("resize", () => (viewport.width = window.innerWidth));

// Keep the saved layout when a small window temporarily needs the whole column.
export const compactSidebar = shallowRef(false);
export function dismissSidebarDrawer() {
  compactSidebar.value = false;
}
watch([() => viewport.width < SIDEBAR_DOCK_MIN, () => ui.sidebarOpen, () => ui.inspectorOpen,
  () => ui.typeOpen, () => ui.settingsOpen, () => snapshot.value?.workspace?.root, () => snapshot.value?.sessionId], () => {
  dismissSidebarDrawer();
}, { flush: 'sync' });

/** Whether the sidebar shows: the user's choice, except that it steps aside while the inspector
 *  is open in a window too narrow for both beside the conversation (the choice is kept). A wide
 *  panel needs more room than a list, so the sidebar steps aside for it sooner. */
export function sidebarShown(): boolean {
  if (viewport.width < SIDEBAR_DOCK_MIN) return compactSidebar.value;
  return ui.sidebarOpen
    && sidebarFits(viewport.width, inspectorShown(), isWide());
}

/** Whether the open inspector floats over the conversation as a drawer (the `max-width: 799px`
 *  rule in styles.css) rather than sitting beside it. */
export function inspectorFloats(): boolean {
  return inspectorShown() && viewport.width < 800;
}

/** Show the sidebar; in a window too narrow for it and the inspector, the inspector closes. */
export function showSidebar() {
  // A shortcut can arrive after a resize but before the browser's resize event.
  if (typeof window !== 'undefined') viewport.width = window.innerWidth;
  if (!sidebarFits(viewport.width, inspectorShown(), isWide())) ui.inspectorOpen = false;
  if (viewport.width < SIDEBAR_DOCK_MIN) compactSidebar.value = true;
  else ui.sidebarOpen = true;
}

export function toggleSidebar() {
  if (compactSidebar.value) dismissSidebarDrawer();
  else if (sidebarShown()) ui.sidebarOpen = false;
  else showSidebar();
}

export function sidebarWidthLimit(): number {
  return maxSidebarWidth(viewport.width, inspectorShown(), isWide());
}

function preferredInspectorWidth(): number {
  return Math.max(MIN_WIDTH, isWide() ? workspace.wideWidth : workspace.narrowWidth);
}

export function sidebarWidth(): number {
  const panel = inspectorShown() ? preferredInspectorWidth() : 0;
  return clampSidebarWidth(workspace.sidebarWidth ?? defaultSidebarWidth(viewport.width, panel), sidebarWidthLimit());
}

export function setSidebarWidth(width: number) {
  const clamped = clampSidebarWidth(width, sidebarWidthLimit());
  if (clamped !== sidebarWidth()) workspace.sidebarWidth = clamped;
}

export function inspectorLimit(): number {
  const sidebar = !sidebarShown() ? 0 : workspace.sidebarWidth === null ? null : sidebarWidth();
  return maxInspectorWidth(viewport.width, sidebar);
}

/** The inspector's width: the chosen one, narrowed when the window leaves too little room. */
export function inspectorWidth(): number {
  return Math.min(preferredInspectorWidth(), inspectorLimit());
}

/** Resize the inspector to `width` CSS pixels, keeping room for the conversation. */
export function setInspectorWidth(width: number) {
  const clamped = Math.round(Math.min(inspectorLimit(), Math.max(MIN_WIDTH, width)));
  if (clamped === inspectorWidth()) return;
  if (isWide()) workspace.wideWidth = clamped;
  else workspace.narrowWidth = clamped;
  const root = snapshot.value?.workspace?.root;
  if (root) setProjectPref("widths", root, { narrow: workspace.narrowWidth, wide: workspace.wideWidth });
}
// Each project keeps its own panel widths; one without any starts from the last used.
watch(() => snapshot.value?.workspace?.root, (root) => {
  const saved = root ? projectPref<{ narrow?: unknown; wide?: unknown }>("widths", root) : undefined;
  if (Number.isFinite(saved?.narrow)) workspace.narrowWidth = saved!.narrow as number;
  if (Number.isFinite(saved?.wide)) workspace.wideWidth = saved!.wide as number;
}, { flush: "sync", immediate: true });

/** Text to place at the terminal's prompt, never run: a file's path or a command Dial ran. */
export const terminalInsert = shallowRef<{ root: string; text: string } | null>(null);
export function insertInTerminal(text: string) {
  const root = snapshot.value?.workspace?.root;
  if (!root) return;
  terminalInsert.value = { root, text };
  showPanel("terminal");
}

/** Show panel `tab` in the inspector. */
export function showPanel(tab: InspectorTab) {
  if (tab === "files") { ui.fileLines = null; fileTrail.value = []; }
  ui.settingsOpen = false;
  ui.inspectorOpen = true;
  ui.inspectorTab = tab;
}

/** Reveal a conversation entry even when already viewing Activity at that same entry. */
export function inspectActivity(index: number) {
  showPanel("activity");
  ui.activityRequest = { index };
}

// Timeline keeps a Review's identity while its receipts are unchanged. Remember its place
// across virtualized card remounts, without retaining old turns or crossing sessions.
interface ReviewSelection {
  paths: string[];
  selected?: string;
  position?: { key: string; top: number; left: number; hunk: number };
}
let selections = new WeakMap<Review, ReviewSelection>();
export const activeReview = shallowRef<ReviewSelection | null>(null);
export function reviewSelection(review: Review, paths: string[]) {
  let selection = selections.get(review);
  if (!selection) {
    selection = { paths };
    selections.set(review, selection);
  }
  return selection;
}
watch([() => snapshot.value?.workspace?.root, () => snapshot.value?.sessionId, () => snapshot.value?.engineId], () => {
  selections = new WeakMap();
  if (activeReview.value) ui.diffPath = null;
}, { flush: "sync" });

// List navigation selects paths without a turn baseline.
watch(() => ui.diffPath, () => { ui.diffTurn = null; activeReview.value = null; restoredDiff.value = null; }, { flush: "sync" });

/** Open a file review in the sidebar, optionally against a specific turn's checkpoint. */
export function showDiff(path: string, turn: number | null = null, selection: ReviewSelection | null = null) {
  ui.diffPath = path;
  ui.diffTurn = turn;
  activeReview.value = selection;
  if (selection) selection.selected = path;
  showPanel("changes");
}

/** A citation can temporarily replace any inspector panel, including a search hit or another
 * citation. Keep the exact previous view and the activating control, never across sessions. */
interface FileOrigin {
  open: boolean; tab: InspectorTab; settings: boolean;
  path: string | null; lines: LineRange | null; source: HTMLElement | null;
}
const fileTrail = shallowRef<FileOrigin[]>([]);
export const canGoBackFromFile = () => fileTrail.value.length > 0;

// Persist only display choices. Never replay commands, navigation or editor text. An open diff keeps
// its comparison: a turn of this chat, or null for its current changes. Same bounded store as Files.
type SessionDiff = { path: string; turn: number | null; paths?: string[] };
type SessionView = { layout: Layout; path: string | null; lines: LineRange | null; diff?: SessionDiff | null };
function sessionView(): SessionView {
  const path = ui.filePath;
  const relative = path && isProjectRelativePath(path);
  const diff = ui.diffPath ? { path: ui.diffPath, turn: ui.diffTurn, paths: activeReview.value?.paths } : null;
  return { layout: currentLayout(), path: relative ? path : null, lines: relative ? ui.fileLines : null, diff };
}
let activeView: string | null = null;
/** The diff a chat switch brought back. It opens beside the conversation, never expanded over it. */
export const restoredDiff = shallowRef<string | null>(null);
function restoreDiff(saved: unknown) {
  const diff = saved && typeof saved === 'object' ? saved as Partial<SessionDiff> : null;
  const path = typeof diff?.path === 'string' && diff.path ? diff.path : null;
  const turn = diff?.turn ?? null;
  const paths = diff?.paths;
  ui.diffPath = null;
  ui.diffExpanded = false;
  if (!path || (turn !== null && (!Number.isSafeInteger(turn) || turn < 0))) return;
  ui.diffPath = path;
  ui.diffTurn = turn;
  if (Array.isArray(paths) && paths.includes(path) && paths.every(p => typeof p === 'string')) activeReview.value = { paths, selected: path };
  restoredDiff.value = path;
}
/** A terminal first mounted by a restored layout should show history, not start a shell. */
export let restoredTerminal = false;
function saveView() {
  if (activeView) setProjectPref('sessionView.v1', activeView, sessionView());
}
watch(sessionView, saveView);
watch([() => snapshot.value?.workspace?.root, () => snapshot.value?.sessionId], ([root, id], [oldRoot, oldId]) => {
  saveView(); // Include changes made in the same event as the switch.
  activeView = root && id ? JSON.stringify([root, id]) : null;
  fileTrail.value = [];
  workspace.pendingUrl = null;
  workspace.passage = null;
  const saved = activeView ? projectPref<SessionView>('sessionView.v1', activeView) : null;
  if (saved?.layout && typeof saved.layout === 'object') {
    Object.assign(ui, parseLayout(JSON.stringify(saved.layout)), { inspectorParked: false });
  }
  restoredTerminal = ui.inspectorOpen && (ui.inspectorTab === 'terminal' || ui.dockedPanel === 'terminal');
  // A newly started conversation acquires its id after the first send.
  if (!saved && oldRoot === root && !oldId) return;
  restoreDiff(saved?.diff);
  ui.filePath = null;
  ui.fileLines = null;
  if (typeof saved?.path !== 'string' || !isProjectRelativePath(saved.path)) return;
  ui.filePath = saved.path;
  const range = saved.lines;
  if (ui.filePath && range && Number.isSafeInteger(range.start) && Number.isSafeInteger(range.end) &&
      range.start > 0 && range.end >= range.start) ui.fileLines = { start: range.start, end: range.end };
}, { flush: 'sync', immediate: true });

export function showFile(path: string, lines: LineRange | null = null, source?: HTMLElement) {
  const trail = fileTrail.value;
  const origin: FileOrigin = { open: ui.inspectorOpen, tab: ui.inspectorTab, settings: ui.settingsOpen,
    path: ui.filePath, lines: ui.fileLines, source: source ?? null };
  showPanel("files");
  if (lines || source) fileTrail.value = [...trail.slice(-15), origin];
  ui.filePath = path;
  ui.fileLines = lines;
}

/** Open a file or folder the conversation named. Answers often shorten a path to its end
 * (`limiter.rs`), so look it up; ask when several files match. */
export async function openFileReference(root: string, path: string, lines: LineRange | null, source?: HTMLElement) {
  if (isAbsolutePath(path)) return files.openExternalFile(path, lines?.start);
  if (path.endsWith('/')) {
    if (!isProjectRelativePath(path.slice(0, -1))) return showToast(`Could not open ${path}`);
    return files.reveal(joinPath(root, path.slice(0, -1)));
  }
  const hits = await workspaceFiles.search(path, 50).catch(() => [] as string[]);
  if (snapshot.value?.workspace?.root !== root) return;
  const matches = hits.includes(path) ? [path] : hits.filter(hit => hit.endsWith(`/${path}`));
  if (matches.length < 2 || !source?.isConnected) return showFile(matches.length === 1 ? matches[0] : path, lines, source);
  const box = source.getBoundingClientRect();
  ui.menu = { x: box.left, y: box.bottom + 4, anchor: source, trigger: source, title: 'Which file?',
    items: matches.slice(0, 12).map(match => ({ label: match, run: () => showFile(match, lines, source) })) };
}

export function goBackFromFile() {
  const origin = fileTrail.value.at(-1);
  if (!origin) return;
  fileTrail.value = fileTrail.value.slice(0, -1);
  ui.inspectorOpen = origin.open;
  ui.inspectorTab = origin.tab;
  ui.settingsOpen = origin.settings;
  ui.filePath = origin.path;
  ui.fileLines = origin.lines;
  void nextTick(() => {
    if (origin.source?.isConnected) {
      origin.source.focus({ preventScroll: true });
      origin.source.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  });
}

/** Open `url` (an address or a search) in the browser panel. */
export function openInBrowser(url: string) {
  workspace.passage = null;
  workspace.pendingUrl = url;
  showPanel("browser");
}

/** Request native scroll-to-text without running script on an untrusted page. */
export function openEvidencePassage(url: string, snippet: string) {
  const page = sourceLink(url);
  if (!page) {
    showToast('Cannot open this source. Use an HTTP or HTTPS link without credentials.');
    return;
  }
  if (!exploreSource(url)) return openInBrowser(url);
  // An excerpt can join non-contiguous matches. Target one contiguous phrase, not the ellipses.
  const text = snippet.replace(/\s+/g, ' ').trim().slice(0, 1200);
  const phrase = text.replace(/^\[\d{4}-\d{2}-\d{2}\]\s*/, '').split(/…|\.{3,}/).map(s => s.trim()).find(s => s.length >= 12);
  if (phrase && !page.hash.includes(':~:')) {
    const start = phrase.length <= 180 ? phrase : phrase.slice(0, 180).replace(/\s+\S*$/, '');
    // Hyphens are reserved by the text fragment grammar; keep an existing anchor as fallback.
    page.hash += ':~:text=' + encodeURIComponent(start.replace(/[\uD800-\uDFFF]/gu, '')).replace(/-/g, '%2D');
  }
  openInBrowser(page.href);
  if (text) workspace.passage = { url: page.href.split('#', 1)[0], text };
}

/** Follow the agent's browser tools without taking over the window: pages open in the panel when
 *  it is on screen, and otherwise load out of sight while the panel's controls light up. */
export async function followAgentBrowser(): Promise<() => void> {
  try {
    return await browserApi.onAgent((event) => {
      if (event.kind === "activity") workspace.agentActivity = event.busy ? (event.text ?? "Using the browser") : null;
      if (browserShown()) {
        if (event.kind === "open") openInBrowser(event.url);
        return;
      }
      if (event.kind !== "activity" || event.busy) workspace.agentBrowserUnseen = true;
      // Out of sight: load the page in the background so it is ready when the user looks.
      if (event.kind === "open") void browserApi.load(event.url).catch(() => { /* The panel shows its own load errors. */ });
    });
  } catch {
    // Outside Tauri there is no browser.
    return () => {};
  }
}

type AgentBoardEvent = { kind: "started"; id: number; root: string; tool: string; text: string } | { kind: "finished"; id: number; ok: boolean; text: string | null };
export type AgentBoardStep = { id: number; root: string; tool: string; text: string; state: "running" | "done" | "failed" };
const STEP_LIMIT = 30;
/** What the agent did with boards this turn, oldest first. Lives here because the Boards panel loads only once shown. */
export const agentBoard = reactive({ steps: [] as AgentBoardStep[] });

/** Keep the agent's board steps for the panel. The chat shows wiring and results itself, so nothing opens. */
export async function followAgentBoards(): Promise<() => void> {
  let fresh = true;
  try {
    const stop = await listen<AgentBoardEvent>("agent-board", ({ payload: event }) => {
      if (event.kind === "finished") {
        const step = agentBoard.steps.find((s) => s.id === event.id);
        if (step) { step.state = event.ok ? "done" : "failed"; step.text = event.text ?? step.text; }
        return;
      }
      if (event.root !== snapshot.value?.workspace?.root) return;
      if (fresh) { agentBoard.steps = agentBoard.steps.filter((s) => s.state === "running"); fresh = false; }
      agentBoard.steps = [...agentBoard.steps, { id: event.id, root: event.root, tool: event.tool, text: event.text, state: "running" as const }].slice(-STEP_LIMIT);
    });
    const unwatch = watch(() => [snapshot.value?.sessionId, snapshot.value?.turnRunning], () => { fresh = true; });
    return () => { stop(); unwatch(); };
  } catch {
    // Outside Tauri there are no boards.
    return () => {};
  }
}

/**
 * Reveal the App panel when the agent starts a guest for the open project, even if the panel was
 * closed. Listens only to the reveal notification, never the frame stream, and checks the open
 * project's root before showing anything.
 */
export async function followAgentApp(): Promise<() => void> {
  try {
    return await appRunnerApi.onReveal((event) => {
      if (event.workspaceRoot !== snapshot.value?.workspace?.root) return;
      // Select the target the agent booted, so the pane shows that run; without the field, nothing moves.
      if (event.guestTarget) appRevealRequest.value = { workspaceRoot: event.workspaceRoot, guestTarget: event.guestTarget };
      showPanel("app");
    });
  } catch {
    // Outside Tauri there is no app runner.
    return () => {};
  }
}

/** Add `text` to the end of the open session's draft as its own paragraph, and focus the composer. */
export function addToPrompt(text: string) {
  const snap = snapshot.value;
  if (!snap?.workspace) return;
  const draft = draftFor(snap as OpenSnapshot);
  const current = draft.text.replace(/\s+$/, "");
  draft.text = current ? `${current}\n\n${text}` : text;
  focusComposer();
}

/** `path` as a Markdown code span the agent reads as a file reference. */
export function mention(path: string): string {
  const ticks = path.match(/`+/g);
  if (!ticks) return `\`${path}\``;
  const fence = "`".repeat(1 + Math.max(...ticks.map(run => run.length)));
  return `${fence} ${path} ${fence}`;
}

// Dev servers announce themselves in tool output ("Local: http://localhost:5173/").
const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g;
const LOCAL_URL =
  /\bhttps?:\/\/(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\]|[a-z0-9-]+\.localhost)(?::\d{2,5})?(?:\/[^\s"'<>`)\]]*)?/gi;
/** Tauri's own webview hosts: never a page to preview, even when a config file or log mentions them. */
const INTERNAL_HOST = /^https?:\/\/(?:ipc|tauri|asset)\.localhost(?:[:/]|$)/i;

/** The local addresses in `text`, in order and without repeats. */
export function previewUrlsIn(text: string): string[] {
  const out: string[] = [];
  for (const match of text.replace(ANSI, "").matchAll(LOCAL_URL)) {
    let url = match[0].replace(/[.,;:!?]+$/, "").replace("://0.0.0.0", "://localhost");
    if (INTERNAL_HOST.test(url)) continue;
    if (!/\/./.test(url.replace(/^https?:\/\//i, "")) && !url.endsWith("/")) url += "/";
    if (!out.includes(url)) out.push(url);
  }
  return out;
}

// Only consume a URL immediately following a server startup label, not links in source or errors.
const SERVER_ANNOUNCEMENT = /^\s*(?:[➜-]\s*)?(?:Local:|(?:Server )?(?:running|listening) (?:on|at):?|Starting development server at)\s+(https?:\/\/\S+)/i;

/** Each call's announced addresses. An entry object never changes once published (a call that
 *  reports more arrives as a new object), so its output is read once, not on every snapshot. */
const announced = new WeakMap<Entry, string[]>();
function announcedBy(entry: Extract<Entry, { kind: "tool" }>): string[] {
  let urls = announced.get(entry);
  if (urls) return urls;
  urls = [];
  const text = [entry.output?.text, entry.progress].filter(Boolean).join("\n");
  for (const line of text.replace(ANSI, "").split("\n")) {
    const address = SERVER_ANNOUNCEMENT.exec(line)?.[1];
    if (!address) continue;
    const [url] = previewUrlsIn(address);
    if (url && /^https?:\/\/[^/]*:\d{2,5}(?:\/|$)/i.test(url) && !urls.includes(url)) urls.push(url);
  }
  announced.set(entry, urls);
  return urls;
}

/** Local dev-server addresses in the session's tool output, oldest first. */
export function previewUrls(entries: Entry[]): string[] {
  const out: string[] = [];
  for (const entry of entries) {
    if (entry.kind !== "tool") continue;
    for (const url of announcedBy(entry)) if (!out.includes(url)) out.push(url);
  }
  return out;
}

let seenSession: string | null | undefined;
let seenRoot: string | undefined;
let loadingHistory = false;
const seen = new Set<string>();

/** Follow the session on screen: list its previews, and open a newly started one. */
export function trackPreviews(snap: OpenSnapshot) {
  const urls = previewUrls(snap.entries);
  // The same list keeps its array, so the Browser panel is not redrawn for every snapshot.
  if (urls.length !== workspace.previews.length || urls.some((url, i) => url !== workspace.previews[i])) workspace.previews = urls;
  const initial = snap.historyLoading || loadingHistory || snap.workspace?.root !== seenRoot || snap.sessionId !== seenSession;
  loadingHistory = snap.historyLoading;
  seenRoot = snap.workspace?.root;
  if (initial) {
    // Opening a session shows its history; only servers started from now on open by themselves.
    seenSession = snap.sessionId;
    seen.clear();
    urls.forEach((url) => seen.add(url));
    return;
  }
  for (const url of urls) {
    if (seen.has(url)) continue;
    seen.add(url);
    if (workspace.autoOpenPreviews) openInBrowser(url);
    else showToast(`Dial started ${url}; open it from the Browser panel`);
  }
}
