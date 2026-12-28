// What can be done to a session, shared by its sidebar menu, the title bar menu and the palette.

import { engine, type RetryModel, files, folders, hiddenSessions, lastSubmission, restoreSessions, showToast, snapshot, trashEmptySessions, wasRestored } from './bridge';
import { engineCall, engineTooOld, goal, goalAction, readable } from './engineTools';
import { beginSend, draftFor, draftIndexReady, hasDraft } from './drafts';
import { draftReady, lastPrompt, readyForFollowUp, restoreInput, sameSessionWorker } from './draftInput';
import { lastAnswerIndex } from './timelineEntries';
import type { OpenSnapshot, Session } from "./types";
import { focusComposer, ui, type MenuItem } from "./ui";
import { dismissType, isTypeSession, typeIdFor, typeState } from "./savedTypes";
import { ref, watch } from "vue";
import { undoFollowUp } from "./undoReport";
import { ask } from "./confirmation";
import { chatFolders, deleteChatFolders, fileChats, nameChatFolder, restoreChatFolders, type ChatFolder } from './chatFolders';
import { hasQueuedFollowUp, queueIndexReady } from './queue';
import { selectIdentityForNewSession } from './identities';
import { historyPage } from './sidebarView';
import type { ScheduleEntry } from './routines';
import { invoke } from '@tauri-apps/api/core';
import { schedulerHeadline, type SchedulerStatus } from './schedules';

/** Start editing the name of session `id` in `place`. */
export function startRename(id: string, place: "sidebar" | "title") {
  ui.renaming = { id, place };
}

/** Take the original title once, not from the live row on every snapshot or blur. */
export function useSessionRename(place: 'sidebar' | 'title', row: (id: string) => Session | undefined | null) {
  const renameDraft = ref('');
  let before = '';
  watch(() => ui.renaming, edit => {
    if (edit?.place === place) renameDraft.value = before = row(edit.id)?.title ?? '';
  }, { immediate: true });

  function finishRename(id: string) {
    // Enter and Esc close the editor first; the blur that follows must not save again.
    if (ui.renaming?.id !== id || ui.renaming.place !== place) return;
    ui.renaming = null;
    const title = renameDraft.value.trim();
    if (title && title !== before) engine.renameSession(id, title);
  }
  return { renameDraft, finishRename };
}

/** The session on screen as its sidebar row, when it has one. */
export function openSession(snap: OpenSnapshot): Session | null {
  return snap.sessions.find((s) => s.selected) ?? null;
}

type SidebarSnapshot = Pick<OpenSnapshot, 'sessions' | 'workspace' | 'collabSessionId' | 'collabSessions'>;

export type ListedRoutine = {
  entry: ScheduleEntry; last_run?: number | null; next_run?: number | null; access: string;
  session_ids?: string[]; last_session_id?: string | null;
};
const routineChats = ref({ root: '', ids: new Set<string>(), active: null as number | null });
let routineRequest = 0;

export async function listRoutines(root: string) {
  const request = ++routineRequest;
  const [{ schedules }, status, runner] = await Promise.all([
    engineCall<{ schedules: ListedRoutine[] }>('list_schedules', {}, root),
    engineCall<{ running: boolean }>('schedule_status', {}, root).catch(() => null),
    invoke<SchedulerStatus>('scheduler_status', { workspaceRoot: root }).catch(() => null),
  ]);
  const engineRunning = status?.running;
  if (request === routineRequest) {
    const running = schedulerHeadline(runner, engineRunning).ours || engineRunning;
    const active = running ? schedules.filter(r => !r.entry.paused).length : engineRunning === false ? 0 : null;
    routineChats.value = { root, ids: new Set(schedules.flatMap(r => r.session_ids ?? [])), active };
  }
  return { schedules, runner, engineRunning };
}

export function activeRoutineCount(root: string) {
  return routineChats.value.root === root ? routineChats.value.active : null;
}

export function isRoutineChat(root: string, id: string) {
  return routineChats.value.root === root && routineChats.value.ids.has(id);
}

function ordinarySession(s: Session, snap: SidebarSnapshot): boolean {
  if (s.id === snap.collabSessionId) return false; // It has its own permanent sidebar row.
  // Companion's research and delegated work stays inside the Companion chat.
  if (snap.collabSessions?.includes(s.id)) return false;
  if (isRoutineChat(snap.workspace.root, s.id)) return false;
  // Deleted with Undo still offered: gone from the list (and ⌘1–9) until Undo brings it back.
  if (hiddenSessions.has(s.id)) return false;
  return !isTypeSession(s.id) && !(s.selected && typeState.pending);
}

function dormant(s: Session, root: string): boolean {
  return s.empty === true && !s.running && !s.waiting && !s.pinned && !s.selected &&
    (!s.activity || s.activity === 'idle') && !hasDraft(root, s.id) && !hasQueuedFollowUp(root, s.id) &&
    !wasRestored(root, s.id);
}

