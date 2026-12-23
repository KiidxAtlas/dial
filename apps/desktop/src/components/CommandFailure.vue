<script setup lang="ts">
import { computed } from 'vue';
import { snapshot } from '../bridge';
import { commandLens } from '../commandLens';
import type { ToolEntry } from '../types';
import { showFile } from '../workspace';

// A folded run and a single receipt share one diagnostic. Once opened, the
// individual highlights take over, including the evidence for retired failures.
const props = defineProps<{ tools: ToolEntry[]; recovered?: Set<string> }>();
const failure = computed(() => {
  for (const tool of props.tools) {
    if (props.recovered?.has(tool.key) || (tool.activity !== 'run' && tool.activity !== 'verify')) continue;
    if (tool.outcome !== 'commandFailed' && tool.outcome !== 'checkFailed' && !(tool.state === 'failed' && !tool.outcome)) continue;
    const first = commandLens(tool, snapshot.value?.workspace?.root ?? '')?.rows[0];
    if (first?.kind === 'Errors' || first?.kind === 'Failed tests') return first;
  }
});
</script>

<template>
  <div v-if="failure" class="diagnostic mono">
    <span :title="failure.text">{{ failure.message ?? failure.text }}</span>
    <button v-if="failure.file" class="truncate" :aria-label="`Open ${failure.file.path}:${failure.file.line}`"
      :title="`${failure.file.path}:${failure.file.line}`"
      @click="showFile(failure.file.path, { start: failure.file.line, end: failure.file.line }, $event.currentTarget as HTMLElement)">
      {{ failure.file.path }}:{{ failure.file.line }}
    </button>
  </div>
</template>

<style scoped>
.diagnostic {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 0 var(--space-sm-md);
  padding-left: calc(14px + var(--space-sm));
  font-size: var(--text-xs);
  line-height: 1.55;
}
.diagnostic span {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
  overflow-wrap: anywhere;
  color: var(--danger);
  user-select: text;
  -webkit-user-select: text;
}
button { max-width: 100%; color: var(--text-muted); text-decoration: underline; text-underline-offset: 3px; }
button:hover, button:focus-visible { color: var(--accent); }
button:focus-visible { outline: 1px solid var(--focus-border); border-radius: var(--radius-sm); }
</style>
