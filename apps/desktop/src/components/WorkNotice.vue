<script setup lang="ts">
import { computed } from 'vue';
import type { TextMatch } from '../chatFind';
import FindText from './FindText.vue';
import Icon, { PATHS } from './Icon.vue';

type IconName = keyof typeof PATHS;

const props = defineProps<{ message: string; kind?: string | null; match?: TextMatch | null }>();
const steering = 'Steering received; continuing with the new instruction.';
/** Fallbacks and outages change what the reader can rely on, so they stand apart from routine notes. */
const attention = computed(() => props.kind === 'model' || props.kind === 'retry'
  || (props.kind === 'omni' && /^Omni · (?:Offline|Strategy: unavailable)/.test(props.message)));
const ICONS: Record<string, IconName> = {
  omni: 'brain', skill: 'book', tools: 'gear', plan: 'list', coach: 'sparkle', hook: 'link', verification: 'check',
  subagent: 'identity', learning: 'bookmark', compaction: 'compress', steering: 'pencil', wait: 'activity',
};
const icon = computed<IconName | null>(() => attention.value ? 'refresh' : ICONS[props.kind ?? ''] ?? null);
/** The decision model's advice for the turn, in the reader's words rather than its label. */
const APPROACHES: Record<string, string> = {
  focused: 'start with the affected code and its tests',
  cross_module: 'follow the change across connected parts',
  history: 'compare with earlier versions',
  parallel: 'split independent parts where possible',
  visual: 'check how it looks on screen',
};
const approach = computed(() => props.kind === 'omni' ? /^Omni · Strategy: (.+)$/.exec(props.message)?.[1] : undefined);
/** Commands the engine quotes in backticks, set as code. */
const wording = computed(() => {
  if (props.message === steering) return 'Instruction received';
  if (approach.value === 'unavailable') return 'Suggested approach unavailable; continuing without it';
  return approach.value ? `Suggested approach · ${APPROACHES[approach.value] ?? approach.value}` : props.message;
});
/** "Omni · Strategy: focused" names its source first; set that apart from what it says. */
const source = computed(() => /^([A-Z][\w ]{1,18}) · (?=\S)/.exec(wording.value));
const parts = computed(() => wording.value.slice(source.value?.[0].length ?? 0).split(/`([^`]+)`/));
const summary = computed(() => {
  const text = props.message.trim();
  const files = /^Changed files this turn: (\d+)\b/.exec(text);
  if (files) return `${files[1]} ${files[1] === '1' ? 'file' : 'files'} changed this turn`;
  const check = /^Verification (.+) not run: Unverified$/.exec(text);
  if (check) return `Check not run · ${check[1]}`;
  const deferred = 'Completion deferred: ';
  if (text.startsWith(deferred)) {
    const reason = text.slice(deferred.length).split(/\.\s|\n/, 1)[0];
    return `Completion deferred · ${reason.replace(/^Current edits have no passing applicable check: /, 'No passing check: ')}`;
  }
  return text.length > 180 ? text.split(/\.\s|\n/, 1)[0] : '';
});
</script>

<template>
  <div class="work-notice" :class="[kind && `is-${kind}`, { attention }]">
    <span class="mark" aria-hidden="true"><Icon v-if="icon" :name="icon" :size="12" /><i v-else /></span>
    <FindText v-if="match" :text="message" :match="match" />
    <details v-else-if="summary" :key="message" class="long-note">
      <summary><Icon name="chevronRight" :size="12" /><span class="truncate">{{ summary }}</span></summary>
      <div>{{ message }}</div>
    </details>
    <span v-else class="words"><span v-if="source" class="source">{{ source[1] }}<span class="sep"> · </span></span><template v-for="(part, i) in parts" :key="i"><code v-if="i % 2">{{ part }}</code><template v-else>{{ part }}</template></template></span>
  </div>
</template>

<style scoped>
.work-notice { display: flex; align-items: baseline; gap: var(--space-sm); min-width: 0; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; }
.long-note { min-width: 0; width: 100%; color: var(--text-muted); }
summary { display: flex; align-items: center; gap: var(--space-xs-sm); cursor: pointer; list-style: none; min-height: 28px; width: fit-content; max-width: 100%; border-radius: var(--radius-sm); }
summary::-webkit-details-marker { display: none; }
summary:hover, details[open] summary { color: var(--text); }
summary:focus-visible { outline: 1px solid var(--focus-border); }
summary svg { flex: none; }
details[open]:not([data-closing]) svg { transform: rotate(90deg); }
details > div { margin-block: var(--space-xs); padding: var(--space-sm) var(--space-md); background: var(--glass-soft); border-radius: var(--radius-sm); white-space: pre-wrap; }
.mark { display: grid; flex: none; place-items: center; align-self: flex-start; width: 15px; margin-inline-end: -1px; height: 1lh; color: var(--text-faint); }
.long-note + .mark, .work-notice:has(.long-note) .mark { height: 28px; }
.mark i { width: 5px; height: 5px; border-radius: 50%; background: currentColor; opacity: .7; }
.words { min-width: 0; color: var(--text-faint); }
.source { color: var(--text-muted); font-weight: 500; }
.sep { color: var(--text-faint); font-weight: 400; }
.attention :is(.words, .source, .sep) { color: inherit; }
code { padding: 1px 5px; border-radius: var(--radius-xs); background: var(--hover); color: var(--text); font: .95em var(--font-mono); }
.work-notice.attention, .attention .mark { color: var(--warning); }
</style>
