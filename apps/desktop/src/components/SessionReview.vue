<script setup lang="ts">
import { computed, ref } from 'vue';
import { engine, showToast } from '../bridge';
import { readable } from '../engineTools';
import { NUDGES, type Nudge } from '../nudges';
import { ui } from '../ui';
import type { OpenSnapshot } from '../types';

const props = defineProps<{ snap: OpenSnapshot }>();
const sending = ref(false);
const ready = () => props.snap.connection.state === 'live' && !props.snap.historyLoading
  && !!props.snap.sessionId && props.snap.engineId != null;
const rows = computed(() => NUDGES.map(category => ({
  category,
  metric: props.snap.sessionReview?.metrics.find(m => m.label === category.label),
})));

async function nudge(category: Nudge) {
  const { workspace, sessionId, engineId, turnRunning } = props.snap;
  if (!ready() || !turnRunning || sending.value) return;
  sending.value = true;
  try {
    await engine.steer(category.guidance, { workspaceRoot: workspace.root, sessionId, engineId });
    showToast(`${category.label} nudge queued for the next turn step.`);
  } catch (error) {
    showToast(`Could not send nudge: ${readable(error)}`);
  } finally {
    sending.value = false;
  }
}
</script>

<template>
  <section class="session-review" aria-label="Chat behavior">
    <header>
      <strong>Chat behavior</strong>
      <span v-if="snap.sessionReview?.critical" class="review-status">Review threshold reached</span>
    </header>
    <p v-if="!snap.sessionReview">Waiting for the first model or tool observation.</p>
    <p v-else>Across this chat: longest visible reasoning and cumulative tool rates. Higher bars show more of each signal; Actions / reads shows read imbalance.</p>
    <p v-if="snap.sessionReview?.live_reasoning_ms != null">Reasoning now · {{ (snap.sessionReview.live_reasoning_ms / 1000).toFixed(1) }}s</p>
    <p>Manual nudges are available during a turn. <button type="button" class="s-link" @click="ui.settingsTab = 'model'; ui.settingsOpen = true">Automatic nudge settings</button></p>
    <div v-for="{ category, metric } in rows" :key="category.id" class="metric">
      <div class="metric-label">
        <span>{{ category.label }}</span>
        <span v-if="metric" class="metric-score">
          {{ metric.score == null ? 'Unavailable' : `${metric.score}/100` }}
          <small v-if="metric.score != null && metric.prior != null" title="Change from previous observation">
            ({{ metric.score > metric.prior ? '+' : '' }}{{ metric.score - metric.prior }})
          </small>
        </span>
        <button type="button" class="nudge" :aria-label="`Nudge: ${category.label}`"
          :disabled="!ready() || !snap.turnRunning || sending" @click="nudge(category)">Nudge</button>
      </div>
      <div v-if="metric" class="track" :class="{ unavailable: metric.score == null }" aria-hidden="true">
        <div class="fill" :style="{ width: `${metric.score ?? 0}%` }" />
      </div>
    </div>
    <details v-if="snap.sessionReview">
      <summary>Observed details</summary>
      <dl>
        <template v-for="item in snap.sessionReview.metrics" :key="item.label">
          <dt>{{ item.label }}</dt>
          <dd>{{ item.detail }}</dd>
        </template>
      </dl>
    </details>
  </section>
</template>

<style scoped>
.session-review { padding: var(--space-md); border-bottom: 1px solid var(--border); font-size: var(--text-xs); }
header, .metric-label { display: flex; justify-content: space-between; gap: var(--space-sm); }
header strong { font-size: var(--text-base); }
p, dd, small { color: var(--muted); }
p { margin: 5px 0 10px; }
.metric { margin: 7px 0; }
.metric-label { font-variant-numeric: tabular-nums; }
.metric-label { align-items: center; }
.metric-score { margin-left: auto; }
.nudge { margin-left: auto; border: 1px solid var(--border); border-radius: var(--radius-xs); padding: 3px 7px; }
.metric-score + .nudge { margin-left: 0; }
.nudge:disabled { opacity: var(--disabled); }
.track { height: 5px; margin-top: var(--space-xs); border-radius: var(--radius-xs); background: color-mix(in srgb, currentColor 14%, transparent); overflow: hidden; }
.fill { height: 100%; border-radius: inherit; background: var(--accent, currentColor); }
.unavailable { opacity: .5; }
.review-status { font-size: var(--text-xs); }
summary { cursor: pointer; margin-top: 9px; }
dt { font-weight: 600; }
dd { margin: 2px 0 7px; overflow-wrap: anywhere; }
</style>
