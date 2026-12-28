<script setup lang="ts">
// What a finished turn did, in a receipt below it: the files it changed, how its verification
// calls ended, and the next step (review). Opening it shows the turn's own work timeline
// (where calls sent in one request stay joined) together with the recorded file details.
import { computed, reactive, ref, useId } from "vue";
import { rowOutcome, toolTarget, turnSummary } from "../toolFolds";
import { reviewGroups, turnFilesLabel, verificationParts, verificationSummary, type Review } from "../turnReview";
import type { ChangesetCheck, ProofState, ToolEntry } from "../types";
import { changeRows, type GitStatusView } from "../workspaceGit";
import { relativeTo } from "../paths";
import { reviewSelection, showDiff } from "../workspace";
import CodeBlock from "./CodeBlock.vue";
import FileChips from "./FileChips.vue";
import Icon from "./Icon.vue";
import Reveal from './Reveal.vue';

const props = defineProps<{
  review: Review;
  root: string;
  /** Current git status; files it no longer lists are marked as no longer differing. */
  git?: GitStatusView | null;
  /** Retained checkpoints can be offered (the engine is live and the turn list is loaded). */
  checkpoints: boolean;
}>();
const emit = defineEmits<{ evidence: [index: number, key: string]; checkpoint: [path: string]; work: [open: boolean] }>();

const openFiles = reactive(new Set<string>());
function toggleFile(path: string) {
  if (openFiles.has(path)) openFiles.delete(path);
  else openFiles.add(path);
}
const receiptsId = useId();
const receiptsOpen = ref(false);
const receiptsVisited = ref(false);
function toggleReceipts() {
  receiptsOpen.value = !receiptsOpen.value;
  if (receiptsOpen.value) receiptsVisited.value = true;
  emit('work', receiptsOpen.value);
}

const summary = computed(() => turnSummary(props.review));
const changeset = computed(() => props.review.tracking?.changeset ?? null);
const hasChecks = computed(() => props.review.checks.length || changeset.value?.checks.length || changeset.value?.contract.triggered_rules?.length);
// Plain replies already have Undo on the prompt. Keep tracking warnings and checks even without edits.
const hasSummary = computed(() => props.review.files.length || props.review.tracking?.incomplete
  || changeset.value?.groups.length || hasChecks.value || changeset.value?.outcome === 'needs_input');
const verification = computed(() => verificationSummary(props.review, summary.value));
const checksId = useId();
const checksOpen = ref(false);
const proofOrder: Record<ProofState, number> = {
  regression: 0, new_failure: 0, pre_existing_failure: 1, stale: 2, not_run: 2, unknown: 2, passed: 3,
};
const proofs = computed(() => [...(changeset.value?.checks ?? [])].sort((a, b) =>
  proofOrder[a.proof_state] - proofOrder[b.proof_state]));
const receipts = computed(() => [...props.review.checks].sort((a, b) =>
  Number(b.tool.state === 'failed') - Number(a.tool.state === 'failed')));

function receiptResult(tool: ToolEntry): string {
  if (tool.state === 'succeeded' && !tool.outcome) return 'Result not recorded';
  return rowOutcome(tool, false)?.label ?? tool.state;
}

function proofLabel(check: ChangesetCheck): string {
  switch (check.proof_state) {
    case "passed": return check.reused ? "Earlier pass reused · inputs unchanged" : "Passed";
    case "regression": return "Regression · passed before this turn";
    case "pre_existing_failure": return "Pre-existing failure";
    case "new_failure": return "Failed";
    case "stale": return "Stale · inputs changed since this check";
    case "not_run": return "Not run";
    case "unknown": return check.status === "unknown" ? "Result unknown" : `Result unknown · ${check.status.replaceAll("_", " ")}`;
  }
}

