<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import type { OpenSnapshot, Session, TranscriptHit, Workspace } from "../types";
import { engine, folders, hiddenSessions, showToast, snapshot } from "../bridge";
import { changeMainCompanionChat, openCollabChat, startFreshCollab } from "../commands";
import { commandKey, shortcutLabel } from "../keysGuard";
import { useTranscriptSearch } from "../transcriptSearch";
import { hasQueuedFollowUp } from "../queue";
import { hasDraft } from '../drafts';
import RecentlyDeleted from "./RecentlyDeleted.vue";
import { engineUpdateAvailable, installEngine, needsEngineInstall, updateEngine, updates } from "../updates";
import { focusComposer, openMenu, ui, type MenuItem } from "../ui";
import { SIDEBAR_MIN } from "../layoutRoom";
import { dismissSidebarDrawer, sidebarWidth, sidebarWidthLimit, setSidebarWidth, toggleSidebar } from "../workspace";
import { sidebarSections } from "../sidebarSections";
import { clickKind, pickAfter } from "../picking";
import { activeRoutineCount, activityFilter, changeChatFolders, copyText, useEmptyChatCleanup, fileChatsItem, historyFilter, historyLimit, historySize, isRoutineChat, likelyDuplicates, listRoutines, useSessionRename, goToSession, nameChatFolderItem, newChatInFolder, removeChatFolders, visibleHistory, sessionItems, sessionNote, sessionStatus, startRename } from "../sessionActions";
import { dismissType, isTypeSession } from "../savedTypes";
import { clearRecentProjects, forgetProject, loadRecentProjects, projectItems, recentProjects as recent } from "../projects";
import Icon from "./Icon.vue";
import MiddleTruncate from "./MiddleTruncate.vue";
import SidebarTypes from "./types/SidebarTypes.vue";
import SidebarIdentities from "./identities/SidebarIdentities.vue";
import CompanionChatControls from "../features/companion/CompanionChatControls.vue";
import { chatName, type SidebarView } from '../sidebarView';
import { modelShortlist, startWithModel } from "../modelRetry";
import { modelKey } from "../modelPicker";
import { chatFolders, fileChats, reorderChatFolder, setChatFolderIdentity, setChatFolderModel, toggleChatFolder, type ChatFolder, type FolderModel } from "../chatFolders";
import { identities } from "../identities";
import { motionReduced } from '../autoplay';
import ChatPreview from './ChatPreview.vue';

const props = defineProps<{ snap: SidebarView }>();
/** The marker travels from the chat being left to the one being opened. Rows keep their own marker,
 * so nothing here affects layout; long jumps and reduced motion simply switch. */
const selectedChat = computed(() => (ui.settingsOpen || ui.typeOpen ? null : props.snap.sessions.find(s => s.selected)?.id ?? null));
const markedRow = () => document.querySelector<HTMLElement>('.sidebar .session.selected:not(.collab-session)');
watch(selectedChat, async (now, before) => {
  if (!now || !before || motionReduced.value) return;
  const from = markedRow()?.getBoundingClientRect().top;
  await nextTick();
  const row = markedRow();
  if (from === undefined || !row) return;
  const by = from - row.getBoundingClientRect().top;
  if (!by || Math.abs(by) > 480) return;
  row.animate([{ transform: `translateY(${by}px)` }, { transform: 'none' }],
    { duration: 280, easing: 'cubic-bezier(0.2, 0.8, 0.2, 1)', pseudoElement: '::before' });
});

const live = computed(() => props.snap.connection.state === "live");
const openingId = computed(() => ui.opening?.root === props.snap.workspace.root ? ui.opening.id : null);
const collabSelected = computed(() => !!props.snap.collabSessionId && props.snap.sessionId === props.snap.collabSessionId && !ui.settingsOpen && !ui.typeOpen);
function openCollabRow() {
  const id = props.snap.collabSessionId;
  if (id && props.snap.sessionId === id) void goToSession({ id });
  else void openCollabChat(props.snap.workspace.root);
}
const collabTitle = computed(() => props.snap.collabChats?.chats.find(chat => chat.id === props.snap.collabChats?.selected)?.title ?? "Companion chat");
/** Companion's own chat plus the research and delegated sessions it runs, while they work. */
const collabActivity = computed(() => {
  const owned = new Set(props.snap.collabSessions ?? []);
  const sessions = props.snap.sessions.filter(s => s.id === props.snap.collabSessionId || owned.has(s.id));
  const waiting = sessions.filter(s => s.waiting).length;
  const queued = sessions.filter(s => s.activity === 'queued').length;
  const working = sessions.filter(s => s.running && !s.waiting && s.activity !== 'queued').length;
  const counts = [waiting && `Needs you · ${waiting}`, working && `Running · ${working}`, queued && `Queued · ${queued}`].filter(Boolean);
  return { counts, label: counts.join(' · '), waiting: waiting > 0 };
});
const collabLabel = computed(() => [collabTitle.value, collabActivity.value.label].filter(Boolean).join(', '));
const routinesOpen = defineModel<boolean>('routinesOpen', { required: true });
const activeRoutines = computed(() => live.value ? activeRoutineCount(props.snap.workspace.root) : null);
// Refresh when a new chat arrives, not on every streaming snapshot.
watch(() => live.value ? JSON.stringify([props.snap.workspace.root, ...props.snap.sessions.map(s => s.id)]) : '', key => {
  if (key) void listRoutines(props.snap.workspace.root).catch(() => { /* Keep known ids while offline. */ });
}, { immediate: true });
const query = computed(() => ui.sessionFilter.trim());
const { results, searching, searchError, canExpand, loadMore, searchTranscripts, automatic } = useTranscriptSearch(
  () => props.snap.workspace.root, () => query.value, live, engine.searchTranscripts,
);
const messages = ref<HTMLElement | null>(null);
function findMessages() {
  if (!query.value || !live.value) return;
  void searchTranscripts();
  // A long list of matching titles can push even the search status out of sight.
  messages.value?.focus();
  messages.value?.scrollIntoView({ block: 'start' });
}
const visibleHits = computed(() => results.value?.hits.filter(hit => !isTypeSession(hit.session_id) && !hiddenSessions.has(hit.session_id)
  && !isRoutineChat(props.snap.workspace.root, hit.session_id)
  && (hit.session_id === props.snap.collabSessionId || !props.snap.collabSessions?.includes(hit.session_id))) ?? []);
function toggleSettings(page?: "updates") {
  menuOpen.value = false;
  if (page) ui.settingsTab = page;
  ui.settingsOpen = !!page || !ui.settingsOpen;
}

async function openHit(hit: TranscriptHit) {
  const jump = { ...hit, root: props.snap.workspace.root };
  ui.settingsOpen = false;
  dismissType();
  dismissSidebarDrawer(); // A match in the open chat switches nothing that would put it away.
  ui.transcriptJump = jump;
  const pending = ui.transcriptJump;
  if (hit.session_id !== props.snap.sessionId && await engine.resume(hit.session_id, jump.root) !== "local") {
    if (ui.transcriptJump === pending) ui.transcriptJump = null;
  }
}
/** Each session belongs to one group (Shift-click ranges follow the displayed order). */
// Streaming replaces the snapshot, but unchanged rows and workspace keep their identity.
const rows = computed(() => props.snap.sessions);
const companion = computed(() => props.snap.collabSessionId);
const companionSessions = computed(() => props.snap.collabSessions);
const project = computed(() => props.snap.workspace);
useEmptyChatCleanup(() => props.snap);
watch(() => project.value.root, () => { historyFilter.value = ''; }, { immediate: true });
/** A chat just started, by any route, must be on the list: a filter would hide it. */
watch(() => props.snap.sessions.find(s => s.selected && s.empty)?.id, id => { if (id) historyFilter.value = ''; });
watch([query, historyFilter, () => project.value.root], () => { historyLimit.value = historySize; }, { immediate: true });
const draft = (s: Session) => hasDraft(project.value.root, s.id);
const page = computed(() => visibleHistory({ sessions: rows.value, workspace: project.value,
  collabSessionId: companion.value, collabSessions: companionSessions.value }));
const groups = computed(() => page.value.visible);
const sessions = computed(() => groups.value.flatMap((g) => g.sessions));
/** ⌘1–9 numbers for the first nine rows, shown while ⌘ is held. */
const jumpNumber = computed(() => new Map(sessions.value.slice(0, 9).map((s, i) => [s.id, i + 1])));
const mac = navigator.platform.toLowerCase().includes("mac");
const mod = mac ? "⌘" : "Ctrl+";

// ⇧⌘F focuses search. Esc clears the query, then leaves.
const searchInput = ref<HTMLInputElement | null>(null);
// The search field folds into the Chats heading until it is wanted, or still holds a query.
const searchOpen = ref(false);
const viewingActivity = computed(() => activityFilter(historyFilter.value));
// Collapsed folders can contain all the work, even when no idle chat is visible.
const activityHelps = computed(() => page.value.scattered &&
  (page.value.active > sessions.value.length || sessions.value.some(s => !s.running && !s.waiting) ||
    page.value.waiting > 0));
