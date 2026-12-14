<script setup lang="ts">
// What a finished turn did, in one card under it: the files it changed, how its verification
// calls ended, and the next steps (review, undo). Opening it shows the turn's own work timeline
// (where calls sent in one request stay joined) together with the recorded file details.
import { computed, ref, useId } from "vue";
import { checksLabel, turnSummary } from "../toolFolds";
import { turnFilesLabel, type Review } from "../turnReview";
import type { ProofState } from "../types";
import { changeRows, gitStatusOf, type GitStatusView } from "../workspaceGit";
import { ui } from "../ui";
import { showDiff, showPanel } from "../workspace";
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

// Mount details on first expansion, then preserve nested disclosures when collapsed.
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
const checks = computed(() => {
  const cs = changeset.value;
  if (!cs) return checksLabel(summary.value);
  const parts: string[] = [];
  if (cs.summary.regressions) parts.push(`${cs.summary.regressions} regression${cs.summary.regressions === 1 ? "" : "s"}`);
  const newFails = cs.summary.checks_failed - cs.summary.regressions - cs.summary.pre_existing_failures;
  if (newFails > 0) parts.push(`${newFails} failed`);
  if (cs.summary.pre_existing_failures) parts.push(`${cs.summary.pre_existing_failures} pre-existing`);
  if (cs.summary.checks_passed) parts.push(`${cs.summary.checks_passed} passed`);
  if (cs.summary.checks_stale) parts.push(`${cs.summary.checks_stale} stale`);
  if (cs.summary.checks_not_run) parts.push(`${cs.summary.checks_not_run} not run`);
  return parts.length ? parts.join(" · ") : checksLabel(summary.value);
});
/** A regression or new failure colours the card red; pre-existing failures alone stay neutral/amber. */
const tone = computed(() => {
  const cs = changeset.value;
  if (cs) {
    if (cs.summary.regressions > 0) return "failed";
    if (cs.summary.checks_failed > cs.summary.pre_existing_failures) return "failed";
    if (cs.summary.checks_passed > 0 && cs.summary.checks_not_run === 0 && cs.summary.checks_stale === 0) return "passed";
    return "plain";
  }
  return summary.value.failed ? "failed" : summary.value.passed && !summary.value.unknown ? "passed" : "plain";
});

function proofLabel(state: ProofState): string {
  switch (state) {
    case "passed": return "passed";
    case "regression": return "regression";
    case "pre_existing_failure": return "pre-existing";
    case "new_failure": return "failed";
    case "stale": return "stale";
    case "not_run": return "not run";
  }
}

function inspectChangesetFile(path: string) {
  showDiff(path, changeset.value?.checkpoint_turn ?? null);
}
const relative = (path: string) => (path.startsWith(`${props.root}/`) ? path.slice(props.root.length + 1) : path);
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

function reviewChanges() {
  ui.diffPath = null;
  showPanel("changes");
}
function workingTree(path: string) {
  showDiff(path);
}
</script>

