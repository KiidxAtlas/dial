<script setup lang="ts">
import LoadingRows from "../LoadingRows.vue";
// Review a file against Git or a turn checkpoint. Outside Git, the default is the file
// as it was before Dial first edited it in this chat, compared with the file now.
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { ask } from "../../confirmation";
import { checkpointPreview, diffHunks, type DiffHunk } from "../../diff";
import { showToast, workspaceChange, workspaceFiles } from "../../bridge";
import { activeReview, addToPrompt, mention, showFile } from "../../workspace";
import { openMenu } from "../../ui";
import { copyText } from "../../sessionActions";
import { paneError, paneErrorText, type PaneError } from "../../paneErrors";
import { relativeTo } from "../../paths";
import { workspaceGitApi } from "../../workspaceGitApi";
import { engineCall, type SessionScope } from "../../engineTools";
import type { DiffScope, DiffView, FileView } from "../../types";
import CodeBlock from "../CodeBlock.vue";
import Icon from "../Icon.vue";

const props = defineProps<{
  path: string;
  root: string;
  revision?: number;
  expanded: boolean;
  active: boolean;
  index: number;
  total: number;
  session?: SessionScope | null;
  turn?: number | null;
  canCompareGit?: boolean;
}>();
const emit = defineEmits<{ back: []; expand: []; move: [step: -1 | 1]; compareGit: [] }>();

const view = ref<DiffView | null>(null);
const scope = ref<DiffScope>("all");
const modes: DiffScope[] = ["all", "unstaged", "staged"];
function navigateScope(event: KeyboardEvent) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const current = modes.indexOf(scope.value);
  let index: number;
  switch (event.key) {
    case "Home": index = 0; break;
    case "End": index = modes.length - 1; break;
    case "ArrowLeft": index = (current + modes.length - 1) % modes.length; break;
    case "ArrowRight": index = (current + 1) % modes.length; break;
    default: return;
  }
  event.preventDefault();
  scope.value = modes[index];
  (event.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>('[role="tab"]')[index].focus();
}
const error = ref<PaneError | null>(null);
const currentFile = ref<FileView | null>(null);
const fileError = ref<PaneError | null>(null);
const reverting = ref(false);

/** The checkpoint a session-mode diff was read from; restoring needs its turn and token. */
interface Checkpoint { turn: number; token: string; safe_restore?: boolean; conflict?: string | null }
const checkpoint = ref<Checkpoint | null>(null);
const tracked = computed(() => !!props.session?.sessionId);

async function checkpointDiff() {
  const scope = props.session!, root = props.root, path = relativeTo(root, props.path);
  let turn = props.turn;
  if (turn == null) {
    const turns = await engineCall<{ session_id: string; turns: { turn: number | null; files: string[] }[] }>(
      "evidence", { action: "turns" }, root, scope);
    if (turns.session_id !== scope.sessionId) throw new Error("The chat changed. Open the file again.");
    for (const candidate of turns.turns) {
      if (candidate.turn && (turn == null || candidate.turn < turn) && candidate.files.includes(path)) turn = candidate.turn;
    }
  }
  if (!turn) throw new Error("Dial kept no copy of this file from before its edits in this chat.");
  const { diff, truncated, ...checkpoint } = await engineCall<Checkpoint & { path: string; diff: string; truncated?: boolean }>(
    "checkpoint_diff", { session_id: scope.sessionId, turn, path }, root, scope);
  const view: DiffView = { path: checkpoint.path, ...checkpointPreview(diff, truncated), base: "checkpoint", deleteOnRevert: false };
  return { view, checkpoint };
}

