<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { entryKey, runItemKey, toggle, ui } from "../ui";
import JobDiscovery from './JobDiscovery.vue';
import LoadingRows from './LoadingRows.vue';
import ActivityOutcome from './ActivityOutcome.vue';
import SessionReview from './SessionReview.vue';
import ToolRun from "./ToolRun.vue";
import { keepReviews, reviewsByRun, turnReviews, type Review } from '../turnReview';
import { conversationEntries, keepRuns, toolRuns, type ToolRun as Run } from "../toolFolds";

const props = defineProps<{ snap: OpenSnapshot; active: boolean }>();

/** Newest groups first, with calls in each group kept in execution order. */
const ACTIVITY_PAGE = 50;
const activityLimit = ref(ACTIVITY_PAGE);
const activity = ref<HTMLElement>();
const sessionKey = computed(() => JSON.stringify([props.snap.workspace.root, props.snap.sessionId, props.snap.engineId]));
const activityPrefix = computed(() => `activity:${props.snap.sessionId ?? 'new'}:`);
const runs = computed<Map<number, Run>>((previous) => keepRuns(previous, toolRuns(conversationEntries(props.snap.entries), props.snap.sessionId, props.snap.turnFiles, props.snap.workspace.root)));
const reviews = computed<Map<number, Review[]>>((previous) => keepReviews(previous, turnReviews(props.snap.entries, props.snap.turnRunning, props.snap.turnFiles, props.snap.workspace.root)));
const runReviews = computed(() => reviewsByRun(runs.value, reviews.value));
// Plan and Workers already show these updates. Never hide mixed groups, messages,
// failures, live work or an explicit inspection from the transcript.
const includeUpdates = ref(false);
const updates = computed(() => new Set([...runs.value.values()].filter(run =>
  run.items.every(({ entry }) => entry.kind === 'tool' && entry.state === 'succeeded'
    && (entry.activity === 'plan' || entry.activity === 'workers')))));
const groups = computed(() => [...runs.value.values()].reverse().filter(run => includeUpdates.value || !updates.value.has(run)));
const visibleGroups = computed(() => groups.value.slice(0, activityLimit.value));
const stalled = computed(() => props.snap.connection.state === 'failed' || props.snap.connection.state === 'ended');
const counts = computed(() => {
  // Speech is shown as messages, not listed or counted again as calls.
  const totals = { running: 0, succeeded: 0, failed: 0, unknown: 0 };
  for (const run of groups.value) for (const tool of run.tools) totals[tool.state]++;
  return totals;
});
const thoughtKey = (index: number) => entryKey(props.snap.sessionId, 'activity-thought', index);
const reasoningOpen = (index: number) => ui.expanded.has(thoughtKey(index));
function groupKey(run: Run) {
  return run.items.length === 1 ? runItemKey(props.snap.sessionId, run.items[0], activityPrefix.value) : activityPrefix.value + run.key;
}
function toggleGroup(run: Run, event: MouseEvent) {
  const open = !ui.expanded.has(groupKey(run));
  for (const group of event.altKey ? visibleGroups.value : [run]) {
    const key = groupKey(group);
    if (open) ui.expanded.add(key);
    else ui.expanded.delete(key);
  }
}
watch([() => props.snap.workspace.root, () => props.snap.sessionId], () => { activityLimit.value = ACTIVITY_PAGE; includeUpdates.value = false; });
watch(() => ui.activityRequest, async (request) => {
  if (!request) return;
  ui.activityRequest = null;
  const { index } = request;
  const contains = (run: Run) => run.start <= index && index <= run.end;
  if ([...updates.value].some(contains)) includeUpdates.value = true;
  const at = groups.value.findIndex(contains);
  if (at < 0) return;
  activityLimit.value = Math.max(activityLimit.value, at + 1);
  const run = groups.value[at];
  ui.expanded.add(groupKey(run));
  const item = run.items.find(item => item.index === index);
  if (item && (run.items.length === 1 || index !== run.start)) {
    const key = runItemKey(props.snap.sessionId, item, activityPrefix.value);
    if (key) ui.expanded.add(key);
  }
  await nextTick();
  const row = activity.value?.querySelector<HTMLElement>(`[data-entry="${index}"]`);
  if (!row) return;
  const header = index === run.start && row.closest('.run')?.querySelector<HTMLButtonElement>('.line');
  const target = header || row.querySelector('button') || row;
  target.focus({ preventScroll: true });
  target.scrollIntoView({ block: 'center' });
});
</script>

