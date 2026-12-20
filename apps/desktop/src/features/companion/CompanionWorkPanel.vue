<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useDocumentVisible } from '../../documentVisible';
import type { CompanionBoardAction } from '../../bridge';
import { goToSession } from '../../sessionActions';
import type { CollabDelegation, CollabMind } from '../../types';
import { boardTime, finished, inProgress, isoTime, livenessText, needsYou, shortTime, stateLabel, stateTone } from './boardPresentation';

const props = defineProps<{
  mind: CollabMind;
  busy: boolean;
  manage: (action: CompanionBoardAction) => Promise<boolean>;
}>();
const RECENT = 5;
const showAll = ref(false);
const now = ref(Date.now() / 1000);
const latest = (a: CollabDelegation, b: CollabDelegation) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0);
const recent = computed(() => props.mind.delegations.filter(item => finished(item.state)).sort(latest));
const groups = computed(() => [
  { id: 'waiting', title: 'Needs you', rows: props.mind.delegations.filter(needsYou), more: 0 },
  { id: 'active', title: 'Running & queued', rows: props.mind.delegations.filter(inProgress), more: 0 },
  { id: 'idle', title: 'Stalled', rows: props.mind.delegations.filter(item => item.state === 'idle'), more: 0 },
  { id: 'unknown', title: 'Status unknown', rows: props.mind.delegations.filter(item => item.state === 'unknown'), more: 0 },
  { id: 'recent', title: 'Recent', rows: showAll.value ? recent.value : recent.value.slice(0, RECENT), more: recent.value.length - RECENT },
]);
const visible = useDocumentVisible();
// Only live activity ages show seconds. Relative update times change by minutes.
watch(() => {
  if (!visible.value || !props.mind.delegations.length) return 0;
  return groups.value.some(group => group.rows.some(item => item.liveness?.lastActivityAt != null)) ? 1000 : 60_000;
}, (period, _, onCleanup) => {
  if (!period) return;
  const tick = () => { now.value = Date.now() / 1000; };
  tick();
  const clock = window.setInterval(tick, period);
  onCleanup(() => window.clearInterval(clock));
}, { immediate: true });
</script>

<template>
  <div>
    <div class="companion-panel-head"><h2>Working on</h2></div>
    <p class="companion-hint">Sessions Companion handed off. Open one to follow along or answer it.</p>
    <p v-if="!mind.delegations.length" class="companion-empty">Nothing delegated yet. When Companion hands off a task, it appears here with its progress.</p>
    <template v-for="group in groups" :key="group.id">
      <section v-if="group.rows.length" class="companion-section" :aria-labelledby="`companion-work-${group.id}`">
        <div class="companion-section-head"><h3 :id="`companion-work-${group.id}`">{{ group.title }}</h3><span class="companion-tally">{{ group.id === 'recent' ? recent.length : group.rows.length }}</span></div>
        <ul class="companion-list">
          <li v-for="item in group.rows" :key="item.id" class="companion-row" :class="{ 'needs-you': needsYou(item) }">
            <div class="companion-row-head">
              <span :id="`companion-delegation-${item.id}`" class="companion-title" :title="item.goal">{{ item.goal }}</span>
              <span class="companion-meta">
                <span class="companion-chip" :data-tone="stateTone(item.state)">{{ item.state === 'running' && item.startedAt === null ? 'Starting' : stateLabel[item.state] ?? item.state }}</span>
                <time :datetime="isoTime(item.updatedAt)" :title="`Started ${boardTime(item.startedAt)} · Status updated ${boardTime(item.updatedAt)}`">{{ shortTime(item.updatedAt, now) }}</time>
              </span>
            </div>
            <p v-if="item.summary" class="companion-detail" :title="item.summary">{{ item.summary }}</p>
            <p v-if="item.liveness" class="companion-detail companion-liveness">{{ livenessText(item.liveness, now) }}</p>
            <div class="companion-actions">
              <button v-if="item.sessionId" type="button" class="btn btn-secondary" :aria-describedby="`companion-delegation-${item.id}`" @click="goToSession({ id: item.sessionId })">Open session</button>
              <button v-if="item.state === 'running' || needsYou(item)" type="button" class="btn btn-quiet" :aria-describedby="`companion-delegation-${item.id}`" :disabled="busy" @click="manage({ kind: 'stopDelegation', id: item.id })">Stop session</button>
              <button v-else-if="finished(item.state)" type="button" class="btn btn-quiet" :aria-describedby="`companion-delegation-${item.id}`" :disabled="busy" @click="manage({ kind: 'removeDelegation', id: item.id })">Remove from list</button>
            </div>
          </li>
        </ul>
        <div v-if="group.more > 0" class="companion-actions">
          <button type="button" class="btn btn-quiet" :aria-expanded="showAll" @click="showAll = !showAll">{{ showAll ? 'Show fewer' : `Show ${group.more} older` }}</button>
        </div>
      </section>
    </template>
  </div>
</template>
