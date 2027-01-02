// The only place the UI talks to the Rust side.

import { getVersion } from "@tauri-apps/api/app";
import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { downloadDir } from "@tauri-apps/api/path";
import { listen } from "@tauri-apps/api/event";
import { ask } from "./confirmation";
import { paged, patchEntries } from './entryPages';
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { relaunch } from "@tauri-apps/plugin-process";
import { check as checkAppUpdate, type DownloadEvent, type Update } from "@tauri-apps/plugin-updater";
import { computed, reactive, ref, shallowRef, watch } from "vue";
import { alreadyDeleted, readTrash, trashKey, updateTrash, type Deletable } from './deferredDelete';
import { attachmentPayload, voiceImagePayload } from './attachmentFormats';
import { lastPrompt, sameSessionWorker } from './draftInput';
import { draftFor, hasDraft } from './drafts';
import type { KeyProvider } from './providerKeys';
import { LastSubmission } from './promptEdit';
import { beginSubmission, submissionKey } from './submissions';
import { displayChatTitle } from './features/companion/liveInstructions';
import { canRestore, confirmReplayWrite, restartDone, settingOwner, trackSettingChange, type SettingChange } from './settingsFeedback';
import { applySettingsChange, settingsApplyNote } from './engineTools';
import { inspectorShown, ui } from './ui';
import { undoPreviewText, type UndoPreview, type UndoReply } from './undoReport';
import { activeIdentityId, recordIdentityTurn, settleIdentitySelection } from "./identities";
import { createVoiceReadiness, isPiperModelChoice, useVoiceSetup, type VoiceProgress, type VoiceTarget, type VoiceSetupReport } from './voiceSetup';
import type {
  Answer,
  ApprovalMode,
  Attachment,
  Bounds,
  BrowserState,
  CompanionChatChange,
  Decision,
  DiffView,
  EngineUpdateView,
  DirEntry,
  FileView,
  ModelOption,
  OpenSnapshot,
  PageInfo,
  Setting,
  SettingScope,
  Snapshot,
  TerminalEvent,
  Workspace,
} from "./types";
import type { WatchPeerBoard, WatchWorker } from './activityWatch';

/** Latest state published by the app; `null` until the first one arrives. Parts unchanged since
 * the previous snapshot keep their identity (see {@link share}), so Vue skips redrawing them. */
export const snapshot = shallowRef<Snapshot | null>(null);
export const lastSubmission = new LastSubmission();
export const startupError = ref<string | null>(null);
export const connecting = ref(false);
/** Incremented whenever the native workspace filesystem watcher reports external changes. */
export const workspaceChange = ref<{ root: string; rev: number }>({ root: "", rev: 0 });

/**
 * `next`, reusing every object or array of `prev` that holds the same data. The app republishes the
 * whole transcript about once a frame while a turn streams; without this every message and tool row
 * would get a new object, and be redrawn, on every update. Returns `prev` itself when nothing changed.
 */
export function share<T>(prev: unknown, next: T): T {
  if (prev === next || typeof prev !== "object" || typeof next !== "object" || !prev || !next) return next;
  if (Array.isArray(prev) !== Array.isArray(next)) return next;
  if (Array.isArray(next)) {
    if (paged(next)) return next; // Already shared by applyPatch.
    const old = prev as unknown[];
    let same = old.length === next.length;
    for (let i = 0; i < next.length; i++) {
      next[i] = share(old[i], next[i]);
      if (next[i] !== old[i]) same = false;
    }
    return same ? (prev as T) : next;
  }
  const old = prev as Record<string, unknown>;
  const fresh = next as Record<string, unknown>;
  const keys = Object.keys(fresh);
  let same = keys.length === Object.keys(old).length;
  for (const key of keys) {
    fresh[key] = share(old[key], fresh[key]);
    if (fresh[key] !== old[key] || !(key in old)) same = false;
  }
  return same ? (prev as T) : next;
}

const emptyModels: ModelOption[] = [];
/** Switchable models for the worker on screen, from the same revision as its active model. */
export const models = computed(() => snapshot.value?.models ?? emptyModels);

export const collabApi = {
  status: (workspaceRoot: string) => invoke<boolean | null>('collab_status', { workspaceRoot }),
  set: (workspaceRoot: string, enabled: boolean) => invoke<boolean>('collab_set', { workspaceRoot, enabled }),
  wakeWord: () => invoke<boolean>('companion_wake_word'),
  setWakeWord: (enabled: boolean) => invoke<boolean>('set_companion_wake_word', { enabled }),
  openChat: (workspaceRoot: string) => invoke<void>('collab_open_chat', { workspaceRoot }),
  changeChat: (workspaceRoot: string, change: CompanionChatChange) => invoke<void>('collab_chat_change', { workspaceRoot, ...change }),
  reset: (workspaceRoot: string, scope: 'transcript' | 'all', sessionId?: string | null) =>
    invoke<void>('collab_reset', { workspaceRoot, scope, sessionId }),
  removeNote: (workspaceRoot: string, id: number) => invoke<void>('collab_remove_note', { workspaceRoot, id }),
  manage: (workspaceRoot: string, action: CompanionBoardAction) => invoke<void>('collab_manage', { workspaceRoot, action }),
  draft: (workspaceRoot: string, drafting: boolean) => invoke<void>('collab_draft', { workspaceRoot, drafting }),
  setAutonomy: (workspaceRoot: string, enabled: boolean) => invoke<void>('collab_set_autonomy', { workspaceRoot, enabled }),
  research: (workspaceRoot: string, topic?: string | null) =>
    invoke<void>('collab_research', { workspaceRoot, topic: topic?.trim() || null }),
  onWidgetClosed: (fn: () => void) => listen('collab-widget-closed', fn),
};

export type CompanionBoardAction =
  | { kind: 'addNote'; category: string; text: string }
  | { kind: 'editNote'; id: number; text: string }
  | { kind: 'resolveProposal'; id: number; accepted: boolean }
  | { kind: 'dismissLead' | 'researchLead' | 'removeQueuedTask' | 'removeReport' | 'removeDelegation' | 'stopResearch' | 'stopDelegation'; id: number };

/** Both the recipient and the sending session are explicit; ids on the two transports are unrelated. */
export const activityWatchApi = {
  workers: (workspaceRoot: string, sessionId: string) => invoke<WatchWorker[]>('watch_workers', { workspaceRoot, sessionId }),
  peers: (workspaceRoot: string, sessionId: string) => invoke<WatchPeerBoard>('watch_peers', { workspaceRoot, sessionId }),
  message: (workspaceRoot: string, sessionId: string, id: string, text: string, watchToken: string) => invoke<unknown>('watch_message', { workspaceRoot, sessionId, id, text, watchToken }),
  peerMessage: (workspaceRoot: string, sessionId: string, id: string, text: string) => invoke<unknown>('watch_peer_message', { workspaceRoot, sessionId, id, text }),
};

export interface DownloadStatus {
  repo: string; file: string | null; expectedBytes: number; running: boolean; message: string;
  percent: number | null; receivedBytes: number | null; completedBytes: number | null; totalBytes: number | null;
  completedFiles: number | null; totalFiles: number | null; elapsedSecs: number; retryable: boolean;
  completed?: boolean;
}
export interface CachedModelFile { revision: string; path: string; bytes: number }
export interface CachedModel { repo: string; bytes: number; files: CachedModelFile[] }
export interface HubModel { id: string; downloads: number; likes: number; pipeline_tag: string | null; params?: number | null; contextLength?: number | null; lastModified?: string | null }
export type HubSort = 'downloads' | 'trending' | 'likes' | 'recent';
export interface HubFile { path: string; size: number; split: boolean }
type ModelHelperProgress =
  | { phase: 'prepare' | 'verify' | 'install' }
  | { phase: 'download'; receivedBytes: number; totalBytes: number | null };
export const modelHelper = ref<ModelHelperProgress | null>(null);
export const modelDownloads = {
  async setup() {
    if (modelHelper.value) throw new Error('Model helper setup is already running.');
    modelHelper.value = { phase: 'prepare' };
    try {
      return await withProgress<boolean, ModelHelperProgress>('model_hub_setup', {}, event => { modelHelper.value = event; });
    } finally {
      modelHelper.value = null;
    }
  },
  status: () => invoke<DownloadStatus>('model_download_status'),
  cancel: () => invoke<DownloadStatus>('model_download_cancel'),
  cached: () => invoke<CachedModel[]>('model_cache_list'),
  search: (query: string, format: 'MLX' | 'GGUF' | 'Images', sort: HubSort = 'downloads') => invoke<HubModel[]>('model_hub_search', { query, format, sort }),
  hostMemory: () => invoke<number | null>('model_host_memory'),
  files: (repo: string) => invoke<HubFile[]>('model_hub_files', { repo }),
  async start(repo: string, size: string, bytes: number, file?: string, useFor: '' | 'image' | 'chat' = '') {
    const what = file ? `${file} from ${repo}` : repo;
    const effect = useFor === 'chat' ? 'Dial then uses it in this chat. If it needs an engine, Dial asks before installing it.' : useFor === 'image' ? 'After the download, Dial will check the generator and use it for the image role if it works. Any required runtime installation asks separately.' : 'This does not switch your chat model.';
    if (!await ask(`Download ${what} (${bytes ? `about ${size}` : size}) from Hugging Face to this computer? ${effect}`, { title: 'Download model?', okLabel: 'Download' })) return null;
    const start = () => invoke<DownloadStatus | null>('model_download_start', { repo, file: file ?? null, expectedBytes: bytes });
    const started = await start();
    if (started) return started;
    // Null means the helper executable is missing (other failures reject). Keep the confirmed
    // repo/file and retry only after separate native consent for the helper installation.
    if (!await modelDownloads.setup()) return null;
    const retried = await start();
    if (!retried) throw new Error('The model helper was not found after setup.');
    return retried;
  },
  async removeFile(repo: string, f: CachedModelFile) {
    if (!await ask(`Remove ${f.path} from ${repo} at revision ${f.revision}?\n\nOther files and revisions are kept. Shared cache blobs are not deleted, so this may not free disk space.`, { title: 'Remove GGUF file?', kind: 'warning', okLabel: 'Remove file' })) return false;
    await invoke('model_cache_remove_file', { repo, revision: f.revision, file: f.path });
    return true;
  },
  /** Delete a downloaded model from the Hugging Face cache after confirming; the bytes freed, or `null` if cancelled. */
  async remove(repo: string, size: string) {
    if (!await ask(`Delete the entire ${repo} repository (${size}) from this computer?\n\nAll its cached files and revisions will be deleted. They can be downloaded again later.`, { title: 'Delete entire repository?', kind: 'warning', okLabel: 'Delete repository' })) return null;
    return invoke<number>('model_cache_remove', { repo });
  },
};