let request = 0;
let comparisonId = 0;
let deferred = false;
let disposed = false;
onBeforeUnmount(() => { disposed = true; request++; comparisonId++; });
// A hidden pane keeps its scroll and scope. Coalesce changes until it is visible again.
watch(() => props.active, (active) => {
  // Returning from Files can follow a save before any watcher event arrives.
  if (active && (deferred || currentFile.value || fileError.value)) void load();
}, { flush: "post" });
async function load() {
  if (disposed) return;
  const current = ++request;
  deferred = !props.active;
  if (deferred) return;
  try {
    if (props.turn != null && !tracked.value) throw new Error('The chat changed. Reopen the turn to review its checkpoint.');
    const result = tracked.value ? await checkpointDiff() : null;
    const next = result?.view ?? await workspaceFiles.diff(props.path, props.root, scope.value);
    if (current === request) {
      error.value = null;
      checkpoint.value = result?.checkpoint ?? null;
      view.value = next;
      if (!next.diff && !next.truncated) await loadCurrentFile(current);
      else currentFile.value = fileError.value = null;
    }
  } catch (e) {
    if (current === request) {
      checkpoint.value = null;
      view.value = null;
      error.value = paneError(e);
      await loadCurrentFile(current);
    }
  }
}

async function loadCurrentFile(current: number) {
  try {
    const file = await workspaceFiles.read(relative.value, props.root);
    if (current === request) { fileError.value = null; currentFile.value = file; }
  } catch (e) {
    if (current !== request) return;
    currentFile.value = null;
    fileError.value = paneError(e);
  }
}

/** Restore the displayed checkpoint, after the user confirms. */
async function restoreCheckpoint(hunk?: number) {
  const path = relative.value, root = props.root, saved = checkpoint.value, scope = props.session;
  const id = comparisonId;
  if (!saved?.safe_restore || !scope || (hunk !== undefined && view.value?.truncated)) return;
  const confirmed = await ask(
    hunk === undefined
      ? `Restore ${path} to ${props.turn != null ? 'how it was before this turn' : 'how it was before Dial edited it in this chat'}? Only this file changes.`
      : `Undo this change in ${path}? The rest of the file stays as it is.`,
    { title: hunk === undefined ? "Restore file" : "Undo change", kind: "warning", okLabel: hunk === undefined ? "Restore file" : "Undo change" },
  );
  const latest = checkpoint.value;
  if (!confirmed || !props.active || id !== comparisonId || root !== props.root || path !== relative.value
      || !latest?.safe_restore || latest.turn !== saved.turn || latest.token !== saved.token
      || (hunk !== undefined && view.value?.truncated)) return;
  reverting.value = true;
  try {
    if (hunk === undefined) {
      await engineCall("restore_checkpoint_files", { session_id: scope.sessionId, turn: saved.turn, files: [{ path, token: saved.token }] }, root, scope);
    } else {
      await engineCall("restore_checkpoint_hunk", { session_id: scope.sessionId, turn: saved.turn, path, token: saved.token, hunk_index: hunk }, root, scope);
    }
    showToast(hunk === undefined ? `Restored ${path}` : `Undid a change in ${path}`);
    await load();
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    reverting.value = false;
  }
}

/** Discard every uncommitted change to this file, after the user confirms. */
async function revert() {
  if (tracked.value) return restoreCheckpoint();
  const id = comparisonId;
  const path = relative.value, root = props.root;
  // A staged addition can be diffed against HEAD but still has no committed version.
  const untracked = view.value?.deleteOnRevert;
  const confirmed = await ask(
    untracked
      ? `Delete ${path}? It has no committed version, so this removes the file. Your own edits to it are lost too, not just Dial's.`
      : `Revert ${path} to the last commit? This discards every uncommitted change to the file, including your own edits and staged changes, not just Dial's.`,
    { title: untracked ? "Delete new file" : "Revert file", kind: "warning", okLabel: untracked ? "Delete file" : "Revert file" },
  );
  if (!confirmed || !props.active || id !== comparisonId || root !== props.root || path !== relative.value) return;
  reverting.value = true;
  try {
    await workspaceGitApi.revert(path, root);
    showToast(untracked ? `Deleted ${path}` : `Reverted ${path}`);
    await load();
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    reverting.value = false;
  }
}

function hunkText(hunk: DiffHunk) {
  return [hunk.header, ...hunk.lines.map((line) => line.text)].join("\n");
}

/** Undo just this hunk in the working tree, after the user confirms. A hunk that no longer matches
 *  the file is refused by the backend rather than guessed at. */
