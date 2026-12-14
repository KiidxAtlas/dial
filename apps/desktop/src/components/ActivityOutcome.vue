<script setup lang="ts">
import { computed } from 'vue';
import type { TurnChangeset, TurnFiles } from '../types';

const props = defineProps<{ running: boolean; historyLoading: boolean; turnFiles?: Record<number, TurnFiles> }>();

const latest = computed(() => {
  let index = -1;
  let result: TurnChangeset | null = null;
  for (const [key, receipt] of Object.entries(props.turnFiles ?? {})) {
    if (Number(key) > index) {
      index = Number(key);
      result = receipt.changeset?.outcome ? receipt.changeset : null;
    }
  }
  return result;
});
const status = computed(() => {
  const value = latest.value?.outcome.replace(/_/g, ' ') ?? '';
  return value.charAt(0).toUpperCase() + value.slice(1);
});
const checks = computed(() => {
  const summary = latest.value?.summary;
  if (!summary) return '';
  return [
    [summary.checks_passed, 'passed'],
    [summary.checks_failed, 'failed'],
    [summary.checks_stale, 'stale'],
    [summary.checks_not_run, 'not run'],
  ].filter(([count]) => count).map(([count, label]) => `${count} ${label}`).join(' · ')
    || 'No checks recorded';
});
</script>

<template>
  <section class="activity-outcome" aria-label="Outcome">
    <header>
      <strong>Outcome</strong>
      <span v-if="running">Turn in progress</span>
    </header>
    <p v-if="historyLoading">Loading recorded outcomes…</p>
    <template v-else-if="latest">
      <dl>
        <div><dt>Last recorded turn</dt><dd>{{ status }}</dd></div>
        <div v-if="checks"><dt>Verification</dt><dd :class="{ failed: latest.summary.checks_failed > latest.summary.pre_existing_failures }">{{ checks }}</dd></div>
      </dl>
    </template>
    <p v-else>No recorded outcome yet.</p>
  </section>
</template>

<style scoped>
.activity-outcome { padding: var(--space-md); border-bottom: 1px solid var(--border); font-size: 12px; }
header, dl div { display: flex; justify-content: space-between; gap: var(--space-sm); }
header strong { font-size: 13px; }
dt, p { color: var(--text-muted); }
header span { color: var(--accent); }
.failed { color: var(--danger); font-weight: 560; }
p, dl { margin: 5px 0 0; }
dl div + div { margin-top: var(--space-xs); }
dd { margin: 0; text-align: end; overflow-wrap: anywhere; }
</style>
