// The host runs one Hub download at a time. Keep one poller across Settings remounts,
// the chat picker and any recommendation waiting for that same transfer.
import { computed, ref, watch } from 'vue';
import { modelDownloads, type DownloadStatus } from './bridge';
import { downloadProgress } from './modelDownloadProgress';

export const transfer = ref<DownloadStatus | null>(null);
export const pending = ref(false);
export const pollError = ref('');
export const cancelError = ref('');
export const progress = computed(() => pollError.value ? null : downloadProgress(transfer.value));
let version = 0;
let timer: ReturnType<typeof setTimeout> | undefined;

export async function refreshTransfer() {
  if (pending.value) return;
  clearTimeout(timer);
  const id = ++version;
  try {
    const next = await modelDownloads.status();
    if (id !== version) return;
    if (typeof next?.running !== 'boolean') {
      pollError.value = 'No download status received. Retry to check progress.';
    } else {
      transfer.value = next;
      pollError.value = '';
      if (!next.running) cancelError.value = '';
    }
  } catch (e) {
    if (id !== version) return;
    pollError.value = String(e);
  }
  if (transfer.value?.running) timer = setTimeout(refreshTransfer, 1000);
}

export async function startTransfer(...args: Parameters<typeof modelDownloads.start>) {
  if (pending.value || transfer.value?.running) return null;
  pending.value = true;
  ++version;
  clearTimeout(timer);
  pollError.value = cancelError.value = '';
  try {
    const next = await modelDownloads.start(...args);
    if (next) transfer.value = next;
    return next;
  } finally {
    pending.value = false;
    void refreshTransfer();
  }
}

export async function cancelTransfer() {
  if (pending.value || !transfer.value?.running) return;
  pending.value = true;
  ++version;
  clearTimeout(timer);
  cancelError.value = '';
  try {
    transfer.value = await modelDownloads.cancel();
  } catch (e) {
    cancelError.value = String(e);
  } finally {
    pending.value = false;
    void refreshTransfer();
  }
}

export function transferCompleted(repo: string, file: string | null = null): Promise<boolean> {
  return new Promise(resolve => {
    function check() {
      const status = transfer.value;
      const matches = status?.repo === repo && (status.file ?? null) === file;
      if (matches && status.running && !pending.value) return;
      stop();
      resolve(matches && !pending.value && status.completed === true);
    }
    // Stop also revokes permission to switch, even if the transfer wins the cancellation race.
    const stop = watch([transfer, pending], check, { flush: 'sync' });
    check();
  });
}