async function revertHunk(hunk: DiffHunk) {
  const path = relative.value, root = props.root;
  const id = comparisonId;
  const added = hunk.lines.filter((line) => line.kind === "add").length;
  const removed = hunk.lines.filter((line) => line.kind === "del").length;
  const confirmed = await ask(
    `Revert this change in ${path} (+${added} −${removed} lines at ${hunk.header.replace(/^@@ (.*?) @@.*$/, "$1")})? The rest of the file stays as it is. Your own edits in these lines are lost too.`,
    { title: "Revert hunk", kind: "warning", okLabel: "Revert hunk" },
  );
  if (!confirmed || !props.active || id !== comparisonId || root !== props.root || path !== relative.value) return;
  reverting.value = true;
  try {
    await workspaceGitApi.revertHunk(path, hunkText(hunk), root);
    showToast(`Reverted a change in ${path}`);
    await load();
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    reverting.value = false;
  }
}

/** Stage just this hunk into Git's index. */
async function stageHunk(hunk: DiffHunk) {
  const path = relative.value, root = props.root;
  reverting.value = true;
  try {
    await workspaceGitApi.stageHunk(path, hunkText(hunk), root);
    showToast(`Staged a change in ${path}`);
    await load();
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    reverting.value = false;
  }
}

/** Unstage just this hunk from Git's index while keeping the working tree edit. */
async function unstageHunk(hunk: DiffHunk) {
  const path = relative.value, root = props.root;
  reverting.value = true;
  try {
    await workspaceGitApi.unstageHunk(path, hunkText(hunk), root);
    showToast(`Unstaged a change in ${path}`);
    await load();
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    reverting.value = false;
  }
}

/** Resolve an active merge conflict on this file using ours, theirs, or manual resolution. */
async function resolveConflict(strategy: "ours" | "theirs" | "resolved") {
  const path = relative.value, root = props.root;
  const id = comparisonId;
  if (strategy === "ours" || strategy === "theirs") {
    const label = strategy === "ours" ? "Keep ours" : "Take theirs";
    const confirmed = await ask(
      `${label} for ${path}? This replaces the file with ${strategy === "ours" ? "your branch's" : "the incoming"} version and stages it as resolved.`,
      { title: "Resolve merge conflict", kind: "warning", okLabel: label },
    );
    if (!confirmed || !props.active || id !== comparisonId || root !== props.root || path !== relative.value) return;
  }
  reverting.value = true;
  try {
    await workspaceGitApi.resolveConflict(path, strategy, root);
    showToast(
      strategy === "resolved"
        ? `Marked ${path} as resolved`
        : `Resolved ${path} (${strategy === "ours" ? "kept ours" : "took theirs"})`,
    );
    await load();
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    reverting.value = false;
  }
}

const hunks = computed(() => diffHunks(view.value?.diff ?? ""));
const diffLines = ref<HTMLElement | null>(null);
const selectedHunk = ref(0);
// Remember only the last comparison for this review. Capture its owner before
// navigation clears activeReview, while the outgoing element still has layout.
watch([diffLines, activeReview, () => view.value?.base], ([lines, review, base], _, cleanup) => {
  if (!lines || !review || !base) return;
  const key = JSON.stringify([props.path, props.turn, base, scope.value, props.revision]);
  const saved = review.position;
  if (saved?.key === key) {
    lines.scrollTo(saved.left, saved.top);
    selectedHunk.value = Math.min(saved.hunk, Math.max(0, hunks.value.length - 1));
  }
  cleanup(() => {
    review.position = { key, top: lines.scrollTop, left: lines.scrollLeft, hunk: selectedHunk.value };
  });
}, { flush: 'sync' });
watch(hunks, (next) => {
  selectedHunk.value = Math.min(selectedHunk.value, Math.max(0, next.length - 1));
});

async function moveHunk(step: -1 | 1) {
  const count = hunks.value.length;
  if (count < 2) return;
  selectedHunk.value = (selectedHunk.value + step + count) % count;
  // Apply aria-current before scrolling so WebKit lays out the target at its real height.
  await nextTick();
  diffLines.value?.children[selectedHunk.value]?.scrollIntoView({ block: "start", inline: "nearest" });
}

