<script setup lang="ts">
import { computed, defineAsyncComponent, ref, watch, type Ref } from "vue";
import type { Change, OpenSnapshot, ToolEntry } from "../types";
import { openMenu, ui } from "../ui";
import { activeReview, addToPrompt, mention, projectPref, restoredDiff, setProjectPref, showDiff, showPanel } from "../workspace";
import { changeRows, gitLabel, inNestedRepo, otherNestedChanges, stagedCount, stageState, type GitFileStatus, type GitStatusView } from "../workspaceGit";
import { workspaceGitApi, type GitBranchInfo, type GitStashEntry } from "../workspaceGitApi";
import { queuedRefresh } from "../queuedRefresh";
import { folders, showToast, workspaceChange } from "../bridge";
import { relativeTo } from "../paths";
import { aiReviewView, gitLogView, worktreesView } from "../commandRunner";
import { vKeepScroll } from "../keepScroll";
import { paneErrorText } from "../paneErrors";
import Icon from "./Icon.vue";
import { toolFiles } from "../toolFolds";
import { useInspectorCommit } from "./useInspectorCommit";

const DiffPane = defineAsyncComponent(() => import("./workspace/DiffPane.vue"));
const props = defineProps<{ snap: OpenSnapshot; active: boolean; visible: boolean; expanded: boolean }>();

/** Git status with +/- counts for the Changes list; refreshed when it is shown or a file changes. */
const status = ref<GitStatusView>({ repo: false, files: [] });
const gitRepo = computed(() => status.value.repo);
const nestedRepos = computed(() => status.value.nestedRepos ?? []);
const branchInfo = ref<GitBranchInfo | null>(null);
const stashes = ref<GitStashEntry[]>([]);
const syncing = ref(false);
const gitActionsOpen = ref(false);
watch(() => props.snap.workspace.root, () => {
  gitActionsOpen.value = false;
  branchInfo.value = null;
  stashes.value = [];
});
/** Files with something staged, across the whole project (a commit takes them all). */
const staged = computed(() => stagedCount(status.value.files.filter(f => !inNestedRepo(f.path, nestedRepos.value))));
/** A stage, unstage or commit is running; the controls wait for it. */
const gitBusy = ref(false);
const {
  commitMessage, review, dismissReview, reviewStaged, commitStaged,
  writing, aiWarning, writeMessage, author, saveAuthor,
} = useInspectorCommit(props, gitBusy, staged, loadGit);

/** Open a nested repository as the project: the explicit choice Git actions need. */
function openNestedRepo(repo: string) {
  const root = props.snap.workspace.root.replace(/[\\/]+$/, "");
  void folders.open(`${root}/${repo}`);
}
let gitRequest = 0;
const queueGit = queuedRefresh();
function loadGit() {
  const root = props.snap.workspace.root, id = ++gitRequest;
  return queueGit(() => readGit(root, id));
}
async function readGit(root: string, id: number) {
  const current = () => id === gitRequest && root === props.snap.workspace.root;
  if (!current()) return;
  const view = await workspaceGitApi.status(root, true).catch(() => ({ repo: false, files: [] }));
  if (!current()) return;
  status.value = view;
  if (!view.repo) {
    branchInfo.value = null;
    stashes.value = [];
    return;
  }
  const [branches, stashList] = await Promise.all([
    workspaceGitApi.branches(root).catch(() => null),
    workspaceGitApi.stash("list", root).catch(() => []),
  ]);
  if (current()) {
    branchInfo.value = branches;
    stashes.value = stashList;
  }
}

/** Sync has its own busy flag so it can be stopped without blocking staging. */
async function runGit(busy: Ref<boolean>, action: (root: string) => Promise<void>) {
  const root = props.snap.workspace.root;
  busy.value = true;
  try {
    await action(root);
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    busy.value = false;
    if (root === props.snap.workspace.root) await loadGit();
  }
}

