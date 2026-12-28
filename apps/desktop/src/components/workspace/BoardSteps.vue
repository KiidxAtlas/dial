<script setup lang="ts">
// What Dial did with the board this turn: the latest step in one line, the rest on demand.
import { computed, ref } from 'vue';
import type { AgentBoardStep } from '../../workspace';
import Icon from '../Icon.vue';

const props = defineProps<{ steps: AgentBoardStep[] }>();
defineEmits<{ clear: [] }>();
const open = ref(false);
const latest = computed(() => [...props.steps].reverse().find(s => s.state === 'running') ?? props.steps[props.steps.length - 1]);
const STATE = { running: 'Running', done: 'Done', failed: 'Failed' } as const;
</script>

<template>
  <section class="steps" :class="latest.state" aria-label="Dial’s work on the board">
    <header>
      <p role="status">
        <i v-if="latest.state === 'running'" class="pulse" aria-hidden="true" /><Icon v-else :name="latest.state === 'done' ? 'check' : 'cross'" :size="13" aria-hidden="true" />
        <span>Dial: {{ latest.text }}<span class="sr"> · {{ STATE[latest.state] }}</span></span>
      </p>
      <button v-if="steps.length > 1" :aria-expanded="open" @click="open = !open">{{ open ? 'Hide' : `${steps.length} steps` }}</button>
      <button v-if="latest.state !== 'running'" class="icon" title="Clear" aria-label="Clear Dial’s steps" @click="$emit('clear')"><Icon name="cross" :size="12" /></button>
    </header>
    <ol v-if="open && steps.length > 1">
      <li v-for="s in steps" :key="s.id" :class="s.state"><span>{{ s.text }}</span><small>{{ STATE[s.state] }}</small></li>
    </ol>
  </section>
</template>

<style scoped src="./boardBase.css"></style>
<style scoped>
.steps { flex: none; padding: var(--space-xs-sm) var(--space-sm-md); border-radius: var(--radius-sm); background: var(--active); --mark: var(--success); } .steps.failed { --mark: var(--danger); }
header { display: flex; align-items: center; gap: var(--space-xs-sm); } header p { flex: 1; display: flex; align-items: center; gap: var(--space-sm); color: var(--text); min-width: 0; } header p > :first-child { flex: none; color: var(--mark); }
header button { border-color: transparent; background: transparent; padding: 2px 6px; font-size: 12px; color: var(--text-muted); } header button:hover { background: var(--hover); color: var(--text); }
.pulse { width: 8px; height: 8px; border-radius: 50%; background: var(--mark); animation: pulse 1.4s ease-in-out infinite; }
@keyframes pulse { 50% { opacity: .35; } }
@media (prefers-reduced-motion: reduce) { .pulse { animation: none; } }
.sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
ol { list-style: none; margin: var(--space-xs-sm) 0 0; padding: 0; max-height: 150px; overflow: auto; font-size: 12px; }
li { display: flex; justify-content: space-between; gap: var(--space-sm); padding: 4px 0; border-top: 1px solid var(--border); overflow-wrap: anywhere; } li small { flex: none; } li.failed small { color: var(--danger); }
</style>
