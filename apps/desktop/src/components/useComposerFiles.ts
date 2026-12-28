import { onMounted, onUnmounted, ref, shallowRef, watch, type Ref } from "vue";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { files, showToast } from "../bridge";
import type { OpenSnapshot } from "../types";
import { readingFiles, type Draft } from "../draftInput";
import { clipboardAction } from "../attachmentFormats";
import { ui } from "../ui";
import * as attachments from "../attachments";

export function useComposerFiles(
  props: { snap: OpenSnapshot },
  draft: Ref<Draft>,
  input: Ref<HTMLTextAreaElement | null>,
  focus: () => void,
) {
  /** Files are being dragged over the window. */
  const dropping = ref(false);

  async function chooseFiles() {
    const target = draft.value;
    try {
      await readingFiles(target, async () => attachments.addPaths(target, await files.chooseFiles()));
    } catch (error) {
      showToast(`Could not open the file picker: ${error}`);
    }
    if (target === draft.value) focus();
  }

  async function paste(action: ReturnType<typeof clipboardAction>) {
    const target = draft.value;
    const before = target.attachments.length;
    const platform = props.snap.platform;
    await readingFiles(target, async () => {
      if (action.kind === 'files') {
        if (action.hasDirectory) showToast('Folders cannot be attached. Choose the files inside instead.');
        await attachments.addBlobs(target, action.files);
      } else if (action.kind === 'macImage') await attachments.addNativeClipboardImage(target);
      else if (action.kind === 'nativeFiles') await attachments.addNativeClipboardFiles(target, platform);
    });
    if (!unmounted && target === draft.value && target.attachments.length > before) focus();
  }

  // Keep the textarea as the only source of prompt text, including for undo and send.
  const pasted = shallowRef<{ start: number; text: string }>();
  watch(draft, () => { pasted.value = undefined; }, { flush: 'sync' });
  watch(() => draft.value.text, text => {
    const block = pasted.value;
    if (block && !text.startsWith(block.text, block.start)) pasted.value = undefined;
  });
  function selectPaste() {
    const block = pasted.value;
    if (!block || !input.value?.value.startsWith(block.text, block.start)) return;
    input.value.focus();
    input.value.setSelectionRange(block.start, block.start + block.text.length);
  }

  /** Only intercept file pastes in the composer or transcript. Text keeps its normal behavior. */
  function onPaste(event: ClipboardEvent) {
    const el = event.target;
    const inTranscript = el instanceof HTMLElement && !!el.closest('.main .scroller') && !el.closest('input, textarea, [contenteditable=true]');
    if (el !== input.value && !inTranscript || ui.settingsOpen || ui.paletteOpen || ui.shortcutsOpen || draft.value.sending) return;
    const action = clipboardAction(event, props.snap.platform);
    if (action.kind === 'text') {
      const field = input.value;
      if (!field || el !== field) return;
      const start = field.selectionStart;
      const owner = draft.value;
      // Observe the native insertion, not clipboard contents that may never be inserted.
      setTimeout(() => {
        if (owner !== draft.value || field !== input.value || event.defaultPrevented) return;
        const text = field.value.slice(start, field.selectionEnd);
        if (text.length >= 200 || text.includes('\n')) pasted.value = { start, text };
      }, 0);
      return;
    }
    event.preventDefault();
    void paste(action);
  }

  // Files dropped anywhere on the window attach to the draft.
  let unlistenDrop: (() => void) | null = null;
  let unmounted = false;
  onMounted(async () => {
    document.addEventListener('paste', onPaste);
    const unlisten = await getCurrentWebview()
      .onDragDropEvent(({ payload }) => {
        dropping.value = !ui.settingsOpen && (payload.type === "enter" || payload.type === "over");
        if (payload.type === "drop" && payload.paths.length && !ui.settingsOpen) {
          const target = draft.value;
          const paths = payload.paths;
          void readingFiles(target, () => attachments.addPaths(target, paths)).then(() => {
            if (target === draft.value) focus();
          });
        }
      })
      .catch(() => null);
    if (unmounted) unlisten?.();
    else unlistenDrop = unlisten;
  });
  onUnmounted(() => {
    document.removeEventListener('paste', onPaste);
    unmounted = true;
    unlistenDrop?.();
  });

  return { dropping, pasted, chooseFiles, paste, selectPaste };
}
