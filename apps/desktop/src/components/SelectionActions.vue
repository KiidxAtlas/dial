<script setup lang="ts">
// The Quote and Save buttons that appear over text selected in the conversation.
// The timeline calls `check()` when a selection may have changed and `clear()` when the text
// under the buttons moves away; Quote is the timeline's to do, as it is for a whole message.
import { nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { pendingSave, saveMenu } from "../savedTypes";
import type { OpenSnapshot } from "../types";
import Icon from "./Icon.vue";

const props = defineProps<{
  snap: OpenSnapshot;
  /** The conversation's scroller; selections outside it are not offered. */
  within: HTMLElement | null;
}>();
const emit = defineEmits<{ quote: [text: string] }>();

/** Selected conversation text, with where to show its buttons (window coordinates). */
const selection = ref<{ text: string; x: number; y: number } | null>(null);

const toolbar = ref<HTMLElement | null>(null);
let pending: number | undefined;
function clear() {
  clearTimeout(pending);
  if (selection.value) selection.value = null;
}

function check() {
  // After the click lands, so a click that clears the selection hides the buttons.
  clearTimeout(pending);
  pending = window.setTimeout(async () => {
    const sel = window.getSelection();
    const text = sel?.toString() ?? "";
    const node = sel?.anchorNode instanceof Element ? sel.anchorNode : sel?.anchorNode?.parentElement;
    if (!sel || sel.isCollapsed || !text.trim() || !node?.closest(".row.k-user, .row.k-assistant, .row .spoken, .received-detail") || !props.within?.contains(node) || !props.within.contains(sel.focusNode)) {
      selection.value = null;
      return;
    }
    const rect = sel.getRangeAt(0).getBoundingClientRect();
    selection.value = { text, x: 0, y: 0 };
    await nextTick();
    const bar = toolbar.value;
    if (!bar || !selection.value) return;
    const gap = 8;
    const x = rect.left + (rect.width - bar.offsetWidth) / 2;
    const above = rect.top - bar.offsetHeight - gap;
    const y = above < gap ? rect.bottom + gap : above;
    selection.value.x = Math.max(gap, Math.min(x, window.innerWidth - bar.offsetWidth - gap));
    selection.value.y = Math.max(gap, Math.min(y, window.innerHeight - bar.offsetHeight - gap));
  });
}

/** Offer the selected text to a type, as the Save under an answer does for the whole answer. */
function saveSelection(event: MouseEvent, text: string) {
  // At the pointer: the selection's buttons go away once the menu is open.
  saveMenu(event, pendingSave(text, [], props.snap.workspace.root, props.snap.sessionId));
  window.getSelection()?.removeAllRanges();
  selection.value = null;
}

function onSelectionChange() {
  if (selection.value && window.getSelection()?.isCollapsed) selection.value = null;
}
onMounted(() => {
  document.addEventListener("selectionchange", onSelectionChange);
  window.addEventListener('resize', clear);
});
onBeforeUnmount(() => {
  clear();
  document.removeEventListener("selectionchange", onSelectionChange);
  window.removeEventListener('resize', clear);
});

defineExpose({ check, clear });
</script>

<template>
  <Teleport to="body">
    <div
      v-if="selection"
      ref="toolbar" class="quote-pop"
      :style="{ left: `${selection.x}px`, top: `${selection.y}px` }"
      @mousedown.prevent
    >
      <button title="Quote the selection in your reply" @click="emit('quote', selection.text)">
        <Icon name="quote" :size="13" /> Quote
      </button>
      <button title="Save the selection to a type…" @click="saveSelection($event, selection.text)">
        <Icon name="bookmark" :size="13" /> Save to type
      </button>
    </div>
  </Teleport>
</template>

<style scoped>
.quote-pop {
  position: fixed;
  z-index: var(--z-float);
  display: inline-flex;
  align-items: center;
  gap: var(--space-xxs);
  padding: var(--space-xxs);
  width: max-content;
  max-width: calc(100vw - 16px);
  border-radius: 999px;
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  animation: rise var(--dur-fast) var(--ease) both;
}
.quote-pop button {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: var(--space-xxs) var(--space-sm-md);
  border-radius: 999px;
  color: var(--text);
  font-size: var(--text-sm);
}
.quote-pop button:hover { background: var(--hover); }
</style>
