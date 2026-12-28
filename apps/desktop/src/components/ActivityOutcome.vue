<script setup lang="ts">
import LoadingRows from "./LoadingRows.vue";
import { computed } from 'vue';
import type { TurnChangeset, TurnFiles } from '../types';
import { statusText } from '../activityWatch';
import { checkParts } from '../turnReview';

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
const status = computed(() => statusText(latest.value?.outcome ?? ''));
const checks = computed(() => latest.value ? checkParts(latest.value.summary) : []);
</script>

<template>
  <section class="activity-outcome" aria-label="Outcome">
    <header>
      <strong>Outcome</strong>
      <span v-if="running">Turn running</span>
    </header>
    <LoadingRows v-if="historyLoading" label="Loading recorded outcomes" :rows="1" />
    <template v-else-if="latest">
      <dl>
        <div><dt>Last recorded turn</dt><dd>{{ status }}</dd></div>
        <div><dt>Verification</dt><dd><span v-for="part in checks" :key="part.text" :class="part.tone">{{ part.text }}</span></dd></div>
      </dl>
    </template>
    <p v-else>No recorded outcome yet.</p>
  </section>
</template>

<style scoped>
.activity-outcome { padding: var(--space-md); border-bottom: 1px solid var(--border); font-size: var(--text-xs); }
header, dl div { display: flex; justify-content: space-between; gap: var(--space-sm); }
header strong { font-size: var(--text-base); }
dt, p { color: var(--text-muted); }
header span { color: var(--accent); }
.failed { color: var(--danger); font-weight: 560; }
dd span + span::before { content: ' · '; color: var(--text-muted); }
.partial { color: var(--warning); }
.passed { color: var(--success); }
p, dl { margin: 5px 0 0; }
dl div + div { margin-top: var(--space-xs); }
dd { margin: 0; text-align: end; overflow-wrap: anywhere; }
</style>
