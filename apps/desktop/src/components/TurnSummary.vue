<script setup lang="ts">
// What a finished turn did, in one card under it: the files it changed, how its verification
// calls ended, and the next steps (review, undo). Opening it shows the turn's own work timeline
// (where calls sent in one request stay joined) together with the recorded file details.
import { computed, reactive, ref, useId } from "vue";
import { toolTarget, turnSummary, type FileChange } from "../toolFolds";
import { turnFilesLabel, verificationSummary, type Review } from "../turnReview";
import type { ChangesetFile, ProofState } from "../types";
import { changeRows, gitStatusOf, type GitStatusView } from "../workspaceGit";
import { relativeTo } from "../paths";
import { reviewSelection, showDiff } from "../workspace";
import CodeBlock from "./CodeBlock.vue";
import FileChips from "./FileChips.vue";
import Icon from "./Icon.vue";

const props = defineProps<{
  review: Review;
  root: string;
  /** Current git status; files it no longer lists are marked as no longer differing. */
  git?: GitStatusView | null;
  /** The conversation's last turn, which Undo can still take back. */
  undoable: boolean;
  /** Retained checkpoints can be offered (the engine is live and the turn list is loaded). */
  checkpoints: boolean;
}>();
const emit = defineEmits<{ evidence: [index: number, key: string]; checkpoint: [path: string]; undo: []; work: [open: boolean] }>();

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
// Plain replies already have Undo on the prompt. Keep tracking warnings and checks even without edits.
const hasSummary = computed(() => props.review.files.length || props.review.checks.length
  || props.review.tracking?.incomplete || changeset.value?.groups.length || changeset.value?.checks.length);
const verification = computed(() => verificationSummary(props.review, summary.value));
const checksId = useId();
const checksOpen = ref(false);
const hasChecks = computed(() => props.review.checks.length || changeset.value?.checks.length || changeset.value?.contract.triggered_rules?.length);
const proofs = computed(() => [...(changeset.value?.checks ?? [])].sort((a, b) =>
  Number(a.proof_state === 'passed') - Number(b.proof_state === 'passed')));