const showSearch = computed(() => searchOpen.value || !!ui.sessionFilter || (!!historyFilter.value && !viewingActivity.value));
const openTray = ref<'identities' | 'types' | null>(null);
/** A section hidden in settings cannot stay open. */
const tray = computed(() => openTray.value && sidebarSections[openTray.value] ? openTray.value : null);
function toggleTray(name: 'identities' | 'types') {
  openTray.value = tray.value === name ? null : name;
}
function toggleActivity(filter: 'Active' | 'Needs you') {
  historyFilter.value = historyFilter.value === filter ? '' : filter;
}
function toggleSearch() {
  if (showSearch.value && !ui.sessionFilter) { searchOpen.value = false; historyFilter.value = ''; }
  else { searchOpen.value = true; void nextTick(() => searchInput.value?.focus()); }
}
function closeIdleSearch(event: FocusEvent) {
  if (event.relatedTarget instanceof Element && event.relatedTarget.closest('.history-tools, .item.search')) return;
  if (!ui.sessionFilter) searchIdle.value = true; // Left with text in it, the field stays.
}
/** Folding the search field moves the list, so it waits until a press has been delivered to what it
 * landed on, and until a menu that press opened has closed. */
const searchIdle = ref(false);
const pressing = ref(false);
watch(() => searchIdle.value && !pressing.value && !ui.menu, fold => {
  if (!fold) return;
  searchIdle.value = false;
  if (!ui.sessionFilter) searchOpen.value = false;
});
watch(pressing, (down, _, cleanup) => {
  if (!down) return;
  // The click follows the release within the same task.
  const release = () => setTimeout(() => { pressing.value = false; });
  window.addEventListener('pointerup', release, true);
  window.addEventListener('pointercancel', release, true);
  cleanup(() => {
    window.removeEventListener('pointerup', release, true);
    window.removeEventListener('pointercancel', release, true);
  });
}, { flush: 'sync' });
function startPress() {
  suppressDragClick = false;
  pressing.value = true;
}
// The list is newest first, so age groups run together without headings.
const quietGroups = new Set(["Recents", "New chat", "Today", "Yesterday", "This week", "Older"]);
watch(
  () => ui.focusSearch,
  async (request) => {
    if (!request) return;
    searchOpen.value = true;
    await nextTick();
    if (!searchInput.value || ui.focusSearch !== request) return;
    ui.focusSearch = 0;
    searchInput.value?.focus();
    searchInput.value?.select();
  },
  { immediate: true },
);
function onSearchKey(event: KeyboardEvent) {
  if (event.key !== "Escape" || event.isComposing) return;
  event.preventDefault();
  event.stopPropagation();
  if (ui.sessionFilter) ui.sessionFilter = '';
  else if (historyFilter.value) historyFilter.value = '';
  else (event.target as HTMLInputElement).blur();
}

const status = computed(() => {
  const c = props.snap.connection;
  switch (c.state) {
    case "starting":
      return { tone: "warning", text: "Starting…", retry: false };
    case "live":
      return { tone: "success", text: c.engineVersion ? `dial ${c.engineVersion}` : "Connected", retry: false };
    case "preview":
      return { tone: "violet", text: "Design preview", retry: false };
    case "failed":
      // The error itself, and what to do about it, is in the one banner above the conversation;
      // the footer only names the state, without a second alarm colour.
      return {
        tone: "faint",
        text: c.problem === "missing" ? "No Dial engine" : c.problem === "incompatible" ? "Engine needs an update" : "Engine could not start",
        retry: true,
      };
    case "ended":
      return { tone: "faint", text: "Engine stopped", retry: true };
  }
  return { tone: "faint", text: "", retry: false };
});

// The project menu: recent projects and "Open folder…".
const projectMenu = ref<HTMLElement | null>(null);
const projectButton = ref<HTMLButtonElement | null>(null);
const menuOpen = ref(false);

async function toggleMenu() {
  menuOpen.value = !menuOpen.value;
  if (menuOpen.value) await loadRecentProjects();
}

function openFolder(root: string | null) {
  menuOpen.value = false;
  if (root) folders.open(root);
  else folders.choose();
}

/** Right-click (or "…") on a project: open it elsewhere, reveal it, copy its path, forget it. */
function projectMenuFor(event: MouseEvent, w: Workspace, current = false, anchor?: HTMLElement | null) {
  openMenu(event, projectItems(w, current), anchor);
}

function onOutside(event: MouseEvent) {
  if (projectMenu.value && !projectMenu.value.contains(event.target as Node)) menuOpen.value = false;
}
function onMenuKey(event: KeyboardEvent) {
  if (event.key !== "Escape" || event.isComposing || event.defaultPrevented || ui.menu || ui.paletteOpen || ui.shortcutsOpen || ui.modelPickerOpen) return;
  event.preventDefault();
  event.stopPropagation();
  menuOpen.value = false;
  projectButton.value?.focus({ preventScroll: true });
}
watch(menuOpen, (isOpen, _, cleanup) => {
  if (!isOpen) return;
  document.addEventListener("mousedown", onOutside);
  document.addEventListener("keydown", onMenuKey, true);
  cleanup(() => {
    document.removeEventListener("mousedown", onOutside);
    document.removeEventListener("keydown", onMenuKey, true);
  });
});

function newSession() {
  ui.settingsOpen = false;
  engine.newSession();
  focusComposer();
}

function createFolderItem(root: string) {
  return nameChatFolderItem(root, undefined, [], () => {
    if (project.value.root !== root) return;
    // A search hides empty folders and an activity filter hides them all; reveal the new one.
    ui.sessionFilter = '';
    historyFilter.value = '';
  });
}

function newChatFolder(event: MouseEvent) {
  openMenu(event, [createFolderItem(project.value.root)], event.type === 'click' ? event.currentTarget as HTMLElement : null, 'Chat folders');
}

/** Only selects: the person sees the rows and decides whether to delete them. */
function selectDuplicates() {
  const list = likelyDuplicates(props.snap);
  if (!list.length) return showToast('No likely duplicates. Dial already clears empty chats.');
  ui.sessionFilter = '';
  historyFilter.value = '';
  const wanted = new Set(list.map(s => s.id));
  void nextTick(async () => { // Clearing a filter resets the page size, so grow it afterwards.
    historyLimit.value = Math.max(historyLimit.value, props.snap.sessions.length);
    await nextTick();
    ui.picked.clear();
    for (const s of sessions.value) if (wanted.has(s.id)) ui.picked.add(s.id);
    showToast(`Selected ${ui.picked.size} short ${ui.picked.size === 1 ? 'chat' : 'chats'} with the same name as a newer one. Review before deleting.`);
  });
}

const preview = ref<InstanceType<typeof ChatPreview> | null>(null);

function sidebarActions(event: MouseEvent) {
  if (event.defaultPrevented || (event.target as Element | null)?.closest('input, textarea, [contenteditable]')) return;
  openMenu(event, [
    { label: 'New chat', icon: 'plus', disabled: !live.value, run: newSession },
    createFolderItem(project.value.root),
    { divider: true },
    { label: 'Select likely duplicates…', icon: 'check', disabled: !live.value, run: selectDuplicates },
  ], null, 'Chats');
}

/** The folder's own choice stays listed even when it is no longer among the suggestions. */
function folderModelItems(root: string, folder: ChatFolder): MenuItem[] {
  const chosen = folder.defaultModel;
  const choose = (model?: FolderModel) => changeChatFolders(() => setChatFolderModel(root, folder.id, model));
  const others = modelShortlist(null, 9).filter(m => !chosen || modelKey(m) !== modelKey(chosen));
  return [
    { label: 'Same as the open chat', hint: chosen ? undefined : '✓', run: () => choose() },
    ...(chosen ? [{ label: chosen.label, hint: '✓', run: () => choose(chosen) }] : []),
    ...others.map(m => ({ label: m.label, run: () => choose(m) })),
  ];
}

function folderActions(event: MouseEvent, folder: ChatFolder) {
  const root = project.value.root;
  if (ui.picked.has(folderKey(folder)) && ui.picked.size > 1) {
    openMenu(event, [selectionDeleteItem(root)], event.type === 'click' ? event.currentTarget as HTMLElement : null);
    return;
  }
  const choose = (id?: string) => changeChatFolders(() => setChatFolderIdentity(root, folder.id, id));
  const defaultId = identities.list.find(item => item.id === folder.defaultIdentityId)?.id;
  openMenu(event, [
    { label: 'New chat in folder', icon: 'plus', disabled: !live.value, run: () => {
      ui.settingsOpen = false;
      void newChatInFolder(root, folder.id).then(id => { if (id && folder.defaultModel) return startWithModel(id, folder.defaultModel); });
    } },
    { label: 'Default Identity', icon: 'identity', submenu: [
      { label: 'Default Dial', hint: defaultId ? undefined : '✓', run: () => choose() },
      ...identities.list.map(item => ({ label: item.name, hint: item.id === defaultId ? '✓' : undefined, run: () => choose(item.id) })),
    ] },
    { label: 'Default model', icon: 'chip', submenu: folderModelItems(root, folder) },
    nameChatFolderItem(root, folder),
    createFolderItem(root),
    { label: 'Remove folder (keep chats)', icon: 'trash', danger: true,
      run: () => removeFolders(root, [folder]),
    },
  ], event.type === 'click' ? event.currentTarget as HTMLElement : null, folder.name);
}

// Folders and chats share display order and the range anchor, not their underlying IDs.
const folderKey = (folder: ChatFolder) => `folder:${folder.id}`;
const rowKeys = computed(() => groups.value.flatMap(g => [
  ...(g.folder ? [folderKey(g.folder)] : []), ...g.sessions.map(s => s.id),
]));
const anchor = ref<string | null>(null);

/** A search or filter opens every folder to show its matches, without changing the saved state. */
const foldersForcedOpen = computed(() => !!query.value || !!historyFilter.value);

