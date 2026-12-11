<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { createMarkdownStream } from '../markdown';
import { vStreamReveal } from '../streamReveal';
import MarkdownPart from './MarkdownPart.vue';

/** `nested`: Markdown inside an interactive card, which does not mount cards of its own. */
const props = defineProps<{ text: string; workspaceRoot: string; streaming?: boolean; nested?: boolean }>();
const render = createMarkdownStream();

// Coalesce bursts into one parse per paint. Never queue a typing backlog: copy, find
// and the final response must see all the text, even if a frame is still pending.
const shown = ref(props.text);
let frame = 0;
watch([() => props.text, () => props.streaming], ([text, streaming]) => {
  if (!streaming || !text.startsWith(shown.value)) {
    cancelAnimationFrame(frame);
    frame = 0;
    shown.value = text;
  } else if (!frame && text !== shown.value) {
    frame = requestAnimationFrame(() => {
      frame = 0;
      shown.value = props.text;
    });
  }
});
onBeforeUnmount(() => cancelAnimationFrame(frame));

const parts = computed(() => render(shown.value, !!props.streaming));
const liveTail = computed(() => props.streaming ? parts.value.length - 1 : -1);
// Ordinary fragments contain only renderer-produced HTML, with no cards or assets to mount.
const interactive = (html: string) => /(?:class="reply-(?:app|diagram)"|<(?:img|span) [^>]*data-workspace-(?:image|media)=)/.test(html);
</script>

<template>
  <div class="prose">
    <template v-for="(html, index) in parts" :key="index" v-memo="[html, index === liveTail, workspaceRoot, nested]">
      <MarkdownPart v-if="interactive(html)" :html="html" :workspace-root="workspaceRoot" :nested="nested" />
      <div v-else class="markdown-part" v-stream-reveal="{ html, streaming: index === liveTail }" v-html="html" />
    </template>
  </div>
</template>

<style scoped>
.prose :deep(.code-head > span) { letter-spacing: 0.025em; }
.prose :deep(.code-block pre) { scrollbar-width: thin; }
@media (prefers-reduced-motion: no-preference) {
  .prose :deep(.stream-reveal) {
    animation: stream-reveal var(--stream-duration) var(--ease) both;
  }
}
@keyframes stream-reveal {
  from { opacity: 0.42; }
  to { opacity: 1; }
}
</style>
