<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue';
import { createMarkdownStream } from '../markdown';
import { vStreamReveal } from '../streamReveal';
import MarkdownPart from './MarkdownPart.vue';
import Icon from './Icon.vue';
import { moveBlocks, still } from '../disclosure';

/** `nested`: Markdown inside an interactive card, which does not mount cards of its own. */
const props = defineProps<{ text: string; workspaceRoot: string; cardScope?: string; streaming?: boolean; nested?: boolean }>();
const render = createMarkdownStream();

// Gather token fragments into short phrases, but never wait for a slow provider.
// The source for copy/find isn't delayed, and completion and corrections flush immediately.
const shown = ref(props.text);
let frame = 0;
let timer = 0;
function cancelPaint() {
  cancelAnimationFrame(frame);
  clearTimeout(timer);
  frame = timer = 0;
}
function schedulePaint() {
  // Hidden webviews can suspend animation frames indefinitely.
  if (document.hidden) {
    cancelPaint();
    shown.value = props.text;
    return;
  }
  clearTimeout(timer);
  timer = 0;
  frame = requestAnimationFrame(() => {
    frame = 0;
    shown.value = props.text;
  });
}
watch([() => props.text, () => props.streaming, () => props.cardScope, () => props.workspaceRoot],
  ([text, streaming, scope, root], [, , lastScope, lastRoot]) => {
    if (!streaming || lastScope !== scope || lastRoot !== root || !text.startsWith(shown.value)) {
      cancelPaint();
      shown.value = text;
    } else if (!frame && text !== shown.value) {
      const added = text.slice(shown.value.length);
      if (!shown.value || added.length >= 32 || /[\n.!?。！？,;:]|\S+\s+\S+\s+\S+\s/u.test(added)) schedulePaint();
      else if (!timer) timer = window.setTimeout(schedulePaint, 80);
    }
  });
onBeforeUnmount(cancelPaint);

const parts = computed(() => render(shown.value, !!props.streaming));
const liveTail = computed(() => props.streaming ? parts.value.length - 1 : -1);

// Top-level blocks are already isolated by the Markdown renderer. Collapse only on
// request: never hide warnings automatically, split a list or remount a live card.
const folded = ref(new Set<number>());
const depths = ['Essential', 'Conversational', 'In depth'] as const;
type Depth = typeof depths[number];
const depth = ref<Depth>('In depth');
const revealed = ref(new Set<number>());
function chooseDepth(value: Depth) {
  stopMoving();
  depth.value = value;
  revealed.value.clear();
  folded.value.clear();
}

// Extractive views only: preserve complete blocks, section leads, warnings and
// the closing paragraph. Never replace the underlying Markdown or unmount cards.
const reading = computed(() => {
  if (props.nested || props.streaming || shown.value.length < 600) return null;
  const proseIndices: number[] = [];
  const leads = new Set<number>();
  let nextLead = true;
  parts.value.forEach((html, index) => {
    if (/^<h[1-6][ >]/.test(html)) nextLead = true;
    if (!html.startsWith('<p>') || interactive(html)) return;
    if (nextLead || /<strong>|\b(?:warning|caution|important|risk|unsafe|do not|never|uncertain|failed)\b/i.test(html)) leads.add(index);
    nextLead = false;
    proseIndices.push(index);
  });
  const last = proseIndices.at(-1);
  if (last === undefined) return null;
  leads.add(last);
  const details = proseIndices.filter(i => !leads.has(i));
  if (details.length < 2) return null;
  // Keep the first supporting paragraph in each run in the middle view.
  const extra = details.filter((i, n) => n > 0 && details[n - 1] === i - 1);
  return { details, extra: extra.length ? extra : details.slice(Math.ceil(details.length / 2)) };
});
/** Folded blocks still on screen while they close. */
const leaving = ref(new Set<number>());
const prose = ref<HTMLElement | null>(null);
let halt: (() => void) | null = null;
function stopMoving() {
  halt?.();
  halt = null;
  leaving.value = new Set();
}
onBeforeUnmount(stopMoving);
watch([() => props.text, () => props.workspaceRoot, () => props.cardScope], () => chooseDepth('In depth'));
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
const excerpts = computed(() => {
  const hidden = new Set<number>();
  const runs = new Map<number, number[]>();
  if (depth.value !== 'In depth' && reading.value) {
    let start = -1;
    for (const i of depth.value === 'Essential' ? reading.value.details : reading.value.extra) {
      if (sections.value?.hidden.has(i) || revealed.value.has(i)) continue;
      if (!hidden.has(i - 1)) {
        start = i;
        runs.set(start, []);
      }
      runs.get(start)!.push(i);
      hidden.add(i);
    }
  }
  return { hidden, runs };
});
const gone = (index: number) => (excerpts.value.hidden.has(index) || !!sections.value?.hidden.has(index)) && !leaving.value.has(index);
function expandRun(index: number) {
  for (const i of excerpts.value.runs.get(index) ?? []) revealed.value.add(i);
  nextTick(() => {
    const first = prose.value?.querySelector<HTMLElement>(`[data-part="${index}"] > p`);
    if (first) {
      first.tabIndex = -1;
      first.focus({ preventScroll: true });
    }
  });
}
async function toggleSection(index: number) {
  stopMoving();
  const before = new Set(sections.value?.hidden);
  const opening = folded.value.delete(index);
  if (!opening) folded.value.add(index);
  const root = prose.value;
  if (!root || still(root)) return;
  const after = sections.value?.hidden ?? new Set<number>();
  const moved = opening ? [...before].filter(i => !after.has(i)) : [...after].filter(i => !before.has(i));
  if (!opening) leaving.value = new Set(moved);
  await nextTick();
  // A part is `display: contents`; its blocks carry the height.
  const blocks = moved.flatMap(i => [...root.querySelectorAll<HTMLElement>(`:scope > [data-part="${i}"] > *`)]);
  halt = moveBlocks(blocks, opening, () => { halt = null; leaving.value = new Set(); });
}
// Ordinary fragments need neither mounted content nor horizontal scroll tracking.
const interactive = (html: string) => /(?:<table\b|class="(?:code-block|reply-app|reply-diagram)"|<(?:img|span) [^>]*data-workspace-(?:image|media)=)/.test(html);
</script>