function pickRow(id: string, kind: ReturnType<typeof clickKind>) {
  const current = props.snap.sessions.find(s => s.selected)?.id ?? null;
  const next = pickAfter({ picked: ui.picked, anchor: anchor.value }, rowKeys.value, id, kind, current);
  ui.picked.clear();
  for (const pickedId of next.picked) ui.picked.add(pickedId);
  anchor.value = next.anchor;
}

function pickFolder(folder: ChatFolder, kind: ReturnType<typeof clickKind>) {
  pickRow(folderKey(folder), kind);
  if (kind === 'open' && !foldersForcedOpen.value) changeChatFolders(() => toggleChatFolder(project.value.root, folder.id, !folder.collapsed));
}

function pick(session: Session, kind: ReturnType<typeof clickKind>) {
  pickRow(session.id, kind);
  if (kind === 'open') {
    dismissSidebarDrawer();
    goToSession(session);
  }
}

const pickedSessions = computed(() => sessions.value.filter(s => ui.picked.has(s.id)));
const pickedFolders = computed(() => groups.value.flatMap(g => g.folder && ui.picked.has(folderKey(g.folder)) ? [g.folder] : []));

// macOS reports a primary Ctrl-click as contextmenu; some webviews also emit click.
const macControlClick = (event: MouseEvent) => mac && event.button === 0 && event.ctrlKey;
function pickOnClick(event: MouseEvent, run: (kind: ReturnType<typeof clickKind>) => void) {
  if (!macControlClick(event)) run(clickKind(event));
}
function rowContextMenu(event: MouseEvent, toggle: () => void, menu: () => void) {
  if (!macControlClick(event) || (event.target as Element).closest('.row-btn, input')) return menu();
  event.preventDefault();
  event.stopPropagation();
  toggle();
}

// Use pointer capture for in-app moves, leaving the native file-drop bridge alone.
type DragItem = { kind: 'chat'; title: string; ids: string[]; canUnfile: boolean } | { kind: 'folder'; title: string; id: string };
type DropTarget = { id: string; side: 'inside' | 'before' | 'after' } | { id?: never; side: 'unfile' };
const dragGhost = ref<{ x: number; y: number; item: DragItem } | null>(null);
const dropTarget = ref<DropTarget | null>(null);
let sidebarDrag: { pointer: number; x: number; y: number; root: string; item: DragItem; origin: Element } | null = null;
let suppressDragClick = false;

function startDrag(event: PointerEvent, item: DragItem) {
  if (!event.isPrimary || event.button !== 0 || event.pointerType === 'touch' ||
      (event.target as Element).closest('.row-btn, input')) return;
  sidebarDrag = { pointer: event.pointerId, x: event.clientX, y: event.clientY, root: project.value.root, item, origin: event.target as Element };
}

function startChatDrag(event: PointerEvent, session: Session) {
  if (renamingHere(session.id)) return;
  const ids = ui.picked.has(session.id) ? pickedSessions.value.map(s => s.id) : [session.id];
  const canUnfile = chatFolders(project.value.root).some(folder => folder.sessions.some(id => ids.includes(id)));
  startDrag(event, { kind: 'chat', title: session.title || 'Untitled session', ids, canUnfile });
}

function targetAtPointer(event: PointerEvent, item: DragItem): DropTarget | null {
  const hit = document.elementFromPoint(event.clientX, event.clientY);
  if (!hit || !(event.currentTarget as HTMLElement).contains(hit)) return null;
  const group = hit.closest<HTMLElement>('[data-chat-folder]');
  const id = group?.dataset.chatFolder;
  if (item.kind === 'chat') {
    if (id) return { id, side: 'inside' };
    if (item.canUnfile && hit.closest('[data-unfile-drop]') && !hit.closest('.search-all')) return { side: 'unfile' };
    return null;
  }
  if (!group || !id || item.id === id) return null;
  const box = group.getBoundingClientRect();
  return { id, side: event.clientY < box.top + box.height / 2 ? 'before' : 'after' };
}

function trackDrag(event: PointerEvent) {
  const drag = sidebarDrag;
  if (!drag || drag.pointer !== event.pointerId) return;
  if (drag.root !== project.value.root || !(event.buttons & 1)) return clearDrag();
  if (!dragGhost.value) {
    if (Math.hypot(event.clientX - drag.x, event.clientY - drag.y) < 5) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  }
  dragGhost.value = { x: event.clientX, y: event.clientY, item: drag.item };
  dropTarget.value = targetAtPointer(event, drag.item);
}

function clearDrag(event?: PointerEvent) {
  if (event && sidebarDrag?.pointer !== event.pointerId) return;
  sidebarDrag = null;
  dragGhost.value = null;
  dropTarget.value = null;
}
watch(() => project.value.root, () => clearDrag());

function finishDrag(event: PointerEvent) {
  const drag = sidebarDrag;
  if (!drag || drag.pointer !== event.pointerId) return;
  const moved = !!dragGhost.value;
  clearDrag();
  // Deliver the click here when the browser will not. Past the drag threshold, pointer capture
  // sends it to the sidebar; it still counts if it lands on the row it began on. Without a drag,
  // the list can move or redraw under a still pointer (another chat starts or finishes), so the
  // release misses the pressed row and no click reaches it.
  const hit = document.elementFromPoint(event.clientX, event.clientY);
  const row = drag.origin.closest('.folder-toggle, .session');
  const onRow = !!hit && !!row?.contains(hit);
  suppressDragClick = moved;
  if (row?.isConnected && (moved ? onRow : !onRow)) {
    suppressDragClick = false;
    row.dispatchEvent(new MouseEvent('click', {
      bubbles: true, cancelable: true, detail: 1, button: 0, clientX: event.clientX, clientY: event.clientY,
      shiftKey: event.shiftKey, ctrlKey: event.ctrlKey, metaKey: event.metaKey, altKey: event.altKey,
    }));
    suppressDragClick = true;
    return;
  }
  const target = moved ? targetAtPointer(event, drag.item) : null;
  if (!target || drag.root !== project.value.root) return;
  const { item, root } = drag;
  if (item.kind === 'folder') {
    const { id, side } = target;
    if (side === 'before' || side === 'after') changeChatFolders(() => reorderChatFolder(root, item.id, id, side));
  } else {
    const ids = item.ids.filter(id => sessions.value.some(s => s.id === id));
    if (ids.length) changeChatFolders(() => fileChats(root, ids, target.id));
  }
}

function stopDragClick(event: MouseEvent) {
  if (!suppressDragClick || event.detail === 0) return;
  suppressDragClick = false;
  event.preventDefault();
  event.stopPropagation();
}

function removeFolders(root: string, list: ChatFolder[]) {
  const undo = removeChatFolders(root, list.map(folder => folder.id));
  if (undo) showToast(list.length === 1 ? `Removed folder “${list[0].name}”` : `Removed ${list.length} folders`,
    { action: { label: 'Undo', run: undo } });
}

async function remove(root: string, list: Session[], selectedFolders: ChatFolder[]) {
  if (project.value.root !== root) return;
  if (!list.length) removeFolders(root, selectedFolders);
  else if (!await engine.deleteSessions(list, undefined,
    () => selectedFolders.length ? removeChatFolders(root, selectedFolders.map(folder => folder.id)) : undefined)) return;
  // Folders that could not be removed are still listed, and stay picked.
  const kept = new Set(chatFolders(root).map(folder => folder.id));
  if (project.value.root !== root) return;
  for (const s of list) ui.picked.delete(s.id);
  for (const folder of selectedFolders) if (!kept.has(folder.id)) ui.picked.delete(folderKey(folder));
}

function removePicked() {
  void remove(project.value.root, pickedSessions.value, pickedFolders.value);
}

function selectionDeleteItem(root: string) {
  const list = pickedSessions.value, selectedFolders = pickedFolders.value;
  const label = selectedFolders.length
    ? (list.length ? 'Delete selected (keep unselected chats)' : 'Remove selected folders (keep chats)')
    : `Move ${list.length} chats to Recently Deleted`;
  return { label, icon: 'trash', danger: true, hint: shortcutLabel('⌫', mac), run: () => remove(root, list, selectedFolders) };
}

function menuFor(event: MouseEvent, s: Session, anchor?: HTMLElement | null) {
  if (ui.picked.size > 1 && ui.picked.has(s.id)) {
    const root = project.value.root;
    const list = pickedSessions.value;
    const pinned = list.every(p => p.pinned);
    openMenu(event, pickedFolders.value.length ? [selectionDeleteItem(root)] : [
      {
        label: pinned ? `Unpin ${list.length} sessions` : `Pin ${list.length} sessions`,
        icon: pinned ? 'unpin' : 'pin',
        run: () => list.forEach(p => engine.pinSession(p.id, !pinned)),
      },
      fileChatsItem(root, list),
      { divider: true },
      selectionDeleteItem(root),
    ], anchor);
    return;
  }
  // The session menu reads the whole conversation (export, compact…), which the sidebar is not handed.
  openMenu(event, sessionItems(snapshot.value as OpenSnapshot, s, "sidebar"), anchor);
}