/** Wait for both local indexes before moving anything. An unavailable store is not evidence of emptiness. */
export function useEmptyChatCleanup(current: () => SidebarSnapshot) {
  return watch(() => {
    const snap = current(), root = snap.workspace.root;
    const filed = new Set(chatFolders(root).flatMap(folder => folder.sessions));
    const ids = snap.sessions.filter(s => s.empty && ordinarySession(s, snap) && !omitFromRecents(s) &&
      !filed.has(s.id) && s.id !== ui.renaming?.id && s.id !== ui.opening?.id && dormant(s, root)).map(s => s.id);
    return { root, ids: draftIndexReady.value && queueIndexReady.value ? ids : [] };
  }, ({ root, ids }) => trashEmptySessions(root, ids), { immediate: true });
}

export function listedSession(s: Session, snap: SidebarSnapshot): boolean {
  return ordinarySession(s, snap) && !dormant(s, snap.workspace.root);
}

/** External sessions are attachable by explicit search, not suggestions to continue. */
function omitFromRecents(s: Session): boolean {
  // Older CLIs interpreted Desktop's literal attach invocation as the first prompt/title.
  // Match only the whole command with a full journal id; these chats stay searchable.
  return !!s.openElsewhere || /^attach (?:-- )?[0-9a-f]{16}$/i.test(s.title);
}

export function recentSession(s: Session, snap: SidebarSnapshot): boolean {
  return !omitFromRecents(s) && !s.empty && listedSession(s, snap);
}

/** The age bucket of a session row, read from its "3h ago · 12 messages" line. */
function ageGroup(meta: string): string {
  const age = meta.split("·")[0].trim().toLowerCase();
  if (age === "just now" || /^\d+[mh] ago$/.test(age)) return "Today";
  if (age === "yesterday") return "Yesterday";
  if (/^\d+d ago$/.test(age)) return "This week";
  return "Older";
}

/** The live tab's state, not a conclusion drawn from the last visible plan or transcript. */
export function sessionStatus(s: Session, snap: Pick<OpenSnapshot, 'approvals' | 'question' | 'plan'>): string {
  if (s.openElsewhere) return 'Open elsewhere · Attach in terminal';
  switch (s.activity) {
    case 'needsApproval': return s.selected && snap.approvals[0] ? `Approve: ${snap.approvals[0].summary}` : 'Needs approval';
    case 'needsAnswer': return 'Has a question for you';
    case 'queued': return 'Queued';
    case 'waitingForBackground': return 'Waiting for background work';
    case 'unknown': return 'Status unknown';
    case 'done': return 'Turn done';
    case 'cancelled': return 'Turn stopped';
    case 'failed': return 'Turn failed';
    case 'idle': return '';
  }
  if (s.waiting) {
    if (!s.selected) return "Waiting for you";
    if (snap.question) return "Has a question for you";
    return snap.approvals[0] ? `Approve: ${snap.approvals[0].summary}` : "Waiting for you";
  }
  if (!s.running) return "";
  return (s.selected && snap.plan.find((t) => t.status === "in_progress")?.text) || "Running";
}

/** What a chat row says under its name. Plain work is already shown by its dot and group heading. */
export function sessionNote(s: Session, snap: Pick<OpenSnapshot, 'approvals' | 'question' | 'plan'>): string {
  const working = s.running && !s.waiting && (!s.activity || s.activity === 'running');
  return working ? '' : sessionStatus(s, snap);
}

/**
 * Filed sessions stay in their folders, even while working or waiting. Unfiled sessions are grouped
 * by status, pin and age. A type's own conversations are not listed: they open with their type.
 */
type SessionGroup = { name: string; sessions: Session[]; folder?: ChatFolder; activity?: { working: number; waiting: number } };

// Shared with keyboard navigation, scoped to one project and never persisted.
export const historySize = 30;
export const historyLimit = ref(historySize);
export const historyFilter = ref('');

export function activityFilter(filter: string) {
  return filter === 'Active' || filter === 'Needs you';
}

/** A temporary view across pins and folders. Never change filing or expand a saved folder. */
function activityGroups(active: Session[], filter: string, query: string): SessionGroup[] {
  const title = query.trim().toLowerCase();
  const matching = stableBusyOrder(active).filter(s => !title || s.title.toLowerCase().includes(title));
  const groups = [{ name: 'Needs you', sessions: matching.filter(s => s.waiting) }];
  if (filter === 'Active') {
    groups.push(
      { name: 'Running', sessions: matching.filter(s => !s.waiting && s.activity !== 'queued') },
      { name: 'Queued', sessions: matching.filter(s => !s.waiting && s.activity === 'queued') },
    );
  }
  return groups.filter(group => group.sessions.length);
}

/** One live status per chat, independent of pins, folders and transcript notices. */
function inboxGroups(snap: SidebarSnapshot, query: string): SessionGroup[] {
  const title = query.trim().toLowerCase();
  const waiting: Session[] = [], failed: Session[] = [], done: Session[] = [];
  const seen = new Set<string>();
  for (const row of snap.sessions) {
    const target = row.waiting || row.activity === 'needsApproval' || row.activity === 'needsAnswer' ? waiting
      : row.running ? null : row.activity === 'failed' ? failed : row.activity === 'done' ? done : null;
    if (!target || seen.has(row.id) || !ordinarySession(row, snap) || (title && !row.title.toLowerCase().includes(title))) continue;
    seen.add(row.id);
    target.push(row);
  }
  return [{ name: 'Needs you', sessions: waiting }, { name: 'Failed', sessions: failed }, { name: 'Done', sessions: done }]
    .filter(group => group.sessions.length);
}

