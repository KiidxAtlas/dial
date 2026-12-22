<script setup lang="ts">
import { computed } from 'vue';
import type { TextMatch } from '../chatFind';
import FindText from './FindText.vue';
import Icon from './Icon.vue';

const props = defineProps<{ message: string; match?: TextMatch | null }>();
const steering = 'Steering received; continuing with the new instruction.';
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
  <div class="work-notice">
    <FindText v-if="match" :text="message" :match="match" />
    <details v-else-if="summary" :key="message" class="long-note">
      <summary><Icon name="chevronRight" :size="12" /><span class="truncate">{{ summary }}</span></summary>
      <div>{{ message }}</div>
    </details>
    <span v-else>{{ message === steering ? 'Instruction received' : message }}</span>
  </div>
</template>

<style scoped>
.work-notice { min-width: 0; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; }
.long-note { min-width: 0; width: 100%; color: var(--text-muted); }
summary { display: flex; align-items: center; gap: var(--space-xs-sm); cursor: pointer; list-style: none; min-height: 28px; width: fit-content; max-width: 100%; border-radius: var(--radius-sm); }
summary::-webkit-details-marker { display: none; }
summary:hover, details[open] summary { color: var(--text); }
summary:focus-visible { outline: 1px solid var(--focus-border); }
summary svg { flex: none; }
details[open] svg { transform: rotate(90deg); }
details > div { margin-block: var(--space-xs); padding: var(--space-sm) var(--space-md); background: var(--glass-soft); border-radius: var(--radius-sm); white-space: pre-wrap; }
</style>