const rows = computed(() => hunks.value.flatMap((hunk) => hunk.lines));
const added = computed(() => rows.value.filter((line) => line.kind === "add").length);
const removed = computed(() => rows.value.filter((line) => line.kind === "del").length);
const source = computed(() => tracked.value || props.turn != null ? 'Checkpoint' : 'Git');
const baseLabel = computed(() => {
  if (view.value?.base === "checkpoint") return props.turn != null ? "Before this turn → now" : "Before Dial’s first edit in this chat → now";
  if (scope.value === "staged") return "Staged changes (index vs. HEAD)";
  if (scope.value === "unstaged") {
    return view.value?.base === "untracked" ? "Untracked file vs. empty file" : "Unstaged changes (working tree vs. index)";
  }
  switch (view.value?.base) {
    case "head": return "Working tree vs. HEAD";
    case "index": return "Working tree vs. index (no commits yet)";
    case "untracked": return "Untracked file vs. empty file";
  }
});
const relative = computed(() => view.value?.path ?? relativeTo(props.root, props.path));
const directory = computed(() => relative.value.slice(0, relative.value.lastIndexOf('/') + 1));

function openInFiles(source?: HTMLElement) {
  showFile(relative.value, null, source);
}

// Primitive sources keep unrelated snapshot updates from restarting checkpoint reads.
watch([
  () => props.root, () => props.path, scope, () => props.session?.sessionId,
  () => props.session?.engineId, () => props.turn, () => props.revision,
], (next, previous) => {
  // A revision-only refresh keeps the current diff or error visible until replaced.
  if (!previous.length || next.slice(0, -1).some((value, i) => value !== previous[i])) {
    comparisonId++;
    view.value = checkpoint.value = error.value = null;
    currentFile.value = fileError.value = null;
  }
  void load();
}, { immediate: true });
watch(workspaceChange, ({ root }) => {
  if (root && root === props.root) void load();
});
function askAbout(hunk: DiffHunk) {
  const patch = hunkText(hunk);
  const excerpt = patch.length > 4000 ? `${patch.slice(0, 4000)}\n[excerpt truncated]` : patch;
  const ticks = excerpt.match(/`+/g) ?? [];
  const fence = "`".repeat(ticks.reduce((n, run) => Math.max(n, run.length + 1), 3));
  addToPrompt(`Review this diff hunk in ${mention(relative.value)} (${baseLabel.value}):\n\n${fence}diff\n${excerpt}\n${fence}`);
}

function copy() {
  if (view.value?.diff && !view.value.truncated) void copyText(view.value.diff, "Diff copied");
}

function askAboutFile() {
  addToPrompt(`About the ${source.value} · ${baseLabel.value} diff for ${mention(relative.value)}: `);
}

/** The less-used file actions, behind "⋯" so the header stays one row. */
function more(event: MouseEvent) {
  const source = event.currentTarget as HTMLElement;
  openMenu(event, [
    { label: "Open in Files", icon: "file", run: () => openInFiles(source) },
    { label: "Copy relative path", icon: "copy", run: () => copyText(relative.value, "Path copied") },
    { label: "Copy diff", icon: "copy", disabled: !view.value?.diff || view.value.truncated, run: copy },
    { label: "Refresh", icon: "refresh", run: () => void load() },
    ...(view.value?.nested ? [] : [
      { divider: true as const },
      tracked.value
        ? { label: "Restore file…", icon: "undo", danger: true, disabled: !(view.value?.diff || view.value?.truncated) || !checkpoint.value?.safe_restore || reverting.value, run: () => void revert() }
        : { label: view.value?.deleteOnRevert ? "Delete file…" : "Revert file…", icon: "undo", danger: true, disabled: !(view.value?.diff || view.value?.truncated) || reverting.value, run: () => void revert() },
    ]),
  ], event.currentTarget as HTMLElement);
}
</script>

<template>
  <div class="diff">
    <!-- One row: back, the file and its counts, file-to-file stepping, expand, and "⋯" for the rest. -->
    <div class="head">
      <button class="icon-btn" title="All changed files" aria-label="All changed files" @click="emit('back')">
        <Icon name="arrowLeft" :size="14" />
      </button>
      <span class="mono file-path" :title="relative"><span class="truncate directory">{{ directory }}</span><span class="truncate filename">{{ relative.slice(directory.length) }}</span></span>
      <span v-if="view && !view.truncated" class="counts"><b class="add">+{{ added }}</b> <b class="del">−{{ removed }}</b></span>
      <div v-if="index >= 0 && total > 1" class="file-nav" aria-label="Changed files navigation">
        <button class="icon-btn" title="Previous file" aria-label="Previous file" :disabled="index === 0" @click="emit('move', -1)"><Icon name="chevronLeft" :size="14" /></button>
        <span>{{ index + 1 }}/{{ total }}</span>
        <button class="icon-btn" title="Next file" aria-label="Next file" :disabled="index + 1 === total" @click="emit('move', 1)"><Icon name="chevronRight" :size="14" /></button>
      </div>
      <button class="icon-btn" title="Open file in Files to view or edit" aria-label="Open file" @click="openInFiles($event.currentTarget as HTMLElement)"><Icon name="file" :size="14" /></button>
      <button
        class="icon-btn"
        :title="expanded ? 'Shrink diff' : 'Expand diff'"
        :aria-label="expanded ? 'Shrink diff' : 'Expand diff'"
        :aria-pressed="expanded"
        @click="emit('expand')"
      ><Icon :name="expanded ? 'compress' : 'expand'" :size="14" /></button>
      <button class="icon-btn" title="More file actions" aria-label="More file actions" @click="more"><Icon name="more" :size="14" /></button>
    </div>
    <div class="scope-bar">
      <div v-if="!tracked" class="scopes" role="tablist" aria-label="Diff view" @keydown="navigateScope">
        <button v-for="mode in modes" :key="mode" role="tab" :aria-selected="scope === mode" :tabindex="scope === mode ? 0 : -1" class="scope-tab" :class="{ on: scope === mode }" @click="scope = mode">
          {{ mode === 'all' ? 'All' : mode === 'unstaged' ? 'Unstaged' : 'Staged' }}
        </button>
      </div>
      <button v-if="turn != null && canCompareGit" class="btn btn-secondary" aria-label="Compare current Git diff" @click="emit('compareGit')">Compare with Git</button>
      <button v-if="baseLabel" class="icon-btn" title="Ask Dial about this change" aria-label="Ask Dial about this change" @click="askAboutFile"><Icon name="chat" :size="14" /></button>
      <div v-if="hunks.length > 1" class="hunk-nav" role="group" aria-label="Diff hunks"
        @keydown.up.exact.prevent.stop="moveHunk(-1)" @keydown.down.exact.prevent.stop="moveHunk(1)">
        <button class="icon-btn" title="Previous hunk (↑)" aria-label="Previous hunk" @click="moveHunk(-1)"><Icon name="chevronUp" :size="14" /></button>
        <span role="status">Hunk {{ selectedHunk + 1 }}/{{ hunks.length }}</span>
        <button class="icon-btn" title="Next hunk (↓)" aria-label="Next hunk" @click="moveHunk(1)"><Icon name="chevronDown" :size="14" /></button>
      </div>
      <p v-if="view" class="note"><strong>{{ source }} · {{ baseLabel }}</strong><template v-if="view.nested"> · Open this repository as a project to stage, revert or commit changes.</template><template v-if="tracked && checkpoint && !checkpoint.safe_restore && view.diff"> · Restore unavailable: {{ checkpoint.conflict || 'the file changed after Dial’s last edit' }}</template></p>
    </div>
    <div v-if="view?.conflicted && !view.nested" class="conflict-bar" role="region" aria-label="Merge conflict resolution">
      <strong>Merge conflict</strong>
      <div class="conflict-actions">
        <button class="btn btn-secondary" :disabled="reverting" @click="resolveConflict('ours')">Keep ours</button>
        <button class="btn btn-secondary" :disabled="reverting" @click="resolveConflict('theirs')">Take theirs</button>
        <button class="btn btn-secondary" :disabled="reverting" @click="resolveConflict('resolved')">Mark resolved</button>
        <button class="btn btn-secondary" @click="openInFiles($event.currentTarget as HTMLElement)">Edit in Files</button>
      </div>
    </div>
    <div v-if="view?.truncated" class="file-context" role="status">
      <strong>Large diff · partial preview</strong>
      <span>Hunk actions are unavailable. File actions still affect the entire file.</span>
      <button class="btn btn-secondary" @click="openInFiles($event.currentTarget as HTMLElement)">Open file</button>
    </div>
    <template v-if="error || (view && !view.diff && !view.truncated)">
      <div class="file-context" role="status">
        <template v-if="error">
          <strong>{{ source }} comparison unavailable: {{ error.title }}</strong>
          <span v-if="error.hint">{{ error.hint }}</span>
          <span class="mono detail">{{ error.detail }}</span>
          <button class="btn btn-secondary" @click="load">Try again</button>
        </template>
        <strong v-else>{{ tracked ? 'No changes left' : scope === 'staged' ? 'No staged changes' : scope === 'unstaged' ? 'No unstaged changes' : 'No uncommitted changes' }}</strong>
      </div>
      <div v-if="currentFile?.text != null" class="lines file-preview">
        <CodeBlock caption="Current file · working copy" :text="currentFile.text" :max-height="100000" />
        <p v-if="currentFile.truncated" class="note">Only the first 512 KB are shown.</p>
      </div>
      <div v-else-if="currentFile" class="empty" role="status">
        <strong>Binary file</strong><span>This file cannot be displayed as text.</span>
        <button class="btn btn-secondary" @click="openInFiles($event.currentTarget as HTMLElement)">Open in Files</button>
      </div>
      <div v-else-if="fileError" class="empty" role="alert">
        <strong>Cannot show the current file</strong><span class="mono detail">{{ fileError.detail }}</span>
        <button v-if="!error" class="btn btn-secondary" @click="load">Try again</button>
      </div>
      <LoadingRows v-else label="Opening current file" :rows="5" />
    </template>
    <div v-else-if="view" ref="diffLines" class="lines diff-lines mono">
      <template v-if="hunks.length">
        <section v-for="(hunk, i) in hunks" :key="i" @focusin="selectedHunk = i"
          :aria-current="hunks.length > 1 && i === selectedHunk ? 'true' : undefined">
          <header class="hunk">
            <span class="truncate" :title="hunk.header">{{ hunk.header }}</span>
            <span v-if="!view.truncated" class="hunk-actions">
              <button
                v-if="tracked && checkpoint?.safe_restore"
                class="btn btn-secondary"
                title="Undo just this change, back to how it was before Dial"
                :disabled="reverting"
                @click="restoreCheckpoint(i)"
              >Undo change</button>
              <button
                v-if="!tracked && scope === 'staged' && !view.nested"
                class="btn btn-secondary"
                title="Unstage just this hunk from Git's index"
                :disabled="reverting"
                @click="unstageHunk(hunk)"
              >Unstage hunk</button>
              <button
                v-if="!tracked && scope !== 'staged' && view.base !== 'untracked' && !view.nested"
                class="btn btn-secondary"
                title="Stage just this hunk into Git's index"
                :disabled="reverting"
                @click="stageHunk(hunk)"
              >Stage hunk</button>
              <button
                v-if="!tracked && scope !== 'staged' && view.base !== 'untracked' && !view.nested"
                class="btn btn-secondary"
                title="Undo just this change in the working tree"
                :disabled="reverting"
                @click="revertHunk(hunk)"
              >Revert hunk</button>
              <button class="btn btn-secondary" @click="askAbout(hunk)">Ask Dial</button>
            </span>
          </header>
          <div v-for="(line, j) in hunk.lines" :key="j" class="line" :class="line.kind">
            <span class="line-no" aria-label="Old line">{{ line.old }}</span>
            <span class="line-no" aria-label="New line">{{ line.next }}</span>
            <span>{{ line.text }}</span>
          </div>
        </section>
      </template>
      <pre v-else class="note">{{ view.diff }}</pre>
    </div>
    <!-- Lines shaped like a diff while it loads, so the pane does not jump when it arrives. -->
    <div v-else class="lines skeleton" role="status" :aria-label="`Loading ${source} diff`">
      <span v-for="(w, i) in [62, 48, 80, 35, 70, 55, 44, 66]" :key="i" :class="{ add: i === 2 || i === 3, del: i === 5 }" :style="{ width: `${w}%` }" />
    </div>
  </div>
</template>

<style scoped>
/* The pane already frames the file; its code block needs no second outline. */
.file-preview :deep(.code-block) { margin: 0; border: 0; border-radius: 0; background: transparent; }
.diff {
  container-type: inline-size;
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}
.head {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  padding-bottom: var(--space-sm);
  font-size: var(--text-sm);
}
.file-path {
  display: flex;
  flex: 1;
  min-width: 0;
}
/* Keep the path readable before making room for the navigation toolbar. */
@container (max-width: 410px) {
  .head { flex-wrap: wrap; }
  .file-path { flex-basis: calc(100% - 40px); }
  .file-nav { margin-right: auto; }
}
.directory { color: var(--text-muted); min-width: 0; }
.filename { flex: none; max-width: 100%; font-weight: 500; }
.hunk-nav,
.file-nav {
  display: flex;
  flex: none;
  align-items: center;
  gap: 0;
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
  color: var(--text-faint);
}
.hunk-nav { color: var(--text-muted); margin-left: auto; }
.counts {
  font-size: var(--text-xs);
  white-space: nowrap;
}
.skeleton {
  display: flex;
  flex-direction: column;
  gap: 9px;
  padding: var(--space-md) var(--space-sm-md);
}
.skeleton span {
  height: 8px;
  border-radius: var(--radius-xs);
  background: var(--hover);
  animation: shimmer 1.4s ease-in-out infinite;
}
.skeleton span.add { background: color-mix(in srgb, var(--success) 16%, transparent); }
.skeleton span.del { background: color-mix(in srgb, var(--danger) 16%, transparent); }
@keyframes shimmer { 50% { opacity: 0.5; } }
@media (prefers-reduced-motion: reduce) { .skeleton span { animation: none; } }
.add {
  color: var(--success);
}
.del {
  color: var(--danger);
}
.lines {
  flex: 1;
  overflow: auto;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--bg);
  font-size: var(--text-sm);
  line-height: 1.65;
  tab-size: 4;
  user-select: text;
  -webkit-user-select: text;
}
.lines > section:not(:first-child, [aria-current]) {
  content-visibility: auto;
  contain-intrinsic-block-size: auto 200px;
}
/* One shared column as wide as the longest line (at least the pane), so every row's tint
 * reaches the same edge when scrolled sideways. `cqi` is the visible pane width, which the
 * hunk header uses to stay put while the code scrolls under it. */