/** Keep the sidebar, number shortcuts and next/previous on the same visible rows. */
export function visibleHistory(snap: SidebarSnapshot) {
  const root = snap.workspace.root, filter = historyFilter.value;
  const active = snap.sessions.filter(s => (s.running || s.waiting || s.activity === 'queued') && ordinarySession(s, snap));
  const matches = (s: Session) => filter === 'Pinned' ? s.pinned : ageGroup(s.meta ?? '') === filter;
  const groups = filter === 'Inbox' ? inboxGroups(snap, ui.sessionFilter)
    : activityFilter(filter) ? activityGroups(active, filter, ui.sessionFilter)
    // Like a search, a filter shows its matches in collapsed folders too.
    : sessionGroups(filter ? { ...snap, sessions: snap.sessions.filter(matches) } : snap, ui.sessionFilter, !!filter);
  const page = historyPage(groups, historyLimit.value, s => hasDraft(root, s.id) || hasQueuedFollowUp(root, s.id) ||
    (ui.opening?.root === root && s.id === ui.opening.id) || s.id === ui.renaming?.id);
  // Headings already show unfiled work; the filters add something only for work inside folders,
  // under Pinned, or still queued.
  const headed = new Set(groups.filter(g => !g.folder && (g.name === 'Needs you' || g.name === 'Running')).flatMap(g => g.sessions));
  return { ...page, active: active.length, waiting: active.filter(s => s.waiting).length, scattered: active.some(s => !headed.has(s)) };
}

export function sessionGroups(snap: SidebarSnapshot, filter = "", includeCollapsed = false): SessionGroup[] {
  const f = filter.trim().toLowerCase();
  const ordinary = snap.sessions.filter(s => ordinarySession(s, snap));
  const folders = chatFolders(snap.workspace.root);
  const filed = new Set(folders.flatMap(folder => folder.sessions));
  const matching = ordinary.filter(s => {
    if (!filed.has(s.id) && dormant(s, snap.workspace.root) && !(f && omitFromRecents(s))) return false;
    return !f || s.title.toLowerCase().includes(f);
  });
  const busy = stableBusyOrder(ordinary.filter(s => s.running || s.waiting));
  const ordered = [...busy.filter(s => s.waiting), ...busy.filter(s => !s.waiting), ...matching.filter(s => !s.running && !s.waiting)];
  const visible = new Set(matching);
  const idle = matching.filter(s => !filed.has(s.id) && !s.pinned && !s.running && !s.waiting);
  const folderGroups = folders.flatMap(folder => {
    const ids = new Set(folder.sessions);
    const sessions = ordered.filter(s => ids.has(s.id) && visible.has(s)).sort((a, b) => Number(!!b.pinned) - Number(!!a.pinned));
    const active = busy.filter(s => ids.has(s.id));
    const waiting = active.filter(s => s.waiting).length;
    return !f || sessions.length ? [{
      name: folder.name, folder,
      sessions: !f && folder.collapsed && !includeCollapsed ? [] : sessions,
      activity: { working: active.length - waiting, waiting },
    }] : [];
  });
  // Keep a fresh conversation reachable immediately without counting selection as history.
  const blank = idle.find((s) => s.selected && s.empty && !hasDraft(snap.workspace.root, s.id));
  const recents = idle.filter((s) => s !== blank && (f || !omitFromRecents(s)));
  const byAge = new Map<string, Session[]>();
  for (const s of recents) {
    const name = ageGroup(s.meta ?? "");
    const group = byAge.get(name);
    if (group) group.push(s);
    else byAge.set(name, [s]);
  }
  const aged = f || byAge.size < 2
    ? [{ name: "Recents", sessions: recents }]
    : ["Today", "Yesterday", "This week", "Older"].map((name) => ({ name, sessions: byAge.get(name) ?? [] }));
  const unfiledBusy = busy.filter(s => visible.has(s) && !filed.has(s.id) && !s.pinned);
  return [
    { name: "Pinned", sessions: matching.filter(s => s.pinned && !filed.has(s.id)) },
    ...folderGroups,
    { name: "Needs you", sessions: unfiledBusy.filter((s) => s.waiting) },
    { name: "Running", sessions: unfiledBusy.filter((s) => !s.waiting) },
    ...aged,
    { name: "New chat", sessions: blank ? [blank] : [] },
  ].filter((g) => 'folder' in g || g.sessions.length);
}

/**
 * Short chats that share a name with a newer chat: the newest of each name is never offered.
 * Open, busy, pinned, filed and longer chats, and those with a draft, are left out.
 */
export function likelyDuplicates(snap: SidebarSnapshot): Session[] {
  const root = snap.workspace.root, filed = new Set(chatFolders(root).flatMap(folder => folder.sessions));
  const seen = new Set<string>();
  return snap.sessions.filter(s => ordinarySession(s, snap) && !s.empty).filter(s => {
    const name = s.title.trim().toLowerCase(), first = !seen.has(name);
    seen.add(name);
    const messages = Number(/(\d+) messages?/.exec(s.meta ?? '')?.[1] ?? NaN);
    return !first && messages <= 4 && !s.selected && !s.pinned && !s.running && !s.waiting && !s.openElsewhere &&
      !filed.has(s.id) && !hasDraft(root, s.id) && !hasQueuedFollowUp(root, s.id);
  });
}