<template>
  <section class="turn-summary" :class="tone" aria-label="Turn summary">
    <div class="head">
      <button class="what" :aria-expanded="receiptsOpen" :aria-controls="receiptsId" @click="toggleReceipts">
        <span class="status" aria-hidden="true">
          <Icon v-if="tone === 'passed'" name="check" :size="12" />
          <Icon v-else-if="tone === 'failed'" name="cross" :size="12" />
          <span v-else class="dot" />
        </span>
        <span class="headline">
          <strong :title="review.tracking?.incomplete ?? (review.tracking ? 'Net changes to tracked workspace files' : 'Only tool receipts are available for this turn')">{{ filesLabel }}</strong>
          <span class="meta">
            <span v-if="summary.added" class="added">+{{ summary.added }}</span>
            <span v-if="summary.removed" class="removed">−{{ summary.removed }}</span>
            <span class="checks">{{ checks }}</span>
          </span>
        </span>
        <Icon class="chevron" name="chevronRight" :size="12" />
      </button>
      <div v-if="summary.files.length || undoable" class="actions">
        <button v-if="summary.files.length" class="btn btn-secondary" title="Open the Changes panel" @click="reviewChanges">Review changes</button>
        <button v-if="undoable" class="btn btn-secondary" title="Undo this turn: restore its files and remove it" @click="emit('undo')">
          <Icon name="undo" :size="13" /> Undo turn
        </button>
      </div>
    </div>
    <div v-show="receiptsOpen" :id="receiptsId" class="receipts">
      <template v-if="receiptsVisited">
    <div v-if="changeset && (changeset.groups.length || changeset.checks.length)" class="changeset">
      <div v-if="changeset.contract.triggered_rules?.length" class="contract-strip">
        <span class="contract-badge" v-for="rule in changeset.contract.triggered_rules" :key="rule">Contract: {{ rule }}</span>
      </div>
      <div v-if="changeset.groups.length" class="groups">
        <div v-for="group in changeset.groups" :key="group.id" class="group">
          <div class="group-title">
            <span>{{ group.label }}</span>
            <span class="group-count">{{ group.files.length }}</span>
          </div>
          <div class="group-files">
            <button
              v-for="file in group.files"
              :key="file.path"
              class="file-pill"
              :class="{ active: ui.inspectorOpen && ui.inspectorTab === 'changes' && ui.diffPath === file.path && ui.diffTurn === (changeset.checkpoint_turn ?? null), settled: changeset.checkpoint_turn == null && settled.has(file.path) }"
              :title="file.contract_rules?.length ? `Contract rules: ${file.contract_rules.join(', ')}` : file.path"
              @click="inspectChangesetFile(file.path)"
            >
              <span>{{ relative(file.path) }}</span>
              <span v-if="file.overlap" class="pill-warn" :title="file.overlap">!</span>
            </button>
          </div>
        </div>
      </div>
      <div v-if="changeset.checks.length" class="proof-strip">
        <span
          v-for="chk in changeset.checks"
          :key="chk.command"
          class="proof-pill"
          :class="chk.proof_state"
          :title="`${chk.command}${chk.baseline_status ? ` (baseline: ${chk.baseline_status})` : ''}${chk.required_by_contract?.length ? ` · required by ${chk.required_by_contract.join(', ')}` : ''}`"
        >
          <span class="proof-name">{{ chk.name }}</span>
          <span class="proof-state">{{ proofLabel(chk.proof_state) }}</span>
        </span>
      </div>
    </div>
    <FileChips v-else-if="summary.files.length" class="chips" :files="chipFiles" :settled="settled" />
      <section v-if="review.files.length">
        <h4>Files</h4>
        <details v-for="file in review.files" :key="file.path">
          <summary :title="file.path"><Icon class="chevron" name="chevronRight" :size="12" />{{ relative(file.path) }}</summary>
          <p v-if="!file.calls.length">No separate recorded patch for this file.</p>
          <div v-for="call in file.calls" :key="call.tool.key">
            <CodeBlock v-if="call.tool.output?.caption === 'diff' && call.tool.changedPaths.length === 1" caption="Recorded change · this turn" :text="call.tool.output.text" lang="diff" :max-height="280" />
            <p v-else>No separate recorded patch for this file.</p>
            <button class="btn btn-secondary" @click="emit('evidence', call.index, call.tool.key)">Show tool receipt · {{ call.tool.state }}</button>
          </div>
          <button v-if="checkpoints" class="btn btn-secondary" @click="emit('checkpoint', file.path)">Review retained checkpoint…</button>
          <button class="btn btn-secondary" @click="workingTree(file.path)">Compare current working tree</button>
        </details>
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
  border-block: 1px solid var(--border);
  color: var(--text-muted);
  font-size: var(--text-sm);
  transition: border-color var(--dur-base) var(--ease), background var(--dur-base) var(--ease);
}
.turn-summary.passed { --tone: var(--success); }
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
.what:focus-visible, summary:focus-visible, .file-pill:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 1px; }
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
.checks:not(:first-child)::before { content: "·"; margin-right: var(--space-sm); color: var(--text-faint); }
.failed .checks { color: var(--danger); font-weight: 560; }
.head .btn { height: 28px; }
.chips { padding: 0 var(--space-md) var(--space-sm-md); }
.changeset { padding: 0 var(--space-md) var(--space-sm-md); display: flex; flex-direction: column; gap: var(--space-sm); }
.contract-strip { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); }
.contract-badge { padding: 2px 7px; border-radius: 999px; font-size: var(--text-xs); font-weight: 560; color: var(--text); background: color-mix(in srgb, var(--accent, #6366f1) 16%, transparent); border: 1px solid color-mix(in srgb, var(--accent, #6366f1) 35%, transparent); }
.groups { display: flex; flex-direction: column; gap: var(--space-xs-sm); }
.group { display: flex; flex-direction: column; gap: var(--space-xs); }
.group-title { display: flex; align-items: center; gap: var(--space-xs-sm); font-size: var(--text-xs); font-weight: 600; color: var(--text-faint); text-transform: uppercase; letter-spacing: 0.03em; }
.group-count { font-family: var(--font-mono); font-weight: 500; }
.group-files { display: flex; flex-wrap: wrap; gap: 5px; }
.file-pill { display: inline-flex; align-items: center; gap: var(--space-xs); padding: 3px 8px; border-radius: var(--radius-sm); border: 1px solid var(--border); background: var(--surface, transparent); color: var(--text); font-family: var(--font-mono); font-size: var(--text-xs); cursor: pointer; }
.file-pill, .proof-pill { max-width: 100%; overflow-wrap: anywhere; }
.file-pill:hover, .file-pill.active { border-color: var(--text-muted); background: var(--hover); }
.file-pill.settled { opacity: 0.6; text-decoration: line-through; }
.pill-warn { color: var(--danger); font-weight: 700; }
.proof-strip { display: flex; flex-wrap: wrap; gap: 5px; }
.proof-pill { display: inline-flex; align-items: center; gap: 5px; padding: 2px 7px; border-radius: var(--radius-sm); border: 1px solid var(--border); font-size: var(--text-xs); font-family: var(--font-mono); }
.proof-pill.passed { border-color: color-mix(in srgb, var(--success) 45%, transparent); color: var(--success); }
.proof-pill.regression, .proof-pill.new_failure { border-color: color-mix(in srgb, var(--danger) 50%, transparent); color: var(--danger); }
.proof-pill.pre_existing_failure { border-color: color-mix(in srgb, var(--warning, #d97706) 45%, transparent); color: var(--warning, #d97706); }
.proof-pill.stale, .proof-pill.not_run { color: var(--text-faint); }
.proof-state { opacity: 0.85; font-weight: 600; }
.receipts { border-top: 1px solid var(--border); }
@media (prefers-reduced-motion: no-preference) {
  .receipts, details[open] > div { animation: rise var(--dur-base) var(--ease) both; }
}
summary {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  padding: 7px 12px;
  cursor: pointer;
  list-style: none;
  overflow-wrap: anywhere;
}
summary::-webkit-details-marker { display: none; }
summary:hover { background: var(--hover); color: var(--text); }
.chevron { flex: none; color: var(--text-faint); transition: transform var(--dur-base) var(--ease); }
details[open] > summary > .chevron { transform: rotate(90deg); }
.receipts section { min-width: 0; padding: var(--space-sm) var(--space-md); border-top: 1px solid var(--border); }
h4 { margin: 0 0 var(--space-xs); font-size: inherit; font-weight: 600; }
p { margin: var(--space-xs) 0; }
.receipts section summary { padding: var(--space-xs-sm) 0; font-family: var(--font-mono); }
.receipts section .btn { max-width: 100%; height: auto; min-height: 28px; margin: var(--space-xs) 0; white-space: normal; }
.receipts section details > div { padding-inline-start: var(--space-md-lg); }
.results { margin: var(--space-sm) var(--space-md); }
@media (prefers-reduced-motion: reduce) { .chevron { transition: none; } }
</style>