.diff-lines {
  container-type: inline-size;
  display: grid;
  /* At least the longest line, else the whole pane (a percentage minimum would cap the
   * column at the pane, because a grid only grows tracks into free space). */
  grid-template-columns: minmax(max-content, 1fr);
  align-content: start;
}
.line {
  --row: transparent;
  display: grid;
  grid-template-columns: 5.5ch 5.5ch auto;
  white-space: pre;
  padding-right: var(--space-sm-md);
  background: var(--row);
}
/* The gutter stays pinned on the left; it repaints the row tint over an opaque base so code
 * scrolling underneath never shows through. */
.line-no {
  position: sticky;
  left: 0;
  z-index: 1;
  text-align: right;
  padding-right: 1ch;
  color: var(--text-faint);
  background: linear-gradient(var(--row), var(--row)), var(--bg);
  user-select: none;
  -webkit-user-select: none;
}
.line-no + .line-no { left: 5.5ch; box-shadow: inset -1px 0 var(--border); }
.line > :last-child { padding-left: 1.5ch; }
.line.add, .line.del { color: var(--text); }
.line.add { --row: color-mix(in srgb, var(--success) 11%, transparent); }
.line.del { --row: color-mix(in srgb, var(--danger) 11%, transparent); }
.line.add .line-no:not(:empty) { color: var(--success); }
.line.del .line-no:not(:empty) { color: var(--danger); }
.line.add > .line-no:first-child { box-shadow: inset 2px 0 color-mix(in srgb, var(--success) 75%, transparent); }
.line.del > .line-no:first-child { box-shadow: inset 2px 0 color-mix(in srgb, var(--danger) 75%, transparent); }
.line:hover { --row: var(--hover); }
.line.add:hover { --row: color-mix(in srgb, var(--success) 18%, transparent); }
.line.del:hover { --row: color-mix(in srgb, var(--danger) 18%, transparent); }
.hunk {
  position: sticky;
  left: 0;
  z-index: 2;
  box-sizing: border-box;
  width: 100cqi;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-xs) var(--space-sm);
  padding: 5px var(--space-xs) 5px var(--space-sm-md);
  color: var(--text-faint);
  font-size: var(--text-xs);
  background: color-mix(in srgb, var(--text) 3%, var(--bg));
  border-block: 1px solid var(--border);
}
.lines > section:first-child > .hunk { border-top: 0; }
section[aria-current] .hunk { box-shadow: inset 2px 0 var(--accent); color: var(--text-muted); }
.hunk > .truncate { flex: 1 1 20ch; }
.hunk-actions { display: flex; flex-wrap: wrap; gap: 2px; }
/* Hunk actions are quiet text buttons until pointed at, so the code stays the subject. */
.hunk-actions .btn {
  height: 24px;
  padding: 0 var(--space-sm);
  font-family: var(--font-ui);
  font-size: var(--text-xs);
  background: transparent;
  box-shadow: none;
  color: var(--text-muted);
}
.hunk-actions .btn:hover:not(:disabled) { background: var(--hover); color: var(--text); }
.hunk-actions .btn:focus-visible { box-shadow: inset 0 0 0 1px var(--focus-border); }
.scope-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-xs-sm);
  padding-bottom: var(--space-xs-sm);
}
.scopes {
  display: inline-flex;
  gap: var(--space-xxs);
  padding: var(--space-xxs);
  border-radius: var(--radius-sm);
  background: var(--active);
}
.scope-tab {
  border: 0;
  background: transparent;
  color: var(--text-muted);
  font: inherit;
  font-size: var(--text-xs);
  min-height: 28px;
  padding: 3px 10px;
  border-radius: calc(var(--radius-sm) - 1px);
  cursor: pointer;
}
.scope-tab:hover { background: var(--hover); color: var(--text); }
.scope-tab:focus-visible { outline: 2px solid currentColor; outline-offset: -2px; }
.scope-tab.on {
  background: var(--raised);
  color: var(--text);
  box-shadow: var(--shadow-lift);
}
.note {
  margin: 0;
  padding: 0 var(--space-xs);
  font-family: var(--font-ui);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.conflict-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: var(--space-sm);
  margin-bottom: var(--space-sm);
  padding: 7px 10px;
  border: 1px solid color-mix(in srgb, var(--warning) 45%, var(--border));
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--warning) 10%, var(--surface));
  font-size: var(--text-xs);
}
.conflict-bar strong {
  color: var(--warning);
  font-weight: 600;
}
.conflict-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs-sm);
}
.file-context {
  display: grid;
  justify-items: start;
  gap: var(--space-xs);
  margin-bottom: var(--space-sm);
  color: var(--text-muted);
  font-size: var(--text-xs);
  overflow-wrap: anywhere;
}
.file-context strong { font-weight: 600; }
.file-preview { min-height: 0; }
.file-preview .note { padding: var(--space-xs) var(--space-sm); }
.empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-xxs);
  margin-top: var(--space-xl);
  text-align: center;
}
.empty strong {
  font-weight: 500;
  color: var(--text-muted);
}
.empty span {
  font-size: var(--text-sm);
  color: var(--text-faint);
  color: var(--text-faint);
}
.empty .detail {
  max-width: 100%;
  overflow-wrap: anywhere;
  font-size: var(--text-xs);
}
</style>