/** When each busy session started working, by id: the busy groups keep that order. */
const busySince = new Map<string, number>();
let busyTick = 0;

/**
 * Busy sessions in the order they started working. The list from the engine moves a session up
 * when it is opened, so without this, clicking between working sessions reshuffles the group.
 * A session keeps its place until it stops working (moving between Working and Needs you keeps it).
 */
function stableBusyOrder(busy: Session[]): Session[] {
  const ids = new Set(busy.map((s) => s.id));
  for (const id of busySince.keys()) if (!ids.has(id)) busySince.delete(id);
  for (const s of busy) if (!busySince.has(s.id)) busySince.set(s.id, ++busyTick);
  return [...busy].sort((a, b) => busySince.get(a.id)! - busySince.get(b.id)!);
}

/** The sidebar's sessions top to bottom: what ⌘1–9 and next/previous session step through. */
export function sessionOrder(snap: OpenSnapshot): Session[] {
  return visibleHistory(snap).visible.flatMap(g => g.sessions);
}

/** Open `session` from the keyboard or a list. */
export async function goToSession(session: Pick<Session, 'id'>) {
  ui.transcriptJump = null;
  ui.settingsOpen = false;
  dismissType();
  const snap = snapshot.value;
  const root = snap?.workspace?.root;
  if (!root) return;
  if (snap.sessionId === session.id) {
    ui.transcriptEndRequest = { root, id: session.id };
    return;
  }
  const current = ui.opening;
  if (current?.id === session.id && current.root === root) return;
  ui.opening = { id: session.id, root };
  const request = ui.opening;
  ui.transcriptEndRequest = null; // Asked of the chat being left, not of its next opening.
  try {
    // Only a local resume publishes the requested conversation in this window.
    const placement = await engine.resume(session.id, root);
    if (ui.opening !== request || snapshot.value?.workspace?.root !== root) return;
    if (placement === 'external') {
      showToast('This chat is open elsewhere. Use the terminal to attach, or close the other session and reopen it here.');
    } else if (placement === 'local') {
      await snapshotSettles(s => s?.workspace?.root !== root || s.sessionId === session.id ||
        s.connection.state === 'failed' || s.connection.state === 'ended', 5000);
    }
  } finally {
    if (ui.opening === request) ui.opening = null;
  }
}

/** Open the session `step` places below (or above, when negative) the open one, wrapping around. */
export function stepSession(snap: OpenSnapshot, step: number) {
  const list = sessionOrder(snap);
  if (!list.length) return;
  const at = list.findIndex((s) => s.selected);
  const next = at < 0 ? (step > 0 ? 0 : list.length - 1) : (at + step + list.length) % list.length;
  goToSession(list[next]);
}

/** Whether the conversation on screen has a turn that can be undone. */
export function canUndo(snap: OpenSnapshot) {
  return !snap.turnRunning && snap.entries.some((e) => e.kind === "user");
}

/** Local preview bytes only, tied to a confirmed transcript row (never resolve paths from chat). */
export const sentImagesFor = (row: Extract<OpenSnapshot['entries'][number], { kind: 'user' }>) => lastSubmission.imagesFor(row);

/** This session's prompts, newest first, with repeats removed (for ↑/↓ in the composer). */
export function promptHistory(snap: OpenSnapshot): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (let i = snap.entries.length - 1; i >= 0; i--) {
    const entry = snap.entries[i];
    if (entry.kind !== "user" || !entry.text.trim() || seen.has(entry.text)) continue;
    seen.add(entry.text);
    out.push(entry.text);
  }
  return out;
}

/** Recent prompts of this project's other listed chats, for ↑ in a chat that has none yet. */
export async function otherChatPrompts(snap: OpenSnapshot): Promise<string[]> {
  const sessionIds = snap.sessions.filter(s => s.id !== snap.sessionId && !s.empty && ordinarySession(s, snap)).slice(0, 12).map(s => s.id);
  if (!sessionIds.length || snap.connection.state !== 'live') return [];
  // A convenience: without an answer ↑ simply has nothing to recall.
  return await invoke<string[] | null>('chat_prompts', { workspaceRoot: snap.workspace.root, sessionIds }).catch(() => null) ?? [];
}

/** Whether the last turn failed, so its prompt can be sent again: the conversation ends in an error. */
export function canRetry(snap: OpenSnapshot) {
  if (snap.turnRunning || snap.connection.state !== "live") return false;
  for (let i = snap.entries.length - 1; i >= 0; i--) {
    const kind = snap.entries[i].kind;
    if (kind === "notice" || kind === "received") continue;
    return kind === "error";
  }
  return false;
}

/** Whether the conversation can be compacted now. */
export function canCompact(snap: OpenSnapshot) {
  return snap.connection.state === "live" && !snap.turnRunning && snap.entries.length > 0;
}