/** The page and its destination are accepted together, through the snapshot sequence. */
export const settingsPage = computed(() => snapshot.value?.settingsPage ?? null);

export interface ToastAction {
  label: string;
  run: () => void;
}

export interface Toast {
  id: number;
  message: string;
  /** A button on the toast, like Undo; pressing it also dismisses the toast. */
  action?: ToastAction;
}

const TOAST_MS = 6000;
export const toasts = ref<Toast[]>([]);
let lastToast = 0;

const timers = new Map<number, ReturnType<typeof setTimeout>>();
/** How long each toast stays when not the default. */
const durations = new Map<number, number>();

function dismissLater(id: number) {
  clearTimeout(timers.get(id));
  timers.set(
    id,
    setTimeout(() => {
      timers.delete(id);
      durations.delete(id);
      toasts.value = toasts.value.filter((t) => t.id !== id);
    }, durations.get(id) ?? TOAST_MS),
  );
}

/**
 * Show `message`; one already on screen stays single and just stays longer. A toast with an
 * `action` is always its own. Returns the toast's id.
 */
export function showToast(message: string, options: { action?: ToastAction; ms?: number } = {}): number {
  const shown = !options.action && toasts.value.find((t) => t.message === message && !t.action);
  if (shown) {
    // No timer means the reader has paused dismissal by hovering or focusing.
    if (timers.has(shown.id)) dismissLater(shown.id);
    return shown.id;
  }
  const id = ++lastToast;
  if (options.ms) durations.set(id, options.ms);
  // At most three; an older plain toast makes room before one that offers an action (Undo).
  let kept = toasts.value;
  while (kept.length > 2) {
    const drop = kept.findIndex((t) => !t.action);
    const gone = kept[drop < 0 ? 0 : drop];
    clearTimeout(timers.get(gone.id));
    timers.delete(gone.id);
    durations.delete(gone.id);
    kept = kept.filter((t) => t !== gone);
  }
  toasts.value = [...kept, { id, message, action: options.action }];
  dismissLater(id);
  return id;
}

/** Run a toast's action button, then dismiss it. */
export function runToastAction(id: number) {
  const toast = toasts.value.find((t) => t.id === id);
  dismissToast(id);
  toast?.action?.run();
}

/** Remove a toast now (its close button). */
export function dismissToast(id: number) {
  clearTimeout(timers.get(id));
  timers.delete(id);
  durations.delete(id);
  toasts.value = toasts.value.filter((t) => t.id !== id);
}

/** Keep a toast while the pointer rests on it, so it can be read or copied. */
export function holdToast(id: number) {
  clearTimeout(timers.get(id));
  timers.delete(id);
}

/** Resume a held toast's countdown. */
export function releaseToast(id: number) {
  if (toasts.value.some((t) => t.id === id)) dismissLater(id);
}

/** The `snapshot` event (`view::SnapshotEvent`): the whole snapshot, or what changed since `base`. */
interface SnapshotEvent {
  seq: number;
  base: number;
  full?: Snapshot;
  patch?: Partial<Snapshot> & {
    entriesFrom?: number;
    entriesTail?: Snapshot["entries"];
    entriesUpdates?: [number, Snapshot["entries"][number]][];
  };
}

/** Number of the snapshot on screen; `0` before the first. */
let snapshotSeq = 0;
let resyncing = false;
let resyncAgain = false;

function accept(seq: number, next: Snapshot) {
  snapshotSeq = seq;
  if (next.workspace?.root !== snapshot.value?.workspace?.root) loadTrash(next.workspace?.root);
  // Clean generated titles once for all readers, including search, tooltips and rename.
  // Streaming patches normally share the previous session list.
  next.title = displayChatTitle(next.title);
  if (next.sessions !== snapshot.value?.sessions) {
    for (const session of next.sessions) session.title = displayChatTitle(session.title);
  }
  snapshot.value = share(snapshot.value, next);
  lastSubmission.observe(snapshot.value);
  startupError.value = null;
}

/** `prev` with `patch` applied; unchanged entries keep their identity. */
export function applyPatch(prev: Snapshot, patch: NonNullable<SnapshotEvent["patch"]>): Snapshot {
  const { entriesFrom, entriesTail, entriesUpdates, ...fields } = patch;
  const next = { ...prev, ...fields };
  if (entriesFrom !== undefined || entriesUpdates?.length) {
    next.entries = patchEntries(prev.entries, entriesFrom, entriesTail, entriesUpdates);
  }
  return next;
}

function receive(event: SnapshotEvent) {
  if (event.seq <= snapshotSeq) return; // Already included in a snapshot loaded meanwhile.
  if (event.full) accept(event.seq, event.full);
  else if (snapshot.value && event.base === snapshotSeq && event.patch) accept(event.seq, applyPatch(snapshot.value, event.patch));
  else void resync().catch(connectionError);
}

/** Load the latest snapshot whole, after missing an event (or at start). */
async function resync() {
  if (resyncing) {
    resyncAgain = true;
    return;
  }
  resyncing = true;
  try {
    do {
      resyncAgain = false;
      const latest = await invoke<{ seq: number; snapshot: Snapshot }>("snapshot");
      if (latest.seq > snapshotSeq) accept(latest.seq, latest.snapshot);
    } while (resyncAgain);
  } finally {
    resyncing = false;
  }
}

function connectionError(error: unknown) {
  if (snapshot.value) showToast(`Could not refresh Dial: ${error}`);
  else startupError.value = String(error);
}

export const capturePaused = ref<boolean>();
let subscribed = false;
/** Retry only bridge setup. Keep successful listeners across snapshot retries. */
export async function connect() {
  if (connecting.value) return;
  connecting.value = true;
  const partial: (() => void)[] = [];
  try {
    if (!subscribed) {
      partial.push(await listen<SnapshotEvent>("snapshot", e => receive(e.payload)));
      partial.push(await listen<boolean>("capture-privacy", e => { capturePaused.value = e.payload; }));
      partial.push(await listen<string>("toast", ({ payload }) => voiceToast(payload)));
      partial.push(await listen<{ root: string; session: string }>("attach-session", async ({ payload }) => {
        if (snapshot.value?.workspace?.root !== payload.root) return;
        const { openTaskTerminal } = await import("./commandRunner");
        openTaskTerminal({ kind: "attach", session: payload.session }, payload.root);
      }));
      partial.push(await listen<string>("workspace-changed", e => {
        workspaceChange.value = { root: e.payload, rev: workspaceChange.value.rev + 1 };
      }));
      subscribed = true;
    }
    await resync();
  } catch (error) {
    if (!subscribed) partial.forEach(unlisten => unlisten());
    connectionError(error);
  } finally {
    connecting.value = false;
  }
}

async function call(command: string, args?: Record<string, unknown>, confirmed = false) {
  try {
    const reply = await invoke(command, args);
    if (!confirmed || reply === true) return true;
    if (reply === false) return false; // Superseded before it ran.
    throw new Error("Dial did not confirm the model setting");
  } catch (error) {
    showToast(String(error));
    return false;
  }
}

