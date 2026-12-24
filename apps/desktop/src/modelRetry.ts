// Models beyond the picker: the short lists in menus, one reply from another model, and the last
// model that answered when the current one fails.
import { ref, watch } from 'vue';
import { engine, models, showToast, snapshot } from './bridge';
import type { FolderModel } from './chatFolders';
import { isCurrentConversationModel, useConversationModelChoice } from './conversationModelChoice';
import { devicePreference } from './devicePreference';
import { readyForFollowUp, sameSessionWorker } from './draftInput';
import { modelKey, usableModels } from './modelPicker';
import { isFavoriteModel, recentModelKeys } from './modelPreferences';
import { regenerateLast, snapshotSettles } from './sessionActions';
import { lastAnswerIndex } from './timelineEntries';
import type { ModelOption, OpenSnapshot } from './types';

const settleMs = 15_000;
const { choose } = useConversationModelChoice(() => snapshot.value?.workspace ? snapshot.value as OpenSnapshot : null);

function ready(m: ModelOption) {
  const chat = m.roleReadiness?.chat;
  return !m.catalogOnly && (!chat || chat.state === 'ready');
}

/** The models worth offering in a menu: recent first, then favorites, then the configured ones. */
export function modelShortlist(except?: OpenSnapshot['model'], limit = 8): ModelOption[] {
  const rank = (m: ModelOption) => {
    const recent = recentModelKeys.value.indexOf(modelKey(m));
    return recent >= 0 ? recent : isFavoriteModel(m) ? 1000 : m.configured ? 2000 : 3000;
  };
  return usableModels(models.value).filter(m => ready(m) && !isCurrentConversationModel(m, except))
    .sort((a, b) => rank(a) - rank(b)).slice(0, limit);
}

/** Change the open chat's model and wait until it can send with it. */
async function switchTo(snap: OpenSnapshot, m: ModelOption, applied?: () => void): Promise<boolean> {
  if (!sameSessionWorker(snapshot.value, snap) || !await choose(m)) return false;
  applied?.();
  const settled = () => readyForFollowUp(snapshot.value, snap) && isCurrentConversationModel(m, snapshot.value.model);
  await snapshotSettles(now => !sameSessionWorker(now, snap) || settled(), settleMs);
  return settled();
}

/** Give a chat that was just created its folder's model. */
export async function startWithModel(sessionId: string, wanted: FolderModel) {
  const snap = snapshot.value;
  if (!snap?.workspace || snap.sessionId !== sessionId) return;
  const option = usableModels(models.value).find(m => modelKey(m) === modelKey(wanted));
  if (!option) return void showToast(`${wanted.label}, this folder’s default model, is not available. This chat uses ${snap.model?.label ?? 'the usual model'}.`);
  if (!isCurrentConversationModel(option, snap.model)) await choose(option);
}

/** Regenerate the last answer with `m`, then return the chat to its own model and effort. */
export async function regenerateWith(snap: OpenSnapshot, m: ModelOption) {
  const own = snap.model;
  if (!own) return;
  let switched = false;
  try {
    await regenerateLast(snap, { label: m.label, prepare: () => switchTo(snap, m, () => { switched = true; }) });
  } finally {
    if (switched) {
      if (sameSessionWorker(snapshot.value, snap)) {
        // Sent while the turn runs, this waits for it to end; a model picked meanwhile replaces it.
        const listed = models.value.find(o => isCurrentConversationModel(o, own));
        void engine.setModel(snap, own.provider, own.modelId, listed?.roleReadiness !== undefined, own.thinking);
      } else showToast(`“${snap.title}” still uses ${m.label}. Open it to choose its model again.`);
    }
  }
}

// ── The last model that answered ────────────────────────────────────────────

const workedPreference = devicePreference<string[]>('dial.workedModels', raw => {
  try {
    const saved: unknown = JSON.parse(raw ?? '[]');
    return Array.isArray(saved) ? saved.filter((key): key is string => typeof key === 'string').slice(0, 5) : [];
  } catch { return []; }
});
const worked = ref(workedPreference.read());

watch(() => {
  const snap = snapshot.value;
  return { chat: JSON.stringify([snap?.workspace?.root, snap?.sessionId, snap?.engineId]), running: !!snap?.turnRunning,
    key: snap?.model ? modelKey(snap.model) : null };
}, (now, before) => {
  // The model that ran the turn is the one before it ended; a queued switch applies right after.
  if (!before.running || now.running || now.chat !== before.chat || !before.key) return;
  if (!snapshot.value?.workspace || lastAnswerIndex(snapshot.value as OpenSnapshot) < 0) return;
  worked.value = [before.key, ...worked.value.filter(key => key !== before.key)].slice(0, 5);
  workedPreference.write(worked.value);
});

/** The most recent other model that completed a turn and can still be chosen. */
export function lastWorkingModel(snap: OpenSnapshot): ModelOption | null {
  const options = usableModels(models.value).filter(m => ready(m) && !isCurrentConversationModel(m, snap.model));
  for (const key of worked.value) {
    const option = options.find(m => modelKey(m) === key);
    if (option) return option;
  }
  return null;
}

/** Switch the chat to `m` and send the failed prompt again. */
export async function retryWith(snap: OpenSnapshot, m: ModelOption) {
  if (await switchTo(snap, m)) return void await engine.retryTurn(snap);
  if (sameSessionWorker(snapshot.value, snap)) showToast(`Could not switch to ${m.label}. Nothing was sent.`);
}
