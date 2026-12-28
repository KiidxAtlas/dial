<script setup lang="ts">
import { computed, defineAsyncComponent, h, nextTick, reactive, ref, watch } from "vue";
import type { Change, OpenSnapshot, ToolEntry } from "../types";
import { entryKey, openMenu, runItemKey, toggle, ui, type DockPanel, type InspectorTab } from "../ui";
import { activeReview, addToPrompt, inspectorLimit, inspectorWidth, mention, MIN_WIDTH, projectPref, restoredDiff, setInspectorWidth, setProjectPref, showDiff, showPanel, workspace } from "../workspace";
import { boardPrefs } from "../panelPreferences";
import { changeRows, gitLabel, inNestedRepo, otherNestedChanges, stagedCount, stageState, type GitFileStatus } from "../workspaceGit";
import { workspaceGitApi, type CommitReview, type GitBranchInfo, type GitStashEntry } from "../workspaceGitApi";
import { queuedRefresh } from "../queuedRefresh";
import { useDocumentVisible } from "../documentVisible";
import { folders, showToast, workspaceChange } from "../bridge";
import { relativeTo } from "../paths";
import { aiReviewView, gitLogView, worktreesView } from "../commandRunner";
import { vKeepScroll } from "../keepScroll";
import { needsGitIdentity, paneErrorText } from "../paneErrors";
import Icon from "./Icon.vue";
// Each panel (and the terminal emulator, editor and browser code behind it) loads on first visit.
const BrowserPane = defineAsyncComponent(() => import("./workspace/BrowserPane.vue"));
const DiffPane = defineAsyncComponent(() => import("./workspace/DiffPane.vue"));
const FilesPane = defineAsyncComponent(() => import("./workspace/FilesPane.vue"));
const TerminalPane = defineAsyncComponent(() => import("./workspace/TerminalPane.vue"));
const BoardsPane = defineAsyncComponent(() => import("./workspace/BoardsPane.vue"));
const AppPane = defineAsyncComponent(() => import("./workspace/AppPane.vue"));
import JobDiscovery from './JobDiscovery.vue';
import LoadingRows from './LoadingRows.vue';
import { statusText } from '../activityWatch';
import ActivityWatch from './ActivityWatch.vue';
import ActivityOutcome from './ActivityOutcome.vue';
import SessionReview from './SessionReview.vue';
import ToolRun from "./ToolRun.vue";
import { keepReviews, reviewsByRun, turnReviews, type Review } from '../turnReview';
import { conversationEntries, keepRuns, toolFiles, toolRuns, type ToolRun as Run } from "../toolFolds";
import { codeParts } from "../codeParts";

const props = defineProps<{ snap: OpenSnapshot; open: boolean }>();

const pinned = [
  { id: "plan", label: "Plan", icon: "list" },
  { id: "changes", label: "Changes", icon: "diff" },
] as const;
const rosters = [
  { id: "workers", label: "Workers", icon: "workers" },
  { id: "peers", label: "Peers", icon: "chat" },
] as const;
/** Workspace tools: one click each, shown as icons beside the two main tabs. */
const toolTabs = [
  { id: "files", label: "Files", icon: "files" },
  { id: "terminal", label: "Terminal", icon: "terminal" },
  { id: "browser", label: "Browser", icon: "globe" },
] as const;
/** Less used panels, in the overflow menu. */
const auxiliary = [
  { id: "work", label: "Work", icon: "activity" },
  { id: "peers", label: "Peers", icon: "chat" },
  { id: "app", label: "App", icon: "monitor" },
  { id: "boards", label: "Boards", icon: "chip" },
] as const;
/** What Dial is doing in this chat: its tool calls and background jobs, or its workers. */
const workViews = [
  { id: "activity", label: "Activity" },
  { id: "workers", label: "Workers" },
] as const;
type WorkView = (typeof workViews)[number]["id"];
const workView = ref<WorkView>("activity");
const isWork = (tab: InspectorTab): tab is WorkView => tab === "activity" || tab === "workers";
watch(() => ui.inspectorTab, tab => { if (isWork(tab)) workView.value = tab; }, { immediate: true });
const openAuxiliary = computed(() => auxiliary.find(t => t.id === (isWork(ui.inspectorTab) ? "work" : ui.inspectorTab)));
/** Reopens the last view, unless it is already docked below. */
function openAux(id: (typeof auxiliary)[number]["id"]) {
  if (id !== "work") return showPanel(id);
  showPanel(ui.dockedPanel === workView.value ? "activity" : workView.value);
}
const modifier = navigator.platform.includes("Mac") ? "⌘" : "Ctrl+";
const hints: Partial<Record<InspectorTab, string>> = { files: `${modifier}⇧E`, terminal: modifier === "⌘" ? "⌃`" : "Ctrl+`", browser: `${modifier}⇧B` };
const panelButton = ref<HTMLButtonElement>();
const inspector = ref<HTMLElement>();
function panelMenu(event: MouseEvent) {
  const items = auxiliary.filter(tab => tab.id !== "boards" || boardPrefs.showShortcut);
  openMenu(event, items.map(tab => ({ label: tab.label, icon: tab.icon, run: () => openAux(tab.id) })), event.currentTarget as HTMLElement);
}

