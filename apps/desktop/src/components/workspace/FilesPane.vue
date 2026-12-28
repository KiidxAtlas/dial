<script setup lang="ts">
// The Files panel: the project as a lazily loaded tree beside a viewer for one file. A file can
// be mentioned in the prompt so the agent reads it. Git-ignored entries are hidden unless asked for,
// and changed files carry their Git status letter.
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from "vue";
import LoadingRows from "../LoadingRows.vue";
import { ask } from "../../confirmation";
import { files as fileActions, showToast, workspaceChange, workspaceFiles } from "../../bridge";
import { useFileTreeSearch } from "../../fileTreeSearch";
import { openMenu, ui, type MenuItem } from "../../ui";
import { copyText } from "../../sessionActions";
import { addToPrompt, canGoBackFromFile, goBackFromFile, insertInTerminal, mention, projectPref, setProjectPref, showDiff, showFile, showPanel, workspaceDrafts } from "../../workspace";
import { paneError, paneErrorText, type PaneError } from "../../paneErrors";
import { renamedPath } from "../../workspaceDrafts";
import { joinPath } from "../../paths";
import { gitMarkers, type GitFileStatus, type GrepMatch } from "../../workspaceGit";
import { workspaceGitApi, type GitDirEntry } from "../../workspaceGitApi";
import type { DirEntry, FileView, OpenSnapshot } from "../../types";
import CodeBlock from "../CodeBlock.vue";
import { shellQuote } from "../../paths";
import { vKeepScroll } from "../../keepScroll";
import Icon from "../Icon.vue";

const props = defineProps<{ snap: OpenSnapshot; active: boolean }>();
let deferredRefresh = false;
let recoveryWarned = false;
workspaceDrafts.enableRecovery(() => {
  if (!recoveryWarned) showToast("Editor draft recovery unavailable. Save your edits before quitting.");
  recoveryWarned = true;
});

/** Loaded folders' entries, by relative path (`""` is the root). */
const children = reactive(new Map<string, GitDirEntry[]>());
const expanded = reactive(new Set<string>());
const loading = reactive(new Map<string, number>());
let request = 0, fileRequest = 0, statusRequest = 0;
const contentMode = ref(false);
const { filter, query, paths, status, refreshSearch } = useFileTreeSearch(workspaceFiles.search, () => !contentMode.value);
const file = ref<FileView | null>(null);
const fileError = ref<PaneError | null>(null);
/** Why the project folder itself could not be listed. */
const treeError = ref<PaneError | null>(null);
const editing = ref(false);
const conflict = computed(() => {
  const view = file.value;
  if (!ui.filePath || (!view && !fileError.value)) return;
  const saved = workspaceDrafts.get(props.snap.workspace.root, ui.filePath);
  if (saved && (!view || view.truncated || view.text === null || saved.baseSha256 !== view.sha256 || saved.baseText === null)) return saved;
});

async function discardConflict() {
  const saved = conflict.value;
  if (!saved || !await ask(`Discard unsaved changes to ${saved.path}?`, {
    title: "Unsaved changes", kind: "warning", okLabel: "Discard",
  })) return;
  if (conflict.value === saved) workspaceDrafts.clear(saved.root, saved.path);
}
const saving = computed(() => !!file.value && workspaceDrafts.isSaving(props.snap.workspace.root, file.value.path));
const dirty = computed(() => editing.value && !!file.value && workspaceDrafts.isDirty(props.snap.workspace.root, file.value.path));
const draft = computed({
  get() {
    const view = file.value;
    return view ? workspaceDrafts.get(props.snap.workspace.root, view.path)?.text ?? view.text ?? "" : "";
  },
  set(text: string) {
    const view = file.value;
    if (!editing.value || !view || view.text === null) return;
    workspaceDrafts.update(props.snap.workspace.root, view.path, text, view.text, view.sha256);
  },
});
const canEdit = computed(() => !conflict.value && !!file.value && file.value.text !== null && !file.value.truncated);
const reader = computed(() => !!ui.fileLines || canGoBackFromFile());
const IGNORED_KEY = "dial.files.showIgnored";
const WIDTH_KEY = "dial.files.treeWidth";
function stored(key: string): string | null {
  try { return localStorage.getItem(key); } catch { return null; }
}
function store(key: string, value: string) {
  try { localStorage.setItem(key, value); } catch { /* Storage may be unavailable. */ }
}
/** List `.gitignore`d entries too (dimmed). */
const showIgnored = ref(stored(IGNORED_KEY) === "1");
/** Changed paths from the latest `git status`; empty outside Git. */
const gitFiles = ref<GitFileStatus[]>([]);
const marker = computed(() => gitMarkers(gitFiles.value));
/** The tree column's width in pixels, dragged with the splitter. */
const treeWidth = ref(Number(stored(WIDTH_KEY)) || 220);