<template>
  <div ref="prose" class="prose" :class="{ answer: !nested, live: streaming }">
    <div v-if="reading" class="depth" role="group" aria-label="Reading depth">
      <button v-for="(label, i) in depths" :key="label" class="depth-option" :aria-pressed="depth === label"
        :title="['Opening and closing paragraphs with section leads', 'Include supporting paragraphs', 'Show the full answer'][i]"
        @click="chooseDepth(label)">{{ label }}</button>
    </div>
    <template v-for="(html, index) in parts" :key="index" v-memo="[html, index === liveTail, workspaceRoot, cardScope, nested, sections?.headings.has(index), gone(index), folded.has(index), excerpts.runs.get(index)?.length]">
      <button v-if="excerpts.runs.has(index)" class="read-more" @click="expandRun(index)">
        <Icon name="chevronRight" :size="14" /> Show {{ excerpts.runs.get(index)!.length }} {{ excerpts.runs.get(index)!.length === 1 ? 'paragraph' : 'paragraphs' }}
      </button>
      <button v-if="sections?.headings.has(index)" v-show="!gone(index)" class="section-toggle"
        :aria-expanded="!folded.has(index)" :title="folded.has(index) ? 'Expand section' : 'Collapse section'"
        :aria-label="`${folded.has(index) ? 'Expand' : 'Collapse'} ${sections.headings.get(index)}`" @click="toggleSection(index)">
        <Icon :name="folded.has(index) ? 'chevronRight' : 'chevronDown'" :size="14" />
      </button>
      <MarkdownPart v-if="interactive(html)" v-show="!gone(index)" :data-part="index" :html="html" :workspace-root="workspaceRoot" :nested="nested"
        :card-scope="cardScope && html.includes('reply-app') ? `${cardScope}:${index}` : undefined" />
      <div v-else v-show="!gone(index)" :data-part="index" class="markdown-part" v-stream-reveal="{ html, streaming: index === liveTail }" v-html="html" />
    </template>
  </div>
</template>

<style scoped>
.answer > .markdown-part :deep(> :is(p, ul, ol, blockquote)) { max-inline-size: 68ch; }
.answer > .markdown-part :deep(> p) { text-wrap: pretty; }
.answer > .markdown-part[data-part="0"] :deep(> p:only-child) {
  color: var(--text-strong);
  font-size: var(--reading-lead-size);
  line-height: 1.55;
  letter-spacing: -.008em;
  font-weight: 500;
}
.answer.live :deep(:is(.reply-app, .reply-diagram)[aria-busy]) {
  min-block-size: 8em;
  display: grid;
  align-content: center;
}
.depth {
  display: flex;
  gap: var(--space-xs);
  flex-wrap: wrap;
  margin-bottom: var(--space-md);
  border-bottom: 1px solid var(--border);
  max-inline-size: 68ch;
}
.depth-option, .read-more {
  color: var(--text-muted);
  font: 500 var(--text-sm)/1.5 var(--font-ui);
  padding: var(--space-xs-sm) var(--space-sm);
}
.depth-option { border-bottom: 2px solid transparent; }
.depth-option[aria-pressed="true"] { color: var(--text-strong); border-color: var(--accent); }
.depth-option:hover, .read-more:hover { color: var(--text-strong); background: var(--hover); }
.read-more { display: flex; align-items: center; gap: var(--space-xs); margin: -.5em 0 1em; }
.read-more svg { color: var(--accent); }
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