const actionsDisabled = computed(() => gitBusy.value || syncing.value);
function switchBranch(name: string, create = false) {
  const target = name.trim();
  if (!target || actionsDisabled.value) return;
  return runGit(gitBusy, async root => {
    const active = await workspaceGitApi.checkout(target, create, root);
    showToast(create ? `Created and switched to ${active}` : `Switched to ${active}`);
  });
}

function newBranchMenu(event: MouseEvent) {
  openMenu(event, [{
    label: "Create branch",
    icon: "plus",
    prompt: {
      label: "New branch name",
      placeholder: "feat/my-change",
      maxLength: 120,
      confirm: "Create & switch",
      submit: (value) => void switchBranch(value, true),
    },
  }], event.currentTarget as HTMLElement);
}

function syncGit(action: "fetch" | "pull" | "push") {
  if (actionsDisabled.value) return;
  return runGit(syncing, async root => {
    const summary = await workspaceGitApi.sync(action, root);
    showToast(summary.split("\n")[0] || `git ${action} complete`);
  });
}

async function cancelSyncGit() {
  if (!syncing.value) return;
  try {
    await workspaceGitApi.cancelSync(props.snap.workspace.root);
  } catch (e) {
    showToast(paneErrorText(e));
  }
}

function runStash(action: "push" | "pop") {
  if (actionsDisabled.value) return;
  return runGit(gitBusy, async root => {
    stashes.value = await workspaceGitApi.stash(action, root);
    showToast(action === "push" ? "Stashed uncommitted changes" : "Restored latest stash");
  });
}

/** Session files Git can stage here: still changed, and not inside a nested repository. */
const stageable = computed(() => rows.value.filter(r => r.git && !inNestedRepo(r.git.path, nestedRepos.value)));
const allStaged = computed(() => stageable.value.length > 0 && stageable.value.every(r => stageState(r.git) === true));
const someStaged = computed(() => stageable.value.some(r => stageState(r.git) !== false));
/** Stage a row or the whole list; unstage only if the selection is fully staged. */
function setStaged(paths: string[], stage: boolean) {
  if (!paths.length) return;
  dismissReview();
  return runGit(gitBusy, root => workspaceGitApi.stage(paths, stage, root));
}

watch(
  [() => props.visible, () => props.snap.workspace.root, () => props.snap.changes.map((c) => c.revision).join()],
  ([visible]) => { if (visible) void loadGit(); },
  { immediate: true },
);
watch(workspaceChange, ({ root }) => {
  if (props.visible && root && root === props.snap.workspace.root) void loadGit();
});
/** Session-touched files; those git no longer reports as changed (committed or reverted) last. */
const sessionPath = (c: Change) => (c.dir + c.name).replaceAll("\\", "/");
const canCompareGit = computed(() => {
  const path = ui.diffPath && relativeTo(props.snap.workspace.root, ui.diffPath);
  return gitRepo.value || !!(path && inNestedRepo(path, nestedRepos.value));
});
/** An explicit turn review uses its checkpoint regardless of Git status. */
const checkpointScope = computed<{ sessionId: string; engineId?: number | null } | null>((previous) => {
  if (!props.snap.sessionId || (ui.diffTurn === null && canCompareGit.value)) return null;
  const { sessionId, engineId } = props.snap;
  return previous?.sessionId === sessionId && previous.engineId === engineId ? previous : { sessionId, engineId };
});
const rows = computed(() => changeRows(props.snap.changes, sessionPath, status.value.files, gitRepo.value, nestedRepos.value));
const nestedChanges = computed(() => otherNestedChanges(status.value.files, nestedRepos.value, props.snap.changes.map(sessionPath)));
/** Other nested-repository changes, one group per repository, each row split into name and folder. */
const nestedGroups = computed(() => {
  const groups = new Map<string, { repo: string; files: { git: GitFileStatus; name: string; dir: string }[] }>();
  const repos = [...nestedRepos.value].sort((a, b) => b.length - a.length);
  for (const git of nestedChanges.value) {
    const repo = repos.find(r => git.path.startsWith(r + "/")) ?? "";
    const rest = git.path.slice(repo.length + 1);
    const cut = rest.lastIndexOf("/");
    const group = groups.get(repo) ?? { repo, files: [] };
    group.files.push({ git, name: rest.slice(cut + 1), dir: cut < 0 ? "" : rest.slice(0, cut + 1) });
    groups.set(repo, group);
  }
  return [...groups.values()];
});
/** Line counts Dial's own calls reported, for rows git has no numbers for (no repository yet). */
const reported = computed(() => toolFiles(props.snap.entries.filter((e): e is ToolEntry => e.kind === "tool")));
function reportedFor(change: Change) {
  const path = sessionPath(change);
  return reported.value.find((f) => { const p = f.path.replaceAll("\\", "/"); return p === path || p.endsWith(`/${path}`) || path.endsWith(`/${p}`); });
}

