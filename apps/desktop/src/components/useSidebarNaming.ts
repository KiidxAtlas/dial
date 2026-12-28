import { nextTick, ref } from "vue";
import { showToast } from "../bridge";

// A template ref inside v-for would be an array, even with only one editor.
export const vSelectName = { mounted(input: HTMLInputElement) { input.focus(); input.select(); } };

/** Each sidebar tray owns one name field. A null id creates rather than renames. */
export function useSidebarNaming(save: (id: string | null, name: string) => Promise<void>) {
  const naming = ref<{ id: string | null; before: string } | null>(null);
  const draft = ref("");
  const busy = ref(false);
  let opener: HTMLElement | null = null;

  function startNaming(id: string | null = null, before = "") {
    opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    draft.value = before;
    naming.value = { id, before };
  }

  async function finishNaming() {
    const target = naming.value;
    if (!target || busy.value) return;
    const name = draft.value.trim();
    if (!name || name === target.before) {
      naming.value = null;
      return;
    }
    busy.value = true;
    try {
      await save(target.id, name);
    } catch (error) {
      showToast(String(error));
    } finally {
      busy.value = false;
      naming.value = null;
    }
  }

  function onKey(event: KeyboardEvent) {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      void finishNaming();
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      naming.value = null;
      // Don't steal focus if something else took it while the field disappeared.
      const back = opener;
      void nextTick(() => {
        if (document.activeElement === document.body && back?.isConnected) back.focus();
      });
    }
  }

  return { naming, draft, busy, startNaming, finishNaming, onKey };
}
