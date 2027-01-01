// Recommend a local model and prepare a selected library download for the current chat.
// Setup outlives the settings page, so closing Settings during a download does not lose it.
import { reactive, watch } from 'vue';
import { engine, models, showToast, snapshot } from './bridge';
import { transferCompleted } from './modelTransfer';
import { useConversationModelChoice } from './conversationModelChoice';
import { readable } from './engineTools';
import { weightFit } from './hubSizes';
import { chosenModel, unavailableForChat } from './modelPicker';
import type { ModelOption, OpenSnapshot } from './types';

export interface SuggestedModel {
  name: string;
  description: string;
  format: string;
  repo: string;
  revision: string;
  bytes: number;
  file: string | null;
  companions?: string[];
  requiresAppleSilicon?: boolean;
}

/** The largest suggested model that fits comfortably in memory. Nothing is recommended when the
 *  memory size is unknown, or when a model needs an engine the user has to choose first. */
export function recommendedModel(catalog: readonly SuggestedModel[], appleSilicon: boolean, ram: number | null): SuggestedModel | null {
  return catalog
    .filter(m => !m.companions?.length && (appleSilicon || !(m.requiresAppleSilicon || m.format === 'MLX')))
    .filter(m => weightFit(m.bytes, ram)?.tone === 'fits')
    .reduce<SuggestedModel | null>((best, m) => !best || m.bytes > best.bytes ? m : best, null);
}

type ChatDownload = Pick<SuggestedModel, 'name' | 'repo' | 'file'> & { revision?: string };

/** Match the complete snapshot-relative path, never just the filename or the first cached revision. */
export function downloadedRow(model: ChatDownload, rows: readonly ModelOption[]): ModelOption | undefined {
  const folder = `/models--${model.repo.replaceAll('/', '--')}/snapshots/`;
  const matches = rows.filter(row => {
    if (!row.local || row.provider !== 'mlx' || row.catalogOnly) return false;
    const path = row.modelId.replaceAll('\\', '/');
    const start = path.lastIndexOf(folder);
    if (start < 0) return false;
    const [revision, ...parts] = path.slice(start + folder.length).split('/');
    return !!revision && (!model.revision || revision === model.revision) && parts.join('/') === (model.file ?? '');
  });
  return matches.length === 1 ? matches[0] : undefined;
}

export const recommendedSetup = reactive({ repo: '', phase: '' as '' | 'download' | 'select', notice: '', error: '' });

export function chatForModel(): OpenSnapshot | null {
  const snap = snapshot.value;
  return snap?.workspace && snap.sessionId && snap.connection.state === 'live' ? snap as OpenSnapshot : null;
}
const sameChat = (a: OpenSnapshot | null, b: OpenSnapshot | null) =>
  !!a && !!b && a.workspace.root === b.workspace.root && a.sessionId === b.sessionId && a.engineId === b.engineId;

const LISTING_TIMEOUT = 30_000;
/** Wait for a requested discovery to list the model. */
function listed(model: ChatDownload, active: () => OpenSnapshot | null): Promise<ModelOption | undefined> {
  return new Promise(resolve => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stop = watch([models, active], ([rows, chat]) => {
      if (!chat) { finish(); return; }
      const row = downloadedRow(model, rows);
      if (row) finish(row);
    });
    const finish = (row?: ModelOption) => { clearTimeout(timer); stop(); resolve(row); };
    timer = setTimeout(finish, LISTING_TIMEOUT);
    const now = downloadedRow(model, models.value);
    if (now) finish(now);
  });
}

/** Download when needed (`download` asks first and answers whether it began), then switch `chat` to
 *  the model. Choosing it installs its engine, which asks separately. A chat the user has left is
 *  not switched. */
export async function setUpRecommended(model: ChatDownload, download: (() => Promise<boolean>) | null): Promise<void> {
  if (recommendedSetup.phase) return;
  const chat = chatForModel();
  const selected = chosenModel(chat, models.value);
  // Leaving and returning to a session must not revive its original selection intent.
  let valid = !!chat;
  const active = () => valid ? chatForModel() : null;
  const stop = watch(chatForModel, current => {
    const next = chosenModel(current, models.value);
    if (!sameChat(chat, current) || selected?.provider !== next?.provider || selected?.modelId !== next?.modelId) valid = false;
  }, { flush: 'sync' });
  Object.assign(recommendedSetup, { repo: model.repo, phase: 'download', notice: '', error: '' });
  try {
    if (download) {
      if (!await download()) return;
      // A cancelled or failed download is reported by the download panel.
      if (!await transferCompleted(model.repo, model.file)) return;
    }
    if (!chat) { finished(`${model.name} is downloaded. Open a chat to use it.`); return; }
    recommendedSetup.phase = 'select';
    const refresh = active() && await engine.refreshModels(chat);
    const row = refresh && active() ? await listed(model, active) : undefined;
    if (!active()) { finished(`${model.name} is downloaded. Choose it from the model picker.`); return; }
    if (!row) throw new Error(`Dial could not identify a unique local copy of ${model.name}. Refresh the chat models below, then choose it.`);
    if (unavailableForChat(row)) throw new Error(`${model.name} is downloaded, but cannot be used for chat with this engine.`);
    const { choose } = useConversationModelChoice(active);
    const ok = await choose(row, stop);
    if (!sameChat(chat, chatForModel())) return;
    if (ok) {
      finished(snapshot.value?.turnRunning ? `This chat switches to ${model.name} when the current turn ends.` : `This chat now uses ${model.name}.`);
    } else recommendedSetup.notice = `${model.name} is downloaded, but this chat did not switch to it.`;
  } catch (e) {
    recommendedSetup.error = readable(e);
  } finally {
    stop();
    recommendedSetup.phase = '';
  }
}
function finished(text: string) {
  recommendedSetup.notice = text;
  showToast(text);
}