// Editing a session's name in its row.
const { renameDraft, finishRename } = useSessionRename('sidebar', id => rows.value.find(s => s.id === id));
const renameInput = ref<HTMLInputElement[]>([]);
watch(
  () => ui.renaming,
  async (now) => {
    if (now?.place !== "sidebar") return;
    await nextTick();
    const input = renameInput.value[0];
    input?.focus();
    input?.select();
  },
);
function onRenameKey(event: KeyboardEvent, s: Session) {
  if (event.key === "Enter" && !event.isComposing) {
    event.preventDefault();
    finishRename(s.id);
  } else if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    ui.renaming = null;
  }
}
const renamingHere = (id: string) => ui.renaming?.id === id && ui.renaming.place === "sidebar";
const queuedFollowUp = (s: Session) => s.activity !== 'queued' && hasQueuedFollowUp(props.snap.workspace.root, s.id);

// Bulk actions apply only to rows still visible in the current list, never hidden matches.
watch(rowKeys, keys => {
  if (!ui.picked.size && !anchor.value) return;
  const visible = new Set(keys);
  for (const id of ui.picked) if (!visible.has(id)) ui.picked.delete(id);
  if (anchor.value && !visible.has(anchor.value)) anchor.value = null;
}, { immediate: true });

function onKey(event: KeyboardEvent) {
  const target = event.target as HTMLElement | null;
  const typing = target?.closest("input, textarea, select, [contenteditable]");
  if (typing || event.defaultPrevented || event.isComposing) return;
  if (ui.picked.size && (event.key === "Delete" || event.key === "Backspace") && !event.metaKey && !event.ctrlKey && !event.altKey) {
    event.preventDefault();
    removePicked();
  } else if (commandKey(event, mac) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "a") {
    event.preventDefault();
    for (const s of sessions.value) ui.picked.add(s.id);
  }
}

const width = computed(sidebarWidth);
const widthLimit = computed(sidebarWidthLimit);
const resizeDrag = ref<{ id: number; x: number; width: number } | null>(null);

function startResize(event: PointerEvent) {
  if (event.button !== 0 || resizeDrag.value) return;
  const handle = event.currentTarget as HTMLElement;
  handle.focus();
  handle.setPointerCapture(event.pointerId);
  resizeDrag.value = { id: event.pointerId, x: event.clientX, width: width.value };
}

function moveResize(event: PointerEvent) {
  const drag = resizeDrag.value;
  if (drag?.id === event.pointerId) setSidebarWidth(drag.width + event.clientX - drag.x);
}

function endResize(event: PointerEvent) {
  if (resizeDrag.value?.id === event.pointerId) resizeDrag.value = null;
}

function resizeByKey(event: KeyboardEvent) {
  const step = event.shiftKey ? 64 : 16;
  if (event.key === "ArrowLeft") setSidebarWidth(width.value - step);
  else if (event.key === "ArrowRight") setSidebarWidth(width.value + step);
  else if (event.key === "Home") setSidebarWidth(SIDEBAR_MIN);
  else if (event.key === "End") setSidebarWidth(widthLimit.value);
  else return;
  event.preventDefault();
}
</script>