/** Wait for a reactive condition, releasing the watcher even if the operation times out. */
function waitUntil(ready: () => boolean, ms: number): Promise<boolean> {
  if (ready()) return Promise.resolve(true);
  return new Promise((resolve) => {
    const stop = watch(ready, () => {
      clearTimeout(timer);
      resolve(true);
    }, { once: true });
    const timer = setTimeout(() => { stop(); resolve(false); }, ms);
  });
}

export function snapshotSettles(test: (snap: typeof snapshot.value) => boolean, ms = 3000): Promise<boolean> {
  return waitUntil(() => test(snapshot.value), ms);
}

/** Drafts with an Edit or Regenerate click already waiting for them to load. */
const waitingForDraft = new WeakSet<object>();

/**
 * The loaded, idle draft of `snap` once it is safe to replace with `entry`'s prompt, or null after
 * a toast (still loading or preparing) or silently (an earlier click is already waiting, or the
 * chat or its last turn changed during the wait).
 */
async function draftForLastPrompt(snap: OpenSnapshot, entry: NonNullable<ReturnType<typeof lastPrompt>>) {
  const draft = draftFor(snap);
  let loaded = true;
  if (draft.loading) {
    if (waitingForDraft.has(draft)) return null;
    waitingForDraft.add(draft);
    // Let storage reveal any unsent text before deciding whether the draft can be replaced.
    try { loaded = await waitUntil(() => !draft.loading, 2000); } finally { waitingForDraft.delete(draft); }
  }
  const now = snapshot.value;
  if (!sameSessionWorker(now, snap) || lastPrompt(now) !== entry) return null;
  if (!loaded || !draftReady(draft)) {
    showToast('Wait for your draft and attachments to finish preparing or sending');
    return null;
  }
  return draft;
}

/** Undo the last turn (after confirming) and put its prompt back in the composer to edit. */
export async function editLastPrompt(snap: OpenSnapshot) {
  const entry = lastPrompt(snap);
  if (!entry) return;
  const draft = await draftForLastPrompt(snap, entry);
  if (!draft) return;
  if (draft.text || draft.attachments.length) {
    showToast("Send or clear your current draft before editing the last prompt");
    return;
  }
  const original = lastSubmission.forRow(entry);
  const stillCurrent = () => {
    const current = snapshot.value;
    return sameSessionWorker(current, snap) &&
      !current.turnRunning && lastPrompt(current) === entry && !draft.text && !draft.attachments.length && draftReady(draft);
  };
  // The prompt leaves the conversation only when undo rewound it. A partial undo that kept the
  // conversation leaves the prompt there, so the composer must stay as it is.
  const undone = await engine.undoTurn(snap, { missingImages: original ? 0 : entry.images, stillCurrent });
  if (!undone || !undoFollowUp(undone).restore) return;
  // Preserve any typing that arrived while the native undo request was in flight.
  restoreInput(draft, original ?? { text: entry.text, attachments: [] });
  if (sameSessionWorker(snapshot.value, snap)) focusComposer();
}

/** Why the last answer cannot be regenerated, or `""` when it can (see {@link regenerateLast}). */
export function regenerateBlocker(snap: OpenSnapshot): string {
  if (!readyForFollowUp(snap, snap) || !canUndo(snap)) return "Regenerate needs Dial ready to send in this chat";
  const entry = lastPrompt(snap);
  if (!entry) return "There is no prompt to send again";
  if (lastAnswerIndex(snap) < 0) return 'There is no completed answer to regenerate';
  if (entry.images && !lastSubmission.forRow(entry)) return "Its images are no longer available; use Edit to attach them again";
  return "";
}

/**
 * Regenerate the last answer: undo the last turn (files included, after confirming) and send the
 * same prompt, with its files, again. Built from undo + send because the engine's retry only
 * resends a prompt whose turn failed.
 */
export async function regenerateLast(snap: OpenSnapshot, model?: RetryModel) {
  const blocker = regenerateBlocker(snap);
  if (blocker) return void showToast(blocker);
  const entry = lastPrompt(snap)!;
  const original = lastSubmission.forRow(entry);
  const draft = await draftForLastPrompt(snap, entry);
  if (!draft) return;
  const content = original ?? { text: entry.text, attachments: [] };
  const previous = lastPrompt({ entries: snap.entries.slice(0, snap.entries.lastIndexOf(entry)) });
  const here = (s: typeof snapshot.value) => sameSessionWorker(s, snap);
  const answer = snap.entries[lastAnswerIndex(snap)];
  const stillCurrent = () => readyForFollowUp(snapshot.value, snap) && lastPrompt(snapshot.value) === entry &&
    snapshot.value.entries[lastAnswerIndex(snapshot.value)] === answer && draftReady(draft);
  // A selected file can disappear after its original submission. Discover that before
  // undoing the turn; send_prompt also rechecks in case it changes during confirmation.
  try {
    for (const file of content.attachments) if (file.path) await files.validateAttachment(file.path);
  } catch (error) { return showToast(`Cannot regenerate with these attachments: ${error}`); }
  if (!stillCurrent()) return;
  // Resending needs a complete undo: a partial one may leave files or the turn behind. The prompt goes
  // back to the draft only when the turn left the conversation, and nothing is sent after a partial one.
  const undone = await engine.undoTurn(snap, { missingImages: 0, stillCurrent, regenerate: true, model });
  const follow = undone ? undoFollowUp(undone) : null;
  if (!follow?.restore) return;
  if (!follow.resend || !draftReady(draft)) {
    restoreInput(draft, content);
    if (follow.resend) showToast('The turn was undone. Its prompt is back in the original draft.');
    return;
  }
  const finish = beginSend(draft, content);
  let sent = false;
  try {
    // Only resend when the *expected* preceding turn is back, never on a timeout,
    // transient empty history, different prompt or a switch to another session.
    const ready = (s: typeof snapshot.value) => readyForFollowUp(s, snap) && lastPrompt(s) === previous;
    const settled = await snapshotSettles(s => !here(s) || ready(s));
    if (!settled || !ready(snapshot.value)) return;
    const scope = { workspaceRoot: snap.workspace.root, sessionId: snap.sessionId, engineId: snap.engineId, typeId: typeIdFor(snap.sessionId) };
    sent = await engine.send(content.text, content.attachments, scope);
  } finally {
    finish(sent);
    if (!sent) showToast('Regeneration was not confirmed. The prompt is back in the original draft; check the transcript before sending.');
  }
}