/** Heavy panels mount on first visit and stay mounted, so a shell or a page survives tab switches. */
const visited = reactive(new Set<InspectorTab>());
watch(
  () => [ui.inspectorTab, props.open, ui.dockedPanel] as const,
  ([tab, open, docked]) => {
    if (!open) return;
    visited.add(tab);
    if (docked) visited.add(docked);
  },
  { immediate: true },
);
const visiblePanel = (tab: InspectorTab) => ui.inspectorTab === tab || ui.dockedPanel === tab;
const shown = (tab: InspectorTab) => props.open && !ui.settingsOpen && visiblePanel(tab);
const liveRoster = computed(() => props.snap.connection.state === 'live' && props.snap.sessionId);
const documentVisible = useDocumentVisible();
const changesVisible = computed(() => documentVisible.value && shown("changes"));
// Key each pane once. Put the dock last in DOM order so keyboard navigation follows the stack.
const blocks = computed(() => [...toolTabs, ...rosters]
  .filter(tab => visited.has(tab.id))
  .sort((a, b) => Number(a.id === ui.dockedPanel) - Number(b.id === ui.dockedPanel)));
const previousPanel = ref<InspectorTab>("changes");
watch(() => ui.inspectorTab, (_, previous) => { previousPanel.value = previous; });
function toggleDock(tab: DockPanel) {
  // Moving a panel must not reset file navigation or clear a selected line range.
  if (ui.dockedPanel === tab) {
    ui.dockedPanel = null;
    ui.inspectorTab = tab;
  } else {
    ui.inspectorTab = ui.dockedPanel ?? previousPanel.value;
    ui.dockedPanel = tab;
  }
  // The panel's button moves between the bar and its docked header; focus follows it.
  void nextTick(() => inspector.value?.querySelector<HTMLElement>(`.dock-action[data-panel="${tab}"]`)?.focus());
}
function DockButton({ panel, label }: { panel: DockPanel; label: string }) {
  const docked = ui.dockedPanel === panel;
  const action = docked ? 'Undock' : 'Dock';
  return h('button', {
    type: 'button', class: 'icon-btn dock-action', 'data-panel': panel, 'aria-label': `${action} ${label}`,
    title: docked ? `Show ${label} as its own panel` : `Keep ${label} below the other panels`,
    onClick: () => toggleDock(panel),
  }, [h(Icon, { name: docked ? 'expand' : 'panelBottom', size: 14 })]);
}
/** The open panel, when it can be docked: its Dock button is always in the bar. */
const dockable = computed(() => [...toolTabs, ...rosters].find((tab): tab is typeof tab & { id: DockPanel } =>
  tab.id === ui.inspectorTab && tab.id !== 'peers'));

const done = computed(() => props.snap.plan.filter((t) => t.status === "completed").length);
const progress = computed(() => (props.snap.plan.length ? (done.value / props.snap.plan.length) * 100 : 0));
/** Newest groups first, with calls in each group kept in execution order. */
const ACTIVITY_PAGE = 50;
const activityLimit = ref(ACTIVITY_PAGE);
const activity = ref<HTMLElement>();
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

/** Git status with +/- counts for the Changes list; refreshed when it is shown or a file changes. */
const gitFiles = ref<GitFileStatus[]>([]);
/** Whether the project is a git repository; `false` until a status says so. */
const gitRepo = ref(false);
const nestedRepos = ref<string[]>([]);
/** The checked-out branch from the latest status. */
/** The checked-out branch from the latest status. */
const gitBranch = ref<string | null>(null);
const branchInfo = ref<GitBranchInfo | null>(null);
const stashes = ref<GitStashEntry[]>([]);
const syncing = ref(false);
const gitActionsOpen = ref(false);
watch(() => props.snap.workspace.root, () => { gitActionsOpen.value = false; });
/** Files with something staged, across the whole project (a commit takes them all). */
const staged = computed(() => stagedCount(gitFiles.value.filter(f => !inNestedRepo(f.path, nestedRepos.value))));
const commitMessage = ref("");
/** A stage, unstage or commit is running; the controls wait for it. */
const gitBusy = ref(false);
const review = ref<CommitReview | null>(null);
let reviewRevision = 0;
function dismissReview() {
  reviewRevision++;
  review.value = null;
}
watch([() => props.snap.workspace.root, () => props.snap.sessionId, commitMessage, () => shown("changes")], dismissReview, { flush: "sync" });
watch(() => props.snap.workspace.root, () => { commitMessage.value = ""; author.value = null; branchInfo.value = null; stashes.value = []; });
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
  try {
    const view = await workspaceGitApi.status(root, true);
    if (!current()) return;
    gitFiles.value = view.files;
    nestedRepos.value = view.nestedRepos ?? [];
    gitRepo.value = view.repo;
    gitBranch.value = view.branch ?? null;
    if (view.repo) {
      const [branches, stashList] = await Promise.all([
        workspaceGitApi.branches(root).catch(() => null),
        workspaceGitApi.stash("list", root).catch(() => []),
      ]);
      if (current()) {
        branchInfo.value = branches;
        stashes.value = stashList;
      }
    } else {
      branchInfo.value = null;
      stashes.value = [];
    }
  } catch {
    if (current()) {
      gitFiles.value = [];
      nestedRepos.value = [];
      gitRepo.value = false;
      gitBranch.value = null;
      branchInfo.value = null;
      stashes.value = [];
    }
  }
}