<template>
  <aside class="sidebar" aria-label="Projects and chats" :class="{ 'dragging-sidebar': dragGhost }"
    :style="{ '--sidebar-width': `${width}px` }"
    @pointerdown.capture="startPress" @pointermove="trackDrag" @pointerup="finishDrag"
    @pointercancel="clearDrag" @lostpointercapture="clearDrag" @pointerleave="dragGhost || clearDrag($event)"
    @click.capture="stopDragClick" @contextmenu="sidebarActions"
  >
    <!-- The window bar: traffic lights on the left, hide on the right. -->
    <div class="brand" data-tauri-drag-region>
      <button class="collapse" :title="`Hide sidebar (${mod}B)`" aria-label="Hide sidebar" @click="toggleSidebar()">
        <Icon name="panelLeft" :size="16" />
      </button>
    </div>

    <div ref="projectMenu" class="project">
      <Transition name="pop">
        <div v-if="menuOpen" class="menu">
          <div class="menu-head">
            <span class="menu-path mono truncate" :title="snap.workspace.root">{{ snap.workspace.display }}</span>
            <button class="head-btn" title="Project actions" aria-label="Project actions" @click.stop="projectMenuFor($event, snap.workspace, true, $event.currentTarget as HTMLElement)">
              <Icon name="more" :size="13" />
            </button>
          </div>
          <template v-if="recent.length">
            <div class="menu-label">
              <span>Recent</span>
              <button class="clear" title="Remove every project from this list (folders stay on disk)" @click.stop="clearRecentProjects()">Clear</button>
            </div>
            <div v-for="w in recent" :key="w.root" class="menu-item" @contextmenu="projectMenuFor($event, w)">
              <button class="menu-row" :title="`${w.root}\nRight-click for more`" @click="openFolder(w.root)">
                <Icon name="folder" :size="14" />
                <MiddleTruncate :text="w.name" />
              </button>
              <button class="forget" :aria-label="`Remove ${w.name} from recent projects`" :title="`Remove from this list (the folder stays on disk)`" @click.stop="forgetProject(w.root)">
                <Icon name="cross" :size="12" />
              </button>
            </div>
          </template>
          <div class="menu-divider" />
          <button class="menu-row" @click="openFolder(null)">
            <Icon name="plus" :size="14" /> <span>Open folder…</span>
          </button>
          <button class="menu-row" @click="menuOpen = false; folders.choose(true)">
            <Icon name="external" :size="14" /> <span>Open folder in new window…</span>
          </button>
          <p v-if="updates.appVersion" class="menu-version">Dial {{ updates.appVersion }}</p>
        </div>
      </Transition>
      <!-- One line: the project and its engine state as a dot; the state's words show
           only when something needs attention. -->
      <div class="project-row">
        <button ref="projectButton" class="project-btn" :aria-expanded="menuOpen" :title="`${snap.workspace.root} · ${status.text}${updates.appVersion ? ` · Dial ${updates.appVersion}` : ''} · switch project`" @click="toggleMenu">
          <span class="state" :class="status.tone" :aria-label="status.text"><i /></span>
          <span class="project-text">
            <MiddleTruncate class="name" :text="snap.workspace.name" />
            <span v-if="status.tone !== 'success' && status.tone !== 'violet'" class="truncate state" :class="status.tone">{{ status.text }}</span>
          </span>
          <Icon class="project-chevron" name="chevronDown" :size="13" />
        </button>
        <button v-if="updates.app || engineUpdateAvailable()" class="update-btn" title="Update available" aria-label="Update available" @click="toggleSettings('updates')">
          <Icon name="download" :size="16" />
        </button>
      </div>
      <!-- With the conversation showing, its banner carries the engine error and its buttons;
           here they are only offered while settings cover that banner. -->
      <template v-if="ui.settingsOpen">
        <span v-if="snap.connection.state === 'failed' && updates.engineProgress" role="status">{{ updates.engineProgress }}</span>
        <button
          v-if="snap.connection.state === 'failed' && needsEngineInstall(snap.connection.problem)"
          class="btn btn-primary retry"
          :disabled="!!updates.engineBusy || updates.appPhase !== 'idle'"
          @click="installEngine()"
        >
          <Icon name="download" :size="13" /> {{ updates.engineBusy ? "Installing…" : "Install Dial engine" }}
        </button>
        <button
          v-else-if="snap.connection.state === 'failed' && snap.connection.problem === 'incompatible'"
          class="btn btn-primary retry"
          :disabled="!!updates.engineBusy || updates.appPhase !== 'idle'"
          @click="updateEngine()"
        >
          <Icon name="download" :size="13" /> {{ updates.engineBusy ? "Updating…" : "Update Dial engine" }}
        </button>
        <button v-if="snap.connection.state === 'failed' && snap.connection.problem === 'other'" class="btn btn-secondary retry" @click="copyText(snap.connection.state === 'failed' ? snap.connection.error : '', 'Error copied')">
          <Icon name="copy" :size="13" /> Copy error
        </button>
        <button v-if="status.retry" class="btn btn-secondary retry" @click="engine.reconnect()">
          <Icon name="refresh" :size="13" /> Reconnect
        </button>
      </template>
      <button
        v-if="snap.connection.state === 'live' && !(snap.model?.modelId || snap.connection.model)"
        class="btn btn-secondary retry"
        @click="ui.settingsTab = 'providers'; ui.settingsOpen = true"
      >Set up a provider</button>
    </div>
    <button type="button" class="new-chat" :disabled="!live" :title="`New chat (${mod}N)`" aria-label="New chat" @click="newSession">
      <Icon name="plus" :size="16" /><span>New chat</span><kbd aria-hidden="true">{{ mod }}N</kbd>
    </button>

    <div class="sidebar-content">
    <CompanionChatControls v-if="sidebarSections.companion && snap.collabChats"
      :key="snap.workspace.root" class="collab-row" :chats="snap.collabChats" :opening="!live"
      :change="change => changeMainCompanionChat(snap.workspace.root, change)"
      :start-fresh="() => void startFreshCollab(snap.workspace.root)">
      <template #trigger="{ title, manage, switchChats, expanded, unavailable }">
        <button type="button" class="session collab-session" :class="{ selected: collabSelected, busy: !!collabActivity.label, waiting: collabActivity.waiting }"
          :aria-current="collabSelected ? 'true' : undefined" :aria-label="collabLabel" :disabled="!live"
          :title="`${title} · right-click to manage`"
          @click="openCollabRow" @contextmenu.prevent.stop="manage($event)">
          <Icon name="chat" :size="17" class="chat-ico" />
          <span class="name">
            <span class="chat-title">{{ title }}</span>
            <span v-if="collabActivity.label" class="doing" aria-hidden="true">
              <span v-for="count in collabActivity.counts" :key="count">{{ count }}</span>
            </span>
          </span>
          <i v-if="collabActivity.label" class="activity" :class="collabActivity.waiting ? 'waiting' : 'running'" aria-hidden="true" />
        </button>
        <button type="button" class="icon-btn collab-switch" aria-haspopup="menu" :aria-expanded="expanded"
          :aria-label="`Switch Companion chats: ${title}`" title="Switch Companion chats"
          :aria-disabled="unavailable || undefined" @click="switchChats"
          @keydown.down.prevent="!expanded && ($event.currentTarget as HTMLButtonElement).click()">
          <Icon name="chevronDown" :size="14" />
        </button>
      </template>
    </CompanionChatControls>
    <!-- Routines: prompts that run at set times, such as a morning briefing. It looks like a chat
         row but is not one, so it does not carry `.session` (the chat-row class). -->
    <button v-if="sidebarSections.routines && sidebarSections.companion && snap.collabChats" type="button" class="routines-row"
      :disabled="!live" title="Routines: things Dial does on a schedule" aria-haspopup="dialog" :aria-expanded="routinesOpen"
      @click="routinesOpen = true">
      <Icon name="clock" :size="17" class="chat-ico" />
      <span class="name"><span class="chat-title">Routines</span></span>
      <span v-if="activeRoutines" class="routine-count on"
        :aria-label="`${activeRoutines} active ${activeRoutines === 1 ? 'routine' : 'routines'}`">{{ activeRoutines }}</span>
    </button>

    <!-- Chats heads its list like Identities and Types: its actions sit on the heading. -->
    <div class="chats-head" data-unfile-drop>
      <span class="rail-head">Chats</span>
      <div class="chats-head-actions">
        <button class="head-act" :class="{ on: showSearch }" :title="`Search chats (⇧${mod}F)`" aria-label="Search chats" :aria-expanded="showSearch"
          @mousedown.prevent @click="toggleSearch">
          <Icon name="search" :size="14" />
        </button>
        <button class="head-act" title="New chat folder" aria-label="New chat folder" @click="newChatFolder">
          <Icon name="folder" :size="14" />
        </button>
      </div>
      <span v-if="dragGhost?.item.kind === 'chat' && dragGhost.item.canUnfile" class="unfile-drop"
        :class="{ 'over': dropTarget?.side === 'unfile' }">Drop to remove from folder</span>
    </div>
    <div v-if="!showSearch && (viewingActivity || activityHelps)" class="chat-activity" role="group" aria-label="Chat activity">
      <button class="head-act" :aria-pressed="historyFilter === 'Active'" :title="historyFilter === 'Active' ? 'Show all chats' : 'Show only active chats'" @click="toggleActivity('Active')">
        Active · {{ page.active }}<Icon v-if="historyFilter === 'Active'" name="cross" :size="11" />
      </button>
      <button v-if="page.waiting || historyFilter === 'Needs you'" class="head-act" :aria-pressed="historyFilter === 'Needs you'" :title="historyFilter === 'Needs you' ? 'Show all chats' : 'Show only chats that need you'" @click="toggleActivity('Needs you')">
        <i class="activity waiting" aria-hidden="true" />Needs you · {{ page.waiting }}<Icon v-if="historyFilter === 'Needs you'" name="cross" :size="11" />
      </button>
    </div>
    <form v-if="showSearch" class="item search" @submit.prevent="findMessages">
      <Icon name="search" :size="16" />
      <input ref="searchInput" v-model="ui.sessionFilter" placeholder="Search chats and messages" aria-label="Search chats" spellcheck="false" @keydown="onSearchKey" @focus="searchIdle = false" @blur="closeIdleSearch" />
      <button v-if="ui.sessionFilter" type="button" class="icon-btn" aria-label="Clear search"
        @click="ui.sessionFilter = ''; searchInput?.focus()"><Icon name="cross" :size="12" /></button>
    </form>
    <div v-if="showSearch" class="history-tools" @focusin="searchIdle = false" @focusout="closeIdleSearch">
      <select v-model="historyFilter" aria-label="Filter chat titles">
        <option value="">{{ query ? 'All titles' : 'All chats' }}</option>
        <option v-for="name in ['Pinned', 'Inbox', 'Active', 'Needs you', 'Today', 'Yesterday', 'This week', 'Older']" :key="name">{{ name }}</option>
      </select>
      <button v-if="query" class="btn btn-secondary" @click="ui.filePaletteQuery = query; ui.filePalette = true; ui.paletteOpen = true">Find files</button>
    </div>
    <nav class="list" aria-label="Chats" data-unfile-drop @keydown="onKey">
      <div v-if="query" class="label"><span>Chat titles</span>
        <button v-if="live" type="button" class="message-jump" @click="findMessages">Messages ↓</button>
      </div>
      <p v-if="!groups.length && viewingActivity && !query" class="empty">
        {{ historyFilter === 'Needs you' ? 'No chats need you.' : 'No active chats.' }}
        <button class="btn btn-secondary" @click="historyFilter = ''">All chats</button>
      </p>
      <p v-else-if="!groups.length" class="empty">
        {{ query && live ? 'No matching titles.' : snap.sessions.length ? 'No chats match.' : 'Your chats appear here.' }}
      </p>
      <div v-for="group in groups" :key="group.folder ? `folder:${group.folder.id}` : group.name"
        class="session-group" :data-chat-folder="group.folder?.id" :data-quiet="quietGroups.has(group.name) && !group.folder || undefined"
        :class="group.folder && dropTarget?.id === group.folder.id && {
          'drop-folder': dropTarget.side === 'inside',
          'drop-before': dropTarget.side === 'before',
          'drop-after': dropTarget.side === 'after',
        }">
        <div v-if="group.folder" class="label folder-header"
          :class="{ picked: ui.picked.has(folderKey(group.folder)) }"
          @pointerdown="startDrag($event, { kind: 'folder', title: group.name, id: group.folder.id })"
          @contextmenu="rowContextMenu($event, () => pickFolder(group.folder!, 'toggle'), () => folderActions($event, group.folder!))">
          <button class="folder-toggle" :aria-expanded="foldersForcedOpen || !group.folder.collapsed"
            :aria-pressed="ui.picked.has(folderKey(group.folder))"
            @click="pickOnClick($event, kind => pickFolder(group.folder!, kind))"
            @keydown.space.prevent="pickFolder(group.folder, 'toggle')">
            <Icon :name="!foldersForcedOpen && group.folder.collapsed ? 'chevronRight' : 'chevronDown'" :size="12" />
            <Icon name="folder" :size="17" />
            <span class="folder-text">
              <span class="truncate">{{ group.name }}</span>
              <span v-if="group.activity?.waiting || group.activity?.working" class="folder-activity">
                <span v-if="group.activity.waiting"><i class="activity waiting" aria-hidden="true" />Needs you · {{ group.activity.waiting }}</span>
                <span v-if="group.activity.working"><i class="activity running" aria-hidden="true" />Running · {{ group.activity.working }}</span>
              </span>
            </span>
          </button>
          <button class="row-btn" :aria-label="`Actions for ${group.name}`" @click="folderActions($event, group.folder)"><Icon name="more" :size="14" /></button>
        </div>
        <!-- Recency needs no heading: the list is already newest first. Status groups keep theirs. -->
        <div v-else-if="!quietGroups.has(group.name)" class="label">{{ group.name }}</div>
        <p v-if="group.folder && (historyFilter || !group.folder.collapsed) && !query && !group.sessions.length" class="empty">
          {{ historyFilter ? 'No chats in this folder match.' : 'No chats in this folder.' }}
        </p>
        <div
          v-for="s in group.sessions"
          :key="s.id"
          class="session"
          :class="{
            selected: s.selected && !ui.settingsOpen && !ui.typeOpen,
            filed: !!group.folder,
            opening: openingId === s.id,
            picked: ui.picked.has(s.id),
            editing: renamingHere(s.id),
            busy: s.running || s.waiting,
            waiting: s.waiting,
          }"
          role="button"
          tabindex="0"
          :aria-pressed="ui.picked.has(s.id)"
          :aria-current="s.selected && !ui.settingsOpen && !ui.typeOpen ? 'true' : undefined"
          :aria-busy="openingId === s.id || undefined"
          :aria-label="renamingHere(s.id) ? undefined : [s.title || chatName('', s.empty), sessionStatus(s, snap), draft(s) && 'Draft', queuedFollowUp(s) && 'Queued'].filter(Boolean).join(', ')"
          @pointerenter="!renamingHere(s.id) && preview?.over($event, s, sessionStatus(s, snap))"
          @pointerleave="preview?.hide()"
          @pointerdown="preview?.hide(); startChatDrag($event, s)"
          @click="renamingHere(s.id) || pickOnClick($event, kind => pick(s, kind))"
          @dblclick="!renamingHere(s.id) && clickKind($event) === 'open' && startRename(s.id, 'sidebar')"
          @contextmenu="rowContextMenu($event, () => !renamingHere(s.id) && pick(s, 'toggle'), () => menuFor($event, s))"
          @keydown.self.enter.prevent="pick(s, 'open')"
          @keydown.self.f2.prevent="startRename(s.id, 'sidebar')"
          @keydown.self.space.prevent="pick(s, 'toggle')"
        >
          <input
            v-if="renamingHere(s.id)"
            ref="renameInput"
            class="rename"
            v-model="renameDraft"
            spellcheck="false"
            aria-label="Chat name"
            @keydown="onRenameKey($event, s)"
            @blur="finishRename(s.id)"
          />
          <template v-else>
            <span class="name">
              <span class="chat-title">{{ !query && s.empty && draft(s) && (!s.title || s.title === 'Untitled session') ? 'Unsent draft' : (query && s.title) || chatName(s.title, s.empty) }}</span>
              <span class="doing">
                <span v-if="sessionNote(s, snap)" class="truncate">{{ sessionNote(s, snap) }}</span>
                <span v-if="draft(s)">Draft</span>
                <span v-if="queuedFollowUp(s)" title="Follow-up queued for this chat">Queued</span>
              </span>
            </span>
            <i v-if="s.waiting || s.running" class="activity" :class="s.waiting ? 'waiting' : 'running'" aria-hidden="true" />
            <kbd v-if="ui.jumpHints && jumpNumber.has(s.id)" class="jump-hint">{{ mod }}{{ jumpNumber.get(s.id) }}</kbd>
            <button
              type="button"
              class="row-btn pin-btn"
              :title="s.pinned ? 'Unpin' : 'Pin to top'"
              :aria-label="s.pinned ? 'Unpin chat' : 'Pin chat'"
              :aria-description="s.title || chatName('', s.empty)"
              @click.stop="engine.pinSession(s.id, !s.pinned)"
              @dblclick.stop
            >
              <Icon :name="s.pinned ? 'unpin' : 'pin'" :size="14" />
            </button>
            <button
              class="row-btn"
              title="More"
              aria-label="More actions"
              aria-haspopup="menu"
              @click.stop="menuFor($event, s, $event.currentTarget as HTMLElement)"
            >
              <Icon name="more" :size="14" />
            </button>
          </template>
        </div>
      </div>
      <button v-if="page.remaining" class="search-all" @click="historyLimit += historySize">
        {{ page.active ? 'Show more chats' : 'Show older chats' }} ({{ page.remaining }} more)
      </button>
      <section v-if="query && live" ref="messages" tabindex="-1" class="session-group" aria-label="Transcript search results">
        <div class="label">Messages</div>
        <p v-if="searchError" class="empty" role="alert">{{ searchError }}</p>
        <template v-if="results">
          <p v-if="!visibleHits.length" class="empty" role="status">{{ results.has_more ? 'No visible messages in these results.' : 'No matching messages.' }}</p>
          <button v-for="(hit, index) in visibleHits" :key="`${hit.session_id}:${hit.entry_id}:${index}`" class="hit" @click="openHit(hit)">
            <strong class="truncate" :title="hit.title">{{ chatName(hit.title) }}</strong>
            <span>{{ hit.snippet }}</span>
          </button>
          <button v-if="canExpand" class="btn btn-secondary" :disabled="searching" @click="loadMore">{{ searching ? 'Loading more…' : 'Show more matches' }}</button>
          <p v-else-if="results.has_more" class="empty">Search is limited to the first 1,000 matches. Refine your search for more specific results.</p>
        </template>
        <p v-else-if="searching || (automatic && !searchError)" class="empty" role="status">Searching messages…</p>
        <button v-else class="search-all" @click="searchTranscripts">{{ searchError ? 'Retry message search' : 'Search all messages' }}</button>
      </section>
      <p v-else-if="query" class="empty">Message search needs the Dial engine running.</p>
    </nav>
    <div class="rail-spacer" data-unfile-drop />
    <div v-if="tray" id="sidebar-tray" class="rail-tray">
      <SidebarIdentities v-if="tray === 'identities'" />
      <SidebarTypes v-else />
    </div>
    </div>

    <Transition name="pop">
      <div v-if="ui.picked.size" class="picking">
        <span>{{ ui.picked.size }} selected</span>
        <button class="pick-action danger" :title="pickedFolders.length ? 'Remove selected folders and move only selected chats to Recently Deleted' : `Move selected to Recently Deleted (${shortcutLabel('⌫', mac)})`" @click="removePicked">
          <Icon name="trash" :size="13" /> Delete
        </button>
        <button class="pick-action" title="Clear the selection (Esc)" @click="ui.picked.clear()">Cancel</button>
      </div>
    </Transition>

    <ChatPreview ref="preview" />
    <RecentlyDeleted :root="snap.workspace.root" />

    <!-- Identities and Types open above this row on demand, one at a time. -->
    <div class="rail-foot">
      <button v-if="sidebarSections.identities" type="button" class="foot-btn" :aria-expanded="tray === 'identities'" aria-controls="sidebar-tray" @click="toggleTray('identities')"><Icon name="identity" :size="15" />Identities</button>
      <button v-if="sidebarSections.types" type="button" class="foot-btn" :aria-expanded="tray === 'types'" aria-controls="sidebar-tray" @click="toggleTray('types')"><Icon name="folder" :size="15" />Types</button>
      <button class="settings-btn" :class="{ on: ui.settingsOpen }" :title="`Settings (${mod},)`" aria-label="Settings" :aria-pressed="ui.settingsOpen" @click="toggleSettings()">
        <Icon name="gear" :size="16" />
      </button>
    </div>
    <div class="sidebar-resize" :class="{ active: resizeDrag }"
      role="separator" tabindex="0" aria-orientation="vertical" aria-label="Resize sidebar"
      :aria-valuemin="SIDEBAR_MIN" :aria-valuemax="widthLimit" :aria-valuenow="width"
      title="Drag or use the arrow keys to resize"
      @pointerdown.stop.prevent="startResize" @pointermove.stop="moveResize"
      @pointerup.stop="endResize" @pointercancel.stop="endResize" @lostpointercapture.stop="endResize"
      @keydown="resizeByKey"
    />
    <!-- Inside the root element, so the sidebar has one root and takes `inert` and its transition. -->
    <Teleport to="body">
      <div v-if="dragGhost" class="drag-ghost" aria-hidden="true"
        :style="{ left: `${dragGhost.x}px`, top: `${dragGhost.y}px` }">
        <Icon :name="dragGhost.item.kind === 'folder' ? 'folder' : 'chat'" :size="15" />
        <span class="truncate">{{ dragGhost.item.title }}</span>
        <small v-if="dragGhost.item.kind === 'chat' && dragGhost.item.ids.length > 1">{{ dragGhost.item.ids.length }} chats</small>
      </div>
    </Teleport>
  </aside>