// Opening a diff restores this project's last Expand/Shrink choice.
watch(
  () => ui.diffPath,
  (path, before) => {
    if (path && !before && !restoredDiff.value) ui.diffExpanded = projectPref<boolean>("diffExpanded", props.snap.workspace.root) === true;
  },
  { immediate: true },
);
function toggleExpanded() {
  ui.diffExpanded = !ui.diffExpanded;
  setProjectPref("diffExpanded", props.snap.workspace.root, ui.diffExpanded);
}
// Step through the same rows the user picked from, including nested repository changes.
const diffFiles = computed(() => {
  const files = [
    ...rows.value.map(({ item }) => ({ path: item.path, revision: item.revision })),
    ...nestedChanges.value.map(({ path }) => ({ path, revision: undefined })),
  ];
  if (!activeReview.value) return files;
  const revisions = new Map(files.map(file => [relativeTo(props.snap.workspace.root, file.path), file.revision]));
  return activeReview.value.paths.map(path => ({ path, revision: revisions.get(relativeTo(props.snap.workspace.root, path)) }));
});
const fileIndex = computed(() => {
  const root = props.snap.workspace.root, path = ui.diffPath && relativeTo(root, ui.diffPath);
  return diffFiles.value.findIndex(file => relativeTo(root, file.path) === path);
});
function moveFile(step: -1 | 1) {
  if (fileIndex.value < 0) return;
  const file = diffFiles.value[fileIndex.value + step];
  if (file) showDiff(file.path, ui.diffTurn, activeReview.value);
}
</script>