/** Which of the prompts with the same text prompt `index` is (1-based), and how many there are; how `fork_before` finds it. */
export function promptOccurrence(entries: OpenSnapshot["entries"], index: number): { occurrence: number; matches: number } {
  const target = entries[index];
  let occurrence = 0, matches = 0;
  if (target?.kind !== "user") return { occurrence, matches };
  for (const [i, e] of entries.entries()) {
    // fork_before counts persisted user-role records, including harness mail; only the
    // genuine prompt is actionable, even when someone pasted the exact same body in chat.
    if ((e.kind !== 'user' && !(e.kind === 'received' && e.source === 'journal')) || e.text !== target.text) continue;
    matches++;
    if (i === index) occurrence = matches;
  }
  return { occurrence, matches };
}

/** Copy the conversation before prompt `index` into a new session and put that prompt in its box. */
export async function editFromHere(snap: OpenSnapshot, index: number) {
  const entry = snap.entries[index];
  if (entry?.kind !== "user" || !snap.sessionId) return;
  const original = lastSubmission.forRow(entry);
  const { occurrence, matches } = promptOccurrence(snap.entries, index);
  const id = await engine.forkBefore(snap, entry.text, occurrence, matches, true);
  if (!id) return;
  const draft = draftFor({ workspace: snap.workspace, sessionId: id });
  restoreInput(draft, original ?? { text: entry.text, attachments: [] });
  if (entry.images && !original) showToast(`Attach ${entry.images === 1 ? 'the image' : `the ${entry.images} images`} again; only the prompt text is copied`);
  if (await snapshotSettles((s) => s?.workspace?.root === snap.workspace.root && s.sessionId === id)) focusComposer();
}

export function changeChatFolders(action: () => void) {
  try { action(); } catch (error) { showToast(readable(error)); }
}

/** Remove folders but keep their chats. Returns the undo, or nothing if they could not be removed. */
export function removeChatFolders(root: string, ids: string[]): (() => void) | undefined {
  const trashed = new Set(hiddenSessions);
  let undo: (() => void) | undefined;
  changeChatFolders(() => {
    const removed = deleteChatFolders(root, ids);
    if (!removed.length) return;
    undo = () => changeChatFolders(() => {
      restoreChatFolders(root, removed);
      const snap = snapshot.value;
      if (snap?.workspace?.root !== root) return;
      // Out of a folder, a blank chat is tidied into Recently Deleted; bring those back with it.
      const filed = new Set(removed.flatMap(({ folder }) => folder.sessions));
      const blanks = snap.sessions.filter(s => s.empty && filed.has(s.id) && hiddenSessions.has(s.id) && !trashed.has(s.id));
      if (blanks.length) restoreSessions(root, blanks.map(s => s.id));
    });
  });
  return undo;
}

export function nameChatFolderItem(root: string, folder?: ChatFolder, ids: string[] = [], onSaved?: () => void): MenuItem {
  return {
    label: folder ? 'Rename folder…' : 'New chat folder…', icon: 'folder',
    prompt: {
      label: 'Folder name', placeholder: folder?.name ?? 'For example: Research', maxLength: 80,
      confirm: folder ? 'Rename' : 'Create',
      submit: name => changeChatFolders(() => {
        nameChatFolder(root, name, folder?.id, ids);
        onSaved?.();
      }),
    },
  };
}

/** Resolves to the new chat's ID once it is on screen, so its folder's model can be applied. */
export async function newChatInFolder(root: string, folderId: string): Promise<string | undefined> {
  const folder = chatFolders(root).find(f => f.id === folderId);
  if (!folder) { showToast('That folder no longer exists.'); return; }
  try {
    const created = engine.createSession(root);
    const id = folder.defaultIdentityId;
    const session = await (id ? selectIdentityForNewSession(root, created, id) : created);
    changeChatFolders(() => fileChats(root, [session], folderId));
    if (!await snapshotSettles(s => s?.workspace?.root === root && s.sessionId === session)) return;
    focusComposer();
    return session;
  } catch (error) { showToast(readable(error)); }
}