</template>

<style scoped>
.sidebar {
  position: relative;
  width: var(--sidebar-width);
  flex: none;
  display: flex;
  flex-direction: column;
  padding: var(--space-sm) var(--space-md) var(--space-md);
  background: var(--sidebar);
  color: var(--text);
  border-right: 1px solid var(--border);
}
.sidebar-resize {
  position: absolute;
  inset: 0 0 0 auto;
  width: 8px;
  z-index: 2;
  cursor: col-resize;
  touch-action: none;
}
.sidebar-resize::after {
  content: "";
  position: absolute;
  inset: 0 0 0 auto;
  width: 2px;
  background: transparent;
  transition: background-color var(--dur-fast) var(--ease);
}
.sidebar-resize:hover::after { background: var(--border-strong); }
.sidebar-resize.active::after { background: var(--accent); }
.sidebar-resize:focus-visible { outline-offset: -2px; }
:global(.shell:has(.sidebar-resize.active) > .inspector) { transition: none; }
.brand {
  display: flex;
  align-items: center;
  flex: none;
  height: 32px;
  padding: 0 var(--space-sm-md);
}
.mac:not(.fullscreen) .brand {
  /* The window buttons sit on this bar's left; full screen has none. */
  height: 40px;
  margin-top: var(--space-xxs);
}
.collapse {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  margin: 0 -4px 0 auto;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  opacity: 0.55;
  transition:
    opacity var(--dur-fast) var(--ease),
    background var(--dur-fast) var(--ease);
}
.sidebar:hover .collapse,
.collapse:focus-visible {
  opacity: 1;
}
.collapse:hover {
  background: var(--hover);
  color: var(--text);
}
.project-row { display: flex; align-items: stretch; gap: var(--space-xs-sm); container-type: inline-size; }
.project-row .project-btn { flex: 1; min-width: 0; }
@container (max-width: 210px) {
  .project-btn { gap: 7px; padding-inline: var(--space-sm-md); }
}
.settings-btn, .update-btn {
  flex: none;
  display: grid;
  place-items: center;
  width: 30px;
  min-height: 30px;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-muted);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.settings-btn { margin-inline-start: auto; }
