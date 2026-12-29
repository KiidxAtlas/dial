<script setup lang="ts">
// What the open console is printing now: readings as charts, otherwise its last lines.
import { computed, onMounted } from 'vue';
import { boardLive, followBoardConsole } from '../../boardLive';
import { boardSignals } from '../../boardSignals';

onMounted(followBoardConsole);
const signals = computed(() => boardSignals(boardLive.text.slice(-6000)));
const lines = computed(() => boardLive.text.slice(-2000).split('\n').map(l => l.trimEnd()).filter(Boolean).slice(-3));
</script>

<template>
  <section v-if="boardLive.path" class="live" aria-label="Live from the board">
    <header><small><i aria-hidden="true" />Live from {{ boardLive.path.replace('/dev/', '') }}</small><slot /></header>
    <div v-if="signals.length" class="signals">
      <figure v-for="s in signals" :key="s.name">
        <figcaption>{{ s.name }}</figcaption><strong>{{ s.last }}</strong>
        <svg viewBox="0 0 100 30" preserveAspectRatio="none" aria-hidden="true"><polyline :points="s.points" /></svg>
        <small>{{ s.min }} to {{ s.max }}</small>
      </figure>
    </div>
    <pre v-else-if="lines.length">{{ lines.join('\n') }}</pre>
    <p v-else>Connected. Nothing printed yet.</p>
  </section>
</template>

<style scoped>
header { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); }
.live { display: grid; gap: var(--space-sm); min-width: 0; }
small, p { margin: 0; font-size: 12px; color: var(--text-muted); }
i { display: inline-block; width: 7px; height: 7px; margin-right: 7px; border-radius: 50%; background: var(--success); }
.signals { display: grid; grid-template-columns: repeat(auto-fit, minmax(120px, 1fr)); gap: var(--space-sm); }
figure { margin: 0; padding: var(--space-sm-md); border-radius: var(--radius-sm); background: var(--bg); min-width: 0; }
figcaption { font-size: 12px; color: var(--text-muted); } strong { font-size: 24px; font-weight: 600; color: var(--text-strong); font-variant-numeric: tabular-nums; }
svg { display: block; width: 100%; height: 36px; margin: var(--space-xs) 0; } polyline { fill: none; stroke: var(--teal); stroke-width: 2; vector-effect: non-scaling-stroke; }
pre { margin: 0; padding: var(--space-sm); border-radius: var(--radius-sm); background: var(--bg); font: 12px/1.5 var(--font-mono, monospace); white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