/** Project-scoped local trash; no timer deletes a transcript. */
export const hiddenSessions = reactive(new Set<string>());
function replaceTrash(ids: string[]) {
  hiddenSessions.clear();
  for (const id of ids) hiddenSessions.add(id);
}
function loadTrash(root?: string) {
  try { replaceTrash(root ? readTrash(localStorage.getItem(trashKey(root))) : []); }
  catch { replaceTrash([]); showToast('Could not read Recently Deleted on this computer'); }
}
if (typeof window !== 'undefined') window.addEventListener('storage', e => {
  const root = snapshot.value?.workspace?.root;
  if (root && (!e.key || e.key === trashKey(root))) loadTrash(root);
});
function changeTrash(root: string, ids: string[], restore: boolean): boolean {
  try {
    const next = updateTrash(localStorage, root, ids, restore);
    if (snapshot.value?.workspace?.root === root) replaceTrash(next);
    return true;
  } catch { showToast('Could not save Recently Deleted. No local change was made.'); return false; }
}
// Explicitly restored blanks stay available for the rest of this window's lifetime.
const restoredBlanks = reactive(new Set<string>());
export function wasRestored(root: string, id: string) {
  return restoredBlanks.has(JSON.stringify([root, id]));
}
export function restoreSessions(root: string, ids: string[]) {
  if (!changeTrash(root, ids, true)) return false;
  const restored = new Set(ids);
  if (snapshot.value?.workspace?.root === root) {
    for (const row of snapshot.value.sessions) {
      if (row.empty && restored.has(row.id)) restoredBlanks.add(JSON.stringify([root, row.id]));
    }
  }
  return true;
}
export function trashEmptySessions(root: string, ids: string[]) {
  if (ids.length && snapshot.value?.workspace?.root === root) changeTrash(root, ids, false);
}
export async function purgeSessions(root: string, sessions: Deletable[]) {
  if (!sessions.length || snapshot.value?.workspace?.root !== root) return;
  const subject = sessions.length === 1 ? `“${sessions[0].title || 'Untitled chat'}”` : `${sessions.length} chats`;
  if (!await ask(`${subject} and all associated history will be deleted. This cannot be undone.`, { title: 'Delete permanently?', okLabel: 'Delete permanently', kind: 'warning' })) return;
  if (snapshot.value?.workspace?.root !== root) return;
  const sessionIds = sessions.map(s => s.id).filter(id => hiddenSessions.has(id));
  if (!sessionIds.length) return;
  try {
    const errors = await invoke<(string | null)[]>('delete_sessions', { workspaceRoot: root, sessionIds, confirmRemoval: true });
    if (errors?.length !== sessionIds.length) throw new Error('Dial did not confirm the deletion');
    const gone = sessionIds.filter((_, i) => errors[i] === null || alreadyDeleted(errors[i]));
    if (gone.length && !changeTrash(root, gone, true)) return;
    const failure = errors.find(error => error !== null && !alreadyDeleted(error));
    if (failure != null) showToast(`Deleted ${gone.length} of ${sessionIds.length}. ${failure}`);
  } catch (error) {
    showToast(String(error));
  }
}

function activeFileSelection(panel: 'files' | 'changes'): string | null {
  const MAX_BYTES = 2048;
  const bound = (raw: string): string | null => {
    const text = raw.trim();
    if (!text) return null;
    if (new TextEncoder().encode(text).length <= MAX_BYTES) return text;
    let end = Math.min(text.length, MAX_BYTES);
    while (end > 0 && new TextEncoder().encode(text.slice(0, end)).length > MAX_BYTES) end -= 16;
    return text.slice(0, Math.max(0, end)).trim() || null;
  };
  // A docked editor can retain a selection while reviewing a different file's diff.
  const editor = panel === 'files' && document.querySelector<HTMLTextAreaElement>('.files textarea.editor');
  if (editor && editor.selectionEnd > editor.selectionStart) {
    return bound(editor.value.slice(editor.selectionStart, editor.selectionEnd));
  }
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed) return null;
  const anchor = sel.anchorNode instanceof Element ? sel.anchorNode : sel.anchorNode?.parentElement;
  if (!anchor?.closest(panel === 'files' ? '.files' : '.diff')) return null;
  return bound(sel.toString());
}

function currentUiFocus() {
  const panel = inspectorShown() ? ui.inspectorTab : null;
  const selection = panel === 'files' || panel === 'changes' ? activeFileSelection(panel) : null;
  const activeFile = panel === 'changes' && ui.diffPath
    ? { path: ui.diffPath, dirty: true, ...(selection ? { selection } : {}) }
    : panel === 'files' && ui.filePath
      ? { path: ui.filePath, lines: ui.fileLines ? [ui.fileLines.start, ui.fileLines.end] : null, ...(selection ? { selection } : {}) }
      : null;
  return panel || activeFile ? { activePanel: panel, activeFile } : null;
}

/** Another model for one regenerated turn; `prepare` switches to it once the user confirmed. */
export type RetryModel = { label: string; prepare: () => Promise<boolean> };
type PromptScope = { workspaceRoot: string; sessionId: string | null; engineId: OpenSnapshot['engineId']; typeId?: string | null };

/** Each native invocation owns its channel. Late messages cannot update a retry. */
async function withProgress<T, Event = string>(command: string, args: Record<string, unknown>, report?: (event: Event) => void) {
  if (!report || !isTauri()) return invoke<T>(command, args);
  const progress = new Channel<Event>(report);
  try { return await invoke<T>(command, { ...args, progress }); }
  finally { progress.onmessage = () => {}; }
}

/** How the native side reports a setup the user cancelled. */
export const SETUP_CANCELLED = "Setup stopped.";
export const runtimeSetup = ref("");
export const runtimeProgress = ref("");

