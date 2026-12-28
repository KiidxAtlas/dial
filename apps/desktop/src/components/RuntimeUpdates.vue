<script setup lang="ts">
// Settings › Updates › Runtime updates. Checks on open. Updating is two steps: review shows the
// engine's exact plan (commands, destination), and nothing runs until the user confirms that plan.
// The state belongs to the workspace and session it was made in and lives in runtimeUpdateStore.ts,
// so an update that is running when this page closes is still shown, with its result, on return.
import { computed, onMounted, ref, watch } from 'vue';
import { restartQueued, restartWhenIdle, snapshot } from '../bridge';
import { cancelRuntimeUpdate, checkRuntimes, confirmRuntimes, planText, resumeRuntimes, reviewRuntimes, runtimeBusy, runtimeSummary, scopeKey, statusLabel, statusTone } from '../runtimeUpdates';
import { runtimeCheckReady, runtimeHost, runtimePhase, runtimeReady, runtimeState, shownScope } from '../runtimeUpdateStore';
import { installPercent } from '../modelDownloadProgress';
import SGroup from './settings/SGroup.vue';
import SRow from './settings/SRow.vue';

const restarting = ref(false);
const scope = computed(shownScope);
const state = computed(() => runtimeState(scope.value));
const canCheck = computed(runtimeCheckReady);
const ready = computed(runtimeReady);
const busy = computed(() => runtimeBusy(state.value));
const phase = computed(() => runtimePhase(state.value));
const percent = computed(() => installPercent(phase.value));
const availableIds = computed(() => state.value.rows?.filter(r => r.status === 'Available').map(r => r.id) ?? []);
const batch = computed(() => state.value.batch);
const remaining = computed(() => batch.value?.remaining.map(p => p.id) ?? []);
const active = computed(() => state.value.reviewing || state.value.updating);
const queued = computed(() => remaining.value.filter(id => id !== active.value));
const forApproval = computed(() => batch.value?.approval.map(p => p.id) ?? []);
const plans = computed(() => batch.value ? (remaining.value.length ? [] : batch.value.approval) : state.value.pending ?? []);
const batchProgress = computed(() => [
  batch.value?.completed.length ? `Updated: ${batch.value.completed.join(', ')}.` : '',
  queued.value.length ? `${active.value ? 'Queued' : 'Remaining'}: ${queued.value.join(', ')}.` : '',
  forApproval.value.length ? `Needs approval: ${forApproval.value.join(', ')}.` : '',
].filter(Boolean).join(' '));

function check() {
  if (scope.value) void checkRuntimes(state.value, runtimeHost(scope.value));
}
/** Review each runtime and show the plans. Nothing is installed here; the plans wait for confirm(). */
function review(ids: string[]) {
  if (scope.value) void reviewRuntimes(state.value, runtimeHost(scope.value), ids);
}
/** The one explicit confirmation of the plans shown. */
function confirm() {
  if (scope.value) void confirmRuntimes(state.value, runtimeHost(scope.value));
}

function resume() {
  if (scope.value) void resumeRuntimes(state.value, runtimeHost(scope.value));
}

async function restart() {
  const snap = snapshot.value;
  if (!snap?.workspace || !canCheck.value) return;
  restarting.value = !snap.turnRunning;
  try {
    await restartWhenIdle({ ...snap, workspace: snap.workspace });
  } finally { restarting.value = false; }
}

// Check when the page opens or a scope becomes usable, unless it already has a batch to resume.
function autoCheck(onlyUnchecked = false) {
  const s = state.value;
  if (canCheck.value && !busy.value && !s.batch && !s.pending && !s.error && (!onlyUnchecked || s.rows === null)) check();
}
onMounted(() => autoCheck());
watch(() => scopeKey(scope.value), () => autoCheck());
watch(canCheck, now => { if (now) autoCheck(true); });

