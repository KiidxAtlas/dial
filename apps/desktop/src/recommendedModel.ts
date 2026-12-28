// One recommended local chat model: which one suits this computer, and setting it up in one go.
// Setup outlives the settings page, so closing Settings during a download does not lose it.
import { reactive, watch } from 'vue';
import { engine, models, showToast, snapshot } from './bridge';
import { transferCompleted } from './modelTransfer';
import { useConversationModelChoice } from './conversationModelChoice';
import { readable } from './engineTools';
import { weightFit } from './hubSizes';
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

/** The picker row for a downloaded model. Its id is the path of the snapshot in the Hub cache. */
export function downloadedRow(model: SuggestedModel, rows: readonly ModelOption[]): ModelOption | undefined {
  const folder = `/models--${model.repo.replaceAll('/', '--')}/`;
  return rows.find(row => {
    const path = row.modelId.replaceAll('\\', '/');
    return path.includes(folder) && (!model.file || path.endsWith(`/${model.file}`));
  });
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
function listed(model: SuggestedModel): Promise<ModelOption | undefined> {
  return new Promise(resolve => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stop = watch(models, rows => {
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
export async function setUpRecommended(model: SuggestedModel, download: (() => Promise<boolean>) | null): Promise<void> {
  if (recommendedSetup.phase) return;
  const chat = chatForModel();
  Object.assign(recommendedSetup, { repo: model.repo, phase: 'download', notice: '', error: '' });
  try {
    if (download) {
      if (!await download()) return;
      // A cancelled or failed download is reported by the download panel.
      if (!await transferCompleted(model.repo)) return;
    }
    if (!chat) { finished(`${model.name} is downloaded. Open a chat to use it.`); return; }
    recommendedSetup.phase = 'select';
    void engine.refreshModels(chat);
    const row = await listed(model);
    if (!sameChat(chat, chatForModel())) { finished(`${model.name} is ready. Choose it from the model picker.`); return; }
    if (!row) throw new Error(`Dial could not find ${model.name} after the download. Refresh the chat models below, then choose it.`);
    const { choose } = useConversationModelChoice(chatForModel);
    if (await choose(row)) {
      finished(snapshot.value?.turnRunning ? `This chat switches to ${model.name} when the current turn ends.` : `This chat now uses ${model.name}.`);
    } else recommendedSetup.notice = `${model.name} is downloaded, but this chat did not switch to it.`;
  } catch (e) {
    recommendedSetup.error = readable(e);
  } finally {
    recommendedSetup.phase = '';
  }
}
function finished(text: string) {
  recommendedSetup.notice = text;
  showToast(text);
}
