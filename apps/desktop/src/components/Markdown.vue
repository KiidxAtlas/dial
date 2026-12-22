<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { createMarkdownStream } from '../markdown';
import { vStreamReveal } from '../streamReveal';
import MarkdownPart from './MarkdownPart.vue';
import Icon from './Icon.vue';

/** `nested`: Markdown inside an interactive card, which does not mount cards of its own. */
const props = defineProps<{ text: string; workspaceRoot: string; cardScope?: string; streaming?: boolean; nested?: boolean }>();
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

// Top-level blocks are already isolated by the Markdown renderer. Collapse only on
// request: never hide warnings automatically, split a list or remount a live card.
const folded = ref(new Set<number>());
watch([() => props.text, () => props.workspaceRoot, () => props.cardScope], () => {
  if (folded.value.size) folded.value.clear();
});
const sections = computed(() => {
  if (props.nested || props.streaming || shown.value.length < 900) return null;
  const headings = new Map<number, string>();
  const hidden = new Set<number>();
  let untilLevel = 0;
  parts.value.forEach((html, i) => {
    const level = Number(/^<h([1-4])(?: |>)/.exec(html)?.[1]);
    if (level && level <= untilLevel) untilLevel = 0;
    if (untilLevel) hidden.add(i);
    else if (level && i + 1 < parts.value.length) {
      // Use the rendered heading, including inline markup, as the accessible name.
      const label = document.createElement('template');
      label.innerHTML = html;
      headings.set(i, label.content.textContent?.trim() || 'section');
      if (folded.value.has(i)) untilLevel = level;
    }
  });
  return { headings, hidden };
});
function toggleSection(index: number) {
  if (!folded.value.delete(index)) folded.value.add(index);
}
// Ordinary fragments need neither mounted content nor horizontal scroll tracking.
const interactive = (html: string) => /(?:<table\b|class="(?:code-block|reply-app|reply-diagram)"|<(?:img|span) [^>]*data-workspace-(?:image|media)=)/.test(html);
</script>

<template>
  <div class="prose">
    <template v-for="(html, index) in parts" :key="index" v-memo="[html, index === liveTail, workspaceRoot, cardScope, nested, sections?.headings.has(index), sections?.hidden.has(index), folded.has(index)]">
      <button v-if="sections?.headings.has(index)" v-show="!sections.hidden.has(index)" class="section-toggle"
        :aria-expanded="!folded.has(index)" :title="folded.has(index) ? 'Expand section' : 'Collapse section'"
        :aria-label="`${folded.has(index) ? 'Expand' : 'Collapse'} ${sections.headings.get(index)}`" @click="toggleSection(index)">
        <Icon :name="folded.has(index) ? 'chevronRight' : 'chevronDown'" :size="14" />
      </button>
      <MarkdownPart v-if="interactive(html)" v-show="!sections?.hidden.has(index)" :html="html" :workspace-root="workspaceRoot" :nested="nested"
        :card-scope="cardScope && html.includes('reply-app') ? `${cardScope}:${index}` : undefined" />
      <div v-else v-show="!sections?.hidden.has(index)" class="markdown-part" v-stream-reveal="{ html, streaming: index === liveTail }" v-html="html" />
    </template>
  </div>
</template>

<style scoped>
.section-toggle {
  float: right;
  width: 26px;
  height: 26px;
  margin-inline-start: var(--space-sm);
  display: grid;
  place-items: center;
  color: var(--text-faint);
  border-radius: var(--radius-sm);
}
.section-toggle:is(:hover, :focus-visible, [aria-expanded="false"]) { color: var(--accent); background: var(--hover); }
.prose :deep(.code-head > span) {
  font-family: var(--font-mono);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.prose :deep(.code-block pre), .prose :deep(table) { scrollbar-width: thin; }
.prose :deep(.code-block pre) { font-variant-ligatures: none; line-height: 1.55; }
.prose :deep(:is(th, td)) { max-width: 32ch; line-height: 1.48; }
@media (prefers-reduced-motion: no-preference) {
  .prose :deep(.stream-reveal) {
    animation: stream-reveal var(--stream-duration) var(--ease) both;
  }
}
@keyframes stream-reveal {
  from { opacity: 0.55; }
  to { opacity: 1; }
}
</style>
