<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue';
import LoadingRows from './LoadingRows.vue';
import { ask } from "../confirmation";
import { engineCall, readable } from '../engineTools';
import { checkpointPreview, diffHunks } from '../diff';
import { checkpointsFor, reviewedSelection, type CheckpointDiff as Diff, type ReviewedFile } from '../recordedTurns';
import { showToast, snapshot } from '../bridge';
import { draftFor } from '../drafts';
import { draftReady, readyForFollowUp } from '../draftInput';
import { addToPrompt, showDiff } from '../workspace';
import CodeBlock from './CodeBlock.vue';
import Icon from './Icon.vue';

const props = defineProps<{ root: string; session: string; engineId?: number | null; running: boolean }>();
const scope = () => ({ sessionId: props.session, engineId: props.engineId });
interface Turn { id: string; label: string; outcome: string; step_limit: boolean; turn: number | null; files: string[]; details: string[] }
const turns = ref<Turn[]>([]), selected = ref(''), error = ref(''), pending = ref(false), loading = ref(false);
const loadError = ref('');
const panel = ref<HTMLDetailsElement>();
const turn = computed(() => turns.value.find(t => t.id === selected.value));
const receipt = computed(() => {
  const highlights: string[] = [], details: string[] = [];
  for (const line of turn.value?.details ?? []) {
    if (/^(Blocked|Outstanding|Effects|Outside \/undo|Checks|Open tasks):/.test(line)) highlights.push(line);
    else details.push(line);
  }
  return { highlights, details };
});
const paths = computed(() => (turn.value?.files ?? []).map(path => {
  const start = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1;
  return { path, name: path.slice(start), directory: path.slice(0, start) };
}));
const reviewPath = ref('');
const choices = computed(() => reviewPath.value ? checkpointsFor(turns.value, reviewPath.value) : turns.value);
const diff = ref<Diff | null>(null);
const previewPath = ref('');
const hunks = computed(() => (diff.value?.diff ? diffHunks(diff.value.diff) : []));
let revision = 0;
let listRequest = 0;
const files = ref<ReviewedFile[]>([]);
const included = computed(() => files.value.some(file => file.path === diff.value?.path));
const alternatives = computed(() => diff.value ? checkpointsFor(turns.value, diff.value.path, diff.value.turn) : []);
const compareId = ref(''), compareError = ref('');
const comparison = ref<Diff | null>(null);
let comparisonRequest = 0;
let restorePrompt: AbortController | undefined;
function resetPreview() {
  restorePrompt?.abort();
  revision++; diff.value = null; error.value = '';
  previewPath.value = '';
  comparisonRequest++; compareId.value = ''; compareError.value = ''; comparison.value = null;
}
function reset() { resetPreview(); files.value = []; }
/** Recorded results open from a turn's Details, or from interrupted work below. */
const asked = ref(false);
// Present the engine's bounded handoff, not the live plan (which may belong to another turn).
// The labels select excerpts only; never turn recorded text into instructions.
const recovery = computed(() => {
  const latest = turns.value[0];
  if (props.running || loading.value || loadError.value || reviewPath.value || !latest ||
      !(latest.outcome === 'interrupted' || latest.step_limit)) return null;
  return (latest.details ?? []).filter(line => /^(Changed|Checks|Open tasks|Blocked|Outstanding|Effects|Outside \/undo):/.test(line));
});
const followUp = 'Review where the last turn stopped. Check what already changed, what was verified and what remains. Flag uncertain effects. Do not change files or repeat actions yet.';
const canDraft = computed(() => {
  const current = snapshot.value;
  if (!recovery.value || current?.workspace?.root !== props.root ||
      !readyForFollowUp(current, { workspace: current.workspace, ...scope() })) return false;
  const draft = draftFor(current);
  return draftReady(draft) && !draft.text.trimEnd().endsWith(followUp);
});
function draftRecovery() {
  if (canDraft.value) addToPrompt(followUp);
}
async function reveal() {
  asked.value = true;
  await nextTick();
  if (!panel.value) return;
  panel.value.open = true;
  panel.value.querySelector('summary')?.focus({ preventScroll: true });
  panel.value.scrollIntoView({ block: 'center' });
}
/** Open the results at `path`'s retained checkpoints, or every recorded turn when empty. */
const requestedTurn = ref<number | null>(null);
function previewMatch() {
  if (props.running || loading.value || loadError.value || !reviewPath.value || selected.value) return;
  const matches = requestedTurn.value == null ? choices.value : choices.value.filter(t => t.turn === requestedTurn.value);
  if (matches.length !== 1) return;
  selected.value = matches[0].id;
  void review(reviewPath.value);
}
function chooseCheckpoint(path: string, checkpoint?: number | null) {
  // Earlier results can be read while a reply runs; comparing files has to wait for it.
  if (pending.value || (path && props.running)) return;
  void reveal();
  if (!path) { showAll(); return; }
  reset();
  reviewPath.value = path.startsWith(props.root + '/') ? path.slice(props.root.length + 1) : path;
  selected.value = '';
  requestedTurn.value = checkpoint ?? null;
  previewMatch();
}
function selectTurn() { reset(); if (reviewPath.value && turn.value) void review(reviewPath.value); }
function showAll() { reset(); reviewPath.value = ''; selected.value = turns.value[0]?.id ?? ''; }
defineExpose({ chooseCheckpoint, restoreTurn });
onBeforeUnmount(() => { listRequest++; reset(); });
async function load() {
  const request = ++listRequest;
  loading.value = true;
  loadError.value = '';
  try {
    const data = await engineCall<{session_id: string; turns: Turn[]}>('evidence', {action: 'turns'}, props.root, scope());
    if (request !== listRequest) return;
    if (!data || !Array.isArray(data.turns)) throw new Error('No turn history received.');
    if (data.session_id !== props.session) throw new Error('Chat changed. Reopen review.');
    turns.value = data.turns;
    if (!turn.value) {
      reset();
      selected.value = reviewPath.value ? '' : data.turns[0]?.id ?? '';
    }
  } catch (e) { if (request === listRequest) loadError.value = readable(e); }
  finally {
    if (request === listRequest) {
      loading.value = false;
      previewMatch();
    }
  }
}
function onToggle() {
  if (!panel.value?.open) return;
  asked.value = true;
  // The footer often opens at the bottom edge, below the last visible message.
  if (loadError.value) panel.value.querySelector('button')?.scrollIntoView({ block: 'nearest' });
}
function reload() {
  // Keep the disclosure and keyboard position when the retry button disappears.
  asked.value = true;
  panel.value?.querySelector('summary')?.focus({ preventScroll: true });
  void load();
}
watch(() => props.running, (running, previous) => {
  // A native toggle event may still be queued when the running-only panel would disappear.
  if (panel.value?.open) asked.value = true;
  // A checkpoint comparison uses current files, unlike the recorded results above it.
  if (running) reset();
  if (previous === undefined || !running) void load();
}, { immediate: true });
async function readCheckpoint(path: string, checkpoint: number) {
  const result = await engineCall<Diff>('checkpoint_diff', {session_id: props.session, turn: checkpoint, path}, props.root, scope());
  if (result.turn !== checkpoint || result.path !== path) throw new Error('Checkpoint changed. Reopen review.');
  return { ...result, ...checkpointPreview(result.diff, result.truncated) };
}
async function compare() {
  const request = ++comparisonRequest;
  comparison.value = null; compareError.value = '';
  const checkpoint = alternatives.value.find(t => t.id === compareId.value)?.turn;
  if (!checkpoint || !diff.value || props.running) return;
  try {
    const result = await readCheckpoint(diff.value.path, checkpoint);
    if (request === comparisonRequest) comparison.value = result;
  } catch (e) { if (request === comparisonRequest) compareError.value = readable(e); }
}
async function review(path: string) {
  if (props.running || loading.value || loadError.value || !turn.value?.turn) return;
  resetPreview(); const request = revision;
  previewPath.value = path;
  try {
    const result = await readCheckpoint(path, turn.value.turn);
    if (request !== revision) return;
    diff.value = result;
    files.value = reviewedSelection(files.value, result);
  } catch (e) {
    if (request === revision) {
      files.value = files.value.filter(file => file.path !== path);
      error.value = readable(e);
    }
  }
}
function toggleFile() {
  if (diff.value && !pending.value) files.value = reviewedSelection(files.value, diff.value, !included.value);
}
async function confirmRestore(message: string, title: string, okLabel: string) {
  // A new turn or scope change invalidates the preview even with a modal open.
  restorePrompt = new AbortController();
  try {
    return await ask(message, { title, kind: 'warning', okLabel }, restorePrompt.signal);
  } finally {
    restorePrompt = undefined;
  }
}
async function restore() {
  const file = diff.value, request = revision, destination = scope();
  if (props.running || pending.value || !turn.value?.turn || !file) return;
  const checkpoint = turn.value.turn;
  const selection = files.value.length ? files.value : file.safe_restore ? [file] : [];
  if (!selection.length || selection.some(f => f.turn !== checkpoint || !f.token)) return;
  const items = selection.map(({path, token}) => ({path, token}));
  const message = items.length === 1
    ? `Restore ${items[0].path} to its state before turn ${checkpoint}? Only this file will change.`
    : `Restore these ${items.length} entire files to before turn ${checkpoint}? Chat will not rewind.\n\n${items.map(f => f.path).join('\n')}`;
  pending.value = true;
  try {
    if (!await confirmRestore(message, 'Restore checkpointed files', items.length === 1 ? 'Restore file' : 'Restore files') || props.running || request !== revision) return;
    await engineCall('restore_checkpoint_files', {session_id: props.session, turn: checkpoint, files: items}, props.root, destination);
    if (request === revision) { reset(); showToast(items.length === 1 ? `Restored ${items[0].path}` : `Restored ${items.length} files`); }
  } catch (e) { if (request === revision) { reset(); error.value = readable(e); } }
  finally { pending.value = false; }
}
/** Put every file a turn changed back as it was before that turn. Files that changed again since
 *  need a look first, so those open for review instead. */
