// Per-session follow-up prompt queue: prepare next prompts while a turn runs without interrupting it.
import { reactive, ref } from "vue";
import { engine, showToast, snapshot } from './bridge';
import { draftFor, transferDraft, type Draft } from './drafts';
import { draftReady, readyForFollowUp, restoreInput, sameSessionWorker } from './draftInput';
import { QUEUES, localKeys, readLocal, writeLocal } from './localPrompts';
import { canRetry } from "./sessionActions";
import { stopSubmissions, submissionKey, turnShown } from "./submissions";
import type { Attachment, OpenSnapshot } from "./types";
import { focusComposer } from "./ui";
import { typeIdFor } from "./savedTypes";
import { activeIdentityId } from "./identities";

export interface QueuedPrompt {
  id: number;
  text: string;
  attachments: Attachment[];
}

export interface SessionQueue {
  items: QueuedPrompt[];
  /** Set when a turn fails, is aborted, or a send is rejected so queued prompts do not fire blindly. */
  paused: boolean;
  /** Paused only because the user navigated away; clears if they return while the turn still runs. */
  pausedBySwitch: boolean;
  /** The turn finished cleanly and this queue is waiting for `canSend` / local save to settle. */
  pendingDispatch: boolean;
  sending: boolean;
  loading: boolean;
  saving: boolean;
  recovered: boolean;
  /** In-flight abort only; never saved with the journal's queued prompts. */
  stopping?: Promise<boolean>;
}

const queues = new Map<string, SessionQueue>();
const queuedKeys = reactive(new Set<string>());
let queuedIndex: Promise<void> | undefined;
export const queueIndexReady = ref(false);

// The persisted queue belongs to the journal; permission to auto-dispatch belongs to its worker.
const queueWorkers = new WeakMap<SessionQueue, OpenSnapshot['engineId']>();
/** Sidebar badges need only keys, not every saved follow-up's attachment bytes. */
export function hasQueuedFollowUp(root: string, id: string): boolean {
  const key = JSON.stringify([root, id]);
  queuedIndex ??= localKeys(QUEUES).then(keys => {
    for (const k of keys) if (typeof k === 'string') queuedKeys.add(k);
    queueIndexReady.value = true;
  }).catch(() => { /* In-memory queues remain visible even without storage. */ });
  const saved = queuedKeys.has(key);
  const queue = queues.get(key);
  return queue && !queue.loading ? queue.items.length > 0 : saved;
}
let observedKey: string | undefined;
let observedWorker: OpenSnapshot['engineId'];
let observedRunning = false;
let nextId = 0;

function keyOf(snap: Pick<OpenSnapshot, "workspace" | "sessionId">): string {
  return JSON.stringify([snap.workspace.root, snap.sessionId]);
}

async function restore(key: string, queue: SessionQueue) {
  try {
    const saved = await readLocal(QUEUES, key) as { text: string; attachments: Attachment[] }[] | undefined;
    if (!Array.isArray(saved) || !saved.length) return;
    if (saved.some((item) => typeof item?.text !== "string" || !Array.isArray(item.attachments))) {
      throw new Error("Invalid saved queue");
    }
    queue.paused = true;
    queue.recovered = true;
    queuedKeys.add(key);
    queue.items = saved.map(({ text, attachments }) => ({ id: ++nextId, text, attachments }));
  } catch {
    showToast("Could not restore saved follow-ups for this chat.");
  } finally {
    queue.loading = false;
  }
}

async function save(key: string, items: readonly QueuedPrompt[], extra: Record<string, unknown> = {}): Promise<boolean> {
  const saved = items.map(({ text, attachments }) => ({ text, attachments: attachments.map((a) => ({ ...a })) }));
  try {
    await writeLocal(key, { ...extra, [QUEUES]: saved.length ? saved : undefined });
    if (items.length) queuedKeys.add(key); else queuedKeys.delete(key);
    return true;
  } catch {
    showToast("Could not save changes to the follow-up queue.");
    return false;
  }
}

async function changeItems(key: string, queue: SessionQueue, items: QueuedPrompt[], extra?: Record<string, unknown>): Promise<boolean> {
  queue.saving = true;
  try {
    if (!(await save(key, items, extra))) {
      // A failed removal/edit must not auto-send the item the user tried to take back.
      if (queue.items.length) {
        queue.paused = true;
        queue.pausedBySwitch = false;
      }
      return false;
    }
    queue.items = items;
    if (!items.length) {
      queue.paused = false;
      queue.pausedBySwitch = false;
      queue.pendingDispatch = false;
      queue.recovered = false;
    }
    return true;
  } finally {
    queue.saving = false;
    dispatchPending(queue);
  }
}