const turn = computed(() => changeset.value?.checkpoint_turn ?? null);
const relative = (path: string) => relativeTo(props.root, path);
/** The turn's files that git no longer reports as changed, matching the Changes panel. */
const settled = computed(() => {
  const git = props.git;
  if (!git) return new Set<string>();
  const rows = changeRows(summary.value.files, (file) => relative(file.path.replace(/\\/g, "/")), git.files, git.repo, git.nestedRepos ?? []);
  return new Set(rows.filter((row) => row.settled).map((row) => row.item.path));
});
const settledCount = computed(() => turn.value == null ? settled.value.size : 0);
const filesLabel = computed(() => turnFilesLabel(props.review, settledCount.value, 'compact'));
const shortFilesLabel = computed(() => {
  const n = props.review.files.length;
  if (!n) return filesLabel.value;
  const count = `${n} ${n === 1 ? 'file' : 'files'}`;
  return props.review.tracking?.incomplete ? `${count} · Tracking incomplete` : count;
});
const hasPartialCounts = computed(() => summary.value.files.some(file => file.added === null && !file.binary));
const receiptNotes = computed(() => {
  const notes: string[] = [];
  if (!props.review.tracking) notes.push('Tool results only');
  else if (props.review.tracking.incomplete) notes.push('Tracking incomplete');
  if (settledCount.value) {
    const n = props.review.files.length;
    notes.push(settledCount.value === n
      ? (n === 1 ? 'No longer differs' : 'None still differ')
      : `${settledCount.value} no longer ${settledCount.value === 1 ? 'differs' : 'differ'}`);
  }
  return notes;
});
// The drawer says these are individual attempts, so the line itself carries only the results.
const checkParts = computed(() => verificationParts(props.review, summary.value)
  .filter(part => part.text !== 'Tool results only'));
// With nothing known about files, the check result is the whole line.
const checksOnly = computed(() => !props.review.files.length && !props.review.tracking && Boolean(props.review.checks.length));
const hasFiles = computed(() => summary.value.files.length > 0 || (changeset.value?.groups.length ?? 0) > 0);

const groups = computed(() => reviewGroups(props.review, summary.value.files));
const calls = computed(() => new Map(props.review.files.map(file => [file.path, file.calls])));
function reviewChanges(path?: string) {
  const paths = groups.value.flatMap(group => group.files.map(file => file.path));
  const selection = reviewSelection(props.review, paths);
  const selected = selection.selected;
  const first = paths.find(file => turn.value != null || !settled.value.has(file));
  const resume = selected && paths.includes(selected) && (!first || turn.value != null || !settled.value.has(selected));
  const target = path ?? (resume ? selected : first ?? paths[0]);
  if (target) showDiff(target, turn.value, selection);
}
</script>