async function restoreTurn(checkpoint: number) {
  if (props.running || pending.value) return;
  const paths = turns.value.find(t => t.turn === checkpoint)?.files ?? [];
  if (!paths.length) return chooseCheckpoint('');
  reset();
  const request = revision, destination = scope();
  let unsafe = '';
  pending.value = true;
  try {
    const previews = await Promise.all(paths.map(path => readCheckpoint(path, checkpoint)));
    if (props.running || request !== revision) return;
    unsafe = previews.find(p => !p.safe_restore || p.truncated || !p.token)?.path ?? '';
    if (unsafe) return void showToast('Some of these files changed again. Review them before undoing.');
    const items = previews.filter(p => p.diff).map(({ path, token }) => ({ path, token }));
    if (!items.length) return void showToast('These files are already back to how they were');
    const message = `The chat stays as it is. These files go back to how they were before this turn:\n\n${items.map(f => f.path).join('\n')}`;
    if (!await confirmRestore(message, items.length === 1 ? 'Undo 1 file' : `Undo ${items.length} files`, 'Undo') || props.running || request !== revision) return;
    await engineCall('restore_checkpoint_files', { session_id: props.session, turn: checkpoint, files: items }, props.root, destination);
    if (request === revision) { reset(); showToast(items.length === 1 ? `Restored ${items[0].path}` : `Restored ${items.length} files`); }
  } catch (e) { if (request === revision) showToast(readable(e)); }
  finally {
    pending.value = false;
    if (unsafe && request === revision) chooseCheckpoint(unsafe, checkpoint);
  }
}
async function restoreHunk(hunkIndex: number) {
  const file = diff.value, request = revision, destination = scope();
  if (props.running || !file?.safe_restore || file.truncated || pending.value) return;
  pending.value = true;
  try {
    if (!await confirmRestore(`Revert hunk #${hunkIndex + 1} of ${file.path} without rewinding chat?`, 'Revert checkpoint hunk', 'Revert hunk') || props.running || request !== revision) return;
    await engineCall('restore_checkpoint_hunk', {session_id: props.session, turn: file.turn, path: file.path, token: file.token, hunk_index: hunkIndex}, props.root, destination);
    if (request === revision) {
      showToast(`Reverted hunk #${hunkIndex + 1} of ${file.path}`);
      await review(file.path);
    }
  } catch (e) { if (request === revision) { reset(); error.value = readable(e); } }
  finally { pending.value = false; }
}
</script>
<template>
  <details v-if="asked" ref="panel" class="recorded" :class="{ unusual: loadError }" @toggle="onToggle">
    <summary>
      <Icon class="chevron" name="chevronRight" :size="12" />
      <span v-if="loadError" class="load-error">Couldn’t load recorded turn results</span>
      <template v-else>
        Checkpoints
        <span v-if="loading" class="status">Loading…</span>
        <span v-else-if="turns[0]" class="status">Latest · {{ turns[0].outcome.replaceAll('_', ' ') }}{{ turns[0].step_limit ? ' (step limit)' : '' }}</span>
      </template>
    </summary>
    <p v-if="loadError" role="alert">{{ loadError }} <button class="btn btn-secondary" @click="reload">Reload results</button></p>
    <LoadingRows v-else-if="loading" label="Loading recorded results" :rows="2" />
    <template v-else>
    <p v-if="!turns.length">No recorded turn result available.</p>
    <p v-if="reviewPath">
      <span v-if="!turn && requestedTurn != null && choices.length">Turn {{ requestedTurn }} is unavailable. </span>
      {{ turn ? 'Checkpoint for' : choices.length ? 'Choose a retained turn for' : 'No retained checkpoint for' }} <code>{{ reviewPath }}</code>.
      <button class="btn btn-secondary" :disabled="pending" @click="showAll">Show all turns</button>
    </p>
    <p v-if="choices.length === 1 && turn">{{ turn.label }}</p>
    <select v-else-if="choices.length" v-model="selected" :disabled="pending" aria-label="Recorded turns (newest first)" @change="selectTurn"><option v-if="reviewPath" disabled value="">Choose a turn…</option><option v-for="t in choices" :key="t.id" :value="t.id">{{ t.label }} · {{ t.outcome.replaceAll('_', ' ') }}</option></select>
    <template v-if="turn">
      <p><b v-if="choices.length === 1">{{ turn.outcome.replaceAll('_', ' ') }} · </b>{{ turn.step_limit ? 'Step limit reached · ' : '' }}At turn end · not rechecked</p>
      <div v-if="receipt.highlights.length" class="highlights">
        <p v-for="(line, index) in receipt.highlights" :key="index" :class="{ blocker: line.startsWith('Blocked:') }">{{ line }}</p>
      </div>
      <details v-if="receipt.details.length" :key="turn.id" class="receipt">
        <summary><Icon class="chevron" name="chevronRight" :size="12" />Recorded details</summary>
        <div class="details" tabindex="0" role="region" aria-label="Recorded details">
          <p v-for="(line, index) in receipt.details" :key="index">{{ line }}</p>
        </div>
      </details>
      <div v-if="turn.turn && paths.length" class="checkpoint"><b>Checkpoint review</b> · {{ paths.length }} {{ paths.length === 1 ? 'file' : 'files' }}
        <p v-if="running">Wait for the current turn to finish before reviewing checkpoint files.</p>
        <p v-else>Before this turn → now, including later edits.</p>
        <div :key="turn.id" class="paths">
          <button v-for="{ path, name, directory } in paths" :key="path" :title="path" :aria-label="path"
            :disabled="running || pending" :aria-pressed="diff?.path === path" @click="review(path)">
            <Icon name="file" :size="14" /><span class="truncate">{{ name }}</span>
            <span class="directory truncate">{{ directory }}</span><Icon name="chevronRight" :size="12" />
          </button>
        </div>
        <div v-if="files.length">
          <p role="status">Selected for restore: {{ files.map(f => f.path).join(', ') }}</p>
          <button class="btn btn-secondary" :disabled="pending || !diff" @click="restore">Restore selected files ({{ files.length }})…</button>
          <button class="btn btn-secondary" :disabled="pending" @click="files = []">Clear selection</button>
        </div>
      </div>
      <p v-if="error" role="alert">
        <template v-if="previewPath">Preview unavailable for <code>{{ previewPath }}</code>. </template>{{ error }}
        <button v-if="previewPath" class="btn btn-secondary" @click="review(previewPath)">Retry preview</button>
      </p>
      <LoadingRows v-else-if="previewPath && !diff" :label="`Loading preview for ${previewPath}`" :rows="2" />
      <template v-if="diff && !running">
        <p><b>Before turn {{ diff.turn }} → current · <code>{{ diff.path }}</code></b></p>
        <label v-if="turn.files.length > 1 && diff.safe_restore && diff.diff && !diff.truncated">
          <input type="checkbox" :disabled="pending" :checked="included" @change="toggleFile" /> Select entire file for restore
        </label>
        <p v-if="diff.truncated" role="status">Partial preview. Hunk actions are unavailable. Restoring affects the entire file.</p>
        <div v-if="diff.diff && hunks.length" class="hunk-list" tabindex="0" role="region" aria-label="Checkpoint diff">
          <div v-for="(hunk, idx) in hunks" :key="idx" class="hunk-card">
            <div class="hunk-head">
              <code>{{ hunk.header }}</code>
              <button v-if="diff.safe_restore && !diff.truncated" class="btn btn-secondary" :disabled="pending" @click="restoreHunk(idx)">Undo hunk</button>
            </div>
            <pre class="hunk-body"><span v-for="(line, li) in hunk.lines" :key="li" class="hunk-line" :class="line.kind">{{ line.text }}