export function queueFor(snap: Pick<OpenSnapshot, "workspace" | "sessionId">): SessionQueue {
  const key = keyOf(snap);
  let queue = queues.get(key);
  if (!queue) {
    queue = reactive({
      items: [],
      paused: false,
      pausedBySwitch: false,
      pendingDispatch: false,
      sending: false,
      loading: !!snap.sessionId,
      saving: false,
      recovered: false,
    });
    queues.set(key, queue);
    if (snap.sessionId) void restore(key, queue);
  }
  return queue;
}

/** Add a follow-up prompt to this session's queue; returns whether anything was queued. */
export async function enqueuePrompt(snap: OpenSnapshot, text: string, attachments: Attachment[], source?: Draft): Promise<boolean> {
  if (!snap.sessionId || !snap.turnRunning || snap.connection.state !== "live" || !sameSessionWorker(snapshot.value, snap)) return false;
  const trimmed = text.trim();
  if (!trimmed && !attachments.length) return false;
  const queue = queueFor(snap);
  if (queue.loading || queue.saving || queue.sending) return false;
  const key = keyOf(snap);
  if (observedKey === undefined) {
    queueWorkers.set(queue, snap.engineId);
    observedKey = key;
    observedWorker = snap.engineId;
    observedRunning = snap.turnRunning;
  }
  const items = [...queue.items, { id: ++nextId, text: trimmed, attachments: [...attachments] }];
  const saveQueue = (extra?: Record<string, unknown>) => changeItems(key, queue, items, extra);
  return source ? transferDraft(key, source, source, saveQueue) : saveQueue();
}

export async function removeQueued(snap: Pick<OpenSnapshot, "workspace" | "sessionId">, id: number) {
  const key = keyOf(snap);
  const queue = queues.get(key);
  if (!queue || queue.loading || queue.saving || queue.sending) return;
  await changeItems(key, queue, queue.items.filter((item) => item.id !== id));
}

/** Swap a queued prompt with its neighbour: -1 sends it earlier, 1 later. */
export async function moveQueued(snap: Pick<OpenSnapshot, "workspace" | "sessionId">, id: number, step: -1 | 1) {
  const key = keyOf(snap);
  const queue = queues.get(key);
  if (!queue || queue.loading || queue.saving || queue.sending) return;
  const from = queue.items.findIndex((item) => item.id === id);
  const to = from + step;
  if (from < 0 || to < 0 || to >= queue.items.length) return;
  const items = [...queue.items];
  [items[from], items[to]] = [items[to], items[from]];
  await changeItems(key, queue, items);
}

/** Move a queued prompt back into the session's composer draft so the user can edit it. */
export async function editQueued(snap: OpenSnapshot, id: number): Promise<boolean> {
  const key = keyOf(snap);
  const queue = queues.get(key);
  const item = queue?.items.find((entry) => entry.id === id);
  if (!queue || !item || queue.loading || queue.saving || queue.sending) return false;
  const draft = draftFor(snap);
  if (!draftReady(draft)) return false;
  if (draft.text || draft.attachments.length) {
    showToast("Send or clear your current draft before editing a queued prompt");
    return false;
  }
  const remaining = queue.items.filter((entry) => entry.id !== id);
  draft.sending = true;
  try {
    const saved = await transferDraft(key, draft, item, extra => changeItems(key, queue, remaining, extra));
    if (!saved) return false;
    // Preserve input added by another control while the local transaction finished.
    restoreInput(draft, item);
    if (key === observedKey) focusComposer();
    return true;
  } finally {
    draft.sending = false;
  }
}