export const engine = {
  liveSnapshot: (scope: PromptScope) => invoke<string>('live_screen_snapshot', scope),
  liveChange: (scope: PromptScope, before: string, after: string) => invoke<string>('live_screen_change', { ...scope, before, after }),
  liveSpeech: (snap: OpenSnapshot, liveFrame: string, utteranceId: number) => invoke<void>('voice_start', {
    ...sessionDestination(snap), updateOnly: true, images: [], liveFrame, utteranceId,
  }),
  async send(text: string, attachments: Attachment[], scope: PromptScope & { identityId?: string | null; identityAction?: { identityId: string; actionId: string; revision: string; scheduled?: boolean } },
    live?: { frame: string; guide: boolean; instruction: string; current: () => boolean }) {
    // Stop can reach this prompt before its turn shows as running.
    const submission = beginSubmission(submissionKey(scope.workspaceRoot, scope.sessionId, scope.engineId));
    let accepted = false;
    try {
      await settleIdentitySelection();
      if (submission.stopped) {
        showToast('Stopped before sending. The prompt was not sent.');
        return false;
      }
      if (live && !live.current()) return false;
      const current = snapshot.value;
      if (!current || current.workspace?.root !== scope.workspaceRoot || current.sessionId !== scope.sessionId || current.engineId !== scope.engineId) {
        showToast('The chat changed. The prompt was not sent.');
        return false;
      }
      const settle = lastSubmission.start(current, scope, text, attachments);
      const uiFocus = currentUiFocus();
      const identityId = activeIdentityId(scope.workspaceRoot, scope.sessionId);
      try {
        const receipt = await invoke<{ displayed: string | null; identityId: string | null }>('send_prompt', {
          workspaceRoot: scope.workspaceRoot, expectSession: { sessionId: scope.sessionId, engineId: scope.engineId }, typeId: scope.typeId, identityId, text, uiFocus,
          identityAction: scope.identityAction,
          ...(live && { liveFrame: live.frame, liveGuide: live.guide, liveInstruction: live.instruction }),
          ...attachmentPayload(attachments, current.model?.acceptsImages, current.model),
        });
        accepted = true;
        settle?.(receipt?.displayed ?? undefined);
        if (receipt?.identityId) void recordIdentityTurn(scope.workspaceRoot, scope.sessionId, receipt.identityId, receipt.displayed ?? text);
        return true;
      } catch (error) {
        settle?.();
        showToast(String(error));
        return false;
      }
    } finally {
      submission.finish(accepted);
    }
  },
  /** Run a prompt in a new independent background session without disturbing the current turn. */
  async sendToWorker(text: string, attachments: Attachment[], scope: { workspaceRoot: string }) {
    try {
      await invoke("send_to_worker", {
        workspaceRoot: scope.workspaceRoot,
        text,
        ...attachmentPayload(attachments, snapshot.value?.model?.acceptsImages, snapshot.value?.model),
      });
      return true;
    } catch (error) {
      showToast(String(error));
      return false;
    }
  },
  approve: (snap: OpenSnapshot, approvalId: string, decision: Decision) => call("approve", { ...sessionDestination(snap), approvalId, decision }),
  abort: (snap: OpenSnapshot) => call("abort", sessionDestination(snap)),
  newSession: (onlyIfIdle = false) => {
    const snap = snapshot.value;
    return snap?.workspace ? call("new_session", { workspaceRoot: snap.workspace.root, sessionId: snap.sessionId, onlyIfIdle }) : Promise.resolve(false);
  },
  /** Wait for the engine's exact new ID so caller metadata cannot attach to a resumed chat.
   * `sameWork` (`/clear`) also keeps the open chat's folders and approval mode, and `planMode`. */
  async createSession(workspaceRoot: string, setup: { onlyIfIdle?: boolean; sameWork?: boolean; planMode?: boolean } = {}): Promise<string> {
    const snap = snapshot.value;
    if (snap?.workspace?.root !== workspaceRoot) throw new Error('The project changed. No chat was created.');
    const id = await invoke<string | null>('new_session', { workspaceRoot, sessionId: snap.sessionId, confirmCreated: true, ...setup });
    if (!id) throw new Error('Dial did not confirm the new chat.');
    return id;
  },
  async resume(sessionId: string, workspaceRoot?: string, waitForClose = false) {
    try {
      return await invoke<"local" | "external">("resume", { sessionId, workspaceRoot, waitForClose });
    } catch (error) {
      showToast(String(error));
      return false as const;
    }
  },
  async searchTranscripts(workspaceRoot: string, query: string, limit: number) {
    const results = await invoke<import("./types").TranscriptResults>("search_transcripts", { workspaceRoot, query, limit });
    for (const hit of results.hits) hit.title = displayChatTitle(hit.title);
    return results;
  },
  setupAtomic: () => invoke<boolean>('atomic_engine_setup'),
  async setupRuntime(runtime: string) {
    if (runtimeSetup.value) throw new Error(`Already setting up ${runtimeSetup.value}. Wait for it to finish.`);
    runtimeSetup.value = runtime;
    try {
      return await withProgress<boolean>('runtime_setup', { runtime }, line => { runtimeProgress.value = line; });
    } finally {
      runtimeSetup.value = runtimeProgress.value = "";
    }
  },
  localModelDetails: (workspaceRoot: string, model: string) =>
    invoke<import("./types").LocalModelRemoval>("local_model_removal", { workspaceRoot, model, dryRun: true }),
  async removeLocalModel(workspaceRoot: string, model: string, preview: import("./types").LocalModelRemoval) {
    const confirmed = await ask(`Delete ${preview.label} from disk?\n\n${preview.folder}\n\nThis deletes the entire model folder and cannot be undone.`, { title: "Delete downloaded model?", kind: "warning", okLabel: "Delete model" });
    if (!confirmed) return false;
    const result = await invoke<import("./types").LocalModelRemoval>("local_model_removal", { workspaceRoot, model, dryRun: false });
    if (!result.deleted) throw new Error("Dial did not confirm removal");
    await engine.refreshModels();
    return true;
  },
  /** Move chats to Recently Deleted. When the open one goes, `openFresh` (or else the next chat)
   * replaces it, and Undo returns to it unless the user has moved on to another chat. `alongside`
   * runs once the chats are moved; the undo it returns shares their Undo. */
  async deleteSessions(sessions: Deletable[], openFresh?: () => Promise<string>, alongside?: () => (() => void) | undefined): Promise<boolean> {
    const snap = snapshot.value, root = snap?.workspace?.root;
    if (!root || !sessions.length) return false;
    const ids = sessions.map(s => s.id);
    const busy = () => snapshot.value?.sessions.some(s => ids.includes(s.id) && (s.running || s.waiting));
    if (busy()) { showToast('Stop the running chat before moving it to Recently Deleted'); return false; }
    const { goToSession, sessionGroups } = await import('./sessionActions');
    const current = snapshot.value;
    if (current?.workspace?.root !== root || busy()) return false;
    if (!changeTrash(root, ids, false)) return false;
    let undo = () => { restoreSessions(root, ids); };
    if (current.sessionId && ids.includes(current.sessionId)) {
      const left = current.sessionId;
      // Use the Chats list, including collapsed folders, regardless of the current search.
      const remaining = openFresh ? [] : sessionGroups({ ...current, workspace: current.workspace }, '', true).flatMap(group => group.sessions);
      // A chat open in another process would open in a terminal and leave this one on screen.
      const next = remaining.find(s => !s.openElsewhere);
      let landed: string | null = null;
      try {
        if (!next) landed = await (openFresh ?? (() => engine.createSession(root, { onlyIfIdle: true })))();
        else if (await engine.resume(next.id, root) === 'local') landed = next.id;
      } catch (error) {
        showToast(error instanceof Error ? error.message : String(error));
      }
      if (!landed) {
        restoreSessions(root, ids);
        return false;
      }
      undo = () => {
        if (!restoreSessions(root, ids)) return;
        const now = snapshot.value;
        if (now?.workspace?.root === root && now.sessionId === landed) void goToSession({ id: left });
      };
    }
    const undoAlongside = alongside?.();
    showToast(`Moved ${ids.length === 1 ? 'chat' : `${ids.length} chats`} to Recently Deleted`,
      { action: { label: 'Undo', run: () => { undoAlongside?.(); undo(); } } });
    return true;
  },
  async renameSession(sessionId: string, title: string) {
    const snap = snapshot.value;
    const root = snap?.workspace?.root;
    if (!root || (snap?.sessionId === sessionId && !await saveStartupSession(snap))) return false;
    return call("rename_session", { workspaceRoot: root, sessionId, title });
  },
  async pinSession(sessionId: string, pinned: boolean) {
    const snap = snapshot.value;
    if (pinned && snap?.sessionId === sessionId && !await saveStartupSession(snap)) return false;
    return call("pin_session", { sessionId, pinned });
  },
  /** Copy a session into a new one and open the copy. */
  forkSession: (sessionId: string, workspaceRoot = snapshot.value?.workspace?.root) =>
    workspaceRoot ? call("fork_session", { workspaceRoot, sessionId }) : Promise.resolve(false),
  /**
   * Copy the conversation up to (not including) a prompt and open the copy; resolves to the copy's
   * id, or `null` when cancelled or it failed. `edit` words the confirmation for "Edit from here".
   */
  async forkBefore(snap: OpenSnapshot, prompt: string, occurrence: number, matches: number, edit = false): Promise<string | null> {
    if (!snap.sessionId) return null;
    const root = snap.workspace.root;
    try {
      const question = edit
        ? "Create a copy ending before this prompt and put the prompt in the box to edit? The original chat and working files stay unchanged."
        : "Create a copy ending before this prompt? The original chat and working files stay unchanged.";
      if (!await ask(question, { title: edit ? "Edit from this message?" : "Fork from this message?", okLabel: edit ? "Edit in a copy" : "Fork" })) return null;
      const id = await invoke<string>("fork_before", { ...sessionDestination(snap), prompt, occurrence, matches });
      if (sameSessionWorker(snapshot.value, snap)) await engine.resume(id, root);
      else showToast("Fork created in the original project");
      return id;
    } catch (e) {
      showToast(String(e));
      return null;
    }
  },
  /** Ask where to save, inside the project folder, and export the session on screen as Markdown
   * or as a standalone HTML page. */
  async exportSession(snap: OpenSnapshot, title: string, format: "markdown" | "html" = "markdown") {
    if (!sameSessionWorker(snapshot.value, snap)) return showToast("The chat changed. Nothing was exported.");
    const root = snap.workspace.root;
    const destination = sessionDestination(snap);
    const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 60) || "session";
    const html = format === "html";
    try {
      const path = await saveDialog({
        title: `Export chat as ${html ? "HTML" : "Markdown"}`,
        defaultPath: `${root}/${slug}.${html ? "html" : "md"}`,
        filters: [html ? { name: "HTML", extensions: ["html"] } : { name: "Markdown", extensions: ["md"] }],
      });
      if (!path) return;
      if (!sameSessionWorker(snapshot.value, snap)) return showToast("The chat changed. Nothing was exported.");
      await call("export_session", { ...destination, path });
    } catch (error) {
      showToast(`Could not open the save dialog: ${error}`);
    }
  },
  /** Confirm before undoing, then undo. Resolves to the engine's reply, or `null` when nothing was
   * undone or the engine's answer is already shown by the model's Undo toast. Refusals before the
   * request are the only toast here. `regenerate` words the confirmation for undoing so the same
   * prompt can be sent again. */
  async undoTurn(snap: OpenSnapshot, edit?: { missingImages: number; stillCurrent: () => boolean; regenerate?: boolean; model?: RetryModel }): Promise<UndoReply | null> {
    const prompt = lastPrompt(snap);
    const stillCurrent = () => {
      const current = snapshot.value;
      return sameSessionWorker(current, snap) && !current.turnRunning && !!prompt && lastPrompt(current) === prompt;
    };
    if (!stillCurrent()) return null;
    const destination = sessionDestination(snap);
    const regenerate = !!edit?.regenerate;
    const preview = await undoPreview(snap, 1);
    if (!stillCurrent()) return null;
    if (preview?.blocked) {
      showToast(`This turn can’t be undone: ${preview.blocked}`);
      return null;
    }
    const confirmed = await ask(
      (regenerate
        ? 'Dial restores the files the last turn changed, removes its answer, and sends the same prompt again' + (edit?.model ? ` with ${edit.model.label}. The chat keeps its own model.` : '.')
        : 'Dial restores the files the last turn changed and removes that prompt and its answer from the chat.') +
        (preview ? `\n\n${undoPreviewText(preview)}` : '') +
        (edit?.missingImages ? `\n\nOnly the prompt text can be restored. You’ll need to attach ${edit.missingImages === 1 ? 'the image' : `all ${edit.missingImages} images`} again. Cancel to keep the original turn.` : ''),
      {
        title: regenerate ? 'Regenerate the last answer?' : edit ? 'Edit the last prompt?' : 'Undo the last turn?',
        kind: 'warning',
        okLabel: regenerate ? 'Regenerate' : edit ? (edit.missingImages ? 'Edit text only' : 'Edit prompt') : 'Undo',
        cancelLabel: 'Cancel',
      },
    ).catch(() => false);
    if (!confirmed) return null;
    if (edit?.model && !await edit.model.prepare()) return null;
    if (!stillCurrent()) {
      showToast('The turn changed. Nothing was undone.');
      return null;
    }
    if (edit && !edit.stillCurrent()) return null;
    const reply = await invoke<UndoReply | null>('undo_turn', destination).catch((error) => {
      showToast(String(error));
      return null;
    });
    return reply;
  },
  /** Add guidance to the running turn; Dial reads it at its next step. */
  steer: (text: string, { workspaceRoot, sessionId, engineId, typeId }: PromptScope) =>
    call("steer", { workspaceRoot, expectSession: { sessionId, engineId }, typeId, text }),
  /** Send the last prompt again after its turn failed. */
  retryTurn: (snap: OpenSnapshot) => call("retry_turn", {
    ...sessionDestination(snap), identityId: activeIdentityId(snap.workspace.root, snap.sessionId), uiFocus: currentUiFocus(),
  }),
  /** Summarize the conversation so far to free context. */
  compact: (snap: OpenSnapshot) => call("compact_session", sessionDestination(snap)),
  compactWithOptions: (snap: OpenSnapshot, method?: string, instructions?: string) =>
    invoke<{ compacted?: boolean; context_reset?: boolean; outcome?: unknown }>("compact_session", { ...sessionDestination(snap), method, instructions }),
  /** Start voice mode, or talk again while it waits. */
  voiceStart: () => {
    const snap = snapshot.value;
    if (!snap?.workspace) return;
    const open = { ...snap, workspace: snap.workspace };
    return snap.voice.phase === 'off'
      ? checkVoiceSetup(open, 'microphone', () => setVoiceImages(open, false))
      : setVoiceImages(open, false);
  },
  voiceImages: (snap: OpenSnapshot) => setVoiceImages(snap, true),
  voiceTap: (intent?: { microphone: boolean } | { stopPlayback: true } | { heldToken: string }) =>
    call("voice_tap", { identityId: activeIdentityId(), uiFocus: currentUiFocus(), ...intent }),
  voiceCancel: () => call("voice_cancel"),
  voiceMute: (snap: OpenSnapshot, muted: boolean) => {
    const change = () => call('voice_mute', { ...sessionDestination(snap), muted });
    return muted ? change() : checkVoiceSetup(snap, 'speaker', change);
  },
  voiceStop: () => call("voice_stop"),
  capturePaused: () => invoke<boolean>("capture_paused"),
  setCapturePaused: (paused: boolean) => invoke<void>("set_capture_paused", { paused }),
  /** Read a reply aloud; with no text, stop reading. */
  readAloud: (text: string | null) => {
    const snap = snapshot.value;
    const read = () => call('read_aloud', { text });
    return text && snap?.workspace ? checkVoiceSetup({ ...snap, workspace: snap.workspace }, 'speaker', read) : read();
  },
  refreshSessions: () => call("refresh_sessions"),
  refreshModels: (snap?: OpenSnapshot) => call("discover_models", { force: true, ...(snap && sessionDestination(snap)) }),
  discoverModels: () => call("discover_models"),
  /** `thinking` also sets that model's level. While a turn runs, both wait for it to end. */
  setModel: (snap: OpenSnapshot, provider: string, modelId: string, inventory = false, thinking?: string | null) =>
    call("set_model", { ...sessionDestination(snap), provider, modelId, inventory, ...(thinking ? { thinking } : {}) }, true),
  /** `default` restores the model's own level. */
  setThinking: (snap: OpenSnapshot, level: string) => call("set_thinking", { ...sessionDestination(snap), level }, true),
  setApproval: (snap: OpenSnapshot, mode: ApprovalMode) => call("set_approval", { ...sessionDestination(snap), mode }),
  reconnect: () => call("reconnect"),
  /** Reconnect without a toast; resolves to `null`, or why the app refused (work still protected). */
  reconnectQuietly: () => invoke("reconnect").then(() => null, (error) => String(error)),
  /** The question is on screen; the engine starts its answer timeout. */
  questionPresented: (snap: OpenSnapshot, questionId: string) => call("question_presented", { ...sessionDestination(snap), questionId }),
  answerQuestion: (snap: OpenSnapshot, questionId: string, answers: Answer[]) =>
    call("answer_question", { ...sessionDestination(snap), questionId, reply: "answers", answers }),
  skipQuestion: (snap: OpenSnapshot, questionId: string) => call("answer_question", { ...sessionDestination(snap), questionId, reply: "cancel", answers: [] }),
};