const summary = computed(() => {
  const s = state.value;
  if (s.checking) return 'Checking installed runtimes…';
  if (s.reviewing) return batch.value ? `Rechecking the plan for ${s.reviewing}…` : `Reviewing the update for ${s.reviewing}…`;
  if (s.updating) return `Updating ${s.updating}… ${phase.value || 'This can take a few minutes.'}`;
  if (remaining.value.length) return ready.value ? 'Resume to recheck the remaining plans and continue.' : 'Return to this chat with an idle, connected engine to resume.';
  if (plans.value.length) return 'Review the exact plan below, then confirm to install.';
  if (!canCheck.value && s.rows === null) return 'Open a project with a connected engine to check.';
  if (s.rows === null) return s.error ? 'Could not check.' : 'Not checked yet.';
  return runtimeSummary(s.rows);
});
const planTitle = computed(() => plans.value.length === 1 ? `Install ${plans.value[0].id}?` : `Install ${plans.value.length} updates?`);
</script>
<template>
  <SGroup title="Runtime updates" description="Local runtimes and tools Dial uses, such as model runners. These update separately from Dial itself.">
    <SRow label="Installed runtimes" :description="summary">
      <template #below-text>
        <progress v-if="busy" :aria-label="summary" :value="percent" max="100" />
      </template>
      <button v-if="availableIds.length > 1 && !batch" class="btn btn-primary" :disabled="!ready || busy" @click="review(availableIds)">Update all</button>
      <button class="btn btn-secondary" :disabled="!canCheck || busy" @click="check">{{ state.checking ? 'Checking…' : 'Check again' }}</button>
    </SRow>
    <SRow v-for="row in state.rows ?? []" :key="row.id" :label="row.id" :description="active === row.id && row.status === 'Failed' ? undefined : row.detail"
      :status="active === row.id ? { text: state.reviewing ? 'Reviewing…' : 'Updating…' } : { text: statusLabel(row.status), kind: statusTone(row.status) }">
      <button v-if="active !== row.id && (row.status === 'Available' || row.status === 'Failed')" class="btn" :class="row.status === 'Available' ? 'btn-primary' : 'btn-secondary'" :disabled="!ready || busy || !!batch" @click="review([row.id])">
        {{ row.status === 'Failed' ? 'Try again' : 'Update' }}
      </button>
    </SRow>
    <SRow v-if="batch" :label="active ? 'Updating runtimes' : (remaining.length ? 'Runtime updates paused' : 'Runtime updates need approval')" :description="batchProgress">
      <template v-if="remaining.length && !busy">
        <button class="btn btn-primary" :disabled="!ready" @click="resume">Resume updates</button>
        <button class="btn btn-secondary" @click="cancelRuntimeUpdate(state)">Cancel remaining updates</button>
      </template>
    </SRow>
    <SRow v-if="plans.length" stacked :label="planTitle" description="These are the exact commands and destination the engine will run. Nothing is installed until you confirm.">
      <pre v-for="plan in plans" :key="plan.id" class="ru-plan">{{ planText(plan.detail) }}</pre>
      <div class="ru-actions">
        <button class="btn btn-primary" :disabled="!ready || busy" @click="confirm">Confirm and update</button>
        <button class="btn btn-secondary" :disabled="busy" @click="cancelRuntimeUpdate(state)">{{ batch ? 'Cancel remaining updates' : 'Cancel' }}</button>
      </div>
    </SRow>
    <SRow v-if="state.updated.length" :label="`Updated ${state.updated.join(', ')}`" description="Restart the engine to start using the new version.">
      <button class="btn btn-primary" :disabled="restarting || busy || !canCheck" @click="restart">{{ restartQueued(snapshot) ? 'Restarts after this turn · Cancel' : restarting ? 'Restarting…' : snapshot?.turnRunning ? 'Restart after this turn' : 'Restart engine now' }}</button>
    </SRow>
    <template #after>
      <p v-if="state.error" class="s-note ru-lines" role="alert">{{ state.error }}</p>
      <p v-if="state.notice" class="s-note" role="status">{{ state.notice }}</p>
    </template>
  </SGroup>
</template>
<style scoped>
progress { width: 100%; accent-color: var(--accent); }
.ru-plan { margin: var(--space-xs-sm) 0; padding: var(--space-sm); max-height: 240px; overflow: auto; white-space: pre-wrap; user-select: text; font-family: var(--font-mono); font-size: var(--text-xs); border: 1px solid var(--border); border-radius: var(--radius-md); }
.ru-actions { display: flex; gap: var(--space-sm); }
/* One line per runtime that failed in a batch. */
.ru-lines { white-space: pre-line; }
</style>