/** Search file contents instead of paths. */
const GREP_LIMIT = 200;
const hits = ref<GrepMatch[]>([]);
const hitStatus = ref("");
const grepRevision = ref(0);
watch([query, contentMode, grepRevision, () => props.snap.workspace.root], ([q, on, , root], _, cleanup) => {
  hits.value = [];
  hitStatus.value = "";
  if (!on || !q) return;
  if (q.length < 2) return void (hitStatus.value = "Type at least two characters");
  hitStatus.value = "Searching…";
  let current = true;
  const timer = setTimeout(async () => {
    try {
      const found = await workspaceGitApi.grep(q, root, GREP_LIMIT);
      if (!current) return;
      hits.value = found.matches;
      hitStatus.value = [
        found.partial && "Only part of the project could be searched.",
        found.truncated && "Some matches were omitted. Type more to narrow the search.",
        !found.matches.length && (found.partial ? "No matches in the files searched." : "No file contains that text"),
      ].filter(Boolean).join(" ");
    } catch (error) {
      if (current) hitStatus.value = `Search failed: ${paneErrorText(error)}`;
    }
  }, 250);
  cleanup(() => { current = false; clearTimeout(timer); });
});
function toggleContent() {
  contentMode.value = !contentMode.value;
}

/** Folders open in the tree, remembered per project. */
function saveExpanded() {
  setProjectPref("expanded", props.snap.workspace.root, [...expanded]);
}
function restoreExpanded() {
  expanded.clear();
  const saved = projectPref<unknown>("expanded", props.snap.workspace.root);
  if (Array.isArray(saved)) for (const path of saved) if (typeof path === "string" && path) expanded.add(path);
}
/** Load the root and every remembered open folder; ones that are gone are forgotten quietly. */
function loadTree() {
  void load("");
  for (const path of expanded) void load(path, true);
}

const LANGS: Record<string, string> = {
  rs: "rust", ts: "typescript", mts: "typescript", cts: "typescript", tsx: "tsx", js: "javascript", mjs: "javascript",
  cjs: "javascript", jsx: "tsx", vue: "vue", json: "json", toml: "toml", yaml: "yaml", yml: "yaml", sh: "shellscript",
  bash: "shellscript", zsh: "shellscript", py: "python", go: "go", c: "c", h: "c", cpp: "cpp", cc: "cpp", hpp: "cpp",
  java: "java", swift: "swift", html: "html", css: "css", sql: "sql", diff: "diff", patch: "diff", md: "markdown",
};

function lang(path: string): string {
  const ext = path.split(".").pop()?.toLowerCase() ?? "";
  return LANGS[ext] ?? "";
}

async function load(path: string, quiet = false) {
  const root = props.snap.workspace.root, id = ++request;
  loading.set(path, id);
  const current = () => props.snap.workspace.root === root && loading.get(path) === id;
  try {
    const entries = await workspaceGitApi.list(path, root, showIgnored.value);
    if (!current()) return;
    children.set(path, entries);
    if (!path) treeError.value = null;
  } catch (error) {
    if (!current()) return;
    if (!path) treeError.value = paneError(error);
    else if (!quiet) showToast(paneErrorText(error));
    else if (expanded.delete(path)) saveExpanded();
  } finally {
    if (current()) loading.delete(path);
  }
}

/** Re-read Git status markers across the workspace's worktrees. */
async function loadStatus() {
  const root = props.snap.workspace.root, id = ++statusRequest;
  try {
    const view = await workspaceGitApi.status(root);
    if (id === statusRequest && props.snap.workspace.root === root) gitFiles.value = view.files;
  } catch {
    // Markers are a hint; the tree still works without them.
    if (id === statusRequest) gitFiles.value = [];
  }
}

function toggleIgnored() {
  showIgnored.value = !showIgnored.value;
  store(IGNORED_KEY, showIgnored.value ? "1" : "0");
  void refresh();
}

function toggle(entry: DirEntry) {
  if (expanded.delete(entry.path)) return saveExpanded();
  expanded.add(entry.path);
  saveExpanded();
  if (!children.has(entry.path)) void load(entry.path);
}

async function confirmDiscardChanges(): Promise<boolean> {
  if (!dirty.value) return true;
  return ask(`Discard unsaved changes to ${file.value?.path ?? "this file"}?`, {
    title: "Unsaved changes",
    kind: "warning",
    okLabel: "Discard",
  });
}

async function openFile(path: string) {
  const root = props.snap.workspace.root;
  // Never overwrite the active file's baseline sha256 while the user is editing it; doing so
  // would defeat optimistic conflict detection on save and clobber external or agent edits.
  if (editing.value && file.value?.path === path) return;
  const id = ++fileRequest;
  const current = () => id === fileRequest && ui.filePath === path && props.snap.workspace.root === root;
  if (file.value?.path !== path) {
    file.value = null;
    editing.value = false;
  }
  fileError.value = null;
  try {
    await workspaceDrafts.restore(root, path);
    if (!current()) return;
    if (workspaceDrafts.isSaving(root, path)) {
      await workspaceDrafts.pendingSave(root, path);
      if (!current()) return;
    }
    const result = await workspaceFiles.read(path, root);
    if (current() && !(editing.value && file.value?.path === path)) {
      if (result.path !== path) throw new Error("File identity changed. Reopen the file from the tree.");
      workspaceDrafts.reconcile(root, result);
      file.value = result;
      editing.value = canEdit.value && workspaceDrafts.has(root, path);
    }
  } catch (error) {
    if (!current()) return;
    file.value = null;
    editing.value = false;
    fileError.value = paneError(error);
  }
}