export const folders = {
  // Always an array: a null reply (a backend not ready yet, or a mock) must not crash the menus.
  recent: () => invoke<Workspace[] | null>("recent_workspaces").then((list) => list ?? []).catch(() => [] as Workspace[]),
  /** Drop a folder from the recent projects list; the folder itself stays on disk. */
  async forget(path: string) {
    try {
      if (!(await invoke<boolean>("forget_workspace", { path }))) showToast("That project was already gone from the list");
      return true;
    } catch (error) {
      showToast(`Could not remove the project from the list: ${error}`);
      return false;
    }
  },
  /** Switch projects in this window without stopping the previous project's sessions. */
  open: (path: string) => call("open_workspace", { path }),
  /** Make the sample project in the home folder, or find the earlier one, and open it. */
  async sample() {
    try {
      await folders.open(await invoke<string>("create_sample_project"));
    } catch (error) {
      showToast(`Could not create the sample project: ${error}`);
    }
  },
  /** Ask for a folder with the system dialog and open it. */
  async choose(newWindow = false) {
    try {
      const path = await openDialog({ directory: true, multiple: false, title: "Open a project folder" });
      if (typeof path === "string") {
        if (newWindow) await folders.openInWindow(path); else await folders.open(path);
      }
    } catch (error) {
      showToast(`Could not open the folder picker: ${error}`);
    }
  },
  /** Ask for a folder with the system dialog without opening it; `null` when cancelled. */
  async pick(title: string): Promise<string | null> {
    try {
      const path = await openDialog({ directory: true, multiple: false, title });
      return typeof path === "string" ? path : null;
    } catch (error) {
      showToast(`Could not open the folder picker: ${error}`);
      return null;
    }
  },
  /** Open `path` in another Dial window, leaving this one as it is. */
  openInWindow: (path: string) => call("project_window", { path }),
};

/** A checked image file and its thumbnail. */
export interface ImageFile {
  path: string;
  name: string;
  url: string;
}

export const files = {
  /** Check the image at `path` and read its thumbnail; throws a readable message. */
  readImage: (path: string) => invoke<ImageFile>("read_image", { path }),
  validateAttachment: (path: string) => invoke<void>("validate_attachment", { path }),
  readClipboardImage: () => isTauri() ? invoke<string | null>("read_clipboard_image") : Promise.resolve(null),
  readClipboardFilePaths: () => isTauri() ? invoke<string[]>('read_clipboard_file_paths') : Promise.resolve([]),
  readTranscriptImage: (workspaceRoot: string, path: string) =>
    invoke<ImageFile>("read_transcript_image", { workspaceRoot, path }),
  readTranscriptVideo: (workspaceRoot: string, path: string) =>
    invoke<string>("read_transcript_video", { workspaceRoot, path }),
  openTranscriptVideo: (workspaceRoot: string, path: string) =>
    invoke<void>("open_transcript_video", { workspaceRoot, path }).catch((error) => showToast(String(error))),
  async saveTranscriptVideo(workspaceRoot: string, path: string) {
    try {
      if (await invoke<boolean>("save_transcript_video", { workspaceRoot, path })) showToast("Video saved");
    } catch (error) { showToast(String(error)); }
  },
  /** Open a project image in the system's default viewer (Preview on a Mac). */
  openTranscriptImage: (workspaceRoot: string, path: string) =>
    invoke<void>("open_transcript_image", { workspaceRoot, path }).catch((error) => showToast(String(error))),
  /** Open an absolute local file or folder (including outside the project) in its default app. */
  openExternalFile: (path: string, line?: number) =>
    invoke<void>("open_external_file", { path, line }).catch((error) => showToast(String(error))),
  /** Show the file in the system file manager (Finder, Explorer). */
  reveal: (path: string) => revealItemInDir(path).catch((error) => showToast(`Could not show the file: ${error}`)),
  /** Ask for files with the system dialog; empty when cancelled. */
  async chooseFiles(): Promise<string[]> {
    const picked = await openDialog({ multiple: true, title: 'Attach files' });
    return Array.isArray(picked) ? picked : picked ? [picked] : [];
  },
  /** Ask for one program with the system dialog; `null` when cancelled. */
  async chooseExecutable(name: string): Promise<string | null> {
    const picked = await openDialog({ multiple: false, title: `Choose the ${name} executable` });
    return typeof picked === "string" ? picked : null;
  },
  /** Ask for one background image with the system dialog; `null` when cancelled. */
  async chooseBackground(): Promise<string | null> {
    const picked = await openDialog({
      multiple: false,
      title: "Choose a background image",
      filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "gif", "webp"] }],
    });
    return typeof picked === "string" ? picked : null;
  },
  /** Ask where to save an image (Downloads by default) and write its base64 bytes there. */
  async saveImage(fileName: string, extensions: string[], data: string) {
    try {
      const folder = await downloadDir().catch(() => "");
      const path = await saveDialog({
        title: "Save image",
        defaultPath: folder ? `${folder.replace(/\/+$/, "")}/${fileName}` : fileName,
        filters: [{ name: "Image", extensions }],
      });
      if (!path) return;
      await invoke("save_image", { path, data });
      showToast("Image saved");
    } catch (error) {
      showToast(`Could not save the image: ${error}`);
    }
  },
};

/** Open a web link in the system browser instead of navigating the app window. */
export function openExternal(url: string) {
  openUrl(url).catch((error) => showToast(`Could not open the link: ${error}`));
}

export const settings = {
  /** Request a refresh; the result renders through the snapshot, never through the command reply. */
  load(snap: OpenSnapshot) {
    return call("refresh_settings", sessionDestination(snap));
  },
  /** Await this read and a snapshot carrying its saved values (or a later read). */
  async refresh(snap: OpenSnapshot, timeout = 5000): Promise<boolean> {
    const matches = () => sameSessionWorker(snapshot.value, snap) && snapshot.value.connection.state === "live" && !snapshot.value.historyLoading;
    if (!matches()) return false;
    return new Promise(resolve => {
      let revision: number | undefined;
      const finish = (ok: boolean) => { stop(); clearTimeout(timer); resolve(ok); };
      const check = () => {
        if (!matches()) finish(false);
        else if (revision !== undefined && (settingsPage.value?.savedRevision ?? 0) >= revision) finish(true);
      };
      const stop = watch(snapshot, check, { flush: "sync" });
      const timer = setTimeout(() => finish(false), timeout);
      void invoke<number>("refresh_settings", sessionDestination(snap)).then(value => {
        if (!Number.isSafeInteger(value) || value <= 0) return finish(false);
        revision = value;
        check();
      }, () => finish(false));
    });
  },
};