<template>
  <div v-if="ui.diffPath" v-show="ui.inspectorTab === 'changes'" class="panel">
    <DiffPane
      :path="ui.diffPath" :root="snap.workspace.root" :expanded="expanded" :active="active"
      :revision="diffFiles[fileIndex]?.revision"
      :index="ui.diffTurn !== null && !activeReview ? -1 : fileIndex" :total="diffFiles.length"
      :session="checkpointScope" :turn="ui.diffTurn" :can-compare-git="canCompareGit"
      @compare-git="ui.diffTurn = null"
      @back="ui.diffPath = null" @expand="toggleExpanded" @move="moveFile"
    />
  </div>

  <div v-if="ui.inspectorTab === 'changes' && !ui.diffPath" v-keep-scroll="JSON.stringify([snap.workspace.root, snap.sessionId, 'changes'])" class="body">
    <!-- Each turn's results live in the conversation, under its answer.
         Order follows the daily flow: where you are (branch), what changed, then commit it. -->
    <section v-if="gitRepo" class="git-bar top" aria-label="Branch and remote actions">
      <div class="git-bar-row">
        <select
          v-if="branchInfo?.local.length"
          class="s-input git-branch-select mono"
          aria-label="Current Git branch"
          :value="branchInfo.current ?? ''"
          :disabled="actionsDisabled"
          @change="switchBranch(($event.target as HTMLSelectElement).value)"
        >
          <option v-if="!branchInfo.current" value="" disabled>{{ status.branch || "detached HEAD" }}</option>
          <option v-for="b in branchInfo.local" :key="b" :value="b">{{ b }}</option>
        </select>
        <span v-else-if="status.branch" class="git-branch-name mono truncate" :title="status.branch">{{ status.branch }}</span>
        <span v-if="branchInfo?.upstream && (branchInfo.ahead || branchInfo.behind)" class="faint mono git-sync-counts" :title="`${branchInfo.ahead} to push, ${branchInfo.behind} to pull · tracking ${branchInfo.upstream}`">
          <template v-if="branchInfo.ahead">↑{{ branchInfo.ahead }}</template>
          <template v-if="branchInfo.ahead && branchInfo.behind"> </template>
          <template v-if="branchInfo.behind">↓{{ branchInfo.behind }}</template>
        </span>
        <button type="button" class="icon-btn" :disabled="actionsDisabled" title="Create and switch to a new branch" aria-label="New branch" @click="newBranchMenu"><Icon name="plus" :size="14" /></button>
        <button class="btn git-toggle" :aria-label="syncing ? 'Syncing…' : 'Sync & stash'" title="Fetch, pull, push and stash" :aria-expanded="gitActionsOpen || syncing" :disabled="syncing" @click="gitActionsOpen = !gitActionsOpen">
          {{ syncing ? 'Syncing…' : 'Sync' }}<Icon :name="gitActionsOpen || syncing ? 'chevronUp' : 'chevronDown'" :size="12" />
        </button>
      </div>
      <div v-if="gitActionsOpen || syncing" class="git-actions" role="group" aria-label="Sync and stash">
        <button type="button" :disabled="actionsDisabled" title="Fetch remote branches and prune deleted refs" @click="syncGit('fetch')">Fetch</button>
        <button type="button" :disabled="actionsDisabled" title="Fast-forward pull from upstream" @click="syncGit('pull')">Pull<template v-if="branchInfo?.behind"> {{ branchInfo.behind }}</template></button>
        <button type="button" :disabled="actionsDisabled" title="Push current branch to remote" @click="syncGit('push')">Push<template v-if="branchInfo?.ahead"> {{ branchInfo.ahead }}</template></button>
        <button type="button" :disabled="actionsDisabled || !status.files.length" title="Stash uncommitted changes (including untracked files)" @click="runStash('push')">Stash</button>
        <button v-if="stashes.length" type="button" :disabled="actionsDisabled" :title="`Pop latest stash (${stashes[0]?.summary ?? ''})`" @click="runStash('pop')">Pop ({{ stashes.length }})</button>
        <button v-if="syncing" type="button" title="Stop the running Git sync" @click="cancelSyncGit">Stop</button>
      </div>
    </section>
    <div v-if="!snap.changes.length && !nestedChanges.length" class="empty">
      <strong>No changes yet</strong>
      <span>Files Dial edits in this chat appear here.</span>
      <button class="btn btn-secondary" @click="showPanel('files')">Browse project files</button>
    </div>
    <template v-if="snap.changes.length">
      <div class="head files-head" :title="gitRepo ? 'Files Dial edited in this chat. Diffs show every current change to a file, not just Dial’s.' : 'Files Dial edited in this chat, compared with how they were before Dial’s first edit. No Git repository needed.'">
        <label v-if="stageable.length" class="stage">
          <input
            type="checkbox"
            :checked="allStaged"
            :indeterminate="someStaged && !allStaged"
            :disabled="gitBusy"
            :aria-label="allStaged ? 'Unstage all files' : 'Stage all files'"
            :title="allStaged ? 'Unstage all these files' : 'Stage all these files for the next commit'"
            @change="setStaged(stageable.map(r => sessionPath(r.item)), !allStaged)"
          />
        </label>
        <span class="section-label">{{ snap.changes.length }} {{ snap.changes.length === 1 ? "file" : "files" }} edited</span>
        <button v-if="!gitRepo" class="s-link head-link" title="Ask Dial to review these files for bugs and missing tests" @click="addToPrompt('Review the changes to these files for bugs and missing tests:\n' + snap.changes.map(c => mention(c.path)).join('\n'))"><Icon name="sparkle" :size="12" />Review with AI</button>
      </div>
      <div v-for="{ item: change, git, settled } in rows" :key="change.path" class="file-row">
        <label v-if="git && !inNestedRepo(git.path, nestedRepos)" class="stage">
          <input
            type="checkbox"
            :checked="stageState(git) === true"
            :indeterminate="stageState(git) === 'mixed'"
            :disabled="gitBusy"
            :aria-label="`${stageState(git) === true ? 'Unstage' : 'Stage'} ${change.path}`"
            :title="stageState(git) === true ? 'Staged for the next commit; click to unstage' : stageState(git) === 'mixed' ? 'Partly staged; click to stage all of it' : 'Stage for the next commit'"
            @change="setStaged([sessionPath(change)], stageState(git) !== true)"
          />
        </label>
        <span v-else class="stage" />
        <button
          class="file"
          :class="{ settled }"
          :title="settled ? `${change.path}: no uncommitted changes (committed or reverted since)` : change.path"
          @click="ui.diffPath = change.path"
        >
          <Icon name="file" :size="14" />
          <div class="file-text">
            <div class="mono truncate">{{ change.name }}</div>
            <div class="faint truncate">{{ change.dir || "./" }}</div>
          </div>
          <span v-if="git" class="change-stat" :title="gitLabel(git.status)">
            <template v-if="git.added !== undefined"><b v-if="git.added || !git.removed" class="add">+{{ git.added }}</b> <b v-if="git.removed" class="del">−{{ git.removed }}</b></template>
            <span class="code" :class="'code-' + git.status">{{ git.status }}</span>
          </span>
          <span v-else-if="settled" class="change-stat faint">no changes</span>
          <span v-else-if="reportedFor(change)?.added != null" class="change-stat">
            <b v-if="reportedFor(change)!.added || !reportedFor(change)!.removed" class="add">+{{ reportedFor(change)!.added }}</b> <b v-if="reportedFor(change)!.removed" class="del">−{{ reportedFor(change)!.removed }}</b>
          </span>
          <Icon name="chevronRight" :size="13" />
        </button>
      </div>
    </template>
    <section v-if="nestedGroups.length" class="nested-changes" aria-label="Other changes in nested repositories">
      <div class="head" title="Uncommitted changes Dial did not make in this chat, by repository">
        <span class="section-label">Other changes</span>
      </div>
      <details v-for="group in nestedGroups" :key="group.repo" class="nested-group" :open="nestedChanges.length <= 8">
        <summary :title="`${group.files.length} uncommitted ${group.files.length === 1 ? 'change' : 'changes'} in ${group.repo}`">
          <Icon name="chevronRight" :size="12" class="nested-chevron" />
          <span class="mono truncate">{{ group.repo }}</span>
          <span class="faint nested-count">{{ group.files.length }}</span>
          <button v-if="!gitRepo" type="button" class="nested-open" :title="`Open ${group.repo} as the project to use its Git actions`" :aria-label="`Open ${group.repo} as the project`" @click.stop.prevent="openNestedRepo(group.repo)"><Icon name="external" :size="12" /></button>
        </summary>
        <div v-for="{ git, name, dir } in group.files" :key="git.path" class="file-row">
          <span class="stage" />
          <button class="file" :title="git.path" @click="ui.diffPath = git.path">
            <Icon name="file" :size="14" />
            <div class="file-text">
              <div class="mono truncate">{{ name }}</div>
              <div class="faint truncate">{{ dir || "./" }}</div>
            </div>
            <span class="change-stat" :title="gitLabel(git.status)">
              <template v-if="git.added !== undefined"><b v-if="git.added || !git.removed" class="add">+{{ git.added }}</b> <b v-if="git.removed" class="del">−{{ git.removed }}</b></template>
              <span class="code" :class="'code-' + git.status">{{ git.status }}</span>
            </span>
            <Icon name="chevronRight" :size="13" />
          </button>
        </div>
      </details>
    </section>
    <div v-if="!gitRepo && nestedRepos.length" class="nested-repos" aria-label="Git repositories in this folder">
      <span class="section-label">Repositories</span>
      <p class="faint">This folder is not a repository itself. Open one as the project to use its Git actions; Dial never picks between several for you.</p>
      <div v-for="repo in nestedRepos.filter((r) => !nestedGroups.some((g) => g.repo === r))" :key="repo" class="file-row">
        <button type="button" class="file" :title="repo" @click="openNestedRepo(repo)">
          <Icon name="folder" :size="14" />
          <span class="file-text mono truncate">{{ repo }}</span>
          <Icon name="chevronRight" :size="13" />
        </button>
      </div>
    </div>
    <form v-if="gitRepo" class="commit" @submit.prevent="!review && reviewStaged()">
      <div class="commit-head">
        <span class="section-label">Commit</span>
        <button type="button" class="s-link" :disabled="gitBusy || writing || !staged" :title="staged ? 'Dial reads the staged changes and writes a message here; nothing is committed until you review it' : 'Stage files first'" @click="writeMessage">{{ writing ? "Writing…" : "Write with AI" }}</button>
      </div>
      <textarea
        v-model="commitMessage"
        class="commit-message"
        rows="2"
        aria-label="Commit message"
        placeholder="Commit message"
        spellcheck="true"
        @keydown.meta.enter.prevent="!review && reviewStaged()"
        @keydown.ctrl.enter.prevent="!review && reviewStaged()"
      />
      <p v-if="aiWarning" class="faint commit-warning">Dial’s check of this message: {{ aiWarning }}</p>
      <div v-if="author" class="author" role="group" aria-label="Commit author">
        <strong>Git needs your name and email</strong>
        <span class="faint">Git records them on each commit you make. They are saved in Git’s own settings on this computer.</span>
        <input v-model="author.name" class="s-input" aria-label="Your name" placeholder="Your name" autocomplete="name" @keydown.enter.prevent="saveAuthor" />
        <input v-model="author.email" class="s-input" type="email" aria-label="Email address" placeholder="you@example.com" autocomplete="email" spellcheck="false" @keydown.enter.prevent="saveAuthor" />
        <label class="author-scope faint"><input v-model="author.everywhere" type="checkbox" /> Use for all my repositories</label>
        <p v-if="author.error" role="alert" class="s-error">{{ author.error }}</p>
        <div class="commit-foot">
          <button type="button" class="btn btn-secondary" :disabled="author.saving" @click="author = null">Not now</button>
          <button type="button" class="btn btn-primary" :disabled="author.saving || !author.name.trim() || !author.email.trim()" @click="saveAuthor">{{ author.saving ? "Saving…" : "Save author" }}</button>
        </div>
      </div>
      <template v-if="review">
        <strong role="status">Commit {{ review.paths.length }} staged {{ review.paths.length === 1 ? 'path' : 'paths' }}<template v-if="review.branch"> on {{ review.branch }}</template></strong>
        <span class="faint">Includes files staged outside this chat. Only staged changes will be committed.</span>
        <ul aria-label="Staged paths" class="staged-paths mono"><li v-for="path in review.paths" :key="path"><bdi>{{ /[\u0000-\u001f\u007f]/.test(path) ? JSON.stringify(path) : path }}</bdi></li></ul>
        <div class="commit-foot">
          <button type="button" class="btn btn-secondary" :disabled="gitBusy" @click="dismissReview">Cancel</button>
          <button type="button" class="btn btn-primary" :disabled="gitBusy" @click="commitStaged">Commit staged</button>
        </div>
      </template>
      <div v-else class="commit-foot">
        <span class="faint">{{ staged ? `${staged} ${staged === 1 ? "file" : "files"} staged in the project` : "Tick files to stage them" }}</span>
        <button type="submit" class="btn btn-primary" :disabled="gitBusy || !commitMessage.trim()" title="Check the staged files, then commit them (⌘/Ctrl+Enter)">Commit…</button>
      </div>
    </form>
    <nav v-if="gitRepo" class="git-tools" aria-label="Repository views">
      <button type="button" class="git-tool" title="Dial reads your uncommitted changes with the current model and reports; nothing is changed" @click="aiReviewView()">
        <Icon name="sparkle" :size="14" /><span>Review with AI</span>
      </button>
      <button type="button" class="git-tool" title="Recent commits on this branch" @click="gitLogView()">
        <Icon name="list" :size="14" /><span>History</span>
      </button>
      <button type="button" class="git-tool" title="Branches checked out in other folders" @click="worktreesView()">
        <Icon name="folder" :size="14" /><span>Worktrees</span>
      </button>
    </nav>
  </div>