const editor = ref<HTMLTextAreaElement | null>(null);
async function startEdit(offset: number) {
  if (!canEdit.value) return;
  ui.fileLines = null;
  editing.value = true;
  await nextTick();
  editor.value?.focus();
  editor.value?.setSelectionRange(offset, offset);
}

async function cancelEdit() {
  const view = file.value, root = props.snap.workspace.root;
  if (!view || saving.value || !(await confirmDiscardChanges())) return;
  if (file.value !== view || props.snap.workspace.root !== root || saving.value) return;
  workspaceDrafts.clear(root, view.path);
  editing.value = false;
}

const tree = ref<HTMLElement>();
const closeButton = ref<HTMLButtonElement>();
watch(file, async view => {
  const source = document.activeElement;
  if (!view || !tree.value?.contains(source)) return;
  await nextTick();
  if (props.active && !tree.value?.offsetWidth && (document.activeElement === source || document.activeElement === document.body)) {
    closeButton.value?.focus({ preventScroll: true });
  }
});

async function closeFile() {
  const source = tree.value?.querySelector<HTMLButtonElement>('[aria-current="true"]');
  editing.value = false;
  ui.filePath = null;
  await nextTick();
  if (props.active && source?.isConnected) source.focus({ preventScroll: true });
}

async function saveEdit() {
  if (!file.value || !editing.value || conflict.value || saving.value) return;
  const path = file.value.path, root = props.snap.workspace.root;
  const view = file.value;
  try {
    const updated = await workspaceDrafts.save(root, path, snapshot =>
      workspaceGitApi.write(path, snapshot.text, root, snapshot.baseSha256));
    if (props.snap.workspace.root === root && ui.filePath === path && file.value?.path === path) {
      file.value = updated;
      editing.value = workspaceDrafts.has(root, path);
    }
    showToast(`Saved ${path}`);
    void loadStatus();
  } catch (error) {
    // A refused write can mean the disk version changed. Reuse draft recovery,
    // but never replace a newer editor or promote a new hash onto unsaved text.
    if (file.value === view && editing.value && props.snap.workspace.root === root && ui.filePath === path
        && paneError(error).detail.includes("changed on disk since you opened it")) {
      editing.value = false;
      file.value = null;
      await openFile(path);
      if (conflict.value) return;
    }
    showToast(paneErrorText(error));
  }
}

function onEditorKeydown(event: KeyboardEvent) {
  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
    event.preventDefault();
    if (dirty.value) void saveEdit();
  } else if (event.key === "Escape") {
    event.preventDefault();
    void cancelEdit();
  }
}

/** Reload every open folder (Dial may have added or removed files). */
async function refresh() {
  refreshSearch();
  grepRevision.value++;
  const open = ["", ...expanded];
  children.clear();
  loading.clear();
  await Promise.all([
    ...open.map((path) => load(path, path !== "")),
    loadStatus(),
    ui.filePath && !editing.value && openFile(ui.filePath),
  ]);
}
/** Search rows show ranked project-relative paths; browsing keeps the expanded tree intact. */
const rows = computed(() => {
  const row = (entry: GitDirEntry, depth: number) => ({ entry, depth, change: marker.value(entry.path, entry.dir) });
  const out: ReturnType<typeof row>[] = [];
  if (query.value) return contentMode.value ? [] : paths.value.map(path => row({ path, name: path, dir: false } as GitDirEntry, 0));
  const walk = (path: string, depth: number) => {
    for (const entry of children.get(path) ?? []) {
      out.push(row(entry, depth));
      // A folder may have become a link since its children were loaded. Never walk back up.
      if (entry.dir && expanded.has(entry.path) && entry.path && (!path || entry.path.startsWith(`${path}/`))) walk(entry.path, depth + 1);
    }
  };
  walk("", 0);
  return out;
});

function absolute(path: string) {
  return joinPath(props.snap.workspace.root, path);
}

function openInEditor(path: string, line?: number) {
  workspaceGitApi.open(path, props.snap.workspace.root, line).catch((error) => showToast(paneErrorText(error)));
}