.update-btn { color: var(--accent); }
.settings-btn:hover, .update-btn:hover { background: var(--hover); color: var(--text); }
.settings-btn.on {
  background: var(--active);
  color: var(--text);
}
.item {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  height: 34px;
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-ui);
  color: var(--text-muted);
  text-align: left;
  transition:
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease);
}
.item:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}
.item:disabled {
  opacity: var(--disabled);
}
.search {
  flex: none;
  margin: 0 0 var(--space-sm);
  padding-right: 5px;
  background: var(--hover);
  box-shadow: inset 0 0 0 1px var(--border);
  cursor: text;
}
.item.search:hover {
  background: var(--hover);
}
.search:focus-within {
  box-shadow: inset 0 0 0 1px var(--focus-border);
  color: var(--text);
}
.search input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: none;
  color: var(--text);
  font: inherit;
}
.search input::placeholder {
  color: var(--text-muted);
}
.search:focus-within input::placeholder {
  color: var(--text-faint);
}
.history-tools { display: flex; gap: 6px; margin-bottom: var(--space-sm); }
.history-tools select { flex: 1; }
.message-jump { color: var(--accent); min-height: 24px; }
.message-jump:hover { text-decoration: underline; }
/* Date groups and folders inside Chats: quieter than the section names. */
.label {
  padding: 0 var(--space-sm-md) var(--space-xxs);
  font: var(--text-xs) / 1.4 var(--font-label);
  color: var(--text-faint);
}
.chats-head {
  position: relative;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  flex: none;
  min-height: 24px;
  row-gap: var(--space-xs);
  container: chats-head / inline-size;
  border-top: 1px solid var(--border-strong);
  padding: var(--space-sm) var(--space-xs) 0 var(--space-sm-md);
  margin: var(--space-sm) 0 var(--space-xs-sm);
}
.collab-row ~ .chats-head {
  margin-top: var(--space-md);
}
.sidebar-content :deep(.rail-head) { color: var(--text-faint); }
.sidebar-content .chats-head .rail-head { color: var(--text); font-weight: 650; }
.list .label:not(.folder-header) {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  color: var(--text-muted);
  font-weight: 600;
  letter-spacing: .06em;
  text-transform: uppercase;
}
.list .label:not(.folder-header)::after {
  content: '';
  flex: 1;
  height: 1px;
  background: var(--border);
}
.chats-head:has(.unfile-drop) > :is(.rail-head, .chats-head-actions) { visibility: hidden; }
.unfile-drop {
  position: absolute;
  inset: 0;
  z-index: 1;
  display: grid;
  place-items: center;
  border: 1px dashed var(--border-strong);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--text-muted);
  font-size: var(--text-xs);
  pointer-events: none;
}
.unfile-drop.over { border-color: var(--accent); background: var(--hover); color: var(--text); }
.chats-head-actions {
  display: flex;
  align-items: center;
  flex: none;
  gap: var(--space-xs);
  margin-inline-start: auto;
}
/* Secondary actions share the sizing of the other sidebar heading buttons. */
.head-act {
  display: grid;
  place-items: center;
  width: 24px;
  height: 28px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.head-act:hover:not(:disabled), .head-act.on { background: var(--hover); color: var(--text); }
.head-act:disabled { opacity: var(--disabled); }
.chat-activity { display: flex; flex-wrap: wrap; gap: var(--space-xs); margin: 0 var(--space-xs) var(--space-xs-sm); }
.chat-activity .head-act {
  display: inline-flex;
  gap: var(--space-xs);
  width: auto;
  padding: 0 var(--space-sm);
  border-radius: 999px;
  background: var(--surface);
  box-shadow: inset 0 0 0 1px var(--border);
  font-size: var(--text-xs);
  color: var(--text-muted);
}
.chat-activity .head-act[aria-pressed="true"] { background: var(--text); color: var(--bg); box-shadow: none; font-weight: 550; }
.new-chat {
  display: flex;
  align-items: center;
  flex: none;
  gap: var(--space-sm-md);
  height: 34px;
  margin: var(--space-xxs) 0 var(--space-sm);
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  color: var(--text);
  font-size: var(--text-ui);
  font-weight: 500;
  text-align: left;
  transition: background var(--dur-fast) var(--ease);
}
.new-chat span { flex: 1; }
.new-chat kbd { font: var(--text-xs) / 1 var(--font-ui); color: var(--text-faint); opacity: 0; transition: opacity var(--dur-fast) var(--ease); }
.new-chat:is(:hover, :focus-visible) kbd { opacity: 1; }
.new-chat:hover:not(:disabled) { background: var(--hover); }
.new-chat:disabled { opacity: var(--disabled); }
.rail-foot { display: flex; flex: none; align-items: center; gap: var(--space-xxs); padding-top: var(--space-sm); }
.foot-btn { display: inline-flex; align-items: center; gap: var(--space-xs-sm); height: 30px; padding: 0 var(--space-sm); border-radius: var(--radius-sm); font-size: var(--text-sm); color: var(--text-muted); transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease); }
.foot-btn:hover, .foot-btn[aria-expanded="true"] { background: var(--hover); color: var(--text); }
.list .label {
  padding-top: var(--space-xs);
}
.session-group {
  position: relative;
  display: flex;
  flex-direction: column;
  flex: none;
  gap: 3px;
  padding-top: var(--group-gap, 0px);
}
.session-group + .session-group { --group-gap: var(--space-sm); }
.session-group[data-quiet] + .session-group[data-quiet] { --group-gap: 0px; }
.session-group[data-quiet] + .session-group[data-quiet]::before { display: none; }
/* Folders and the return to unfiled chats have no section caption. */
.session-group + .session-group:is([data-chat-folder], [data-quiet])::before { content: ''; height: 1px; margin: 0 var(--space-sm-md) 3px; background: var(--border); }
.folder-header { display: flex; align-items: center; gap: var(--space-xs); padding: 0 var(--space-xs); user-select: none; }
.drop-folder::after,
.drop-before::after,
.drop-after::after {
  content: "";
  position: absolute;
  inset: var(--group-gap, 0px) 0 0;
  pointer-events: none;
}
.drop-folder::after {
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--accent) 12%, transparent);
  box-shadow: inset 0 0 0 1px var(--accent);
}
.drop-before::after, .drop-after::after {
  height: 2px;
  border-radius: 1px;
  background: var(--accent);
}
.drop-before::after { top: max(0px, calc(var(--group-gap, 0px) - 3px)); }
.drop-after::after { top: auto; }
.dragging-sidebar, .dragging-sidebar :is(.session, .folder-header, .folder-header button) { cursor: grabbing; }
.drag-ghost {
  position: fixed;
  z-index: var(--z-drag);
  transform: translate(12px, 10px);
  pointer-events: none;
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  max-width: min(240px, 40vw);
  padding: 7px 10px;
  border: 1px solid var(--focus-border);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--text);
  box-shadow: var(--shadow-soft);
  font-size: var(--text-ui);
}
.drag-ghost svg, .drag-ghost small { flex: none; }
.drag-ghost small { color: var(--text-muted); }
.folder-toggle {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  flex: 1;
  min-width: 0;
  min-height: 36px;
  text-align: left;
  padding: var(--space-xs-sm) var(--space-xs);
  border-radius: var(--radius-sm);
  font: 500 var(--text-ui) / 1.3 var(--font-ui);
  color: var(--text);
}
.folder-text { display: grid; flex: 1; gap: 3px; min-width: 0; }
.folder-activity { display: flex; flex-wrap: wrap; gap: 3px 8px; font-size: var(--text-xs); color: var(--text-muted); }
.folder-activity > span { display: inline-flex; align-items: center; gap: var(--space-xs); }
.folder-toggle:not(:disabled):hover, .folder-toggle:focus-visible { background: var(--hover); color: var(--text); }
.folder-toggle svg { flex: none; }
.folder-header .row-btn { opacity: 1; pointer-events: auto; }
.session.filed { margin-left: var(--space-md); }
.rename {
  flex: 1;
  min-width: 0;
  height: 24px;
  margin: 0 -6px;
  padding: 0 var(--space-xs-sm);
  border: 1px solid var(--accent);
  border-radius: var(--radius-sm);
  outline: none;
  background: var(--bg);
  color: var(--text);
  font: inherit;
}
.sidebar-content { display: contents; }
/* In a short window the optional sections scroll with the sessions instead of squeezing them. */
@media (max-height: 520px) {
  .sidebar-content {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }
  .sidebar-content .list { flex: none; overflow: visible; }
  .rail-tray :deep(section > .rows) { max-height: none; overflow: visible; }
}
.list {
  flex: 0 1 auto;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
/* More sessions below fade out instead of being cut mid-row. The strip is also the list's end
   space, so at the end of the list it covers nothing. */
.list::after {
  content: "";
  position: sticky;
  bottom: 0;
  flex: none;
  height: 14px;
  background: linear-gradient(transparent, var(--sidebar));
  pointer-events: none;
}
.empty {
  margin: var(--space-xs) var(--space-sm-md);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.session {
  position: relative;
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  flex: none;
  min-height: 34px;
  padding: var(--space-xs-sm) var(--space-sm-md);
  border-radius: var(--radius-md);
  font-size: var(--text-ui);
  color: var(--text-muted);
  cursor: default;
  transition:
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease);
}
.session:not(.editing) { user-select: none; }
.list .session:not(.editing) { gap: var(--space-xs-sm); padding-right: var(--space-xs); }
.collab-session:disabled { opacity: var(--disabled); }
/* A dot marks a chat at work; only a chat with more to say (it needs you, it failed, a draft)
   gets a second line. */
.list .session > .activity { margin-inline: var(--space-xs) var(--space-xs-sm); }
.chat-ico { flex: none; color: var(--text-faint); }
.session .name { font-size: inherit; gap: 3px; color: inherit; }
.session:hover .chat-ico { color: var(--text-muted); }
.session.selected .chat-ico { color: var(--text); }
.session .name {
  display: flex;
  flex: 1;
  flex-direction: column;
  min-width: 0;
}
/* One line each; the row's tooltip has the whole name. */
.chat-title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  line-height: 1.35;
}
.session .doing {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.session .doing:empty { display: none; }
.session.waiting .doing {
  color: var(--warning);
}
.session:where(:not(:disabled)):hover,
.session:focus-within {
  background: var(--hover);
  color: var(--text);
}
.session:focus-visible {
  outline-offset: -2px;
}
.session.selected {
  background: var(--active);
  color: var(--text-strong);
}
.session.selected:not(.picked, :disabled):is(:hover, :focus-within) {
  background: color-mix(in srgb, var(--active) 90%, var(--text) 6%);
}
.session.selected .chat-title { font-weight: 550; }
.session.selected:not(.picked, .opening)::before {
  content: '';
  position: absolute;
  inset-inline-start: 0;
  top: 24%;
  height: 52%;
  width: 3px;
  border-radius: 2px;
  background: var(--text-muted);
}
@keyframes select-row {
  from { opacity: 0; transform: scaleY(0.3); }
}
/* Keep the visible session selected while showing which one is still opening. */
.session.opening {
  box-shadow: inset 2px 0 0 var(--accent);
  animation: pulse 1.2s ease-in-out infinite;
}
@media (prefers-reduced-motion: reduce) {
  .session.opening { animation: none; }
}
.session.picked, .folder-header.picked {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--text);
  box-shadow: inset 2px 0 0 var(--accent);
}
.folder-header.picked { border-radius: var(--radius-sm); }
.picking {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  margin: var(--space-xs-sm) 0 0;
  padding: var(--space-xs-sm) var(--space-xs-sm) var(--space-xs-sm) var(--space-sm-md);
  border-radius: var(--radius-md);
  background: var(--surface);
  font-size: var(--text-xs);
  color: var(--text-muted);
}
.picking span {
  flex: 1;
}
.pick-action {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  height: 22px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  color: var(--text-muted);
}
.pick-action:hover {
  background: var(--hover);
  color: var(--text);
}
.pick-action.danger {
  color: var(--danger);
}
.pick-action.danger:hover {
  background: color-mix(in srgb, var(--danger) 12%, transparent);
  color: var(--danger);
}
/* Push the bottom sections to the foot when the chat list leaves room. */
.rail-spacer { flex: 1 1 0; min-height: 8px; }
.collab-row, .routines-row {
  flex: none;
  min-height: 36px;
  margin-bottom: var(--space-xxs);
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  background: transparent;
}
.collab-row { padding-inline-end: var(--space-xs); container-type: inline-size; }
@container (max-width: 205px) {
  .collab-session .chat-ico { display: none; }
  .session.collab-session { padding-inline-end: 0; }
}
.collab-row:is(:hover, :focus-within) { background: var(--hover); }
.routine-count {
  flex: none;
  min-width: 22px;
  padding: 0 6px;
  border-radius: var(--radius-lg);
  background: var(--hover);
  font: 600 var(--text-xs)/20px var(--font-label);
  font-variant-numeric: tabular-nums;
  text-align: center;
}
.routine-count.on { color: var(--text); background: var(--active); }
.routines-row {
  display: flex; align-items: center; gap: var(--space-sm-md); width: 100%;
  padding: 7px var(--space-sm-md);
  font-size: var(--text-ui); color: var(--text-muted); text-align: left; user-select: none; cursor: default;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.routines-row .name { display: flex; flex: 1; flex-direction: column; min-width: 0; color: inherit; }
.routines-row:hover:not(:disabled), .routines-row:focus-visible { background: var(--hover); color: var(--text); border-color: var(--border-strong); }
.routines-row:hover:not(:disabled) .chat-ico { color: var(--text-muted); }
.routines-row:focus-visible { outline-offset: -2px; }
.routines-row:disabled { opacity: var(--disabled); }
.collab-switch { flex: none; }
.collab-switch[aria-expanded="true"] { background: var(--hover); color: var(--text); }
.collab-session {
  flex: 1;
  min-width: 0;
  text-align: left;
  min-height: 36px;
  background: transparent;
  color: var(--text);
}
.collab-session.busy { height: auto; min-height: 50px; padding-block: 7px; }
.collab-session.busy .doing { flex-wrap: wrap; gap: 2px 8px; color: var(--text-muted); font-weight: 500; }
.collab-session.busy.waiting .doing { color: var(--warning); }
.collab-session.busy .doing > span { white-space: nowrap; }
.rail-tray {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: var(--space-xs);
  min-height: 0;
  padding: var(--space-sm) 0;
  border-top: 1px solid var(--border);
}
.jump-hint {
  flex: none;
  margin-left: auto;
  padding: 0 5px;
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-xs);
  font: 500 var(--text-xs)/16px var(--font-mono);
  color: var(--text-muted);
  background: var(--raised);
  animation: hint-in var(--dur-fast) var(--ease);
}
@keyframes hint-in {
  from { opacity: 0; transform: scale(0.9); }
}
.activity {
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
}
.activity.running {
  background: var(--success);
  animation: pulse 1.2s ease-in-out infinite;
}
.activity.waiting {
  background: var(--warning);
}
.row-btn {
  flex: none;
  display: grid;
  place-items: center;
  width: 26px;
  height: 26px;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  opacity: 0;
  pointer-events: none;
  transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.session:is(:hover, :focus-within) .row-btn {
  opacity: 1;
  pointer-events: auto;
}
/* Out of the flow until shown, so titles get the whole row; still in tab order. */
@media (hover: hover) {
  .session:not(:hover, :focus-within) .row-btn { position: absolute; inset-inline-end: var(--space-xs); }
}
@media (hover: none) {
  .session .row-btn { opacity: 1; pointer-events: auto; }
}
.row-btn:hover {
  background: var(--hover);
  color: var(--text);
}
.project {
  position: relative;
  display: flex;
  flex-direction: column;
  flex: none;
  gap: var(--space-xs-sm);
}
.project-btn {
  display: flex;
  align-items: center;
  gap: 9px;
  width: 100%;
  padding: var(--space-sm-md);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-md);
  background: var(--surface);
  text-align: left;
  color: var(--text-muted);
  transition: background var(--dur-fast) var(--ease);
}
.project-btn:is(:hover, [aria-expanded="true"]) {
  background: var(--hover);
}
.project-chevron {
  flex: none;
  transition: transform var(--dur-base) var(--ease);
}
.project-btn[aria-expanded="true"] .project-chevron {
  transform: rotate(180deg);
}
.project-btn .name { font-size: var(--text-lg); font-weight: 650; color: var(--text-strong); }
.menu-version {
  padding: var(--space-xs) var(--space-sm);
  color: var(--text-faint);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
}
.project-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  line-height: 1.3;
}
/* The engine's state can be a short sentence ("Engine could not start"): wrap it, don't cut it. */
.project-text .state {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  line-clamp: 2;
  white-space: normal;
}
.name {
  font-size: var(--text-ui);
  font-weight: 500;
  color: var(--text);
}
.state {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  font-size: var(--text-xs);
  --tone: var(--text-faint);
}
.state i {
  width: 6px;
  height: 6px;
  flex: none;
  border-radius: 50%;
  background: var(--tone);
}
.state.success {
  --tone: var(--success);
}
.state.warning {
  --tone: var(--warning);
}
.state.warning i {
  animation: pulse 1.4s ease-in-out infinite;
}
.state.danger {
  --tone: var(--danger);
  color: var(--danger);
}
.state.violet {
  --tone: var(--violet);
}
.retry {
  width: 100%;
}
.fail-text {
  margin: 0;
  padding: 0 var(--space-xs);
  max-height: 6.5em;
  overflow-y: auto;
  font-size: var(--text-xs);
  color: var(--danger);
  overflow-wrap: anywhere;
  user-select: text;
  -webkit-user-select: text;
}
.menu {
  position: absolute;
  left: 0;
  right: 0;
  top: calc(100% + var(--pop-gap));
  z-index: var(--z-popover);
  padding: var(--space-xs-sm);
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
}
.menu-head {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  padding: 2px 3px 6px 8px;
}
.menu-path {
  flex: 1;
  min-width: 0;
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.head-btn {
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
}
.head-btn:hover {
  background: var(--hover);
  color: var(--text);
}
.menu-label {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: var(--space-xs-sm) var(--space-sm) var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.menu-label .clear {
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.menu-label .clear:hover {
  background: var(--hover);
  color: var(--text);
}
.menu-divider {
  height: 1px;
  margin: var(--space-xs) var(--space-xs-sm);
  background: var(--border);
}
.menu-row {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  width: 100%;
  height: 32px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  text-align: left;
  font-size: var(--text-base);
  color: var(--text-muted);
}
.menu-row:hover {
  background: var(--hover);
  color: var(--text);
}
.menu-item {
  position: relative;
}
.menu-item .menu-row {
  padding-right: var(--space-xxl);
}
.forget {
  position: absolute;
  top: 50%;
  right: 5px;
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  opacity: 0;
  transform: translateY(-50%);
  transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.menu-item:hover .forget,
.forget:focus-visible {
  opacity: 1;
}
.forget:hover {
  background: color-mix(in srgb, var(--danger) 14%, transparent);
  color: var(--danger);
}
.pop-enter-active,
.pop-leave-active {
  transition:
    opacity var(--dur-base) var(--ease),
    transform var(--dur-base) var(--ease);
}
.pop-leave-active { pointer-events: none; transition-duration: var(--dur-fast); }
.menu { transform-origin: top left; }
.pop-enter-from,
.pop-leave-to {
  opacity: 0;
  transform: translateY(4px) scale(0.985);
}
.hit { display: grid; gap: var(--space-xs); width: 100%; padding: var(--space-sm); text-align: left; border-radius: var(--radius-sm); }
.hit:hover { background: var(--hover); }
.hit span { color: var(--text-faint); overflow-wrap: anywhere; }
.search-all {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  width: 100%;
  margin-top: var(--space-xs-sm);
  padding: 7px 10px;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  font-size: var(--text-sm);
  text-align: left;
}
.search-all:hover { background: var(--hover); color: var(--text); }
</style>
