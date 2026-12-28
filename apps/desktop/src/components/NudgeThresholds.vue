<script setup lang="ts">
/** When Dial nudges the open chat by itself. Activity shows the signals; the limits live here. */
import { reactive, watch } from 'vue';
import { changeSession } from '../engineTools';
import { NUDGES, type Nudge } from '../nudges';
import type { OpenSnapshot } from '../types';
import { localComparison } from './settings/rowComparison';
import SGroup from './settings/SGroup.vue';
import SRow from './settings/SRow.vue';

const props = defineProps<{ snap: OpenSnapshot }>();
const draft = reactive<Partial<Record<Nudge['id'], number>>>({});
const ready = () => props.snap.connection.state === 'live' && !props.snap.historyLoading
  && !!props.snap.sessionId && props.snap.engineId != null;
// Another chat's unsaved position must not show here; its queued changes come with its snapshot.
watch(() => props.snap.sessionId, () => { for (const { id } of NUDGES) delete draft[id]; });
const queued = (nudge: Nudge): number | undefined => props.snap.pendingChanges?.changes
  .find(c => c.method === 'set_session_review_threshold' && c.params.signal === nudge.id)?.params.value;
const saved = (nudge: Nudge) => queued(nudge) ?? props.snap.sessionReview?.thresholds?.[nudge.id] ?? nudge.initial;
const threshold = (nudge: Nudge) => draft[nudge.id] ?? saved(nudge);
const text = (nudge: Nudge, value = threshold(nudge)) => value ? `${value}${nudge.unit}` : 'Off';

async function save(nudge: Nudge, value: number) {
  if (ready() && value !== saved(nudge)) {
    draft[nudge.id] = value;
    await changeSession(props.snap, 'set_session_review_threshold', { session_id: props.snap.sessionId, signal: nudge.id, value }, 'Could not save threshold');
  }
  if (draft[nudge.id] === value) delete draft[nudge.id];
}
</script>

<template>
  <SGroup title="Automatic nudges for this chat" description="Dial reminds the model to move on when a signal reaches its limit. A change made during a turn applies when it ends.">
    <SRow v-for="nudge in NUDGES" :key="nudge.id" :label="nudge.label"
      v-bind="ready() ? localComparison(saved(nudge), nudge.initial, v => save(nudge, v), text(nudge, nudge.initial)) : {}">
      <span class="limit">
        <input type="range" min="0" :max="nudge.max" :step="nudge.step" :value="threshold(nudge)" :disabled="!ready()"
          :aria-label="`${nudge.label} nudge threshold`" :aria-valuetext="text(nudge)"
          @input="draft[nudge.id] = ($event.target as HTMLInputElement).valueAsNumber"
          @change="save(nudge, ($event.target as HTMLInputElement).valueAsNumber)" />
        <span class="value">{{ text(nudge) }}</span>
      </span>
    </SRow>
  </SGroup>
</template>

<style scoped>
.limit { display: inline-flex; align-items: center; gap: var(--space-sm); }
.limit input { width: 150px; margin: 0; accent-color: var(--accent); }
.value { min-width: 84px; text-align: right; color: var(--text-muted); font-size: var(--text-sm); font-variant-numeric: tabular-nums; }
</style>
