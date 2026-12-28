// Drafts are stored locally, keyed by project and session. Never sync them to the engine.
import { computed, effectScope, reactive, ref, watch } from 'vue';
import type { OpenSnapshot } from './types';
import { showToast } from "./bridge";
import { DRAFTS, DRAFT_ATTACHMENTS, localKeys, readStores, writeLocal } from './localPrompts';
import { combinedAttachments, restoreInput, type Draft, type DraftContent } from './draftInput';
export { beginSend } from './draftInput';

// Keep a small hot set. An older composer, paste, send or save may still own its
// draft: weak lookup preserves identity without rooting every watcher and image.
const recent = new Set<Draft>();
const drafts = new Map<string, WeakRef<Draft>>();
const forgotten = new FinalizationRegistry<string>(key => {
  if (!drafts.get(key)?.deref()) drafts.delete(key);
});
const unsavedDrafts = new Set<Draft>();

function remember(key: string, draft: Draft) {
  drafts.set(key, new WeakRef(draft));
  forgotten.register(draft, key);
}
let warned = false;
const storedKeys = reactive(new Set<string>());
let indexLoaded: Promise<void> | undefined;
export const draftIndexReady = ref(false);

export function hasDraft(root: string, id: string): boolean {
  const key = JSON.stringify([root, id]);
  indexLoaded ??= localKeys(DRAFTS).then(keys => {
    for (const k of keys) if (typeof k === 'string' && !drafts.get(k)?.deref()) storedKeys.add(k);
    draftIndexReady.value = true;
  }).catch(storageError);
  // Reading reactive draft fields here would let sidebar subscriptions pin
  // every visited session's watcher and its attachment bytes.
  return storedKeys.has(key);
}

function storageError() {
  if (warned) return;
  warned = true;
  showToast("Could not save or restore a local draft. Drafts still work while the app is open.");
}

/** How long typed text may wait before it is saved. */
const SAVE_PAUSE_MS = 300;
/** Saves waiting for that pause; all are made at once when the window is hidden or closed. */
const unsaved = new Set<() => void>();
function saveAll() {
  for (const save of [...unsaved]) save();
}
if (typeof window !== "undefined" && typeof document !== "undefined") {
  window.addEventListener("pagehide", saveAll);
  document.addEventListener("visibilitychange", () => { if (document.visibilityState === "hidden") saveAll(); });
}

function records({ text, attachments }: DraftContent, writeFiles: boolean) {
  const result: Record<string, unknown> = {
    [DRAFTS]: text || attachments.length ? { text, count: attachments.length } : undefined,
  };
  if (writeFiles) result[DRAFT_ATTACHMENTS] = attachments.length ? attachments.map(file => ({ ...file })) : undefined;
  return result;
}

type Commit = (extra: Record<string, unknown>) => Promise<boolean>;
const transfers = new WeakMap<Draft, (next: DraftContent, commit: Commit) => Promise<boolean>>();

/** Move a prompt in either direction in the queue's transaction. Never replace
 * an unread draft, or let a delayed autosave race the transfer. */
export function transferDraft(key: string, draft: Draft, next: DraftContent, commit: Commit) {
  if (drafts.get(key)?.deref() !== draft || !draft.sending) return false;
  return transfers.get(draft)?.(next, commit) ?? false;
}

