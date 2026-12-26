<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue';
import { engine, showToast } from '../bridge';
import { changeSession, readable } from '../engineTools';
import type { OpenSnapshot } from '../types';

const props = defineProps<{ snap: OpenSnapshot }>();
const categories = [
  { id: 'reasoning', label: 'Reasoning time', max: 120, step: 5, initial: 30, unit: 's', guidance: 'Consolidate what is known and take the next evidence-backed action or answer. Do not start the same deliberation again.' },
  { id: 'reads', label: 'Actions / reads', max: 10, step: 1, initial: 5, unit: ' stale reads', guidance: 'Record the settled findings, isolate the missing fact, and make one targeted call. If implementation was requested, act on settled findings; if research only, synthesize what is known.' },
  { id: 'repeats', label: 'Repeats', max: 9, step: 1, initial: 3, unit: ' repeats', guidance: 'Reuse existing results. State the current hypothesis and take a step that distinguishes it from the alternative. Rerun a check after relevant inputs change.' },
  { id: 'wandering', label: 'Wandering', max: 9, step: 1, initial: 0, unit: ' switches', guidance: 'Stop switching between lookups without new evidence. Name the missing fact and test one approach, or act on what is already known.' },
] as const;
type Category = typeof categories[number];
const draft = reactive<Partial<Record<Category['id'], number>>>({});
const sending = ref(false);
const ready = () => props.snap.connection.state === 'live' && !props.snap.historyLoading
  && !!props.snap.sessionId && props.snap.engineId != null;
// Another chat's unsaved position must not show here; its queued changes come with its snapshot.
watch(() => props.snap.sessionId, () => { for (const { id } of categories) delete draft[id]; });
const queued = (category: Category): number | undefined => props.snap.pendingChanges?.changes
  .find(c => c.method === 'set_session_review_threshold' && c.params.signal === category.id)?.params.value;
const saved = (category: Category) => queued(category) ?? props.snap.sessionReview?.thresholds?.[category.id] ?? category.initial;
const threshold = (category: Category) => draft[category.id] ?? saved(category);
const thresholdText = (category: Category) => threshold(category) ? `${threshold(category)}${category.unit}` : 'Off';
const rows = computed(() => categories.map(category => ({
  category,
  metric: props.snap.sessionReview?.metrics.find(m => m.label === category.label),
})));

async function save(category: Category, value: number) {
  if (ready() && value !== saved(category)) {
    draft[category.id] = value;
    await changeSession(props.snap, 'set_session_review_threshold', { session_id: props.snap.sessionId, signal: category.id, value }, 'Could not save threshold');
  }
  if (draft[category.id] === value) delete draft[category.id];
}

async function nudge(category: Category) {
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
  <section class="session-review" aria-label="Session behavior">
    <header>
      <strong>Session behavior</strong>
      <span v-if="snap.sessionReview?.critical" class="review-status">Review threshold reached</span>
    </header>
    <p v-if="!snap.sessionReview">Waiting for the first model or tool observation.</p>
    <p v-else>Across this session: longest visible reasoning and cumulative tool rates. Higher bars show more of each signal; Actions / reads shows read imbalance.</p>
    <p v-if="snap.sessionReview?.live_reasoning_ms != null">Reasoning now · {{ (snap.sessionReview.live_reasoning_ms / 1000).toFixed(1) }}s</p>
    <p>Auto-nudge thresholds are saved per chat; a change made during a turn applies when it ends. Manual nudges are available during a turn.</p>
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
      <label class="threshold">
        <span>Threshold</span>
        <input type="range" min="0" :max="category.max" :step="category.step" :value="threshold(category)"
          :aria-label="`${category.label} nudge threshold`" :aria-valuetext="thresholdText(category)"
          :disabled="!ready()"
          @input="draft[category.id] = ($event.target as HTMLInputElement).valueAsNumber"
          @change="save(category, ($event.target as HTMLInputElement).valueAsNumber)" />
        <span class="threshold-value">{{ thresholdText(category) }}</span>
      </label>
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
.session-review { padding: var(--space-md); border-bottom: 1px solid var(--border); font-size: 12px; }
header, .metric-label { display: flex; justify-content: space-between; gap: var(--space-sm); }
header strong { font-size: 13px; }
p, dd, small { color: var(--muted); }
p { margin: 5px 0 10px; }
.metric { margin: 7px 0; }
.metric-label { font-variant-numeric: tabular-nums; }
.metric-label { align-items: center; }
.metric-score { margin-left: auto; }
.nudge { margin-left: auto; border: 1px solid var(--border); border-radius: var(--radius-xs); padding: 3px 7px; }
.metric-score + .nudge { margin-left: 0; }
.nudge:disabled { opacity: .5; }
.threshold { display: grid; grid-template-columns: auto minmax(0, 1fr) 72px; align-items: center; gap: var(--space-xs-sm); margin-top: 5px; color: var(--muted); }
.threshold input { width: 100%; margin: 0; accent-color: var(--accent); }
.threshold-value { text-align: right; font-variant-numeric: tabular-nums; }
.track { height: 5px; margin-top: var(--space-xs); border-radius: var(--radius-xs); background: color-mix(in srgb, currentColor 14%, transparent); overflow: hidden; }
.fill { height: 100%; border-radius: inherit; background: var(--accent, currentColor); }
.unavailable { opacity: .5; }
.review-status { font-size: var(--text-xs); }
summary { cursor: pointer; margin-top: 9px; }
dt { font-weight: 600; }
dd { margin: 2px 0 7px; overflow-wrap: anywhere; }
</style>