const queuedRestarts = reactive(new Map<string, { cancel: () => void; result: Promise<boolean> }>());
export const restartQueued = (snap?: Snapshot | null) => !!snap?.workspace &&
  queuedRestarts.has(settingOwner({ ...snap, workspace: snap.workspace }));

/** A second button press cancels; automatic callers share the pending reconnect. */
export async function restartWhenIdle(snap: OpenSnapshot, pending: 'toggle' | 'join' = 'toggle'): Promise<boolean> {
  const owner = settingOwner(snap);
  const queued = queuedRestarts.get(owner);
  if (queued) {
    if (pending === 'toggle') queued.cancel();
    return queued.result;
  }
  if (!snap.turnRunning) return restartForSettings(snap);
  let trying = false;
  let cancel!: () => void;
  const result = new Promise<boolean>(resolve => {
    const stop = watch(snapshot, async now => {
      if (trying || !now || now.workspace?.root !== snap.workspace.root || now.sessionId !== snap.sessionId) return;
      if (!sameSessionWorker(now, snap)) return finish(false);
      if (now.connection.state !== 'live') return finish(false);
      if (now.turnRunning || !now.canSend) return;
      trying = true;
      try {
        await invoke('reconnect', sessionDestination(snap));
        restartDone(settingOwner(snap));
        finish(true);
      } catch (error) {
        trying = false;
        // Another turn, such as a queued message, started first. Keep waiting for that one.
        if (sameSessionWorker(snapshot.value, snap) && snapshot.value.turnRunning) return;
        showToast(String(error));
        finish(false);
      }
    });
    function finish(done: boolean) {
      stop();
      queuedRestarts.delete(owner);
      resolve(done);
    }
    cancel = () => { if (!trying) finish(false); };
  });
  queuedRestarts.set(owner, { cancel, result });
  return result;
}

export async function restartForSettings(snap: OpenSnapshot) {
  const restarted = await call("reconnect", sessionDestination(snap));
  if (restarted) restartDone(settingOwner(snap));
  return restarted;
}

export const desktopVoiceSetup = useVoiceSetup();
const voiceReadiness = createVoiceReadiness();
export const piperJob = shallowRef<{ root: string; choice: string; progress: VoiceProgress; error?: string }>();
export const piperSetupBusy = computed(() => !!piperJob.value && !piperJob.value.error);
export const piperSetupRevision = ref(0);
let piperSetupOffer: number | undefined;

const piperProgress = new Map<string, string>([
  ['Piper needs a voice.', 'Downloading and verifying the Piper voice…'],
  ['Piper is not installed.', 'Installing and testing Piper…'],
  ['Piper needs a program and voice.', 'Installing Piper and downloading its voice…'],
]);
export function piperSetupProgress(problem?: string, choice?: string) {
  if (isPiperModelChoice(choice)) {
    problem = problem === 'Piper is not installed.' || problem === 'Piper needs a program and voice.'
      ? 'Piper needs a program and voice.' : 'Piper needs a voice.';
  }
  return piperProgress.get(problem ?? '') ?? 'Setting up Piper…';
}

export function requestDesktopVoiceSetup(snap: OpenSnapshot, kind: VoiceTarget | 'wake', choice?: string, reportProgress?: (event: VoiceProgress) => void) {
  return voiceReadiness.request(snap.workspace.root, kind, choice, () => runVoiceSetup(snap, kind, choice, reportProgress));
}

async function runVoiceSetup(snap: OpenSnapshot, kind: VoiceTarget | 'wake', choice?: string, reportProgress?: (event: VoiceProgress) => void) {
  const installingPiper = kind === 'speaker' && choice && (choice === 'piper' || isPiperModelChoice(choice));
  let progress = reportProgress;
  if (installingPiper) {
    if (piperSetupBusy.value) throw new Error('Piper setup is already running.');
    const job = { root: snap.workspace.root, choice, progress: null };
    piperJob.value = job;
    progress = value => {
      piperJob.value = { ...job, progress: value };
      reportProgress?.(value);
    };
    if (piperSetupOffer !== undefined) dismissToast(piperSetupOffer);
    piperSetupOffer = undefined;
  }
  try {
    const report = await withProgress<VoiceSetupReport, VoiceProgress>('voice_setup', { ...sessionDestination(snap), kind, choice }, progress);
    if (installingPiper && !report.ready) throw new Error(report.setupBlocker || report.problem || 'Piper is not ready yet.');
    if (installingPiper && report.ready && sameSessionWorker(snapshot.value, snap)) {
      const outcome = await applySettingsChange({ ...snap, turnRunning: snapshot.value.turnRunning });
      showToast(`Piper voice is ready.${settingsApplyNote(outcome)}`);
    }
    return report;
  } catch (cause) {
    if (installingPiper && piperJob.value) {
      piperJob.value = { ...piperJob.value, error: String(cause) || 'Piper setup failed.' };
    }
    throw cause;
  } finally {
    if (installingPiper) {
      if (!piperJob.value?.error) piperJob.value = undefined;
      // Even a failed settings write may have published a verified model.
      piperSetupRevision.value++;
    }
  }
}

async function offerPiperSetup(open: OpenSnapshot, problem: string) {
  let report: VoiceSetupReport;
  try {
    report = await requestDesktopVoiceSetup(open, 'speaker');
  } catch {
    if (sameSessionWorker(snapshot.value, open) && !piperSetupBusy.value) showToast(problem);
    return;
  }
  if (!sameSessionWorker(snapshot.value, open) || piperSetupBusy.value || report.ready) return;
  if (piperSetupOffer !== undefined) dismissToast(piperSetupOffer);
  piperSetupOffer = undefined;
  const currentProblem = report.problem ?? problem;
  if (report.options.some(option => isPiperModelChoice(option.id))) {
    piperSetupOffer = showToast(currentProblem, { action: { label: 'Choose a Piper voice', run: () => {
      if (!sameSessionWorker(snapshot.value, open)) return;
      ui.settingsTab = 'voice';
      ui.settingsOpen = true;
    } } });
    return;
  }
  const choice = report.options.find(option => option.id === 'piper');
  if (!choice || report.problem !== 'Piper is not installed.' || report.setupBlocker) {
    showToast([currentProblem, report.setupBlocker].filter(Boolean).join(' '));
    return;
  }
  piperSetupOffer = showToast(currentProblem, { action: { label: choice.label, run: () => {
    if (!sameSessionWorker(snapshot.value, open) || piperSetupBusy.value) return;
    // Keep progress visible through the engine's setup timeout, not the default six seconds.
    const progress = showToast(piperSetupProgress(currentProblem), { ms: 16 * 60_000 });
    void requestDesktopVoiceSetup(open, 'speaker', 'piper').then(result => {
      if (!result.ready) showToast(result.setupBlocker || result.problem || 'Piper is not ready yet. Try setting it up again.');
    }, error => showToast(`Could not set up Piper: ${error}`)).finally(() => dismissToast(progress));
  } } });
}

function voiceToast(message: string) {
  const snap = snapshot.value;
  const problem = message.startsWith('Voice: ') ? message.slice('Voice: '.length) : '';
  if (problem) voiceReadiness.invalidate();
  if (!piperProgress.has(problem) || !snap?.workspace) {
    showToast(message);
    return;
  }
  if (!piperSetupBusy.value) void offerPiperSetup({ ...snap, workspace: snap.workspace }, problem);
}
function checkVoiceSetup(snap: OpenSnapshot, kind: VoiceTarget, resume: () => unknown) {
  return desktopVoiceSetup.check(kind, (kind, choice, progress) => requestDesktopVoiceSetup(snap, kind, choice, progress), async () => {
    if (!sameSessionWorker(snapshot.value, snap)) return;
    try {
      if (await resume() === false) voiceReadiness.invalidate();
    } catch (error) {
      voiceReadiness.invalidate();
      throw error;
    }
  });
}
watch(() => [snapshot.value?.workspace?.root, snapshot.value?.sessionId, snapshot.value?.engineId].join('\0'), desktopVoiceSetup.clear);
watch(() => settingsPage.value?.savedRevision, voiceReadiness.invalidate);

// IndexedDB stores the input; the journal makes its ID discoverable after restart.
function saveStartupSession(snap: Snapshot) {
  if (!snap.workspace || !snap.sessionId || snap.connection.state !== 'live' || snap.turnRunning ||
      snap.sessions.some(s => s.id === snap.sessionId && !s.empty)) return true;
  return call('engine_call', {
    workspaceRoot: snap.workspace.root, method: 'save_session', params: { session_id: snap.sessionId },
    expectSession: { sessionId: snap.sessionId, engineId: snap.engineId },
  });
}
watch(() => {
  const snap = snapshot.value;
  if (!snap?.workspace || !snap.sessionId || snap.connection.state !== 'live' || snap.historyLoading ||
      (snap.startupDraftKey && !snap.startupDraftKey.startsWith('startup:') && snap.startupDraftKey !== snap.sessionId)) return;
  if (hasDraft(snap.workspace.root, snap.sessionId)) return JSON.stringify([snap.workspace.root, snap.engineId, snap.sessionId]);
}, key => { if (key && snapshot.value) void saveStartupSession(snapshot.value); });