/** Give one queued prompt to the running turn as guidance; the rest stay queued. Files cannot be sent this way. */
export async function steerQueued(snap: OpenSnapshot, id: number): Promise<boolean> {
  const key = keyOf(snap);
  const queue = queues.get(key);
  const item = queue?.items.find((entry) => entry.id === id);
  const current = snapshot.value;
  if (!queue || !item || !item.text || item.attachments.length || queue.loading || queue.saving || queue.sending || queue.stopping) return false;
  if (!snap.sessionId || !sameSessionWorker(current, snap) || !current.turnRunning || current.connection.state !== "live") return false;
  // Also holds the automatic send if the turn ends while the engine is answering.
  queue.sending = true;
  try {
    const scope = { workspaceRoot: snap.workspace.root, sessionId: snap.sessionId, engineId: snap.engineId, typeId: typeIdFor(snap.sessionId) };
    if (!(await engine.steer(item.text, scope))) return false;
    const remaining = queue.items.filter((entry) => entry.id !== id);
    queue.items = remaining;
    if (!remaining.length) queue.recovered = false;
    if (!(await save(key, remaining))) {
      queue.paused = true;
      queue.pausedBySwitch = false;
      showToast("Check the transcript if a sent follow-up reappears after restarting.");
    }
    return true;
  } finally {
    queue.sending = false;
    dispatchPending(queue);
  }
}

/** Resume automatic sends for this worker only after explicit review. */
export function resumeQueue(snap: OpenSnapshot) {
  const current = snapshot.value;
  const queue = queues.get(keyOf(snap));
  if (!queue?.paused || queue.loading || queue.saving || queue.sending || queue.stopping || !queue.items.length ||
    !sameSessionWorker(current, snap) || current.connection.state !== "live" || current.turnRunning !== snap.turnRunning) return;
  if (!current.turnRunning) {
    void sendQueuedNext(current, true);
    return;
  }
  queue.paused = false;
  queue.pausedBySwitch = false;
  queue.recovered = false;
}

/** Send one prompt without granting permission to drain a paused queue. */
export async function sendQueuedNext(snap: OpenSnapshot, resume = false): Promise<boolean> {
  const key = keyOf(snap);
  const queue = queues.get(key);
  if (!queue || queue.loading || queue.saving || queue.sending || !queue.items.length || !sameSessionWorker(snapshot.value, snap)) return false;
  if (!snap.sessionId || !readyForFollowUp(snapshot.value, snap)) {
    queue.paused = true;
    queue.pendingDispatch = false;
    return false;
  }
  const [item, ...remaining] = queue.items;
  queue.sending = true;
  const recovered = queue.recovered;
  queue.paused = !resume && remaining.length > 0 && (queue.paused || recovered);
  if (resume) queue.recovered = false;
  queue.pausedBySwitch = false;
  queue.pendingDispatch = false;
  // Keep the restart warning on a rejected or unconfirmed send.
  try {
    const scope = { workspaceRoot: snap.workspace.root, sessionId: snap.sessionId, engineId: snap.engineId, typeId: typeIdFor(snap.sessionId), identityId: activeIdentityId(snap.workspace.root, snap.sessionId) };
    const accepted = await engine.send(item.text, item.attachments, scope);
    if (!accepted) {
      queue.recovered = recovered;
      queue.pausedBySwitch = false;
      // No acceptance: leave the persisted copy intact and require manual review before retry.
      queue.paused = true;
      return false;
    }
    if (!remaining.length) queue.recovered = false;
    queue.items = remaining;
    if (!(await save(key, remaining))) {
      queue.paused = true;
      queue.pausedBySwitch = false;
      showToast("Check the transcript if a sent follow-up reappears after restarting.");
    }
    return true;
  } finally {
    queue.sending = false;
    dispatchPending(queue);
  }
}

// Stops pressed after a prompt was sent but before its turn showed as running, per session worker.
const heldStops = new Map<string, { queue: SessionQueue; request: Promise<boolean>; abort: () => void }>();

function workerKey(snap: Pick<OpenSnapshot, "workspace" | "sessionId" | "engineId">): string {
  return submissionKey(snap.workspace.root, snap.sessionId, snap.engineId);
}

/** Hold Stop until the sent prompt's turn shows, then abort it once. If the send settles first,
 * the turn never showed: report whether nothing ran (a prompt stopped before sending). */
function stopOnStart(snap: OpenSnapshot, queue: SessionQueue, unsent: Promise<boolean>): Promise<boolean> {
  const key = workerKey(snap);
  let resolveStop!: (stopped: boolean) => void;
  const request = new Promise<boolean>(resolve => { resolveStop = resolve; });
  const held = {
    queue,
    request,
    abort: () => engine.abort(snap).then(resolveStop, () => resolveStop(false)),
  };
  heldStops.set(key, held);
  void unsent.then(accepted => {
    if (heldStops.get(key) !== held) return;
    heldStops.delete(key);
    resolveStop(!accepted);
  });
  return request;
}