<template>
  <section v-if="hasSummary" class="turn-summary" :class="[verification.tone, { open: receiptsOpen || checksOpen, bare: !hasFiles }]" aria-label="Turn summary">
    <div class="head">
      <button v-if="!checksOnly" class="what" :aria-expanded="receiptsOpen" :aria-controls="receiptsId" :aria-label="`${filesLabel} · ${verification.label}`" :title="review.tracking?.incomplete ?? `${filesLabel} · ${verification.label}`" @click="toggleReceipts">
        <span class="status" aria-hidden="true">
          <Icon v-if="verification.tone === 'passed'" name="check" :size="12" />
          <Icon v-else-if="verification.tone === 'failed'" name="cross" :size="12" />
          <span v-else class="dot" />
        </span>
        <span class="headline">
          <strong>{{ shortFilesLabel }}</strong>
          <span v-if="summary.added !== null || summary.removed !== null" class="diff-counts">
            <span v-if="summary.added !== null" class="added">+{{ summary.added }}</span>
            <span v-if="summary.removed !== null" class="removed">−{{ summary.removed }}</span>
          </span>
          <span v-if="hasPartialCounts" class="partial" title="Line counts were not recorded for every file, so the totals leave some files out">some files not counted</span>
        </span>
        <Icon class="chevron" name="chevronRight" :size="12" />
      </button>
      <span v-if="!hasChecks" class="check-note">
        <span v-for="part in checkParts" :key="part.text" class="part" :class="part.tone">{{ part.text }}</span>
      </span>
      <button v-if="hasChecks" class="checks evidence" :class="verification.tone" :title="changeset ? `At turn end · ${verification.label}` : verification.label" :aria-label="`Check details: ${changeset ? 'At turn end · ' : ''}${verification.label}`" :aria-expanded="checksOpen" :aria-controls="checksId" @click="checksOpen = !checksOpen">
        <span v-for="part in checkParts" :key="part.text" class="part" :class="part.tone">{{ part.text }}</span>
        <Icon class="chevron" name="chevronRight" :size="11" />
      </button>
      <div v-if="hasFiles" class="actions">
        <button class="review-btn" aria-label="Review changes" :title="turn != null ? `Compare before turn ${turn} with current files` : 'Open current Git changes for these files'" @click="reviewChanges()">Review</button>
      </div>
    </div>
    <Reveal><FileChips v-if="!receiptsOpen && summary.files.length" class="changed" :files="summary.files" :root="root" :turn="turn" :settled="turn == null ? settled : undefined" :inspect="reviewChanges" /></Reveal>
    <Reveal>
      <div v-if="hasChecks && checksOpen" :id="checksId" class="changeset">
        <div class="drawer-inner">
          <p class="source">{{ changeset ? 'Recorded checks · not rechecked' : 'No check recorded at turn end · tool results only' }}</p>
          <div v-if="changeset?.contract.triggered_rules?.length" class="contract-strip">
            <span class="contract-badge" v-for="rule in changeset.contract.triggered_rules" :key="rule">Contract: {{ rule }}</span>
          </div>
          <div v-if="proofs.length" class="proof-strip">
            <div
              v-for="chk in proofs"
              :key="chk.command"
              class="proof-pill"
              :class="chk.reused && chk.proof_state === 'passed' ? 'reused' : chk.proof_state"
            >
              <strong class="proof-state">{{ proofLabel(chk) }}</strong>
              <span>{{ chk.name }}</span>
              <code v-if="chk.name !== chk.command">{{ chk.command }}</code>
              <span v-if="chk.baseline_status">Baseline: {{ chk.baseline_status.replaceAll('_', ' ') }}</span>
              <span v-if="chk.required_by_contract?.length">Required by {{ chk.required_by_contract.join(', ') }}</span>
            </div>
          </div>
          <div v-if="review.checks.length" class="proof-strip">
            <strong v-if="changeset" class="source">Individual runs</strong>
            <button v-for="call in receipts" :key="call.tool.key" class="evidence" :class="rowOutcome(call.tool, false)?.tone ?? call.tool.state" @click="emit('evidence', call.index, call.tool.key)">
              <span class="attempt">Show output · <code>{{ toolTarget(call.tool) || call.tool.label }}</code></span>
              <span>{{ receiptResult(call.tool) }}</span>
            </button>
          </div>
        </div>
      </div>
    </Reveal>
    <Reveal>
      <div v-show="receiptsOpen" :id="receiptsId" class="receipts">
        <div v-if="receiptsVisited" class="drawer-inner">
          <div v-if="receiptNotes.length" class="receipt-notes" aria-label="Turn details">
            <span v-for="note in receiptNotes" :key="note" class="note-pill">{{ note }}</span>
          </div>
          <p v-if="review.tracking?.incomplete" class="incomplete-note">{{ review.tracking.incomplete }}</p>
          <section v-if="groups.length" class="groups">
            <div v-for="(group, index) in groups" :key="index" class="group">
              <div class="group-title">{{ group.label }} <span class="group-count">{{ group.files.length }}</span></div>
              <FileChips v-slot="{ path }" class="group-files" :files="group.files" :root="root" :turn="turn" :settled="turn == null ? settled : undefined" :inspect="reviewChanges">
                <button class="evidence" :aria-label="`Evidence for ${relative(path)}`" :aria-expanded="openFiles.has(path)" @click="toggleFile(path)">
                  Evidence <Icon class="chevron" name="chevronRight" :size="12" />
                </button>
                <Reveal><div v-if="openFiles.has(path)" class="file-record">
                  <p v-if="!calls.get(path)?.length">No separate tool result for this file.</p>
                  <div v-for="call in calls.get(path)" :key="call.tool.key">
                    <CodeBlock v-if="call.tool.output?.caption === 'diff' && call.tool.changedPaths.length === 1" caption="Recorded change · this turn" :text="call.tool.output.text" lang="diff" :max-height="280" />
                    <p v-else-if="call.tool.changedPaths.length > 1">This result covers {{ call.tool.changedPaths.length }} files.</p>
                    <button class="btn btn-secondary" @click="emit('evidence', call.index, call.tool.key)">Show tool output · {{ call.tool.state }}</button>
                  </div>
                  <button v-if="checkpoints" class="btn btn-secondary" @click="emit('checkpoint', path)">Review retained checkpoint…</button>
                  <button v-if="turn != null" class="btn btn-secondary" @click="showDiff(path)">Open Git working-tree diff</button>
                </div></Reveal>
              </FileChips>
            </div>
          </section>
          <button v-if="checkpoints" class="btn btn-secondary results" @click="emit('checkpoint', '')">Recorded results &amp; checkpoints…</button>
        </div>
      </div>
    </Reveal>
  </section>