export function fileChatsItem(root: string, sessions: Session[]): MenuItem {
  const ids = sessions.map(s => s.id);
  const list = chatFolders(root);
  const put = (folderId?: string) => changeChatFolders(() => fileChats(root, ids, folderId));
  return {
    label: 'Move to chat folder…', icon: 'folder', submenu: [
      ...list.map(folder => ({ label: folder.name, icon: 'folder', run: () => put(folder.id) })),
      nameChatFolderItem(root, undefined, ids),
      { label: 'Remove from folder', disabled: !list.some(f => f.sessions.some(id => ids.includes(id))), run: () => put() },
    ],
  };
}

const movingProjects = new Set<string>();

/** The manually picked path, typed command and agent proposal all go through the same consent. */
export async function moveChatToProject(root: string, session: Session, destination?: string) {
  if (movingProjects.has(root)) return;
  movingProjects.add(root);
  const current = () => snapshot.value?.workspace?.root === root ? snapshot.value : null;
  const check = () => {
    const snap = current();
    const row = snap?.sessions.find(row => row.id === session.id);
    if (snap?.connection.state !== 'live' || !row || hiddenSessions.has(row.id)) throw new Error('That chat is no longer available in this project.');
    if (row.running || row.waiting || row.openElsewhere || (row.selected && snap.turnRunning)) throw new Error('Finish the turn or close the chat in its other window before moving it.');
    if (hasDraft(root, row.id) || hasQueuedFollowUp(root, row.id)) throw new Error('Send or clear the chat’s draft or queued follow-up before moving it.');
    return snap;
  };
  try {
    check();
    const path = destination ?? await folders.pick('Choose a destination project');
    if (!path) return;
    if (path === root) throw new Error('Choose a different project.');
    if (!await ask(`Move “${session.title}” to this project?\n\n${path}\n\nThe chat moves; your project files stay where they are.`, {
      title: 'Move chat to another project?', okLabel: 'Move chat', cancelLabel: 'Cancel',
    })) return;
    let snap = check();
    if (snap.sessionId === session.id) {
      const workers = await engineCall<{ status?: string }[]>('task_status', {}, root, { sessionId: snap.sessionId, engineId: snap.engineId });
      if (workers.some(w => w.status === 'running' || w.status === 'queued')) throw new Error('Wait for this chat’s workers to finish before moving it.');
      snap = check();
      if (snap.sessionId === session.id && !await engine.newSession(true)) return;
      if (!await snapshotSettles(s => s?.workspace?.root === root && !!s.sessionId && s.sessionId !== session.id, 5000)) {
        throw new Error('Could not release the open chat. Switch to another chat and try again.');
      }
      snap = check();
    }
    const moved = await engineCall<{ moved: boolean; path: string; session_id: string }>(
      'move_saved_session', { path, session_id: session.id, confirm: true }, root,
      { sessionId: snap.sessionId, engineId: snap.engineId },
    );
    if (!moved.moved || moved.session_id !== session.id) throw new Error('Dial did not confirm the move.');
    if (current()) void engine.refreshSessions();
    if (chatFolders(root).some(f => f.sessions.includes(session.id))) changeChatFolders(() => fileChats(root, [session.id]));
    showToast('Chat moved to another project', { action: { label: 'Open project', run: () => folders.open(moved.path) } });
  } catch (error) {
    const reason = readable(error);
    showToast(engineTooOld(reason) ? 'Update Dial Engine to move chats between projects.' : `Could not move chat: ${reason}`);
  } finally {
    movingProjects.delete(root);
  }
}

/** Shared by the chat menus and command palette. Moving to trash is local and reversible. */
export function chatAvailability(snap: OpenSnapshot, session: Session) {
  const busy = session.waiting ? 'Respond to the pending request or stop the turn first'
    : session.running || (session.selected && snap.turnRunning) ? 'Wait for this turn to finish, or stop it first' : '';
  const forkBlocker = busy || (snap.connection.state !== 'live' ? "Dial isn't connected. Reconnect first"
    : session.empty ? 'Send a message before duplicating this chat' : '');
  return { duplicate: !forkBlocker, move: !forkBlocker && !session.openElsewhere, trash: !busy, busy, forkBlocker };
}

type SessionItem = MenuItem & { id?: string };