async function switchBranch(name: string, create = false) {
  const target = name.trim();
  if (!target || gitBusy.value || syncing.value) return;
  const root = props.snap.workspace.root;
  gitBusy.value = true;
  try {
    const active = await workspaceGitApi.checkout(target, create, root);
    showToast(create ? `Created and switched to ${active}` : `Switched to ${active}`);
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    gitBusy.value = false;
    if (root === props.snap.workspace.root) await loadGit();
  }
}

function newBranchMenu(event: MouseEvent) {
  openMenu(
    event,
    [
      {
        label: "Create branch",
        icon: "plus",
        prompt: {
          label: "New branch name",
          placeholder: "feat/my-change",
          maxLength: 120,
          confirm: "Create & switch",
          submit: (value) => void switchBranch(value, true),
        },
      },
    ],
    event.currentTarget as HTMLElement,
  );
}

async function syncGit(action: "fetch" | "pull" | "push") {
  if (gitBusy.value || syncing.value) return;
  const root = props.snap.workspace.root;
  syncing.value = true;
  try {
    const summary = await workspaceGitApi.sync(action, root);
    showToast(summary.split("\n")[0] || `git ${action} complete`);
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    syncing.value = false;
    if (root === props.snap.workspace.root) await loadGit();
  }
}

async function cancelSyncGit() {
  if (!syncing.value) return;
  try {
    await workspaceGitApi.cancelSync(props.snap.workspace.root);
  } catch (e) {
    showToast(paneErrorText(e));
  }
}

async function runStash(action: "push" | "pop") {
  if (gitBusy.value || syncing.value) return;
  const root = props.snap.workspace.root;
  gitBusy.value = true;
  try {
    stashes.value = await workspaceGitApi.stash(action, root);
    showToast(action === "push" ? "Stashed uncommitted changes" : "Restored latest stash");
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    gitBusy.value = false;
    if (root === props.snap.workspace.root) await loadGit();
  }
}

/** Stage a file whose changes are not all staged; unstage it otherwise. */
async function toggleStaged(path: string, git: GitFileStatus) {
  const root = props.snap.workspace.root;
  dismissReview();
  gitBusy.value = true;
  try {
    await workspaceGitApi.stage([path], stageState(git) !== true, root);
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    gitBusy.value = false;
    if (root === props.snap.workspace.root) await loadGit();
  }
}

/** Session files Git can stage here: still changed, and not inside a nested repository. */
const stageable = computed(() => rows.value.filter(r => r.git && !inNestedRepo(r.git.path, nestedRepos.value)));
const allStaged = computed(() => stageable.value.length > 0 && stageable.value.every(r => stageState(r.git) === true));
const someStaged = computed(() => stageable.value.some(r => stageState(r.git) !== false));
/** The list's own box: stage every session file, or unstage them all when they already are. */
async function stageAll() {
  const root = props.snap.workspace.root, stage = !allStaged.value;
  const paths = stageable.value.map(r => sessionPath(r.item));
  if (!paths.length) return;
  dismissReview();
  gitBusy.value = true;
  try {
    await workspaceGitApi.stage(paths, stage, root);
  } catch (e) {
    showToast(paneErrorText(e));
  } finally {
    gitBusy.value = false;
    if (root === props.snap.workspace.root) await loadGit();
  }
}

/** Read the entire index, including paths untouched by this session. Confirmation is separate. */
async function reviewStaged() {
  if (gitBusy.value || !commitMessage.value.trim()) return;
  const root = props.snap.workspace.root, revision = ++reviewRevision;
  gitBusy.value = true;
  try {
    const result = await workspaceGitApi.review(root);
    if (revision === reviewRevision) review.value = result;
  } catch (e) {
    if (revision === reviewRevision) showToast(paneErrorText(e));
  } finally {
    gitBusy.value = false;
  }
}

async function commitStaged() {
  const reviewed = review.value;
  if (gitBusy.value || !reviewed || !commitMessage.value.trim()) return;
  const root = props.snap.workspace.root, message = commitMessage.value;
  gitBusy.value = true;
  try {
    const sha = await workspaceGitApi.commit(message, root, reviewed);
    if (root === props.snap.workspace.root && commitMessage.value === message) commitMessage.value = "";
    showToast(`Committed ${sha}`);
  } catch (e) {
    if (needsGitIdentity(e)) void askAuthor(root);
    else showToast(paneErrorText(e));
  } finally {
    dismissReview();
    gitBusy.value = false;
    if (root === props.snap.workspace.root) await loadGit();
  }
}

/** Fill the message box with the engine's message for what is staged (`dial commit --dry-run`). */
const writing = ref(false);
const aiWarning = ref("");
watch(commitMessage, () => { if (!writing.value) aiWarning.value = ""; });
async function writeMessage() {
  if (writing.value || gitBusy.value || !staged.value) return;
  const root = props.snap.workspace.root;
  writing.value = true;
  try {
    const preview = await workspaceGitApi.aiMessage(root);
    if (root !== props.snap.workspace.root) return;
    const written = commitMessage.value;
    commitMessage.value = preview.message;
    aiWarning.value = preview.warning ?? "";
    if (written.trim() && written !== preview.message) {
      showToast("Replaced the message you wrote", { action: { label: "Undo", run: () => restoreMessage(root, written, preview.message) } });
    }
  } catch (e) {
    showToast(`Could not write a message: ${paneErrorText(e)}`);
  } finally {
    writing.value = false;
  }
}