export function repairDesktopMicrophone() {
  const snap = snapshot.value;
  if (!snap?.workspace) return;
  voiceReadiness.invalidate();
  return checkVoiceSetup({ ...snap, workspace: snap.workspace }, 'microphone', () => engine.voiceTap({ microphone: true }));
}

let voiceImagesSent: Promise<unknown> = Promise.resolve();
function setVoiceImages(snap: OpenSnapshot, updateOnly: boolean) {
  const draft = draftFor(snap);
  const images = [...draft.attachments];
  const args = { ...sessionDestination(snap), updateOnly, identityId: activeIdentityId(), uiFocus: currentUiFocus() };
  const send = () => {
    try {
      return call('voice_start', { ...args, images: voiceImagePayload(images) });
    } catch (error) {
      showToast(String(error));
      return false;
    }
  };
  voiceImagesSent = voiceImagesSent.then(send, send);
  return voiceImagesSent;
}

/** What undoing `turns` turns would change, or `null` when the engine cannot say (it predates the
 * method, or did not answer soon): the confirmation then stays general instead of blocking undo. */
export async function undoPreview(snap: OpenSnapshot, turns: number): Promise<UndoPreview | null> {
  const reply = invoke<UndoPreview | null>('engine_call', { ...sessionDestination(snap), method: 'undo_preview', params: { turns } }).catch(() => null);
  const late = new Promise<null>((resolve) => setTimeout(() => resolve(null), 2000));
  const preview = await Promise.race([reply, late]);
  return typeof preview?.messages === 'number' ? preview : null;
}

function sessionDestination(snap: OpenSnapshot) {
  return { workspaceRoot: snap.workspace.root, expectSession: { sessionId: snap.sessionId, engineId: snap.engineId } };
}

type SettingWrite = { action: "set"; key: string; value: unknown; linked?: Record<string, unknown> }
  | { action: "reset"; key: string };

function writeSettingRow(snap: OpenSnapshot, s: Setting, scope: SettingScope, write: SettingWrite) {
  const destination = sessionDestination(snap);
  return trackSettingChange({ ...s, owner: settingOwner(snap), scope },
    async () => {
      const reply = await invoke("write_setting", { ...destination, scope, write });
      if (s.key.startsWith('voice.')) voiceReadiness.invalidate();
      return reply;
    }, showToast, write.action === "set" ? "save" : "reset",
    write.action === 'set' && !write.linked ? write.value : undefined);
}

export async function saveSettingRow(snap: OpenSnapshot, s: Setting, value: unknown, scope: SettingScope, linked?: Record<string, unknown>) {
  const write: SettingWrite = { action: 'set', key: s.key, value, linked };
  if (s.key.startsWith('replay.') || linked) {
    if (!await confirmReplayWrite({ ...linked, [s.key]: value }, scope, ask)) return false;
  }
  return writeSettingRow(snap, s, scope, write);
}

export function resetSettingRow(snap: OpenSnapshot, s: Setting, scope: SettingScope) {
  return writeSettingRow(snap, s, scope, { action: "reset", key: s.key });
}

export async function restoreSettingChange(snap: OpenSnapshot, change: SettingChange) {
  const { delta, scope, key } = change;
  const owner = settingOwner(snap);
  if (!delta || owner !== change.owner) return false;
  const prompt = delta.inherited ? 'Remove this project override and use the global value again?'
    : `Restore ${change.label} from ${delta.after} to ${delta.before} for ${scope === 'project' ? 'this project' : 'every project'}?`;
  if (!await ask(prompt, { title: `Undo ${change.label}?`, okLabel: 'Undo change' })) return false;
  const refreshed = await settings.refresh(snap);
  const row = settingsPage.value?.settings.find(s => s.key === key);
  if (!refreshed || !row || !canRestore(change, owner, row)) {
    showToast('Could not verify the saved value. Review settings before trying again.');
    return false;
  }
  return delta.inherited ? resetSettingRow(snap, row, scope) : saveSettingRow(snap, row, delta.before, scope);
}

/** How the engine binary was chosen (`launcher::EngineOrigin`). */
export type EngineOrigin = "flag" | "env" | "choice" | "desktop" | "path" | "fallback" | "bundled" | "missing";
/** Which engine Desktop runs and what went wrong while starting (`launcher::Startup`). */
export interface StartupReport {
  engine: string | null;
  origin: EngineOrigin | null;
  warnings: string[];
}
/** The engine picked in Settings › Updates (`launcher::EngineChoice`); `null` is the usual order. */
export type EngineChoice = { kind: "custom"; path: string } | { kind: "path" } | { kind: "desktop" };
export const diagnosticsApi = {
  startup: () => invoke<StartupReport>("startup_diagnostics"),
  /** The saved choice, and `flag`/`env` when `--dial` or `DIAL_BIN` outranks it. */
  engineChoice: () => invoke<{ choice: EngineChoice | null; overriddenBy: EngineOrigin | null }>("engine_choice_get"),
  /** Save (and, unless outranked, use from the next engine on) a choice; rejects a binary that does not run. */
  setEngineChoice: (choice: EngineChoice | null) => invoke<StartupReport>("engine_choice_set", { choice }),
  /** `path --version`: the version line, or a readable failure. */
  validateEngine: (path: string) => invoke<string>("engine_validate", { path }),
};
/** One optional capability from `dial doctor --all` (`engine_cli::Capability`). */
/** `supported` is false when this computer can never run it; older engines leave it out. */
export interface Capability { id: string; name: string; installed: boolean; status?: string; supported?: boolean; path: string | null; setupBlocker?: string | null; takesExecutable?: boolean; chosenExecutable?: string | null }
export interface DoctorReport { capabilities: Capability[]; notes: string[]; debuggers?: ProjectDebugger[] }
/** One language in the open project, and the one next step when it has no debugger (`engine_cli::ProjectDebugger`). */
export interface ProjectDebugger { adapter: string; fileTypes: string[]; installed: boolean; setupId?: string | null; fix: string }
/** One stored sign-in of an OAuth provider (`engine_cli::Account`). */
export interface StoredAccount { key: string; detail: string; active: boolean }
/** Whether `dial` in a terminal runs Desktop's engine (`engine_cli::CliLink`). `shell` is the
 *  profile line that puts the link's folder on PATH, where Desktop can add it. */
export interface CliLink { engine: string; link: string; linked: boolean; managed: boolean; onPath: boolean; other: string | null; blocked: boolean; shell: { profile: string; line: string; present: boolean } | null }
/** Engine features reached through `dial` subcommands; none needs an open project. */
export const setupApi = {
  doctor: () => invoke<DoctorReport>("doctor_report"),
  /** What setting `id` up would run; with `apply`, run it. Returns the command's output. */
  fix: (id: string, apply: boolean, workspaceRoot?: string, report?: (line: string) => void) =>
    withProgress<string>("doctor_fix", { id, apply, workspaceRoot }, report),
  /** Ask a running setup to stop; `false` when nothing with this id is running. */
  cancel: (id: string) => invoke<boolean>("setup_cancel", { id }),
  /** Check an existing local model server and use it in every project; `null` stops using it. */
  useExecutable: (id: string, path: string | null) => invoke<string>("use_executable", { id, path }),
  accounts: (provider: string, action?: "select" | "remove", key?: string) =>
    invoke<StoredAccount[]>("auth_accounts", { provider, action: action ?? null, key: key ?? null }),
  cliLink: () => invoke<CliLink>("cli_link_status"),
  setCliLink: (remove: boolean) => invoke<CliLink>("cli_link_set", { remove }),
  /** Append the PATH line to the login shell's profile; show `shell` to the user first. */
  addCliPath: () => invoke<CliLink>("cli_path_add"),
  /** Read the login shell's PATH and API keys again, for engines started from now on. Names only. */
  reloadShellEnv: () => invoke<{ changed: string[]; stale: string[] }>("shell_env_reload"),
  /** A maintenance report: gc, images, images_purge, ps, ps_stop, ps_kill, ps_logs, ps_restart or rules. */
  report: <T = any>(kind: string, options: { apply?: boolean; target?: string } = {}) =>
    invoke<T>("engine_report", { kind, apply: options.apply ?? false, target: options.target ?? null }),
};
/** Settings export and import files (picked with the system dialogs). */
export const settingsFiles = {
  write: (path: string, text: string) => invoke<void>("settings_file_write", { path, text }),
  read: (path: string) => invoke<string>("settings_file_read", { path }),
  /** Which of these program paths have no file on this computer. */
  missingPrograms: (paths: string[]) => invoke<string[]>("settings_missing_programs", { paths }),
};

interface NotificationDestination { workspaceRoot: string; sessionId: string }

export const notificationApi = {
  setEnabled: (enabled: boolean, interactive: boolean, kinds: { approval: boolean; question: boolean; finished: boolean }) => invoke<void>("set_notifications", { enabled, interactive, ...kinds }),
  resume: (destination: NotificationDestination) => call("resume", { ...destination, waitForClose: true }),
  onOpen: (handler: (destination: NotificationDestination) => void) =>
    listen<NotificationDestination>("notification-open", ({ payload }) => handler(payload)),
};