/** Menu items for `session`; the open session also gets the conversation actions. */
export function sessionItems(snap: OpenSnapshot, session: Session, place: "sidebar" | "title"): SessionItem[] {
  const live = snap.connection.state === "live";
  const available = chatAvailability(snap, session);
  const scope = { sessionId: snap.sessionId, engineId: snap.engineId };
  let bookmarkTarget: Promise<string | null> | undefined;
  const items: SessionItem[] = [
    { id: "rename", label: "Rename", icon: "pencil", run: () => startRename(session.id, place) },
    {
      id: "pin", label: session.pinned ? "Unpin" : "Pin to top",
      icon: session.pinned ? "unpin" : "pin",
      run: () => engine.pinSession(session.id, !session.pinned),
    },
    {
      id: "fork", label: "Duplicate",
      icon: "duplicate",
      disabled: !available.duplicate,
      run: () => engine.forkSession(session.id, snap.workspace.root),
    },
    { ...fileChatsItem(snap.workspace.root, [session]), id: "move-folder" },
    {
      id: "move-project", label: 'Move to another project…', icon: 'external',
      disabled: !available.move,
      run: () => void moveChatToProject(snap.workspace.root, session),
    },
  ];
  if (session.selected) {
    items.push(
      { divider: true },
      {
        id: "copy", label: "Copy as Markdown",
        icon: "copy",
        disabled: !snap.entries.length,
        run: () => copyConversation(snap),
      },
      {
        id: "export", label: "Export as Markdown…",
        icon: "download",
        disabled: !live || !snap.entries.length,
        run: () => engine.exportSession(snap, session.title),
      },
      {
        id: "export-html", label: "Export as HTML…",
        icon: "download",
        disabled: !live || !snap.entries.length,
        run: () => engine.exportSession(snap, session.title, "html"),
      },
      { id: "edit", label: "Edit last prompt", icon: "pencil", disabled: !live || !canUndo(snap), run: () => editLastPrompt(snap) },
      { id: "retry", label: "Retry last prompt", icon: "refresh", disabled: !canRetry(snap), run: () => engine.retryTurn(snap) },
      { id: "undo", label: "Undo last turn", icon: "undo", disabled: !live || !canUndo(snap), run: () => engine.undoTurn(snap) },
      { id: "compact", label: "Compact chat", icon: "refresh", disabled: !canCompact(snap), run: () => engine.compact(snap) },
      {
        id: "pack", label: "Pack to a file",
        icon: "download",
        disabled: !live || !snap.entries.length,
        run: () => engineCall<{ path?: string }>("pack_session", { session_id: session.id }, snap.workspace.root, scope).then((r) => showToast(r.path ? `Packed to ${r.path}` : "Chat packed"), (e) => showToast(`Could not pack the chat: ${readable(e)}`)),
      },
      {
        id: "label", label: "Label the latest message…",
        icon: "pin",
        disabled: !live || !snap.entries.length || !snap.sessionId || snap.engineId == null,
        prompt: {
          label: "Label, so the message is easy to find later",
          placeholder: "For example: before the refactor",
          maxLength: 60,
          confirm: "Label",
          prepare: () => {
            bookmarkTarget = engineCall<{ entry_id: string | null }>("label_session", { action: "target", session_id: session.id }, snap.workspace.root, scope)
              .then(result => result.entry_id ?? null, error => {
                showToast(`Could not find the message to label: ${readable(error)}`);
                return null;
              });
          },
          submit: async (value) => {
            const id = await bookmarkTarget;
            if (!id) return showToast("No saved message to label.");
            try {
              const result = await engineCall<{ label: string }>("label_session", { session_id: session.id, entry_id: id, label: value }, snap.workspace.root, scope);
              showToast(`Labeled “${result.label}”`);
            } catch (error) {
              showToast(`Could not label the message: ${readable(error)}`);
            }
          },
        },
      },
      {
        id: "goal", label: goal.value && goal.value.status !== "dropped" && goal.value.status !== "complete" ? "Replace the goal…" : "Set a goal…",
        icon: "check",
        disabled: !live || snap.turnRunning,
        prompt: {
          label: "Goal: what Dial keeps working toward across turns",
          placeholder: "For example: all tests pass on the release branch",
          maxLength: 2000,
          confirm: "Start",
          submit: async (value) => {
            const current = goal.value;
            if (current && current.status !== "dropped" && current.status !== "complete" && !(await goalAction({ action: "drop" }))) return;
            void goalAction({ action: "set", objective: value.trim() });
          },
        },
      },
      {
        id: "archive", label: "Archived chats",
        icon: "list",
        disabled: !live,
        run: async () => (await import("./commandRunner")).runTyped(snap, "archive", "", []),
      },
    );
  }
  items.push(
    { divider: true },
    {
      id: "trash-chat", label: "Move to Recently Deleted",
      icon: "trash",
      danger: true,
      disabled: !available.trash,
      run: () => engine.deleteSessions([session]),
    },
  );
  return items;
}

/** The conversation as Markdown: prompts, answers and one line per tool call. */
export function conversationMarkdown(snap: OpenSnapshot): string {
  const parts: string[] = [`# ${snap.title}`];
  for (const entry of snap.entries) {
    switch (entry.kind) {
      case "user":
        parts.push(`## You\n\n${entry.text}`);
        break;
      case "assistant":
        if (entry.text.trim() && !entry.abandoned) parts.push(`## Dial\n\n${entry.text.trim()}`);
        break;
      case "tool":
        parts.push(`- ${entry.label}${entry.target ? ` \`${entry.target}\`` : ""}`);
        break;
      case "received":
        parts.push(`## Message received from ${entry.sender}\n\n${entry.text}`);
        break;
      case "notice":
      case "error":
        parts.push(`> ${entry.message}`);
        break;
    }
  }
  return parts.join("\n\n") + "\n";
}

/** Copy, confirming with a toast unless `what` is null because the caller confirms in place. */
export async function copyText(text: string, what: string | null = "Copied"): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    if (what) showToast(what);
    return true;
  } catch {
    showToast("Could not copy to the clipboard");
    return false;
  }
}

function copyConversation(snap: OpenSnapshot) {
  copyText(conversationMarkdown(snap), "Chat copied as Markdown");
}
