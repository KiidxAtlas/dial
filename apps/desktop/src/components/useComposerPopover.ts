import { ref, useTemplateRef, watch, type WatchSource } from "vue";
import type { OpenSnapshot } from "../types";

export function useComposerPopover(props: { snap: OpenSnapshot }, usable: WatchSource<boolean>, onOpen?: () => void) {
  const root = useTemplateRef<HTMLElement>("root");
  const trigger = useTemplateRef<HTMLButtonElement>("trigger");
  const open = ref(false);

  // Only explicit dismissal should take focus back from the current target.
  function close() {
    open.value = false;
    trigger.value?.focus();
  }
  function escape(event: KeyboardEvent) {
    if (!open.value) return;
    event.stopPropagation();
    close();
  }

  watch(open, (shown, _, cleanup) => {
    if (!shown) return;
    onOpen?.();
    const outside = (event: Event) => { if (!root.value?.contains(event.target as Node)) open.value = false; };
    document.addEventListener('pointerdown', outside);
    document.addEventListener('focusin', outside);
    cleanup(() => {
      document.removeEventListener('pointerdown', outside);
      document.removeEventListener('focusin', outside);
    });
  });
  watch([usable, () => props.snap.workspace.root, () => props.snap.engineId, () => props.snap.sessionId], () => { open.value = false; });
  return { trigger, open, close, escape };
}
