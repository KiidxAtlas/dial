import { shallowRef } from 'vue';

type Options = { title: string; kind?: 'info' | 'warning'; okLabel?: string; cancelLabel?: string };
export const confirmation = shallowRef<(Options & { key: symbol; message: string; action: string; finish: (yes: boolean) => void }) | null>(null);

/** Never replace an unanswered question or reuse its answer for another action. */
export function ask(message: string, options: Options, signal?: AbortSignal): Promise<boolean> {
  if (confirmation.value || signal?.aborted) return Promise.resolve(false);
  return new Promise(resolve => {
    const cancel = () => finish(false);
    function finish(yes: boolean) {
      if (confirmation.value?.finish !== finish) return;
      confirmation.value = null;
      signal?.removeEventListener('abort', cancel);
      resolve(yes);
    }
    confirmation.value = { ...options, key: Symbol(), message, action: options.okLabel ?? 'Continue', cancelLabel: options.cancelLabel ?? 'Cancel', finish };
    signal?.addEventListener('abort', cancel, { once: true });
  });
}