</span></pre>
          </div>
        </div>
        <CodeBlock v-else-if="diff.diff" :caption="`Checkpoint → current · ${diff.path}`" :text="diff.diff" lang="diff" :max-height="280" />
        <p v-else-if="!diff.truncated">No text differences.</p>
        <p v-if="!diff.safe_restore">Restore unavailable: {{ diff.conflict || 'Final edit could not be verified.' }}</p>
        <button v-if="!files.length && diff.safe_restore && (diff.diff || diff.truncated)" class="btn btn-secondary" :disabled="pending" @click="restore">Restore this file to before the turn…</button>
        <button class="btn btn-secondary" @click="showDiff(diff.path)">Open Git working-tree diff</button>
        <div v-if="alternatives.length" class="checkpoint">
          <label>Compare another checkpoint for <code>{{ diff.path }}</code>
            <select v-model="compareId" :disabled="pending" @change="compare">
              <option value="">No comparison</option>
              <option v-for="t in alternatives" :key="t.id" :value="t.id">Before turn {{ t.turn }} · {{ t.label }}</option>
            </select>
          </label>
          <p v-if="compareError" role="alert">{{ compareError }} <button class="btn btn-secondary" :disabled="pending" @click="compare">Retry comparison</button></p>
          <template v-else-if="comparison">
            <p>Read only · Before turn {{ comparison.turn }} → current. Each preview uses disk contents when opened, not the other checkpoint.</p>
            <p v-if="comparison.truncated" role="status">Partial preview.</p>
            <CodeBlock v-if="comparison.diff" :caption="comparison.path" :text="comparison.diff" lang="diff" :max-height="280" />
            <p v-else-if="!comparison.truncated">No text differences.</p>
          </template>
          <LoadingRows v-else-if="compareId" label="Loading comparison" :rows="2" />
        </div>
      </template>
    </template>
    </template>
  </details>
  <section v-if="recovery" class="recovery" :class="{ earlier: turn !== turns[0] }" aria-label="Resume interrupted work">
    <div class="recap" tabindex="0" role="region" aria-label="Recorded progress">
      <b>Last recorded turn · not rechecked</b>
      <p v-for="(line, index) in recovery" :key="index">{{ line }}</p>
      <p v-if="!recovery.length">No progress details recorded. Check for partial changes before retrying.</p>
    </div>
    <button type="button" class="btn btn-secondary" :disabled="!canDraft" @click="draftRecovery">Add recovery review to draft</button>
  </section>