function proofLabel(state: ProofState): string {
  switch (state) {
    case "passed": return "passed";
    case "regression": return "regression";
    case "pre_existing_failure": return "pre-existing failure";
    case "new_failure": return "failed";
    case "stale": return "stale";
    case "not_run": return "not run";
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
const filesLabel = computed(() => turnFilesLabel(props.review, changeset.value?.checkpoint_turn == null ? settled.value.size : 0));
/** Files no call reported lines for (a shell command or script changed them) take git's count
 *  against the last commit, so every pill still says how much differs. */
const chipFiles = computed(() => {
  const git = props.git;
  if (!git?.repo) return summary.value.files;
  return summary.value.files.map((file) => {
    if (file.added !== null || file.removed !== null) return file;
    const status = gitStatusOf(git.files, relative(file.path.replace(/\\/g, "/")));
    if (status?.added === undefined && status?.removed === undefined) return file;
    return { ...file, added: status.added ?? 0, removed: status.removed ?? 0, sinceCommit: true };
  });
});

// Grouped changes carry contract metadata, but may not cover every recorded path.
const groups = computed(() => {
  const remaining = new Map(chipFiles.value.map(file => [relative(file.path), file]));
  const result: { label: string; files: (FileChange & ChangesetFile)[] }[] = [];
  const seen = new Set<string>();
  for (const group of changeset.value?.groups ?? []) {
    const files: (FileChange & ChangesetFile)[] = [];
    for (const file of group.files) {
      const key = relative(file.path);
      if (seen.has(key)) continue;
      seen.add(key);
      const receipt = remaining.get(key);
      remaining.delete(key);
      files.push({ ...file, ...(receipt ?? { added: null, removed: null }) });
    }
    if (files.length) result.push({ label: group.label, files });
  }
  if (remaining.size) result.push({ label: result.length ? 'Other files' : 'Files', files: [...remaining.values()] });
  return result;
});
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
  <section v-if="hasSummary" class="turn-summary" :class="verification.tone" aria-label="Turn summary">
    <div class="head">
      <button class="what" :aria-expanded="receiptsOpen" :aria-controls="receiptsId" @click="toggleReceipts">
        <span class="status" aria-hidden="true">
          <Icon v-if="verification.tone === 'passed'" name="check" :size="12" />
          <Icon v-else-if="verification.tone === 'failed'" name="cross" :size="12" />
          <span v-else class="dot" />
        </span>
        <span class="headline">
          <strong :title="review.tracking?.incomplete ?? (review.tracking ? 'Net changes to tracked workspace files' : 'Only tool receipts are available for this turn')">{{ filesLabel }}</strong>
          <span class="meta">
            <span v-if="summary.added" class="added">+{{ summary.added }}</span>
            <span v-if="summary.removed" class="removed">−{{ summary.removed }}</span>
            <span v-if="!hasChecks">{{ verification.label }}</span>
          </span>
        </span>
        <Icon class="chevron" name="chevronRight" :size="12" />
      </button>
      <button v-if="hasChecks" class="checks evidence" :aria-label="`Check details: ${verification.label}`" :aria-expanded="checksOpen" :aria-controls="checksId" @click="checksOpen = !checksOpen">
        <span>{{ verification.label }}</span> <Icon class="chevron" name="chevronRight" :size="12" />
      </button>
      <div v-if="summary.files.length || changeset?.groups.length || undoable" class="actions">
        <button v-if="summary.files.length || changeset?.groups.length" class="btn btn-secondary" title="Open the turn’s file diff" @click="reviewChanges()">Review changes</button>
        <button v-if="undoable" class="btn btn-secondary" title="Undo this turn: restore its files and remove it" @click="emit('undo')">
          <Icon name="undo" :size="13" /> Undo turn
        </button>
      </div>
    </div>
    <div v-if="hasChecks" v-show="checksOpen" :id="checksId" class="changeset">
      <template v-if="checksOpen">
        <p>{{ changeset ? 'Verification at turn end · not a live result' : 'Tool receipts only · no turn-end verification available' }}</p>
        <div v-if="changeset?.contract.triggered_rules?.length" class="contract-strip">
          <span class="contract-badge" v-for="rule in changeset.contract.triggered_rules" :key="rule">Contract: {{ rule }}</span>
        </div>
        <div v-if="proofs.length" class="proof-strip">
          <div
            v-for="chk in proofs"
            :key="chk.command"
            class="proof-pill"
            :class="chk.proof_state"
          >
            <strong class="proof-state">{{ proofLabel(chk.proof_state) }}</strong>
            <span>{{ chk.name }}</span>
            <code v-if="chk.name !== chk.command">{{ chk.command }}</code>
            <span v-if="chk.baseline_status">Baseline: {{ chk.baseline_status }}</span>
            <span v-if="chk.required_by_contract?.length">Required by {{ chk.required_by_contract.join(', ') }}</span>
          </div>
        </div>
        <div v-if="review.checks.length" class="proof-strip">
          <button v-for="call in review.checks" :key="call.tool.key" class="evidence" :class="call.tool.state" @click="emit('evidence', call.index, call.tool.key)">
            Show receipt · <span class="truncate mono">{{ toolTarget(call.tool) || call.tool.label }}</span> · {{ call.tool.state }}
          </button>
        </div>
      </template>
    </div>
    <div v-show="receiptsOpen" :id="receiptsId" class="receipts">
      <template v-if="receiptsVisited">
    <p v-if="review.tracking?.incomplete">{{ review.tracking.incomplete }}</p>
    <section v-if="groups.length" class="groups">
      <div v-for="(group, index) in groups" :key="index" class="group">
        <div class="group-title">{{ group.label }} <span class="group-count">{{ group.files.length }}</span></div>
        <FileChips v-slot="{ path }" class="group-files" :files="group.files" :root="root" :turn="turn" :settled="turn == null ? settled : undefined" :inspect="reviewChanges">
          <button class="evidence" :aria-label="`Evidence for ${relative(path)}`" :aria-expanded="openFiles.has(path)" @click="toggleFile(path)">
            Evidence <Icon class="chevron" name="chevronRight" :size="12" />
          </button>
          <div v-if="openFiles.has(path)" class="file-record">
            <p v-if="!calls.get(path)?.length">No separate recorded patch for this file.</p>
            <div v-for="call in calls.get(path)" :key="call.tool.key">
              <CodeBlock v-if="call.tool.output?.caption === 'diff' && call.tool.changedPaths.length === 1" caption="Recorded change · this turn" :text="call.tool.output.text" lang="diff" :max-height="280" />
              <p v-else>No separate recorded patch for this file.</p>
              <button class="btn btn-secondary" @click="emit('evidence', call.index, call.tool.key)">Show tool receipt · {{ call.tool.state }}</button>
            </div>
            <button v-if="checkpoints" class="btn btn-secondary" @click="emit('checkpoint', path)">Review retained checkpoint…</button>
            <button v-if="turn != null" class="btn btn-secondary" @click="showDiff(path)">Compare current working tree</button>
          </div>
        </FileChips>
      </div>
    </section>
      <button v-if="checkpoints" class="btn btn-secondary results" @click="emit('checkpoint', '')">Recorded results &amp; checkpoints…</button>
      </template>
    </div>
  </section>
</template>

<style scoped>
.turn-summary {
  --tone: var(--text-faint);
  margin: var(--space-md) 0 var(--space-xs);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--glass-soft);
  color: var(--text-muted);
  font-size: var(--text-sm);
  transition: border-color var(--dur-base) var(--ease), background var(--dur-base) var(--ease);
}
.turn-summary.passed { --tone: var(--success); }
.turn-summary.partial { --tone: var(--warning); }
.turn-summary.failed {
  --tone: var(--danger);
  border-color: color-mix(in srgb, var(--danger) 35%, var(--border));
  background: color-mix(in srgb, var(--danger) 4%, transparent);
}
.head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-xs) var(--space-sm);
  padding: var(--space-xs-sm) var(--space-sm);
}
.what {
  display: flex;
  flex: 1 1 160px;
  align-items: center;
  gap: var(--space-sm);
  min-width: 0;
  min-height: 32px;
  padding: var(--space-xs);
  text-align: left;
  border-radius: var(--radius-sm);
  transition: background var(--dur-fast) var(--ease);
}
.what:hover { background: var(--hover); }
.what:focus-visible, .evidence:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 1px; }
.headline { display: flex; flex: 1; flex-wrap: wrap; align-items: baseline; gap: var(--space-xxs) var(--space-sm); min-width: 0; overflow-wrap: anywhere; }
.actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: var(--space-xs) var(--space-xs-sm); margin-inline-start: auto; }
.what[aria-expanded="true"] > .chevron { transform: rotate(90deg); }
.status {
  display: grid;
  flex: none;
  place-items: center;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  color: var(--tone);
  background: color-mix(in srgb, var(--tone) 14%, transparent);
  transition: color var(--dur-base) var(--ease), background var(--dur-base) var(--ease);
}
.dot { width: 6px; height: 6px; border-radius: 50%; background: var(--tone); }
.headline strong { font-size: var(--text-ui); font-weight: 560; color: var(--text); }
.meta { display: inline-flex; flex-wrap: wrap; align-items: baseline; gap: var(--space-xxs) var(--space-sm); min-width: 0; }
.added, .removed {
  font-family: var(--font-mono);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
  padding: 1px var(--space-xs);
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, currentColor 10%, transparent);
}
.added { color: var(--success); }
.removed { color: var(--danger); }
.checks, .proof-strip .evidence { max-width: 100%; text-align: left; overflow-wrap: anywhere; }
.failed .checks, .partial .checks { color: var(--tone); font-weight: 560; }
.head .btn { height: 28px; }
.changeset { padding: 0 var(--space-md) var(--space-sm-md); display: flex; flex-direction: column; gap: var(--space-sm); overflow-wrap: anywhere; }
.contract-strip { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); }
.contract-badge { padding: 2px 7px; border-radius: 999px; font-size: var(--text-xs); font-weight: 560; color: var(--text); background: color-mix(in srgb, var(--accent, #6366f1) 16%, transparent); border: 1px solid color-mix(in srgb, var(--accent, #6366f1) 35%, transparent); }
.groups { display: flex; flex-direction: column; gap: var(--space-xs-sm); }
.group { display: flex; flex-direction: column; gap: var(--space-xs); }
.group-title { display: flex; align-items: center; gap: var(--space-xs-sm); font-size: var(--text-xs); font-weight: 600; color: var(--text-faint); text-transform: uppercase; letter-spacing: 0.03em; }
.group-count { font-family: var(--font-mono); font-weight: 500; }
.proof-strip { display: flex; flex-wrap: wrap; gap: 5px; }
.proof-strip .evidence { min-width: 0; }
.proof-strip .evidence.failed { color: var(--danger); }
.proof-pill > * { min-width: 0; overflow-wrap: anywhere; }
.proof-pill { display: inline-flex; flex-wrap: wrap; max-width: 100%; align-items: center; gap: 5px; padding: 2px 7px; border-radius: var(--radius-sm); border: 1px solid var(--border); font-size: var(--text-xs); font-family: var(--font-mono); }
.proof-pill.passed { border-color: color-mix(in srgb, var(--success) 45%, transparent); color: var(--success); }
.proof-pill.regression, .proof-pill.new_failure { border-color: color-mix(in srgb, var(--danger) 50%, transparent); color: var(--danger); }
.proof-pill.pre_existing_failure { border-color: color-mix(in srgb, var(--warning, #d97706) 45%, transparent); color: var(--warning, #d97706); }
.proof-pill.stale, .proof-pill.not_run { color: var(--warning); }
.proof-state { font-weight: 600; }
.receipts { border-top: 1px solid var(--border); }
@media (prefers-reduced-motion: no-preference) {
  .receipts, .file-record { animation: rise var(--dur-base) var(--ease) both; }
}
.evidence { display: inline-flex; align-items: center; gap: var(--space-xs); padding: var(--space-xs-sm); border-radius: var(--radius-sm); }
.evidence:hover { background: var(--hover); color: var(--text); }
.chevron { flex: none; color: var(--text-faint); transition: transform var(--dur-base) var(--ease); }
.evidence[aria-expanded="true"] .chevron { transform: rotate(90deg); }
.receipts section { min-width: 0; padding: var(--space-sm) var(--space-md); }
p { margin: var(--space-xs) 0; }
.receipts section .btn { max-width: 100%; height: auto; min-height: 28px; margin: var(--space-xs) 0; white-space: normal; }
.file-record { grid-column: 1 / -1; min-width: 0; padding-inline-start: var(--space-md-lg); }
.results { margin: var(--space-sm) var(--space-md); }
@media (prefers-reduced-motion: reduce) { .chevron { transition: none; } }
</style>