</template>

<style scoped src="./inspectorBody.css"></style>
<style scoped>
.file-row {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  margin: 0 -8px;
}
/* The list's own stage box lines up with the boxes on its rows. */
.stage {
  flex: none;
  width: 24px;
  height: 24px;
  display: grid;
  place-items: center;
}
/* Drawn here: the native box is a grey block on the dark panel and ignores the theme's edges. */
.stage input {
  appearance: none;
  display: grid;
  place-items: center;
  width: 15px;
  height: 15px;
  margin: 0;
  border: 1.4px solid color-mix(in srgb, var(--text-faint) 80%, transparent);
  border-radius: var(--radius-xs);
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease);
}
.stage input:hover:not(:disabled) { border-color: var(--text-muted); }
.stage input:checked,
.stage input:indeterminate {
  border-color: var(--accent);
  background: var(--accent);
}
.stage input::after {
  content: "";
  width: 9px;
  height: 9px;
  background: var(--on-accent);
  opacity: 0;
}
.stage input:checked::after {
  opacity: 1;
  clip-path: polygon(12% 48%, 0 62%, 40% 100%, 100% 22%, 86% 10%, 38% 72%);
}
.stage input:indeterminate::after {
  opacity: 1;
  clip-path: inset(38% 0);
}
.stage input:disabled { opacity: var(--disabled); cursor: default; }
.file {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  flex: 1;
  min-width: 0;
  padding: var(--space-xs-sm) var(--space-sm) var(--space-xs-sm) var(--space-xs);
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  text-align: left;
}
/* Repository actions are buttons; things that open a view are rows. */
.commit, .git-bar, .git-tools, .nested-changes, .nested-repos {
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
  margin-top: var(--space-md);
  padding-top: var(--space-md);
  border-top: 1px solid var(--border);
}
.git-tools, .nested-changes, .nested-repos { gap: var(--space-xxs); }
.git-tools { flex-flow: row wrap; }
.git-tool:first-child { margin-left: calc(-1 * var(--space-xs-sm)); }
.git-tool {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  height: 28px;
  padding: 0 var(--space-xs-sm);
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  font-size: var(--text-sm);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.git-tool:hover, .nested-group > summary:hover, .nested-open:hover { background: var(--hover); color: var(--text); }
.nested-changes > .head { margin-bottom: var(--space-xs); }
.nested-group > summary {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  min-width: 0;
  margin: 0 -8px;
  padding: 5px 8px;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  font-size: var(--text-sm);
  cursor: pointer;
  list-style: none;
}
.nested-group > summary::-webkit-details-marker { display: none; }
.nested-group > summary:focus-visible { outline: 2px solid var(--focus-border); outline-offset: -2px; }
.nested-chevron { flex: none; transition: transform var(--dur-fast) var(--ease); }
.nested-group[open] > summary .nested-chevron { transform: rotate(90deg); }
.nested-count { margin-left: auto; flex: none; font-variant-numeric: tabular-nums; }
.nested-open {
  flex: none;
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  margin: -3px -4px -3px 0;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
}
.nested-repos > p { margin: 0 0 var(--space-xs); line-height: 1.45; }
@media (prefers-reduced-motion: reduce) { .nested-chevron { transition: none; } }
/* The branch bar heads the Changes panel: the context for every file and commit below it. */
.git-bar.top {
  margin: 0 0 var(--space-md);
  padding: 0 0 var(--space-md);
  border-top: 0;
  border-bottom: 1px solid var(--border);
}
.git-sync-counts { flex: none; font-size: var(--text-xs); }
.git-bar.top .icon-btn { width: 28px; height: 28px; }
.files-head {
  flex-wrap: wrap;
  justify-content: flex-start;
  gap: var(--space-xs);
  margin-left: -8px;
}
.files-head .section-label { flex: none; white-space: nowrap; }
.files-head > .section-label:first-child { margin-left: var(--space-sm); }
.files-head .head-link { margin-left: auto; }
.git-toggle { color: var(--text-muted); }
.git-toggle[aria-expanded="true"] { background: var(--active); color: var(--text); }
.git-bar-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-xs-sm);
  min-width: 0;
}
.git-branch-select,
.git-branch-name {
  flex: 1 1 90px;
  min-width: 0;
  max-width: none;
  font-size: var(--text-sm);
}
.git-branch-select { height: 28px; padding: 0 28px 0 var(--space-xs-sm); }
.git-bar .btn { flex: none; }
.git-bar .btn, .git-actions button {
  height: 28px;
  padding: 0 var(--space-sm-md);
  font-size: var(--text-sm);
}
/* Sync and stash: one joined control strip, so four peers don't read as four primary actions. */
.git-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 1px;
  padding: 1px;
  border-radius: var(--radius-sm);
  background: var(--border);
}
.git-actions button {
  flex: 1 1 auto;
  background: var(--sidebar);
  color: var(--text-muted);
  font-weight: 500;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.git-actions button:first-child { border-radius: calc(var(--radius-sm) - 1px) 0 0 calc(var(--radius-sm) - 1px); }
.git-actions button:last-child { border-radius: 0 calc(var(--radius-sm) - 1px) calc(var(--radius-sm) - 1px) 0; }
.git-actions button:hover:not(:disabled) { background: color-mix(in srgb, var(--text) 7%, var(--sidebar)); color: var(--text); }
.git-actions button:disabled { color: var(--text-faint); opacity: var(--disabled); }
.head-link {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.head-link, .commit-head .s-link {
  flex: none;
  min-height: 24px;
  color: var(--accent);
  font-size: var(--text-sm);
}
.commit-head,
.commit-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-xs-sm) var(--space-sm);
}
.commit-head { min-height: 24px; }
.commit-head .s-link:disabled { color: var(--text-faint); cursor: default; }
.commit-foot { flex-wrap: wrap; }
.commit-foot > .faint { flex: 1 1 80px; font-size: var(--text-xs); }
.commit-foot > .btn:last-child { margin-left: auto; }
.commit-warning { margin: 0; font-size: var(--text-xs); }
.staged-paths { overflow: auto; max-height: 12rem; padding-left: 1.4rem; overflow-wrap: anywhere; font-size: var(--text-sm); }
.author { display: flex; flex-direction: column; gap: var(--space-xs-sm); padding: var(--space-sm-md); border: 1px solid var(--border); border-radius: var(--radius-sm); font-size: var(--text-sm); }
.author .s-input { width: 100%; max-width: 100%; }
.author-scope { display: flex; align-items: center; gap: var(--space-xs-sm); min-height: 24px; }
.commit-message {
  width: 100%;
  min-height: 44px;
  resize: vertical;
  padding: var(--space-xs-sm) var(--space-sm);
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font: inherit;
  font-size: var(--text-sm);
  outline: none;
}
.commit-message:focus { border-color: var(--focus-border); }
.file:hover { background: var(--surface); }
.file.settled .file-text { color: var(--text-faint); }
.file-text {
  flex: 1;
  min-width: 0;
  color: var(--text);
  font-size: var(--text-base);
  line-height: 1.4;
}
.change-stat {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  flex: none;
  font-size: var(--text-xs);
  white-space: nowrap;
}
.change-stat .code { font-family: var(--font-mono); color: var(--warning); }
.change-stat .add, .change-stat .code-A, .change-stat .code-U { color: var(--success); }
.change-stat .del, .change-stat .code-D, .change-stat .code-C { color: var(--danger); }
</style>