</template>

<style scoped>
.turn-summary {
  container-type: inline-size;
  overflow-wrap: anywhere;
  --tone: var(--text-faint);
  margin: var(--space-sm) 0 var(--space-xs);
  border-block-start: 1px solid var(--border);
  padding-top: var(--space-xs);
  color: var(--text-muted);
  font-size: var(--text-sm);
}
.turn-summary.bare:not(.failed) { border: none; padding-top: 0; }
.turn-summary.passed { --tone: var(--text-muted); }
.turn-summary.partial { --tone: var(--warning); }
.turn-summary.failed {
  --tone: var(--danger);
  border-color: color-mix(in srgb, var(--danger) 42%, var(--border));
}
.changed { padding: 0 0 var(--space-xs) 22px; }
.head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-xs) var(--space-xs-sm);
  margin-inline-start: -8px;
  padding-block: 2px;
}
.what {
  display: flex;
  flex: 1 1 130px;
  align-items: center;
  gap: 8px;
  min-width: 0;
  min-height: 28px;
  padding: 0 8px;
  text-align: left;
  border-radius: var(--radius-sm);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.what:hover { background: var(--hover); }
.what:focus-visible, .evidence:focus-visible, .review-btn:focus-visible {
  outline: 1px solid var(--focus-border);
  outline-offset: 1px;
}
.headline {
  display: inline-flex;
  flex: 0 1 auto;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  min-width: 0;
  overflow-wrap: anywhere;
}
.actions {
  display: flex;
  flex-wrap: nowrap;
  align-items: center;
  justify-content: flex-end;
  gap: 4px;
  margin-inline-start: auto;
}
.what[aria-expanded="true"] > .chevron { transform: rotate(90deg); opacity: 1; }
.status {
  display: grid;
  flex: none;
  place-items: center;
  width: 15px;
  height: 15px;
  margin-inline-end: -1px;
  color: var(--tone);
  transition: color var(--dur-base) var(--ease);
}
.dot { width: 5px; height: 5px; border-radius: 50%; background: var(--tone); }
.headline strong {
  font-weight: 500;
  color: var(--text);
  font-size: var(--text-sm);
}
.plain .headline strong { color: var(--text-muted); }
/* Totals that omit files without counts say so next to the numbers they qualify. */
.headline .partial { flex: none; color: var(--text-faint); font-size: var(--text-xs); }
.diff-counts {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-family: var(--font-mono);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
}
.added { color: var(--success); }
.removed { color: var(--danger); }
.checks {
  min-height: 26px;
  max-width: 100%;
  text-align: left;
  padding: 0 8px;
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  color: var(--text-muted);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.checks:hover { background: var(--active); color: var(--text); }
.check-note { display: inline-flex; flex-wrap: wrap; gap: 2px 12px; padding-inline: 8px; font-size: var(--text-xs); }
.checks.evidence { flex-wrap: wrap; gap: 2px 12px; }
.part { display: inline-flex; align-items: center; gap: 5px; font-variant-numeric: tabular-nums; }
.part::before { content: ""; flex: none; width: 5px; height: 5px; border-radius: 50%; background: currentColor; }
.part.plain { color: var(--text-muted); }
.part.plain::before { display: none; }
.part.failed { color: var(--danger); font-weight: 550; }
.part.partial { color: var(--warning); }
.part.passed { color: var(--success); }
.review-btn {
  display: inline-flex;
  align-items: center;
  height: 26px;
  padding: 0 10px;
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--text-muted);
  background: transparent;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.turn-summary:hover .review-btn {
  color: var(--text);
  background: color-mix(in srgb, var(--hover) 70%, transparent);
}
.review-btn:hover {
  background: var(--active);
  color: var(--text-strong);
}
/* Each drawer hangs from the summary's status mark, as calls hang from their run. */
.changeset, .receipts {
  position: relative;
  margin: var(--space-xs) 0 0 7px;
  overflow-wrap: anywhere;
}
.changeset::before, .receipts::before {
  content: "";
  position: absolute;
  inset-block: 0;
  inset-inline-start: 0;
  width: 1px;
  background: color-mix(in srgb, var(--text-faint) 45%, transparent);
  transform-origin: top;
}
.drawer-inner {
  padding: var(--space-xs) 0 var(--space-xs) var(--space-md);
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
}
.receipt-notes {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.note-pill {
  padding: 2px 8px;
  border-radius: 999px;
  font-size: var(--text-xs);
  color: var(--text-muted);
  background: color-mix(in srgb, var(--hover) 80%, transparent);
}
.incomplete-note {
  margin: 0;
  font-size: var(--text-xs);
  color: var(--text-muted);
}
.contract-strip { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); }
.contract-badge { padding: 2px 7px; border-radius: 999px; font-size: var(--text-xs); font-weight: 560; color: var(--text); background: color-mix(in srgb, var(--accent) 16%, transparent); border: 1px solid color-mix(in srgb, var(--accent) 35%, transparent); }
.groups { display: flex; flex-direction: column; gap: var(--space-xs-sm); }
.group { display: flex; flex-direction: column; gap: var(--space-xs); }
.group-title { display: flex; align-items: center; gap: var(--space-xs-sm); font-size: var(--text-xs); font-weight: 600; color: var(--text-faint); text-transform: uppercase; letter-spacing: 0.03em; }
.group-count { font-family: var(--font-mono); font-weight: 500; }
.source { margin: 0; font-size: var(--text-xs); font-weight: 500; color: var(--text-muted); }
.attempt { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
.proof-strip { display: grid; grid-template-columns: minmax(0, 1fr); gap: var(--space-xxs); }
.proof-strip .evidence { justify-content: space-between; gap: var(--space-sm); max-width: 100%; text-align: left; }
.proof-strip .evidence > :last-child { font-size: var(--text-xs); flex: 0 1 auto; }
.proof-strip .evidence.failed { color: var(--danger); }
.proof-pill { display: flex; flex-wrap: wrap; align-items: baseline; gap: var(--space-xxs) var(--space-sm); padding: var(--space-xs-sm); }
.proof-pill > :is(code, span:not(:first-of-type)) { flex-basis: 100%; color: var(--text-muted); font-size: var(--text-xs); }
.proof-pill + .proof-pill { border-top: 1px solid var(--border); }
.proof-pill.passed .proof-state { color: var(--success); }
.proof-pill.regression, .proof-pill.new_failure { color: var(--danger); }
.proof-pill.pre_existing_failure, .proof-pill.stale, .proof-pill.not_run, .proof-pill.unknown { color: var(--warning); }
.proof-state { font-weight: 600; }
code { font-family: var(--font-mono); font-size: var(--text-xs); }
.evidence {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 4px 8px;
  border-radius: var(--radius-sm);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.evidence:hover { background: var(--hover); color: var(--text); }
.chevron {
  flex: none;
  color: var(--text-faint);
  opacity: 0.8;
  transition: opacity var(--dur-fast) var(--ease), transform var(--dur-base) var(--ease);
}
.what:hover .chevron, .checks:hover .chevron, .evidence:hover .chevron,
.evidence[aria-expanded="true"] .chevron { opacity: 1; }
.evidence[aria-expanded="true"] .chevron { transform: rotate(90deg); }
.receipts section { min-width: 0; padding: 0; }
p { margin: var(--space-xs) 0; }
.receipts section .btn { max-width: 100%; height: auto; min-height: 28px; margin: var(--space-xs) 0; white-space: normal; }
.file-record { grid-column: 1 / -1; min-width: 0; padding-inline-start: var(--space-md-lg); }
.results {
  align-self: flex-start;
  margin: var(--space-xs) 0 0;
  max-width: 100%;
  white-space: normal;
  height: auto;
  min-height: 28px;
  padding-inline: 10px;
  box-shadow: none;
  background: color-mix(in srgb, var(--hover) 72%, transparent);
  color: var(--text-muted);
}
.results:hover:not(:disabled) {
  background: var(--active);
  color: var(--text);
}
.revealing::before { animation: hang-rail var(--dur-slow) var(--ease); }
@keyframes hang-rail { from { transform: scaleY(0); } }
@container (max-width: 480px) {
  .what { flex-basis: 100%; }
  .actions { margin-inline-start: 0; justify-content: flex-start; }
  .checks { margin-inline-end: auto; }
  .drawer-inner, .file-record { padding-inline: var(--space-xs); }
}
@container (max-width: 300px) {
  .group-files { grid-template-columns: minmax(0, 1fr); justify-items: start; }
  .file-record { justify-self: stretch; }
  .proof-strip .evidence { flex-wrap: wrap; }
}
@media (prefers-reduced-motion: reduce) {
  .chevron { transition: none; }
}
</style>
