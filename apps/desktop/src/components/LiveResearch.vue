<script setup lang="ts">
import { computed, ref } from 'vue';
import type { Entry, ToolEntry } from '../types';
import { researchEvidence } from '../webSearch';
import { draftResearch } from '../researchAction';
import SearchEvidence from './SearchEvidence.vue';
import Icon from './Icon.vue';

const props = defineProps<{ entries: readonly Entry[]; start: number }>();
const open = ref(false);
const tools = computed(() => props.entries.slice(props.start + 1).filter((entry): entry is ToolEntry => entry.kind === 'tool'));
const searches = computed(() => tools.value.filter(t => t.activity === 'webSearch'));
const evidence = computed(() => searches.value.length ? researchEvidence([...tools.value].reverse()) : null);
const pending = computed(() => searches.value.filter(t => t.state === 'running'));
const failed = computed(() => searches.value.filter(t => t.state === 'failed').length);
const stage = computed(() => {
  if (pending.value.length) return 'Searching';
  const current = [...tools.value].reverse().find(t => t.state === 'running');
  if (current?.activity === 'web') return 'Reading';
  if (current?.check || current?.activity === 'verify') return 'Checking locally';
  if (current?.activity === 'edit' || current?.activity === 'write') return 'Editing';
  return 'Research';
});
</script>

<template>
  <details v-if="searches.length" class="investigation" @toggle="open = ($event.target as HTMLDetailsElement).open">
    <summary>
      <Icon name="globe" :size="14" />
      <span role="status">{{ stage }}<template v-if="evidence"> · {{ evidence.label }}</template><template v-if="failed"> · {{ failed }} failed</template></span>
      <Icon name="chevronDown" :size="12" />
    </summary>
    <template v-if="open">
      <div v-for="tool of pending" :key="tool.key" class="query">{{ tool.target || 'Waiting for results…' }}</div>
      <SearchEvidence v-if="evidence" :evidence="evidence" live />
      <button v-else class="btn btn-secondary" @click="draftResearch('Focus on the primary source and flag missing evidence. Stop searching when the answer is clear.')">Steer research…</button>
    </template>
  </details>
</template>

<style scoped>
.investigation { margin-block: var(--space-xs); color: var(--text-muted); font-size: var(--text-sm); overflow-wrap: anywhere; }
summary { display: flex; align-items: center; gap: var(--space-sm); width: fit-content; min-height: 28px; cursor: pointer; }
summary::-webkit-details-marker { display: none; }
summary:hover { color: var(--text); }
summary svg:first-child { color: var(--accent); }
[open] summary svg:last-child { transform: rotate(180deg); }
.query { padding-block: var(--space-xs); }
</style>
