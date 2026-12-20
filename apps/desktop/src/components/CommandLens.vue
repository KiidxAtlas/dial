<script setup lang="ts">
import { computed, ref } from 'vue';
import { snapshot } from '../bridge';
import { commandLens, type Highlight } from '../commandLens';
import type { ToolEntry } from '../types';
import { addToPrompt, showFile } from '../workspace';

const props = defineProps<{ tool: ToolEntry }>();
const lens = computed(() => commandLens(props.tool, snapshot.value?.workspace?.root ?? ''));
const raw = ref(false);
// Mount potentially large output on demand, then keep each view's scroll position.
const visitedRaw = ref(false);
function toggleRaw() {
  visitedRaw.value = true;
  raw.value = !raw.value;
}
const filter = ref<Highlight['kind'] | null>(null);
const groups = computed(() => {
  const counts = new Map<Highlight['kind'], number>();
  for (const row of lens.value?.rows ?? []) counts.set(row.kind, (counts.get(row.kind) ?? 0) + 1);
  return counts;
});
const visible = computed(() => lens.value?.rows.filter(row => !filter.value || !groups.value.has(filter.value) || filter.value === row.kind));
function ask(row: Highlight) {
  const file = row.file ? ` (${row.file.path}:${row.file.line})` : '';
  addToPrompt(`Help me understand this output from ${props.tool.target.slice(0, 300)}${file}:\n\n${row.text}`);
}
</script>

<template>
  <section v-if="lens" class="command-lens" aria-label="Command highlights">
    <div class="controls">
      <strong>{{ raw ? 'Raw output' : 'Highlights' }}</strong>
      <small v-if="lens.clipped && !raw">Partial · see raw output</small>
      <button class="btn btn-ghost" @click="toggleRaw">{{ raw ? 'Highlights' : 'Raw output' }}</button>
    </div>
    <div v-show="!raw">
      <div v-if="groups.size > 1" class="controls" role="group" aria-label="Filter highlights">
        <button v-for="[kind, count] in groups" :key="kind" class="btn btn-ghost" :aria-pressed="filter === kind"
          @click="filter = filter === kind ? null : kind">{{ kind }} · {{ count }}</button>
      </div>
      <ul tabindex="0" aria-label="Reported output">
        <li v-for="(row, index) in visible" :key="index">
          <span class="mono" :class="{ error: row.kind === 'Errors' || row.kind === 'Failed tests' }">{{ row.text }}</span>
          <button v-if="row.file" class="btn btn-ghost" :aria-label="`Open ${row.file.path}:${row.file.line}`" @click="showFile(row.file.path, { start: row.file.line, end: row.file.line }, $event.currentTarget as HTMLElement)">{{ row.file.path }}:{{ row.file.line }}</button>
          <button v-else class="btn btn-ghost ask" :aria-label="`Ask about ${row.text}`" @click="ask(row)">Ask</button>
        </li>
      </ul>
    </div>
  </section>
  <slot v-if="!lens" />
  <div v-else-if="visitedRaw" v-show="raw"><slot /></div>
</template>

<style scoped>
.command-lens { font-size: var(--text-sm); min-width: 0; }
.controls, li { display: flex; align-items: center; flex-wrap: wrap; gap: var(--space-xs-sm); padding-block: var(--space-xs); }
strong { margin-right: auto; }
small { color: var(--text-muted); }
.btn { max-width: 100%; min-height: 24px; height: auto; white-space: normal; overflow-wrap: anywhere; font-size: var(--text-xs); }
.btn[aria-pressed="true"] { color: var(--accent); background: var(--hover); }
ul { margin: 0; padding: 0; max-height: 280px; overflow: auto; }
li:hover, li:focus-within { background: var(--hover); }
@media (hover: hover) and (pointer: fine) {
  li:not(:hover, :focus-within) .ask { opacity: 0; }
}
@media (any-pointer: coarse) {
  li:not(:hover, :focus-within) .ask { opacity: 1; }
}
li span { flex: 1 1 16rem; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; }
.error { color: var(--danger); }
:focus-visible { outline: 1px solid var(--focus-border); outline-offset: -1px; }
</style>