async function attachPersistence(key: string, draft: Draft) {
  const [raw, files] = await readStores([DRAFTS, DRAFT_ATTACHMENTS], key);
  const stored = raw as { text: string; count?: number; attachments?: DraftContent['attachments'] } | undefined;
  const edited = !!(draft.text || draft.attachments.length || draft.pending);
  const legacy = Array.isArray(stored?.attachments);
  if (stored) {
    const attachments = stored.attachments ?? files ?? [];
    if (typeof stored.text !== 'string' || !Array.isArray(attachments) || (!legacy && attachments.length !== stored.count)) {
      throw new Error('Incomplete saved draft');
    }
    restoreInput(draft, { text: stored.text, attachments });
    storedKeys.add(key);
  }

  // Keys identify immutable payloads, not the user's media-processing choice.
  // Track array replacements separately so text edits never traverse image bytes.
  // Compare with committed state: an earlier transaction may have failed.
  const attachments = computed(() => draft.pending ? combinedAttachments(draft.pending, draft) : [...draft.attachments]);
  const text = () => [draft.pending?.text, draft.text].filter(Boolean).join('\n\n');
  let committed: DraftContent | undefined = legacy || edited ? undefined : { text: stored?.text ?? '', attachments: attachments.value };
  let writing = 0;
  let fileWrites = 0;
  let transferring = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  function cancel() {
    clearTimeout(timer);
    timer = undefined;
    unsaved.delete(save);
  }
  function save() {
    cancel();
    const next = { text: text(), attachments: attachments.value };
    const writeFiles = fileWrites > 0 || !committed || committed.attachments !== next.attachments;
    if (writeFiles) fileWrites++;
    writing++;
    unsavedDrafts.add(draft);
    void writeLocal(key, records(next, writeFiles)).then(() => {
      committed = next;
      unsavedDrafts.delete(draft);
    }, () => {
      committed = undefined;
      unsavedDrafts.add(draft);
      storageError();
    }).finally(() => {
      writing--;
      if (writeFiles) fileWrites--;
    });
  }
  transfers.set(draft, async (next, commit) => {
    transferring = true;
    cancel();
    const content = { text: next.text, attachments: [...next.attachments] };
    const saved = await commit(records(content, true));
    if (saved) committed = content;
    // The caller restores/clears pending input before releasing draft.sending.
    return saved;
  });
  watch([text, attachments, () => draft.sending], ([value, files, sending], previous) => {
    if (value || files.length) storedKeys.add(key); else storedKeys.delete(key);
    if (transferring && sending) return;
    const transferred = transferring;
    transferring = false;
    const sameFiles = committed && (committed.attachments === files || (committed.attachments.length === files.length &&
      committed.attachments.every((file, i) => file.key === files[i].key && file.skipMedia === files[i].skipMedia)));
    if (!writing && sameFiles && committed) {
      committed.attachments = files;
      if (committed.text === value) {
        unsavedDrafts.delete(draft);
        return cancel();
      }
    }
    if (!value || !previous[0] || !sameFiles || sending || previous[2] || transferred) return save();
    unsaved.add(save);
    timer ??= setTimeout(save, SAVE_PAUSE_MS);
  }, { immediate: edited || legacy });
}

// A launch has no durable key yet. Keep only launches with actual input pinned
// until they can be bound; abandoned empty launch objects are weakly held.
const starting = new Map<string, WeakRef<Draft>>();
const abandoned = new FinalizationRegistry<string>(key => {
  if (!starting.get(key)?.deref()) starting.delete(key);
});
const launchWatchers = new WeakMap<Draft, () => void>();

function pinInput(draft: Draft, key?: string) {
  // May be called during a component render. The draft must outlive that view.
  const scope = effectScope(true);
  scope.run(() => watch(() => !!(draft.text || draft.attachments.length || draft.pending), hasInput => {
    if (hasInput) unsavedDrafts.add(draft); else unsavedDrafts.delete(draft);
    if (key) {
      if (hasInput) storedKeys.add(key); else storedKeys.delete(key);
    }
  }, { immediate: true }));
  return () => {
    scope.stop();
    unsavedDrafts.delete(draft);
  };
}

type DraftScope = Pick<OpenSnapshot, 'workspace' | 'sessionId' | 'startupDraftKey'>;

export function draftFor(snap: DraftScope): Draft {
  const startup = snap.startupDraftKey;
  const unbound = startup?.startsWith('startup:');
  const launch = JSON.stringify([snap.workspace.root, startup]);
  // A resume already knows its journal id, even while the worker is briefly in its initial session.
  const id = startup && !unbound ? startup : snap.sessionId;
  if (unbound && !id) {
    let draft = starting.get(launch)?.deref();
    if (!draft) {
      draft = reactive<Draft>({ text: '', attachments: [], sending: false, loading: false, reading: 0 });
      starting.set(launch, new WeakRef(draft));
      abandoned.register(draft, launch);
      launchWatchers.set(draft, pinInput(draft));
    }
    return draft;
  }
  const key = JSON.stringify([snap.workspace.root, id]);
  const earlier = unbound ? starting.get(launch)?.deref() : undefined;
  if (earlier) {
    starting.delete(launch);
    launchWatchers.get(earlier)?.();
    launchWatchers.delete(earlier);
  }
  let draft = drafts.get(key)?.deref();
  if (!draft) {
    // Keep the object itself: a picker, paste or unacknowledged send may still own it.
    const created = earlier ?? reactive<Draft>({ text: '', attachments: [], sending: false, loading: false, reading: 0 });
    created.loading = true;
    remember(key, created);
    void attachPersistence(key, created).catch(() => {
      // Keep edits in memory without overwriting unknown disk state.
      pinInput(created, key);
      storageError();
    }).finally(() => { created.loading = false; });
    draft = created;
  } else if (earlier) {
    // A launch can reconnect to a journal whose draft is already cached.
    const destination = draft;
    const move = () => restoreInput(destination, earlier);
    if (earlier.sending || earlier.reading) {
      effectScope(true).run(() => {
        const stop = watch(() => !earlier.sending && !earlier.reading, ready => { if (ready) { stop(); move(); } });
      });
    } else move();
  }
  recent.delete(draft);
  recent.add(draft);
  if (recent.size > 12) recent.delete(recent.values().next().value!);
  return draft;
}

export type { Draft };