const showChanges = showDiff;
async function createWorkspaceFile(rawPath: string) {
  const path = rawPath.trim().replace(/^\/+/, "");
  if (!path) return;
  const root = props.snap.workspace.root;
  try {
    const created = await workspaceGitApi.createFile(path, "", root);
    await workspaceDrafts.restore(root, created.path);
    if (root !== props.snap.workspace.root) return;
    await refresh();
    if (root !== props.snap.workspace.root) return;
    workspaceDrafts.reconcile(root, created);
    ui.filePath = created.path;
    file.value = created;
    editing.value = canEdit.value;
    showToast(`Created ${created.path}`);
  } catch (error) {
    showToast(paneErrorText(error));
  }
}

async function renameEntry(from: string, rawTo: string) {
  const to = rawTo.trim().replace(/^\/+/, "");
  if (!to || to === from) return;
  const root = props.snap.workspace.root;
  try {
    await workspaceDrafts.prepareRename(root, from, to);
    if (root !== props.snap.workspace.root) return;
    const next = await workspaceGitApi.renameFile(from, to, root);
    workspaceDrafts.rename(root, from, next);
    if (root !== props.snap.workspace.root) return;
    if (ui.filePath) ui.filePath = renamedPath(ui.filePath, from, next);
    for (const path of [...expanded]) {
      const moved = renamedPath(path, from, next);
      if (moved === path) continue;
      expanded.delete(path);
      expanded.add(moved);
    }
    saveExpanded();
    await refresh();
    showToast(`Renamed to ${next}`);
  } catch (error) {
    showToast(paneErrorText(error));
  }
}

async function deleteEntry(entryPath: string, isDir: boolean) {
  const root = props.snap.workspace.root;
  const confirmed = await ask(
    isDir
      ? `Delete empty folder ${entryPath}?`
      : `Delete ${entryPath}? This removes the file from disk.`,
    { title: isDir ? "Delete folder" : "Delete file", kind: "warning", okLabel: "Delete" },
  );
  if (!confirmed || root !== props.snap.workspace.root) return;
  try {
    await workspaceGitApi.deleteFile(entryPath, root);
    workspaceDrafts.clear(root, entryPath);
    if (root !== props.snap.workspace.root) return;
    if (ui.filePath === entryPath) {
      editing.value = false;
      file.value = null;
      ui.filePath = null;
    }
    await refresh();
    showToast(`Deleted ${entryPath}`);
  } catch (error) {
    showToast(paneErrorText(error));
  }
}

function newFileMenu(event: MouseEvent) {
  openMenu(event, [{
    label: "New file",
    prompt: {
      label: "File path",
      placeholder: "example.ts",
      maxLength: 240,
      confirm: "Create",
      submit: createWorkspaceFile,
    },
  }], event.currentTarget as HTMLElement, "New file");
}

function menu(event: MouseEvent, entry: GitDirEntry) {
  const changed = !entry.dir && !!marker.value(entry.path, false);
  const items: MenuItem[] = [
    { label: "Mention in prompt", icon: "chat", run: () => addToPrompt(mention(entry.path)) },
    ...(entry.dir
      ? [{
          label: "New file here…",
          icon: "plus",
          prompt: {
            label: "New file path",
            placeholder: `${entry.path}/file.ts`,
            maxLength: 240,
            confirm: "Create",
            submit: (value) => void createWorkspaceFile(value.includes("/") ? value : `${entry.path}/${value}`),
          },
        } as MenuItem]
      : [{ label: "Open in editor", icon: "external", run: () => openInEditor(entry.path) }]),
    ...(changed ? [{ label: "Show changes", icon: "diff", run: () => showChanges(entry.path) }] : []),
    {
      label: "Rename…",
      icon: "file",
      prompt: {
        label: `Rename ${entry.path}`,
        placeholder: entry.path,
        maxLength: 240,
        confirm: "Rename",
        submit: (value) => void renameEntry(entry.path, value),
      },
    },
    {
      label: "Copy path",
      icon: "copy",
      run: () => copyText(entry.path, "Path copied"),
    },
    { label: "Insert path in terminal", icon: "terminal", run: () => insertInTerminal(shellQuote(entry.path)) },
    { label: "Show in file manager", icon: "folder", run: () => fileActions.reveal(absolute(entry.path)) },
    { divider: true },
    { label: entry.dir ? "Delete empty folder…" : "Delete file…", icon: "trash", danger: true, run: () => void deleteEntry(entry.path, entry.dir) },
  ];
  openMenu(event, items);
}
/** Drag the splitter to resize the tree; the width is kept for next time. */
function startResize(event: PointerEvent) {
  event.preventDefault();
  const handle = event.currentTarget as HTMLElement;
  const left = (handle.parentElement?.getBoundingClientRect().left ?? 0);
  handle.setPointerCapture(event.pointerId);
  const move = (e: PointerEvent) => { treeWidth.value = Math.round(Math.min(600, Math.max(140, e.clientX - left))); };
  const stop = () => {
    handle.removeEventListener("pointermove", move);
    handle.removeEventListener("pointerup", stop);
    store(WIDTH_KEY, String(treeWidth.value));
  };
  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", stop);
}

