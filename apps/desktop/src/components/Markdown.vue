<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { createMarkdownStream } from '../markdown';
import { vStreamReveal } from '../streamReveal';
import { paceStep } from '../streamPace';
import MarkdownPart from './MarkdownPart.vue';

/** `nested`: Markdown inside an interactive card, which does not mount cards of its own. */
const props = defineProps<{ text: string; workspaceRoot: string; streaming?: boolean; nested?: boolean }>();
const render = createMarkdownStream();

// Replies arrive in uneven bursts. Show what has arrived at a steady pace, a few words a frame,
// so the text flows in instead of jumping a paragraph at a time. The pace rises with the
// backlog, so the shown text is never far behind, and a finished reply catches up quickly.
const shown = ref(props.text);
/** Still writing out text that has arrived; the reveal keeps animating until this settles. */
const pacing = ref(false);
let frame = 0;
let last = 0;
let settle: ReturnType<typeof setTimeout> | undefined;
const still = typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : null;
function step(now: number) {
  frame = 0;
  const target = props.text;
  const next = paceStep(shown.value, target, now - last, !!props.streaming);
  last = now;
  shown.value = next;
  if (next.length < target.length) frame = requestAnimationFrame(step);
  else finish();
}
function finish() {
  // Let the last words finish fading before the reply renders as settled.
  clearTimeout(settle);
  settle = setTimeout(() => { if (!frame && shown.value === props.text) pacing.value = false; }, 400);
}
watch(() => props.text, (text) => {
  if ((!props.streaming && !pacing.value) || still?.matches || !text.startsWith(shown.value)) {
    cancelAnimationFrame(frame);
    frame = 0;
    shown.value = text;
    pacing.value = false;
    return;
  }
  pacing.value = true;
  clearTimeout(settle);
  if (!frame) {
    last = performance.now();
    frame = requestAnimationFrame(step);
  }
});
watch(() => props.streaming, (streaming) => { if (!streaming && !frame && pacing.value) finish(); });
onBeforeUnmount(() => { cancelAnimationFrame(frame); clearTimeout(settle); });

const live = computed(() => !!props.streaming || pacing.value);
const parts = computed(() => render(shown.value, live.value));
// Ordinary fragments contain only renderer-produced HTML, with no cards or assets to mount.
const interactive = (html: string) => /(?:class="reply-(?:app|diagram)"|<(?:img|span) [^>]*data-workspace-(?:image|media)=)/.test(html);
</script>

<template>
  <div class="prose">
    <template v-for="(html, index) in parts" :key="index">
      <MarkdownPart v-if="interactive(html)" :html="html" :workspace-root="workspaceRoot" :nested="nested" />
      <div v-else class="markdown-part" v-stream-reveal="{ html, streaming: live }" v-html="html" />
    </template>
  </div>
</template>

<style scoped>
@media (prefers-reduced-motion: no-preference) {
  .prose :deep(.stream-reveal) {
    animation: stream-reveal var(--stream-duration) cubic-bezier(.2, .7, .2, 1) both;
  }
}
@keyframes stream-reveal {
  from { opacity: 0; filter: blur(3px); }
  to { opacity: 1; filter: none; }
}
</style>