</template>
<style scoped>
.recorded { margin: var(--space-xs) 0; padding: 0; font-size: var(--text-xs); color: var(--text-faint); overflow-wrap: anywhere; }
.recorded[open] { padding: var(--space-xs) var(--space-md-lg) var(--space-md); background: var(--glass); border: 1px solid var(--border); border-radius: var(--radius-lg); color: var(--text-muted); }
.recorded > summary { font-weight: 550; font-size: var(--text-sm); }
.recorded[open] > summary { margin-bottom: var(--space-sm); }
.highlights { display: flex; flex-wrap: wrap; gap: var(--space-xs) var(--space-md); margin-block: var(--space-sm); user-select: text; }
.highlights p { margin: 0; }
.blocker { order: -1; flex-basis: 100%; padding-inline-start: var(--space-sm); border-inline-start: 2px solid var(--warning); color: var(--text); font-size: var(--text-sm); }
.receipt > summary { width: fit-content; }
.receipt[open]:not([data-closing]) > summary > .chevron { transform: rotate(90deg); }
summary { display: flex; align-items: center; gap: var(--space-xs); margin: 0 -8px; padding: 5px 8px; border-radius: var(--radius-sm); cursor: pointer; list-style: none; color: var(--text-muted); transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease), opacity var(--dur-fast) var(--ease); }
summary::-webkit-details-marker { display: none; }
summary:hover { background: var(--hover); color: var(--text-strong); }
select {
  display: block;
  max-width: 100%;
  margin-top: var(--space-sm);
  background-color: var(--raised);
}
p { margin: var(--space-xs-sm) 0; }
.btn { margin: 3px; max-width: calc(100% - 6px); overflow-wrap: anywhere; white-space: normal; height: auto; min-height: 28px; }
.chevron { flex: none; margin-right: var(--space-xs-sm); color: var(--text-faint); transition: transform var(--dur-base) var(--ease); } .recorded[open]:not([data-closing]) > summary > .chevron { transform: rotate(90deg); }
.status { margin-inline-start: auto; color: var(--text-muted); font-size: var(--text-xs); }
.unusual .status { color: var(--warning); }
.load-error { color: var(--text-faint); }
.recorded:hover .load-error, .recorded[open] .load-error { color: var(--warning); }
.checkpoint { margin-top: var(--space-sm); padding-top: var(--space-sm); border-top: 1px solid var(--border); }
.checkpoint b, .recorded[open] summary { color: var(--text); }
.paths { overflow: auto; max-height: min(32vh, 14rem); scrollbar-width: thin; }
.paths button {
  display: grid; width: 100%; align-items: center; text-align: left;
  grid-template-columns: auto minmax(0, max-content) minmax(20%, 1fr) auto;
  gap: var(--space-sm); padding: 7px var(--space-sm); border-radius: var(--radius-sm);
  color: var(--text); font-size: var(--text-sm);
}
.paths svg, .directory { color: var(--text-muted); font-size: var(--text-xs); }
.paths button:hover:not(:disabled) { background: var(--hover); }
.paths button[aria-pressed="true"] { color: var(--accent); background: color-mix(in srgb, var(--accent) 12%, transparent); }
.paths button:focus-visible { outline: 2px solid var(--focus-border); outline-offset: -2px; }
.paths button:disabled { opacity: var(--disabled); }
.recorded [role="alert"] { color: var(--danger); }
.hunk-list { max-height: min(45vh, 24rem); overflow: auto; margin-block: var(--space-sm); border: 1px solid var(--border); border-radius: var(--radius-sm); }
.hunk-list:focus-visible { outline: 1px solid var(--focus-border); }
.hunk-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: var(--space-xs); padding: var(--space-xs) var(--space-sm); background: var(--glass-soft); }
.hunk-body { margin: 0; white-space: pre-wrap; user-select: text; font: var(--text-xs)/1.6 var(--font-mono); color: var(--text); }
.hunk-line { display: block; padding-inline: var(--space-sm); }
.hunk-line.add { background: color-mix(in srgb, var(--success) 14%, transparent); }
.hunk-line.del { background: color-mix(in srgb, var(--danger) 14%, transparent); }
.recovery { font-size: var(--text-sm); color: var(--text-muted); overflow-wrap: anywhere; }
.recorded[open] + .recovery .recap, .recorded[open] + .recovery.earlier { display: none; }
.details, .recap { max-height: 12rem; overflow: auto; user-select: text; }
.details:focus-visible, .recap:focus-visible, summary:focus-visible { outline: 1px solid var(--focus-border); }
</style>