<template>
  <div v-if="ui.inspectorTab === 'activity'" class="body">
    <template v-if="active">
      <div class="head tools-head">
        <span class="stats" aria-label="Tool call counts">
          <span v-if="counts.running && !stalled" class="stat"><span class="dot running" />{{ counts.running }} running</span>
          <span class="stat"><span class="dot ok" />{{ counts.succeeded }} done</span>
          <span v-if="counts.failed" class="stat bad-text"><span class="dot bad" />{{ counts.failed }} failed</span>
          <span v-if="counts.unknown" class="stat">{{ counts.unknown }} unknown</span>
        </span>
      </div>
      <JobDiscovery v-if="snap.connection.state === 'live' && snap.sessionId"
        :key="sessionKey"
        :turn-running="snap.turnRunning" :root="snap.workspace.root" :scope="{ sessionId: snap.sessionId, engineId: snap.engineId }" />
      <button v-if="updates.size" class="s-link" :aria-pressed="includeUpdates" @click="includeUpdates = !includeUpdates">
        {{ includeUpdates ? 'Hide' : 'Show' }} completed plan and worker updates ({{ updates.size }})
      </button>
      <LoadingRows v-if="snap.historyLoading && !visibleGroups.length" label="Loading activity" />
      <div v-else-if="!visibleGroups.length && !updates.size" class="empty">
        <strong>No tool calls yet</strong>
        <span>Every command, edit and search Dial runs is listed here.</span>
      </div>
      <div v-else ref="activity" class="activity">
        <ToolRun v-for="run in visibleGroups" :key="run.key" :run="run" :session="snap.sessionId" :root="snap.workspace.root"
          :key-prefix="activityPrefix" :review="runReviews.get(run.start)" :open="ui.expanded.has(groupKey(run))" :match="-1"
          :stalled="stalled" :preview-reasoning="false" :reasoning-open="reasoningOpen"
          @toggle="toggleGroup" @toggle-thought="toggle(thoughtKey($event))" />
        <button v-if="groups.length > visibleGroups.length" class="btn btn-secondary more" @click="activityLimit += ACTIVITY_PAGE">
          Show more ({{ groups.length - visibleGroups.length }} older)
        </button>
      </div>
      <ActivityOutcome :running="snap.turnRunning" :history-loading="snap.historyLoading" :turn-files="snap.turnFiles" />
      <SessionReview :key="sessionKey" :snap="snap" />
    </template>
  </div>
</template>

<style scoped src="./inspectorBody.css"></style>
<style scoped>
.tools-head { margin-top: var(--space-md); gap: var(--space-sm); }
/* The counts sit on the section's own line: a summary, not three tiles. */
.stats {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: var(--space-xs) var(--space-sm-md);
  min-width: 0;
}
.stat {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: var(--text-xs);
  color: var(--text-muted);
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.stat.bad-text { color: var(--danger); }
.dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex: none;
}
.dot.running { background: var(--accent); animation: pulse 1.2s ease-in-out infinite; }
.dot.ok { background: var(--success); }
.dot.bad { background: var(--danger); }
.activity {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-xs-sm);
}
.activity :deep(.run > .line),
.activity :deep(.tool > .head) {
  flex-wrap: wrap;
  row-gap: var(--space-xs);
}
.activity :deep(.run > .line .summary) { white-space: normal; }
.activity :deep(.tool > .head .target) { flex: 1 1 8em; }
.more { margin-top: var(--space-xs-sm); }
</style>