function size(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

// Another folder: start over.
watch(
  () => props.snap.workspace.root,
  () => {
    filter.value = "";
    deferredRefresh = false;
    statusRequest++;
    gitFiles.value = [];
    children.clear();
    loading.clear();
    fileRequest++;
    fileError.value = treeError.value = null;
    restoreExpanded();
    file.value = null;
    editing.value = false;
    if (!props.active) { deferredRefresh = true; return; }
    loadTree();
    void loadStatus();
  },
);

// Each settled tool result advances its paths' revisions, including repeat edits.
watch(() => props.snap.changes, (changes, previous) => {
  if (!props.active) { deferredRefresh = true; return; }
  const old = new Map(previous.map(c => [c.path, c]));
  const affected = changes.filter(change => {
    const prior = old.get(change.path);
    old.delete(change.path);
    return !prior || prior.revision !== change.revision;
  });
  for (const removed of old.values()) affected.push(removed);
  const folders = new Set<string>();
  for (const c of affected) {
    const path = (c.dir + c.name).replaceAll('\\', '/');
    if (path === ui.filePath && !editing.value) void openFile(path);
    // Refresh the nearest visible parent, including when a new subtree was created.
    let dir = path.split('/').slice(0, -1).join('/');
    while (dir && !expanded.has(dir)) dir = dir.split('/').slice(0, -1).join('/');
    folders.add(dir);
  }
  if (affected.length) { refreshSearch(); void loadStatus(); }
  for (const dir of folders) void load(dir);
});
watch([() => props.snap.workspace.root, () => ui.filePath], ([, path]) => {
  flushDrafts();
  if (!props.active) { deferredRefresh = true; return; }
  if (path) void openFile(path);
});
function refreshTree() {
  deferredRefresh = false;
  refreshSearch();
  void loadStatus();
  for (const dir of ["", ...expanded]) void load(dir, dir !== "");
  if (ui.filePath && !editing.value) void openFile(ui.filePath);
}
watch(() => props.active, active => {
  if (!active) flushDrafts();
  if (active && deferredRefresh) refreshTree();
});
watch(workspaceChange, ({ root }) => {
  if (!root || root !== props.snap.workspace.root) return;
  if (props.active) refreshTree();
  else deferredRefresh = true;
});

function flushDrafts() { void workspaceDrafts.flush(); }
function visibilityChanged() {
  if (document.visibilityState === "hidden") flushDrafts();
}
onUnmounted(() => {
  window.removeEventListener("pagehide", flushDrafts);
  document.removeEventListener("visibilitychange", visibilityChanged);
  flushDrafts();
});
onMounted(() => {
  window.addEventListener("pagehide", flushDrafts);
  document.addEventListener("visibilitychange", visibilityChanged);
  restoreExpanded();
  if (!props.active) { deferredRefresh = true; return; }
  loadTree();
  void loadStatus();
  if (ui.filePath) void openFile(ui.filePath);
});

</script>

<template>
  <div class="files">
    <div v-show="!reader" ref="tree" class="tree" :class="{ solo: !ui.filePath }" :style="ui.filePath ? { width: `${treeWidth}px` } : undefined">
      <div class="tree-head">
        <input v-model="filter" type="search" class="filter" :aria-label="contentMode ? 'Search inside project files' : 'Search project files'" :placeholder="contentMode ? 'Find text' : 'Find files'" spellcheck="false" />
        <!-- Says what is searched, like the sidebar's Titles / Messages switch. -->
        <button class="icon-btn contents" :class="{ on: contentMode }" :aria-pressed="contentMode" :title="contentMode ? 'Searching file contents; click to search file names' : 'Searching file names; click to search file contents'" @click="toggleContent">
          {{ contentMode ? "Contents" : "Names" }}
        </button>
        <button class="icon-btn" :class="{ on: showIgnored }" :aria-pressed="showIgnored" :title="showIgnored ? 'Hide files .gitignore excludes' : 'Show files .gitignore excludes'" aria-label="Show files .gitignore excludes" @click="toggleIgnored">
          <Icon name="files" :size="14" />
        </button>
        <button class="icon-btn" title="New file" aria-label="New file" @click="newFileMenu($event)">
          <Icon name="plus" :size="14" />
        </button>
        <button class="icon-btn" title="Refresh" aria-label="Refresh files" @click="refresh">
          <Icon name="refresh" :size="14" />
        </button>
      </div>
      <div v-keep-scroll="JSON.stringify([snap.workspace.root, 'files'])" class="rows">
        <template v-if="query && contentMode">
          <div v-if="hitStatus" class="faint pad" role="status">{{ hitStatus }}</div>
          <button
            v-for="hit in hits"
            :key="`${hit.path}:${hit.line}`"
            class="row hit"
            :class="{ on: hit.path === ui.filePath }"
            :title="`${hit.path}:${hit.line}`"
            @click="showFile(hit.path, { start: hit.line, end: hit.line }, $event.currentTarget as HTMLElement)"
          >
            <span class="mono truncate hit-where">{{ hit.path }}:{{ hit.line }}</span>
            <span class="mono truncate hit-text">{{ hit.text }}</span>
          </button>
        </template>
        <div v-else-if="query && status" class="faint pad" role="status">{{ status }}</div>
        <LoadingRows v-else-if="!query && loading.has('') && !rows.length" label="Loading files" :rows="5" />
        <div v-else-if="!query && treeError" class="empty" role="alert">
          <strong>Cannot list the project files: {{ treeError.title.toLowerCase() }}</strong>
          <span v-if="treeError.hint">{{ treeError.hint }}</span>
          <span class="mono detail">{{ treeError.detail }}</span>
          <button class="btn btn-secondary" @click="load('')">Try again</button>
        </div>
        <div v-else-if="!query && children.has('') && !rows.length" class="empty" role="status">
          <strong>No files to show</strong>
          <span>{{ showIgnored ? "No files are visible in this folder." : "This folder is empty, or its files are hidden or ignored by Git." }}</span>
          <button v-if="!showIgnored" class="btn btn-secondary" @click="toggleIgnored">Show ignored files</button>
        </div>
        <div
          v-for="{ entry, depth, change } in rows"
          :key="entry.path"
          class="entry"
          :class="{ on: !entry.dir && entry.path === ui.filePath, ignored: entry.ignored }"
          @contextmenu="menu($event, entry)"
        >
          <button
            class="row"
            :style="{ '--depth': depth }"
            :aria-expanded="entry.dir ? expanded.has(entry.path) : undefined"
            :aria-current="!entry.dir && entry.path === ui.filePath ? 'true' : undefined"
            :title="entry.path"
            @click="entry.dir ? toggle(entry) : showFile(entry.path)"
          >
            <Icon v-if="entry.dir" :name="expanded.has(entry.path) ? 'chevronDown' : 'chevronRight'" :size="12" class="chev" />
            <span v-else class="chev" />
            <Icon :name="entry.dir ? 'folder' : 'file'" :size="13" class="kind" />
            <span class="truncate">{{ entry.name }}</span>
            <span v-if="!entry.dir && workspaceDrafts.isDirty(snap.workspace.root, entry.path)" class="draft-dot" title="Unsaved draft">●</span>
            <span v-if="entry.dir && change" class="git" :class="'git-' + change.code" :title="change.title">{{ change.text }}</span>
          </button>
          <div class="quick-actions">
            <button class="icon-btn" title="Mention in prompt" :aria-label="`Mention ${entry.path} in prompt`" @click="addToPrompt(mention(entry.path))">
              <Icon name="chat" :size="14" />
            </button>
            <button class="icon-btn" title="Copy path" :aria-label="`Copy path: ${entry.path}`" @click="copyText(entry.path, 'Path copied')">
              <Icon name="copy" :size="14" />
            </button>
          </div>
          <button v-if="!entry.dir && change" class="icon-btn git" :class="'git-' + change.code" :title="`${change.title} — Show changes`" :aria-label="`Show changes for ${entry.path}: ${change.title}`" @click="showChanges(entry.path)">
            {{ change.text }}
          </button>
        </div>
      </div>
    </div>
    <div v-if="!reader && ui.filePath" class="splitter" title="Drag to resize" @pointerdown="startResize" />

    <!-- The viewer shows once a file is picked; until then the tree has the whole panel. -->
    <div v-if="ui.filePath || ui.fileLines" class="viewer" :class="{ reader }">
      <div v-if="reader" class="reader-head">
        <button v-if="canGoBackFromFile()" class="btn btn-secondary" @click="goBackFromFile">Back</button>
        <button class="btn btn-secondary" @click="showPanel('files')">Browse files</button>
        <span class="mono truncate" :title="ui.filePath ?? ''">{{ ui.filePath }}</span>
        <span v-if="ui.fileLines" class="faint">{{ ui.fileLines.end === ui.fileLines.start ? `line ${ui.fileLines.start}` : `lines ${ui.fileLines.start}–${ui.fileLines.end}` }}</span>
        <button v-if="editing && ui.fileLines" class="btn btn-secondary" @click="ui.fileLines = null">{{ dirty ? 'Resume draft' : 'Resume editing' }}</button>
        <template v-else-if="editing">
          <button class="btn btn-secondary" :disabled="saving" @click="cancelEdit">Cancel</button>
          <button class="btn" :disabled="!dirty || saving" @click="saveEdit">{{ saving ? "Saving…" : "Save" }}</button>
        </template>
        <button v-if="ui.filePath && ui.fileLines && file && !editing" class="btn btn-secondary" @click="openInEditor(ui.filePath, ui.fileLines.start)">Open line in VS Code</button>
        <button v-if="ui.filePath && file" class="icon-btn" title="Open in default app" aria-label="Open in default app" @click="openInEditor(ui.filePath)"><Icon name="external" :size="14" /></button>
      </div>
      <div v-if="conflict" class="recovery">
        <span role="status">File changed or unavailable. Copy your unsaved draft before discarding it.</span>
        <textarea readonly class="mono" :aria-label="`Unsaved draft for ${conflict.path}`" :value="conflict.text" spellcheck="false" />
        <button class="btn btn-secondary" @click="discardConflict">Discard draft…</button>
      </div>
      <template v-if="file">
        <div v-if="!reader" class="viewer-head">
          <span class="mono truncate" :title="file.path">{{ file.path }}</span>
          <span class="faint">{{ size(file.size) }}</span>
          <template v-if="editing">
            <button class="btn btn-secondary" :disabled="saving" @click="cancelEdit">Cancel</button>
            <button class="btn" :disabled="!dirty || saving" @click="saveEdit">{{ saving ? "Saving…" : "Save" }}</button>
          </template>
          <button class="icon-btn" title="Mention in prompt" aria-label="Mention in prompt" @click="addToPrompt(mention(file.path))">
            <Icon name="chat" :size="14" />
          </button>
          <button v-if="marker(file.path, false)" class="icon-btn" title="Show changes" aria-label="Show changes" @click="showChanges(file.path)">
            <Icon name="diff" :size="14" />
          </button>
          <button class="icon-btn" title="Open in editor (the system's default app)" aria-label="Open in editor" @click="openInEditor(file.path)">
            <Icon name="external" :size="14" />
          </button>
          <button class="icon-btn" title="Show in file manager" aria-label="Show in file manager" @click="fileActions.reveal(absolute(file.path))">
            <Icon name="folder" :size="14" />
          </button>
          <button ref="closeButton" class="icon-btn" title="Close the file" aria-label="Close the file" @click="closeFile()">
            <Icon name="cross" :size="14" />
          </button>
        </div>
        <div v-if="file.text === null" class="empty">
          <strong>Binary file</strong>
          <span>It cannot be shown as text.</span>
          <button class="btn btn-secondary" @click="openInEditor(file.path)">Open in its app</button>
        </div>
        <!-- Citations refer to saved lines, not potentially shifted draft offsets.
             Keep the current editor mounted so Back restores its caret and scroll. -->
        <div v-else-if="editing" v-show="!ui.fileLines" class="code editing">
          <textarea
            ref="editor"
            v-model="draft"
            class="editor mono"
            :aria-label="`Edit ${file.path}`"
            spellcheck="false"
            @blur="flushDrafts"
            @keydown="onEditorKeydown"
          />
        </div>
        <div v-if="file.text !== null && (!editing || ui.fileLines)" class="code">
          <CodeBlock :caption="lang(file.path) || 'text'" :text="file.text" :lang="lang(file.path)" :max-height="100000" :lines="ui.fileLines"
            :edit-label="canEdit && !editing ? `Click to edit ${file.path}` : undefined" @edit="startEdit" />
          <div v-if="file.truncated" class="faint pad">Only the first 512 KB are shown.</div>
        </div>
      </template>
      <div v-else-if="fileError" class="empty" role="alert">
        <strong>Cannot show the file: {{ fileError.title.toLowerCase() }}</strong>
        <span v-if="fileError.hint">{{ fileError.hint }}</span>
        <span class="mono detail">{{ fileError.detail }}</span>
        <button v-if="ui.filePath" class="btn btn-secondary" @click="openFile(ui.filePath)">Try again</button>
      </div>
      <LoadingRows v-else label="Opening file" :rows="5" />
    </div>
  </div>
</template>

<style scoped>
.files {
  container-type: inline-size;
  display: flex;
  height: 100%;
  min-height: 0;
}
.splitter {
  flex: none;
  width: 9px;
  margin: 0 -1px 0 1px;
  cursor: col-resize;
  border-right: 1px solid var(--border);
}
.splitter:hover {
  border-right-color: var(--border-strong);
}
.entry {
  display: flex;
  align-items: center;
  border-radius: var(--radius-xs);
  color: var(--text-muted);
}
.entry .row { flex: 1; min-width: 0; color: inherit; font-weight: inherit; }
.quick-actions { display: flex; flex: none; }
@media (hover: hover) {
  .entry:not(:hover):not(:focus-within) .quick-actions { display: none; }
}
.entry .icon-btn { width: 24px; height: 24px; }
.rows { container-type: inline-size; }
@container (max-width: 190px) {
  .entry .row:not(.hit) { --indent: min(calc(var(--depth) * 8px), 12%); }
  .entry .row:not(.hit)::before { background-size: 8px 100%; }
  .entry .row .kind { display: none; }
}
.entry.ignored:not(.on):not(:hover):not(:focus-within) {
  color: var(--text-faint);
}
.git {
  flex: none;
  margin-left: auto;
  font-family: var(--font-mono);
  font-size: var(--text-xs);
  color: var(--warning);
}
.git-A,
.git-U {
  color: var(--success);
}
.git-D,
.git-C {
  color: var(--danger);
}
.git-dir {
  color: var(--text-faint);
}
.icon-btn.on {
  background: var(--active);
  color: var(--text);
}
.icon-btn.contents {
  width: auto;
  padding: 0 var(--space-xs-sm);
  font-size: var(--text-xs);
  font-weight: 500;
}
.row.hit {
  flex-direction: column;
  align-items: stretch;
  justify-content: center;
  gap: 0;
  height: auto;
  padding: 3px 6px;
}
.hit-where {
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.hit-text {
  font-size: var(--text-xs);
}
.detail {
  max-width: 100%;
  overflow-wrap: anywhere;
  font-size: var(--text-xs);
}
.viewer.reader { padding: 0; border: 0; }
.reader-head { display: flex; align-items: center; flex-wrap: wrap; gap: var(--space-sm); padding-bottom: var(--space-sm); font-size: var(--text-sm); }
.tree {
  container-type: inline-size;
  max-width: calc(100% - 270px);
  min-width: 140px;
  flex: none;
  display: flex;
  flex-direction: column;
  min-height: 0;
}
.tree.solo {
  flex: 1;
  max-width: none;
}
.tree-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-xs);
  padding-bottom: var(--space-xs-sm);
}
.filter {
  flex: 1 1 110px;
  min-width: 0;
  height: 26px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font: inherit;
  font-size: var(--text-sm);
  outline: none;
}
@container (max-width: 255px) {
  .filter { flex-basis: 100%; }
  .tree-head .icon-btn { width: 24px; }
  .tree-head .contents { width: auto; margin-right: auto; padding: 0 var(--space-xxs); }
}
.filter:focus {
  border-color: var(--focus-border);
}
.rows {
  flex: 1;
  overflow: auto;
}
.row {
  display: flex;
  align-items: center;
  gap: 5px;
  width: 100%;
  height: 28px;
  padding-right: var(--space-xs-sm);
  border-radius: var(--radius-xs);
  font-size: var(--text-sm);
  color: var(--text-muted);
  text-align: left;
}
/* Each guide continues the disclosure chevron above. Leave room for names in narrow trees. */
.row:not(.hit) {
  --indent: min(calc(var(--depth) * 16px), 35%);
  position: relative;
  padding-left: calc(6px + var(--indent));
}
.row:not(.hit)::before {
  content: "";
  position: absolute;
  inset: 0 auto 0 12px;
  width: var(--indent);
  background: repeating-linear-gradient(to right, var(--border-strong) 0 1px, transparent 1px 16px);
}
.row:focus-visible { outline-offset: -2px; }
.row[aria-expanded="true"] .chev,
.row[aria-expanded="true"] .kind,
.entry.on .kind { color: var(--accent); }
.entry:hover, .row.hit:hover {
  background: var(--hover);
  color: var(--text);
}
.entry.on, .row.hit.on {
  background: color-mix(in srgb, var(--accent) 10%, var(--active));
  box-shadow: inset 3px 0 var(--accent);
  font-weight: 600;
  color: var(--text);
}
.chev {
  width: 12px;
  flex: none;
  color: var(--text-faint);
}
.kind {
  color: var(--text-faint);
}
.viewer {
  container-type: inline-size;
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  min-height: 0;
  padding-left: var(--space-sm-md);
}
.recovery { display: grid; gap: var(--space-xs); overflow: auto; padding-bottom: var(--space-sm); font-size: var(--text-sm); }
.recovery textarea { min-width: 0; height: 7em; color: var(--text); background: var(--surface); }
.recovery button { justify-self: start; }
.viewer-head {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  padding-bottom: var(--space-xs-sm);
  font-size: var(--text-sm);
}
.viewer-head .mono {
  flex: 1;
  min-width: 0;
}
@container (max-width: 425px) {
  /* Retain the tree and its filter in place while the file takes the available width. */
  .tree:has(~ .viewer .viewer-head), .splitter:has(~ .viewer .viewer-head) { display: none; }
  .files .viewer { padding-left: 0; }
}
@container (max-width: 380px) {
  .viewer-head { flex-wrap: wrap; }
  .viewer-head .faint { width: 50px; text-align: right; }
  .viewer-head .mono { flex-basis: calc(100% - 56px); }
}
.code {
  flex: 1;
  overflow: auto;
}
.code.editing {
  display: flex;
  overflow: hidden;
}
.editor {
  flex: 1;
  width: 100%;
  height: 100%;
  resize: none;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  padding: var(--space-sm-md) var(--space-md);
  background: var(--surface);
  color: var(--text);
  font-size: var(--text-sm);
  line-height: 1.5;
  tab-size: 2;
}
.editor:focus {
  outline: none;
  border-color: var(--border-strong);
}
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
.empty span,
.faint {
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.draft-dot {
  flex: none;
  font-size: 9px;
  color: var(--accent, var(--text-muted));
}
.pad {
  padding: var(--space-xs-sm);
}
</style>