/** Undo only the replacement itself: never overwrite later edits or another project's message. */
function restoreMessage(root: string, written: string, replacement: string) {
  if (root !== props.snap.workspace.root || commitMessage.value !== replacement) {
    return showToast("The message changed, so yours was not put back.");
  }
  commitMessage.value = written;
}

/** Git refused a commit for want of an author: asked for under the message, then commit again. */
const author = ref<{ name: string; email: string; everywhere: boolean; saving: boolean; error: string } | null>(null);
async function askAuthor(root: string) {
  const known = await workspaceGitApi.identity(root).catch(() => ({ name: "", email: "" }));
  if (root === props.snap.workspace.root) author.value = { ...known, everywhere: true, saving: false, error: "" };
}
async function saveAuthor() {
  const form = author.value, root = props.snap.workspace.root;
  if (!form || form.saving || !form.name.trim() || !form.email.trim()) return;
  form.saving = true;
  form.error = "";
  try {
    const saved = await workspaceGitApi.setIdentity(form.name, form.email, form.everywhere, root);
    if (author.value === form) author.value = null;
    showToast(`Commits are now recorded as ${saved.name} <${saved.email}>. Review and commit again.`);
  } catch (e) {
    form.error = String(e).replace(/^Error:\s*/, "");
  } finally {
    form.saving = false;
  }
}
watch(
  [changesVisible, () => props.snap.workspace.root, () => props.snap.changes.map((c) => c.revision).join()],
  ([visible]) => { if (visible) void loadGit(); },
  { immediate: true },
);
watch(workspaceChange, ({ root }) => {
  if (changesVisible.value && root && root === props.snap.workspace.root) void loadGit();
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
const rows = computed(() => changeRows(props.snap.changes, sessionPath, gitFiles.value, gitRepo.value, nestedRepos.value));
const nestedChanges = computed(() => otherNestedChanges(gitFiles.value, nestedRepos.value, props.snap.changes.map(sessionPath)));
/** Other nested-repository changes, one group per repository, each row split into name and folder. */
const nestedGroups = computed(() => {
  const groups = new Map<string, { repo: string; files: { git: GitFileStatus; name: string; dir: string }[] }>();
  for (const git of nestedChanges.value) {
    const repo = [...nestedRepos.value].sort((a, b) => b.length - a.length).find((r) => git.path.startsWith(r + "/")) ?? "";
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
const width = computed(() => inspectorWidth());
const expanded = computed(() => shown("changes") && !!ui.diffPath && ui.diffExpanded);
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

function taskClass(status: string) {
  if (["abandoned", "cancelled", "canceled", "skipped"].includes(status)) return "dropped";
  return status;
}

/** Drag the left edge to resize. */
function startResize(event: PointerEvent) {
  event.preventDefault();
  const handle = event.currentTarget as HTMLElement;
  handle.setPointerCapture(event.pointerId);
  const move = (e: PointerEvent) => setInspectorWidth(window.innerWidth - e.clientX);
  const stop = () => {
    handle.removeEventListener("pointermove", move);
    handle.removeEventListener("pointerup", stop);
    document.body.classList.remove("resizing");
  };
  document.body.classList.add("resizing");
  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", stop);
}

/** Arrow keys on the focused edge resize too: Left widens, Right narrows; Shift takes bigger steps. */
function resizeByKey(event: KeyboardEvent) {
  const step = event.shiftKey ? 64 : 16;
  if (event.key === "ArrowLeft") setInspectorWidth(width.value + step);
  else if (event.key === "ArrowRight") setInspectorWidth(width.value - step);
  else if (event.key === "Home") setInspectorWidth(MIN_WIDTH);
  else if (event.key === "End") setInspectorWidth(Number.MAX_SAFE_INTEGER);
  else return;
  event.preventDefault();
}
</script>

<template>
  <aside ref="inspector" class="inspector" aria-label="Workspace panels" :class="{ 'wide-review': expanded }" :style="{ '--inspector-width': `${width}px` }">
    <div
      v-if="!expanded"
      class="resize"
      role="separator"
      tabindex="0"
      aria-orientation="vertical"
      aria-label="Resize the panel"
      :aria-valuenow="width"
      :aria-valuemin="MIN_WIDTH"
      :aria-valuemax="inspectorLimit()"
      title="Drag or use the arrow keys to resize"
      @pointerdown="startResize"
      @keydown="resizeByKey"
    />
    <div class="drag" data-tauri-drag-region />
    <div class="tabs" role="group" aria-label="Workspace panels">
      <button
        v-for="tab in pinned"
        :key="tab.id"
        :title="tab.label"
        :aria-label="tab.label"
        :aria-pressed="ui.inspectorTab === tab.id"
        :class="{ active: ui.inspectorTab === tab.id }"
        @click="showPanel(tab.id)"
      >
        <Icon v-if="tab.id === 'plan'" class="plan-icon" name="list" :size="15" />
        <span :class="{ 'plan-name': tab.id === 'plan' }">{{ tab.label }}</span>
        <span v-if="tab.id === 'changes' && snap.changes.length" class="badge">{{ snap.changes.length }}</span>
      </button>
      <span class="grow" />
      <button
        v-for="tab in toolTabs"
        :key="tab.id"
        class="tool"
        :title="tab.id === 'browser' && workspace.agentBrowserUnseen ? 'Browser: Dial used it' : hints[tab.id] ? `${tab.label} (${hints[tab.id]})` : tab.label"
        :aria-label="tab.id === 'browser' && workspace.agentBrowserUnseen ? 'Browser, Dial used it' : tab.label"
        :aria-pressed="ui.inspectorTab === tab.id"
        :class="{ active: ui.inspectorTab === tab.id, 'agent-used': tab.id === 'browser' && workspace.agentBrowserUnseen }"
        @click="showPanel(tab.id)"
      >
        <Icon :name="tab.icon" :size="15" />
        <span class="name">{{ tab.label }}</span>
      </button>
      <DockButton v-if="dockable" :panel="dockable.id" :label="dockable.label" />
      <button class="tool" title="More panels" aria-label="More panels" aria-haspopup="menu" :aria-expanded="ui.menu?.anchor === panelButton" ref="panelButton" :class="{ active: !!openAuxiliary }" @click="panelMenu">
        <span v-if="openAuxiliary" class="menu-name">{{ openAuxiliary.label }}</span>
        <Icon class="more-icon" name="more" :size="15" />
      </button>
    </div>

    <div v-if="isWork(ui.inspectorTab)" class="segmented work-views" role="group" aria-label="Work views">
      <button v-for="view in workViews" :key="view.id" type="button" :class="{ on: ui.inspectorTab === view.id }"
        :aria-pressed="ui.inspectorTab === view.id" @click="showPanel(view.id)">{{ view.label }}</button>
    </div>

    <div v-show="['app', 'boards'].includes(ui.inspectorTab)" class="panel">
      <AppPane v-if="visited.has('app')" v-show="ui.inspectorTab === 'app'" :root="snap.workspace.root" :active="shown('app')" />
      <BoardsPane v-if="visited.has('boards')" v-show="ui.inspectorTab === 'boards'" :key="snap.workspace.root" :root="snap.workspace.root" :active="shown('boards')" />
    </div>

    <div v-if="ui.diffPath" v-show="ui.inspectorTab === 'changes'" class="panel">
      <DiffPane
        :path="ui.diffPath" :root="snap.workspace.root" :expanded="expanded" :active="shown('changes')"
        :revision="diffFiles[fileIndex]?.revision"
        :index="ui.diffTurn !== null && !activeReview ? -1 : fileIndex" :total="diffFiles.length"
        :session="checkpointScope" :turn="ui.diffTurn" :can-compare-git="canCompareGit"
        @compare-git="ui.diffTurn = null"
        @back="ui.diffPath = null" @expand="toggleExpanded" @move="moveFile"
      />
    </div>

    <div v-if="(ui.inspectorTab === 'changes' && !ui.diffPath) || ['plan', 'activity'].includes(ui.inspectorTab)" :key="ui.inspectorTab" v-keep-scroll="ui.inspectorTab === 'changes' ? JSON.stringify([snap.workspace.root, snap.sessionId, 'changes']) : null" class="body">
      <!-- Plan -->
      <template v-if="ui.inspectorTab === 'plan'">
        <LoadingRows v-if="snap.historyLoading && !snap.plan.length" label="Loading plan" />
        <div v-else-if="!snap.plan.length" class="empty">
          <strong>No plan yet</strong>
          <span>Dial shares its task list here as it works.</span>
        </div>
        <template v-else>
          <!-- The tab already says "Plan": the head carries only the progress. -->
          <div class="head progress-head">
            <div class="bar"><span :style="{ width: `${progress}%` }" /></div>
            <span class="faint">{{ done }} of {{ snap.plan.length }} done</span>
          </div>
          <ul class="tasks">
            <li v-for="(task, i) in snap.plan" :key="i" :class="taskClass(task.status)">
              <span class="mark">
                <Icon v-if="task.status === 'completed'" name="check" :size="11" />
                <span v-else-if="task.status === 'in_progress'" class="spinner" />
                <Icon v-else-if="taskClass(task.status) === 'dropped'" name="cross" :size="14" />
              </span>
              <span class="text"><strong v-if="task.status === 'blocked' || taskClass(task.status) === 'dropped'">{{ statusText(task.status) }} · </strong><template v-for="(part, j) in codeParts(task.text)" :key="j"><code v-if="part.code">{{ part.text }}</code><template v-else>{{ part.text }}</template></template></span>
            </li>
          </ul>
        </template>
      </template>

      <!-- Changes -->
      <template v-else-if="ui.inspectorTab === 'changes'">
        <!-- Turn results live in the conversation, under the turn they describe.
             Order follows the daily flow: where you are (branch), what changed, then commit it. -->
        <section v-if="gitRepo" class="git-bar top" aria-label="Branch and remote actions">
          <div class="git-bar-row">
            <select
              v-if="branchInfo?.local.length"
              class="s-input git-branch-select mono"
              aria-label="Current Git branch"
              :value="branchInfo.current ?? ''"
              :disabled="gitBusy || syncing"
              @change="switchBranch(($event.target as HTMLSelectElement).value)"
            >
              <option v-if="!branchInfo.current" value="" disabled>{{ gitBranch || "detached HEAD" }}</option>
              <option v-for="b in branchInfo.local" :key="b" :value="b">{{ b }}</option>
            </select>
            <span v-else-if="gitBranch" class="git-branch-name mono truncate" :title="gitBranch">{{ gitBranch }}</span>
            <span v-if="branchInfo?.upstream && (branchInfo.ahead || branchInfo.behind)" class="faint mono git-sync-counts" :title="`${branchInfo.ahead} to push, ${branchInfo.behind} to pull · tracking ${branchInfo.upstream}`">
              <template v-if="branchInfo.ahead">↑{{ branchInfo.ahead }}</template>
              <template v-if="branchInfo.ahead && branchInfo.behind"> </template>
              <template v-if="branchInfo.behind">↓{{ branchInfo.behind }}</template>
            </span>
            <button type="button" class="icon-btn" :disabled="gitBusy || syncing" title="Create and switch to a new branch" aria-label="New branch" @click="newBranchMenu"><Icon name="plus" :size="14" /></button>
            <button class="btn git-toggle" :aria-label="syncing ? 'Syncing…' : 'Sync & stash'" title="Fetch, pull, push and stash" :aria-expanded="gitActionsOpen || syncing" :disabled="syncing" @click="gitActionsOpen = !gitActionsOpen">
              {{ syncing ? 'Syncing…' : 'Sync' }}<Icon :name="gitActionsOpen || syncing ? 'chevronUp' : 'chevronDown'" :size="12" />
            </button>
          </div>
          <div v-if="gitActionsOpen || syncing" class="git-actions" role="group" aria-label="Sync and stash">
            <button type="button" :disabled="gitBusy || syncing" title="Fetch remote branches and prune deleted refs" @click="syncGit('fetch')">Fetch</button>
            <button type="button" :disabled="gitBusy || syncing" title="Fast-forward pull from upstream" @click="syncGit('pull')">Pull<template v-if="branchInfo?.behind"> {{ branchInfo.behind }}</template></button>
            <button type="button" :disabled="gitBusy || syncing" title="Push current branch to remote" @click="syncGit('push')">Push<template v-if="branchInfo?.ahead"> {{ branchInfo.ahead }}</template></button>
            <button type="button" :disabled="gitBusy || syncing || !gitFiles.length" title="Stash uncommitted changes (including untracked files)" @click="runStash('push')">Stash</button>
            <button v-if="stashes.length" type="button" :disabled="gitBusy || syncing" :title="`Pop latest stash (${stashes[0]?.summary ?? ''})`" @click="runStash('pop')">Pop ({{ stashes.length }})</button>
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
                @change="stageAll"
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
                @change="toggleStaged((change.dir + change.name).replaceAll('\\', '/'), git)"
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
      </template>

      <template v-else-if="shown('activity')">
        <div class="head tools-head">
          <span class="stats" aria-label="Tool call counts">
            <span v-if="counts.running && !stalled" class="stat"><span class="dot running" />{{ counts.running }} running</span>
            <span class="stat"><span class="dot ok" />{{ counts.succeeded }} done</span>
            <span v-if="counts.failed" class="stat bad-text"><span class="dot bad" />{{ counts.failed }} failed</span>
            <span v-if="counts.unknown" class="stat">{{ counts.unknown }} unknown</span>
          </span>
        </div>
        <JobDiscovery v-if="snap.connection.state === 'live' && snap.sessionId"
          :key="JSON.stringify([snap.workspace.root, snap.sessionId, snap.engineId])"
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
        <SessionReview :key="JSON.stringify([snap.workspace.root, snap.sessionId, snap.engineId])" :snap="snap" />
      </template>
    </div>

    <section v-for="tab in blocks" :key="tab.id" v-show="visiblePanel(tab.id)"
      class="block" :class="{ dock: ui.dockedPanel === tab.id && ui.inspectorTab !== tab.id }" :aria-label="`${tab.label} panel`">
      <div v-if="tab.id !== 'peers' && ui.dockedPanel === tab.id && ui.inspectorTab !== tab.id" class="block-head">
        <span class="section-label">{{ tab.label }}</span>
        <DockButton :panel="tab.id" :label="tab.label" />
      </div>
      <template v-if="tab.id === 'workers' || tab.id === 'peers'">
        <ActivityWatch
          v-if="shown(tab.id) && liveRoster"
          :key="JSON.stringify([tab.id, snap.workspace.root, snap.sessionId])"
          :kind="tab.id === 'workers' ? 'worker' : 'peer'" :root="snap.workspace.root" :session-id="liveRoster" :approvals="snap.approvals.length"
        />
        <div v-else-if="shown(tab.id)" class="body empty">
          <span>Connect to a live chat to see {{ tab.id === 'workers' ? 'its workers' : 'other chats on this project' }}.</span>
        </div>
      </template>
      <div v-else class="panel">
        <FilesPane v-if="tab.id === 'files'" :snap="snap" :active="documentVisible && shown('files')" />
        <BrowserPane v-else-if="tab.id === 'browser'" :active="shown('browser')" />
        <KeepAlive v-else>
          <TerminalPane :key="snap.workspace.root" :snap="snap" :active="shown('terminal')" />
        </KeepAlive>
      </div>
    </section>
  </aside>
</template>

<style scoped>
.inspector {
  position: relative;
  width: var(--inspector-width);
  flex: none;
  display: flex;
  flex-direction: column;
  background: var(--sidebar);
  border-left: 1px solid var(--border);
  padding: 0 var(--space-lg) var(--space-md);
  transition: width var(--dur-base) var(--ease);
}
.inspector.wide-review {
  width: min(68%, calc(100% - 320px));
}
:global(body.resizing) .inspector {
  transition: none;
}
:global(body.resizing) {
  cursor: col-resize;
  user-select: none;
}
.resize {
  position: absolute;
  left: -3px;
  top: 0;
  bottom: 0;
  width: 6px;
  cursor: col-resize;
  z-index: 2;
}
.resize:hover {
  background: var(--border-strong);
}
.panel {
  flex: 1;
  min-height: 0;
  padding-top: var(--space-md);
}
.panel > * {
  height: 100%;
}
.block {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
}
.block-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding-top: var(--space-sm);
}
.work-views { flex: none; align-self: flex-start; margin-top: var(--space-sm); }
.dock-action { flex: none; align-self: center; }
.tabs button.dock-action { padding: 0; justify-content: center; }
.block.dock {
  flex: 0 1 44%;
  margin-top: var(--space-md);
  border-top: 1px solid var(--border);
}
/* Centres the 32px tab row on the title bar's line (--topbar is 48px). */
.drag {
  height: 8px;
  flex: none;
}
.tabs {
  display: flex;
  gap: var(--space-xxs);
  height: 32px;
  flex: none;
  container-type: inline-size;
}
.tabs button {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-base);
  color: var(--text-faint);
  white-space: nowrap;
  transition:
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease);
}
.tabs button:hover {
  color: var(--text);
}
.tabs button.active {
  background: var(--active);
  color: var(--text);
}
.tabs .grow {
  flex: 1;
}
.tabs button.tool {
  min-width: 30px;
  justify-content: center;
  padding: 0 7px;
}
.tabs .plan-icon { display: none; }
/* Dial used the browser while another panel showed: its icon takes the accent until opened. */
.tabs button.tool.agent-used {
  color: var(--accent);
  animation: agent-used 900ms var(--ease) 1;
}
@keyframes agent-used {
  0% { color: inherit; box-shadow: 0 0 0 0 color-mix(in srgb, var(--accent) 55%, transparent); }
  60% { box-shadow: 0 0 0 5px color-mix(in srgb, var(--accent) 0%, transparent); }
  100% { color: var(--accent); box-shadow: none; }
}
@media (prefers-reduced-motion: reduce) {
  .tabs button.tool.agent-used { animation: none; }
}
/* The open tool is named beside its icon when the bar has room, as a panel from the menu is.
   In a bar too narrow for both, a menu panel's name stands in for the menu's dots and the
   icons sit a little closer, instead of the name running over the icons beside it. */
.tabs .tool .name,
.tabs .tool.active .more-icon { display: none; }
.tabs:has(.tool.active .more-icon) button.tool {
  min-width: 26px;
  padding: 0 var(--space-xs);
}
@container (min-width: 360px) {
  .tabs .tool.active .name,
  .tabs .tool.active .more-icon { display: inline; }
  .tabs:has(.tool.active .more-icon) button.tool {
    min-width: 30px;
    padding: 0 7px;
  }
}
/* The bar never runs past the panel: a long panel name truncates, and the pinned tabs tighten. */
.tabs button { min-width: 0; }
.tabs .menu-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
@container (max-width: 300px) {
  .tabs > button:not(.tool) { padding: 0 var(--space-xs-sm); gap: var(--space-xs); }
}
@container (max-width: 265px) {
  .tabs .plan-icon { display: inline; }
  .tabs .plan-name { display: none; }
  .tabs button.tool { min-width: 26px; padding: 0 var(--space-xs); }
}
@container (min-width: 490px) {
  .tabs .tool .name { display: inline; }
}
.badge {
  font-size: var(--text-xs);
  color: var(--text-muted);
}
.live {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--accent);
  animation: pulse 1.2s ease-in-out infinite;
}
/* A scroller clips at its own edge, so it reaches 8px into the panel's padding on both sides:
   rows hang out by that much (hover backgrounds, the staging boxes) and must not be cut. */
.body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding-top: var(--space-lg);
  margin: 0 -8px;
  padding-right: var(--space-sm);
  padding-left: var(--space-sm);
}
.empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-sm);
  margin-top: var(--space-xl);
  text-align: center;
}
.empty strong {
  font-weight: 500;
  color: var(--text-muted);
}
.empty span {
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: var(--space-sm);
}
.faint {
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.bar {
  height: 4px;
  border-radius: 2px;
  background: var(--raised);
  overflow: hidden;
  margin-bottom: var(--space-md);
}
.progress-head { gap: var(--space-md); margin-bottom: var(--space-md); }
.progress-head .bar { flex: 1; margin-bottom: 0; }
.progress-head .faint { flex: none; }
/* Green means done here and in the plan card of the conversation. */
.progress-head .bar span { background: var(--success); }
.bar span {
  display: block;
  height: 100%;
  border-radius: 2px;
  background: linear-gradient(90deg, var(--accent), var(--accent-soft));
  transition: width 300ms var(--ease);
}
.tasks {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
}
.tasks li {
  display: flex;
  gap: var(--space-sm-md);
  font-size: var(--text-ui);
  line-height: 1.45;
  overflow-wrap: anywhere;
  color: var(--text-muted);
}
.mark {
  display: grid;
  place-items: center;
  width: 18px;
  height: 18px;
  margin-top: 1px;
  border-radius: 50%;
  flex: none;
  border: 1.4px solid var(--border-strong);
}
.completed .mark {
  border: none;
  background: var(--success);
  color: var(--bg);
}
.in_progress .mark {
  border: none;
  color: var(--accent);
}
.in_progress .text {
  color: var(--text);
}
.dropped .mark {
  border: none;
  color: var(--text-faint);
}
.blocked .mark { border-color: var(--warning); }
.blocked strong { color: var(--warning); }
.tasks .text { min-width: 0; }
.tasks code {
  font-family: var(--font-mono);
  font-size: 0.86em;
  padding: 0.1em 0.36em;
  border-radius: var(--radius-xs);
  background: var(--active);
  color: var(--code-inline);
}
.file-row {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  margin: 0 -8px;
}
.file-row .stage {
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
/* Changes below the file list: three headed sections (Branch, Commit, Repository), each under
   a rule. Things that act on the repository are buttons; things that open a view are rows. */
.commit,
.git-bar,
.git-tools {
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
  margin-top: var(--space-md);
  padding-top: var(--space-md);
  border-top: 1px solid var(--border);
}
.git-tools { flex-flow: row wrap; gap: var(--space-xxs); }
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
.git-tool:hover { background: var(--hover); color: var(--text); }
.nested-changes,
.nested-repos {
  display: flex;
  flex-direction: column;
  gap: var(--space-xxs);
  margin-top: var(--space-md);
  padding-top: var(--space-md);
  border-top: 1px solid var(--border);
}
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
.nested-group > summary:hover { background: var(--hover); color: var(--text); }
.nested-group > summary:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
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
.nested-open:hover { background: var(--hover); color: var(--text); }
.nested-repos > p { margin: 0 0 var(--space-xs); line-height: 1.45; }
@media (prefers-reduced-motion: reduce) { .nested-chevron { transition: none; } }
/* The branch bar heads the Changes panel: the context for every file and commit below it. */
.git-bar.top {
  margin: 0 0 var(--space-md);
  padding: 0 0 var(--space-md);
  border-top: 0;
  border-bottom: 1px solid var(--border);
}
.git-bar.top .git-sync-counts { margin-left: 0; flex: none; }
.git-bar.top .icon-btn { width: 28px; height: 28px; }
/* The list's own stage box lines up with the boxes on its rows. */
.files-head {
  flex-wrap: wrap;
  justify-content: flex-start;
  gap: var(--space-xs);
  margin-left: -8px;
}
.files-head .stage {
  flex: none;
  width: 24px;
  height: 24px;
  display: grid;
  place-items: center;
}
.files-head .section-label { flex: none; white-space: nowrap; }
.files-head > .section-label:first-child { margin-left: var(--space-sm); }
.files-head .head-link { flex: none; }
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
.git-branch-select {
  height: 28px;
  padding: 0 28px 0 var(--space-xs-sm);
}
.git-bar .btn {
  flex: none;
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
  height: 28px;
  padding: 0 var(--space-sm-md);
  background: var(--sidebar);
  color: var(--text-muted);
  font-size: var(--text-sm);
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
  min-height: 24px;
  color: var(--accent);
  font-size: var(--text-sm);
}
.git-sync-counts {
  font-size: var(--text-xs);
  margin-left: auto;
}
.commit-head,
.commit-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-xs-sm) var(--space-sm);
}
.commit-head { min-height: 24px; }
.commit-head .s-link {
  flex: none;
  min-height: 24px;
  color: var(--accent);
  font-size: var(--text-sm);
}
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
.commit-message:focus {
  border-color: var(--focus-border);
}
.resize:focus-visible {
  outline: none;
  background: var(--accent);
}
.file:hover {
  background: var(--surface);
}
.file.settled .file-text {
  color: var(--text-faint);
}
.file-text {
  flex: 1;
  min-width: 0;
  color: var(--text);
  font-size: var(--text-base);
  line-height: 1.4;
}
.tools-head { margin-top: var(--space-md); gap: var(--space-sm); }
.tools-head .section-label { flex: none; white-space: nowrap; }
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
/* A new panel settles in rather than snapping. */
.body { animation: panel-in var(--dur-base) var(--ease) both; }
@keyframes panel-in {
  from { opacity: 0; transform: translateY(3px); }
}
@media (prefers-reduced-motion: reduce) {
  .body { animation: none; }
}
.dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--text-faint);
  flex: none;
}
.dot.running {
  background: var(--accent);
  animation: pulse 1.2s ease-in-out infinite;
}
.dot.ok {
  background: var(--success);
}
.dot.bad {
  background: var(--danger);
}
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
.more {
  margin-top: var(--space-xs-sm);
}
.change-stat {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  flex: none;
  font-size: var(--text-xs);
  white-space: nowrap;
}
.change-stat .add {
  color: var(--success);
}
.change-stat .del {
  color: var(--danger);
}
.change-stat .code {
  font-family: var(--font-mono);
  color: var(--warning);
}
.change-stat .code-A,
.change-stat .code-U {
  color: var(--success);
}
.change-stat .code-D,
.change-stat .code-C {
  color: var(--danger);
}
</style>