/** Pause before calling Stop: turn end can arrive before the engine's reply. An unconfirmed
 * Stop still leaves the user's follow-ups held for manual review. A Stop pressed after sending
 * but before the turn shows is honored: the prompt is not sent, or its turn is aborted on start. */
export function stopTurn(snap: OpenSnapshot): Promise<boolean> {
  const current = snapshot.value;
  if (!sameSessionWorker(current, snap)) return Promise.resolve(false);
  const unsent = current.turnRunning ? undefined : stopSubmissions(snap);
  if (!current.turnRunning && !unsent) return Promise.resolve(false);
  const queue = queueFor(snap);
  queue.paused = true;
  queue.pausedBySwitch = false;
  queue.pendingDispatch = false;
  const held = heldStops.get(workerKey(snap));
  if (held) return held.queue.stopping ?? held.request;
  if (queue.stopping && !unsent) return queue.stopping;
  const request = (unsent ? stopOnStart(snap, queue, unsent) : engine.abort(snap)).finally(() => {
    if (queue.stopping === request) queue.stopping = undefined;
  });
  queue.stopping = request;
  return request;
}

function holdsStop(queue: SessionQueue): boolean {
  for (const held of heldStops.values()) if (held.queue === queue) return true;
  return false;
}

/** Observe snapshots so a finished turn advances the queue (or pauses on error/abort). */
export function syncQueue(snap: OpenSnapshot) {
  const key = keyOf(snap);
  if (snap.turnRunning) {
    // The sent prompt's turn is running: a Stop held for it goes to the engine now, once.
    const held = heldStops.get(workerKey(snap));
    if (held) {
      heldStops.delete(workerKey(snap));
      held.abort();
    }
    turnShown(snap);
  }
  const switched = observedKey !== undefined && key !== observedKey;
  const replaced = observedKey === key && observedWorker !== snap.engineId;
  const finished = !switched && !replaced && observedRunning && !snap.turnRunning;
  if (observedKey && switched) {
    const previous = queues.get(observedKey);
    if (previous) previous.pendingDispatch = false;
    if (previous && (previous.items.length || previous.saving) && !previous.paused) {
      previous.paused = true;
      previous.pausedBySwitch = true;
      showToast('Follow-ups stay with their chat. Reopen it to resume the queue.');
    }
  }
  observedKey = key;
  observedWorker = snap.engineId;
  const queue = queues.get(key) ?? (snap.turnRunning ? queueFor(snap) : undefined);
  if (queue) {
    const changedWorker = queueWorkers.has(queue) && queueWorkers.get(queue) !== snap.engineId;
    queueWorkers.set(queue, snap.engineId);
    if (changedWorker || (!snap.turnRunning && !holdsStop(queue))) queue.stopping = undefined;
    if (changedWorker && (queue.items.length || queue.saving)) {
      queue.paused = true;
      queue.pausedBySwitch = false;
      queue.pendingDispatch = false;
    } else if (snap.turnRunning) {
      queue.pendingDispatch = false;
      if ((switched || replaced || !observedRunning) && !queue.items.length && !queue.saving) {
        queue.paused = false;
        queue.pausedBySwitch = false;
      } else if (switched && queue.pausedBySwitch && !queue.recovered) {
        queue.paused = false;
        queue.pausedBySwitch = false;
      }
    }
  }
  observedRunning = snap.turnRunning;

  if (!queue || (!queue.items.length && !queue.saving)) return;
  if (finished) queue.pendingDispatch = true;
  dispatchPending(queue);
}

/** Either the snapshot or local persistence may settle last. Only a clean turn end arms dispatch. */
function dispatchPending(queue: SessionQueue) {
  if (!queue.pendingDispatch) return;
  const snap = snapshot.value?.workspace ? snapshot.value as OpenSnapshot : null;
  if (!snap || queues.get(keyOf(snap)) !== queue || snap.engineId !== observedWorker) return;
  if (snap.turnRunning) {
    queue.pendingDispatch = false;
    return;
  }
  if (queue.paused || queue.recovered || canRetry(snap) || snap.connection.state !== "live") {
    queue.pendingDispatch = false;
    queue.paused = true;
    showToast("Queued follow-up paused; send it when ready");
    return;
  }
  if (queue.saving || queue.sending) return;
  if (!queue.items.length) {
    queue.pendingDispatch = false;
    return;
  }
  if (!readyForFollowUp(snap, snap)) return;
  queue.pendingDispatch = false;
  void sendQueuedNext(snap);
}