/** The open project's files, for the Files and Changes panels. Calls throw a readable message. */
export const workspaceFiles = {
  /** Folder `path` relative to the project; `""` is its root. */
  list: (path: string, workspaceRoot: string) => invoke<DirEntry[]>("list_dir", { path, workspaceRoot }),
  read: (path: string, workspaceRoot: string) => invoke<FileView>("read_file", { path, workspaceRoot }),
  /** Uncommitted changes of `path` (relative or absolute inside the project). */
  diff: (path: string, workspaceRoot: string, scope: "all" | "unstaged" | "staged" = "all") =>
    invoke<DiffView>("file_diff", { path, workspaceRoot, scope }),
  search: (query: string, limit = 20) => invoke<string[]>("search_files", { query, limit }),
};

/** The integrated browser (a native webview laid over the Browser panel). Calls throw. */
export const browserApi = {
  /** Show it at `bounds`, creating it on first use; opens `url` when given. */
  show: (bounds: Bounds, url?: string) => invoke<BrowserState>("browser_show", { bounds, url: url ?? null }),
  /** Open `url` in the active tab without showing the browser (it loads out of sight). */
  load: (url: string, blankTab?: number) => invoke<BrowserState>("browser_load", { url, blankTab }),
  tab: (action: 'new' | 'select' | 'close', id?: number) => invoke<BrowserState>('browser_tab', { action, id }),
  bounds: (bounds: Bounds) => invoke<void>("browser_bounds", { bounds }),
  hide: () => invoke<void>("browser_hide"),
  /** Open an address or a search; resolves to the URL opened. */
  navigate: (url: string) => invoke<string>("browser_navigate", { url }),
  go: (action: "back" | "forward" | "reload" | "stop") => invoke<void>("browser_go", { action }),
  /** The page's address, title, selection, text and logged errors. */
  inspect: () => invoke<PageInfo>("browser_inspect"),
  state: () => invoke<BrowserState>("browser_state"),
  onState: (handler: (state: BrowserState) => void) => listen<BrowserState>("browser", (e) => handler(e.payload)),
  /** What the agent does with the browser (through its MCP tools). */
  onAgent: (handler: (event: AgentBrowserEvent) => void) =>
    listen<AgentBrowserEvent>("agent-browser", (e) => handler(e.payload)),
};

/** The agent's browser tools ask the panel to open a page or show itself, or report a step. */
export type AgentBrowserEvent =
  | { kind: "open"; url: string }
  | { kind: "show" }
  | { kind: "activity"; busy: boolean; text?: string };

export interface ProviderAccount { provider: string; name: string; signed_in: boolean }
export type { KeyProvider } from './providerKeys';
export type { SearchKey } from './webSearch';
export type ProviderEvent =
  | { event: "auth_url"; provider: string; url: string; instructions: string | null }
  | { event: "auth_progress"; provider: string; message: string }
  | { event: "auth_prompt"; provider: string; prompt_id: string; message: string; placeholder?: string; allow_empty: boolean; secret: boolean }
  | { event: "failed"; message: string };
export type SetupToolsEvent = { event: "extension_progress"; phase: string } | { event: "failed"; message: string };
export type EndpointMethod = "get_settings" | "set_setting" | "reset_setting" | "list_models";
const setupCall = <T>(id: number, method: string, params = {}) => invoke<T>("provider_setup_call", { id, method, params });
export const providerApi = {
  /** `workspaceRoot` null: no project is open, so sign-in runs in the home folder. */
  open: (workspaceRoot: string | null, handler: (event: ProviderEvent) => void) =>
    invoke<number>("provider_setup_open", { workspaceRoot, output: new Channel<ProviderEvent>(handler) }),
  /** `endpoint_keys`: custom endpoints that take a saved key; engines before 0.3.18 omit it.
   *  `search_keys` and `search_order`: web search services and the order Automatic tries them;
   *  older engines omit both. */
  list: (id: number) => setupCall<{ providers: ProviderAccount[]; key_providers?: KeyProvider[]; endpoint_keys?: KeyProvider[]; search_keys?: import('./webSearch').SearchKey[]; search_order?: string[] }>(id, "auth_providers"),
  login: (id: number, provider: string) => setupCall(id, "login", { provider }),
  /** Sign in to a remote MCP server; its events carry the provider `mcp:<server>`. */
  mcpLogin: (id: number, server: string) => setupCall<{ server: string; message: string }>(id, "mcp_login", { server }),
  answer: (id: number, prompt_id: string, code: string) => setupCall(id, "auth_code", { prompt_id, code }),
  cancel: (id: number, provider: string) => setupCall(id, "auth_cancel", { provider }),
  logout: (id: number, provider: string) => setupCall(id, "logout", { provider }),
  removeKey: (id: number, provider: string) => setupCall(id, "remove_api_key", { provider, confirm: true }),
  /** Without a project: read, change or test the user's own endpoints. Older engines refuse. */
  endpoint: <T>(id: number, method: EndpointMethod, params: Record<string, unknown>) => setupCall<T>(id, method, params),
  /** Connectors, skills and the default model without a project; use `toolsCall` in `setupTools.ts`. */
  openTools: (handler: (event: SetupToolsEvent) => void) =>
    invoke<number>("provider_setup_open", { workspaceRoot: null, tools: true, output: new Channel<SetupToolsEvent>(handler) }),
  tools: <T>(id: number, method: string, params: Record<string, unknown>) => setupCall<T>(id, method, params),
  close: (id: number) => invoke<void>("provider_setup_close", { id }),
};

/** Shells for the Terminal panel, running in the project folder. Calls throw. */
export type TerminalTask = { kind: "slash"; command: string } | { kind: "scheduler"; once?: boolean } | { kind: "attach"; session: string } | { kind: "prepareGguf"; source: string; output: string };
/** The Dial Chrome extension (`dial browser-relay`). Calls throw a readable message. */
export const browserExtensionApi = {
  status: (port: number) => invoke<{ connected: boolean; message: string }>("browser_extension_status", { port }),
  /** Writes the extension files; returns the folder to load in Chrome. */
  install: (port: number) => invoke<string>("browser_extension_install", { port }),
};
/** Session and collaboration tools that run the engine's own commands (`src-tauri/src/engine_cli.rs`). Calls throw a readable message. */
export const sessionToolsApi = {
  /** `dial share`: an encrypted link to the session's active branch, or a secret gist through `gh`. */
  share: (workspaceRoot: string, sessionId: string, gist: boolean) =>
    invoke<{ url: string; notes: string[] }>("share_session", { workspaceRoot, sessionId, gist }),
  /** The collaboration relay Desktop runs: its address while running, else `null`. */
  relay: (action: "status" | "start" | "stop", bind?: string) => invoke<{ bind: string | null }>("relay", { action, bind }),
  /** Reload the open conversation after a move through its tree. */
  reload: (workspaceRoot: string, sessionId: string | null) => invoke<void>("reload_session", { workspaceRoot, sessionId }),
};

export const terminalApi = {
  open: (workspaceRoot: string, cols: number, rows: number, task: TerminalTask | undefined, onEvent: (event: TerminalEvent) => void, persistent = false) =>
    invoke<number>("terminal_open", { workspaceRoot, cols, rows, task, persistent, output: new Channel<TerminalEvent>(onEvent) }),
  write: (id: number, data: string) => invoke<void>("terminal_write", { id, data }),
  resize: (id: number, cols: number, rows: number) => invoke<void>("terminal_resize", { id, cols, rows }),
  close: (id: number, detach = false) => invoke<void>("terminal_close", { id, detach }),
};

/**
 * Keeping Dial current (`src-tauri/src/updates.rs`). The engine updates itself through `dial
 * update`; the app through its signed updater. Calls throw a readable message.
 */
export const updatesApi = {
  /** Whether this build checks for app updates (release builds with the update key only). */
  appEnabled: () => invoke<boolean>("app_updates_enabled"),
  appVersion: () => getVersion(),
  /** The newer signed app release, or `null` when this one is current. */
  checkApp: (): Promise<Update | null> => checkAppUpdate(),
  tryReserveRestart: (confirmed: number[]) => invoke<import("./appInstaller").RestartDecision>("app_try_reserve_restart", { confirmed }),
  releaseRestart: () => invoke<void>("app_release_restart"),
  confirmTerminals: (count: number) => ask(`Updating will close ${count} open terminal session${count === 1 ? "" : "s"} and stop any running commands or scheduler tasks in them. Keep working to review or close them yourself.`, {
    title: "Close terminals and restart Dial Desktop?", okLabel: "Close terminals and restart", cancelLabel: "Keep working", kind: "warning",
  }),
  /** Download and verify now; install only once no turns are running. */
  downloadApp: (update: Update, progress: (event: DownloadEvent) => void) => update.download(progress),
  installApp: (update: Update) => update.install(),
  restartApp: relaunch,
  checkEngine: () => invoke<EngineUpdateView>("engine_update_check"),
  /** Run `dial update`; resolves to its output. */
  updateEngine: (report: (line: string) => void) => withProgress<string>("engine_update", {}, report),
  /** Install and select a separate signed release; existing connections stay intact. */
  installEngine: (report: (line: string) => void) => withProgress<string>("engine_install", {}, report),
};

export interface FeedbackSubmission {
  campaign: string;
  sentiment?: string;
  focusAreas: string[];
  improve: string;
  workingWell?: string;
  contact?: string;
}

export const feedbackApi = {
  submit: (submission: FeedbackSubmission) => invoke<void>("submit_feedback", { submission }),
};
