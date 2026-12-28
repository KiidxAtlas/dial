<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import type { Session, TranscriptHit } from "../types";
import { engine, hiddenSessions } from "../bridge";
import { changeMainCompanionChat, openCollabChat, startFreshCollab } from "../commands";
import { shortcutLabel } from "../keysGuard";
import { useTranscriptSearch } from "../transcriptSearch";
import { hasQueuedFollowUp } from "../queue";
import { hasDraft } from '../drafts';
import RecentlyDeleted from "./RecentlyDeleted.vue";
import { ui } from "../ui";
import { dismissSidebarDrawer, sidebarWidth, toggleSidebar } from "../workspace";
import { sidebarSections } from "../sidebarSections";
import { clickKind } from "../picking";
import {
  activeRoutineCount, activityFilter, useEmptyChatCleanup, historyFilter, historyLimit, historySize,
  isRoutineChat, listRoutines, useSessionRename, goToSession, visibleHistory, sessionNote, sessionStatus, startRename,
} from "../sessionActions";
import { dismissType, isTypeSession } from "../savedTypes";
import Icon from "./Icon.vue";
import SidebarTypes from "./types/SidebarTypes.vue";
import SidebarIdentities from "./identities/SidebarIdentities.vue";
import CompanionChatControls from "../features/companion/CompanionChatControls.vue";
import { chatName, type SidebarView } from '../sidebarView';
import { motionReduced } from '../autoplay';
import ChatPreview from './ChatPreview.vue';
import SidebarProject from "./SidebarProject.vue";
import SidebarResize from "./SidebarResize.vue";
import SidebarSearch from "./SidebarSearch.vue";
import { useSidebarDrag } from "./useSidebarDrag";
import { useSidebarSelection } from "./useSidebarSelection";

const props = defineProps<{ snap: SidebarView }>();
/** The marker travels from the chat being left to the one being opened. Rows keep their own marker,
 * so nothing here affects layout; long jumps and reduced motion simply switch. */
const showingChat = computed(() => !ui.settingsOpen && !ui.typeOpen);
const selectedChat = computed(() => showingChat.value ? props.snap.sessions.find(s => s.selected)?.id : null);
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
const collabSelected = computed(() => showingChat.value && !!props.snap.collabSessionId && props.snap.sessionId === props.snap.collabSessionId);
function openCollabRow() {
  const id = props.snap.collabSessionId;
  if (id && props.snap.sessionId === id) void goToSession({ id });
  else void openCollabChat(props.snap.workspace.root);
}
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
const projectMenu = ref<InstanceType<typeof SidebarProject> | null>(null);
function toggleSettings(page?: "updates") {
  projectMenu.value?.close();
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
const mac = navigator.platform.toLowerCase().includes("mac");
const mod = mac ? "⌘" : "Ctrl+";

const viewingActivity = computed(() => activityFilter(historyFilter.value));
const openTray = ref<'identities' | 'types' | null>(null);
/** A section hidden in settings cannot stay open. */
const tray = computed(() => openTray.value && sidebarSections[openTray.value] ? openTray.value : null);
function toggleTray(name: 'identities' | 'types') {
  openTray.value = tray.value === name ? null : name;
}
// The list is newest first, so age groups run together without headings.
const quietGroups = new Set(["Recents", "New chat", "Today", "Yesterday", "This week", "Older"]);

const {
  groups, sessions, pickedFolders, pickedSessions, folderKey, foldersForcedOpen,
  pick, pickFolder, pickOnClick, rowContextMenu, onKey, removePicked,
  newSession, newChatFolder, sidebarActions, folderActions, menuFor,
} = useSidebarSelection(() => props.snap, page, query, live, mac);
const {
  dragGhost, dropTarget, startDrag, startChatDrag, trackDrag, finishDrag, clearDrag, stopDragClick, resetDragClick,
} = useSidebarDrag(project, sessions, pickedSessions);
/** ⌘1–9 numbers for the first nine rows, shown while ⌘ is held. */
const jumpNumber = computed(() => new Map(sessions.value.slice(0, 9).map((s, i) => [s.id, i + 1])));
// Collapsed folders can contain all the work, even when no idle chat is visible.
const activityHelps = computed(() => page.value.scattered &&
  (page.value.active > sessions.value.length || sessions.value.some(s => !s.running && !s.waiting) ||
    page.value.waiting > 0));
const unfile = computed(() => {
  const item = dragGhost.value?.item;
  if (item?.kind !== 'chat' || !item.canUnfile) return null;
  return dropTarget.value?.side === 'unfile' ? 'over' : 'available';
});
const search = ref<InstanceType<typeof SidebarSearch> | null>(null);
function startPress() {
  resetDragClick();
  search.value?.startPress();
}

const preview = ref<InstanceType<typeof ChatPreview> | null>(null);

// Editing a session's name in its row.
const { renameDraft, finishRename } = useSessionRename('sidebar', id => rows.value.find(s => s.id === id));
const renameInput = ref<HTMLInputElement[]>([]);
watch(() => ui.renaming, async edit => {
  if (edit?.place !== 'sidebar') return;
  await nextTick();
  const input = renameInput.value[0];
  input?.focus();
  input?.select();
});
function submitRename(event: KeyboardEvent, id: string) {
  if (event.isComposing) return;
  event.preventDefault();
  finishRename(id);
}
const renamingHere = (id: string) => ui.renaming?.id === id && ui.renaming.place === "sidebar";
const queuedFollowUp = (s: Session) => s.activity !== 'queued' && hasQueuedFollowUp(props.snap.workspace.root, s.id);
const width = computed(sidebarWidth);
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

    <SidebarProject ref="projectMenu" :snap="snap" @updates="toggleSettings('updates')" />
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
          :aria-current="collabSelected ? 'true' : undefined" :disabled="!live"
          :aria-label="[title, collabActivity.label].filter(Boolean).join(', ')" :title="`${title} · right-click to manage`"
          @click="openCollabRow" @contextmenu.prevent.stop="manage($event)">
          <Icon name="chat" :size="17" class="chat-ico" />
          <span class="name">
            <span class="chat-title truncate">{{ title }}</span>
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
      <span class="name"><span class="chat-title truncate">Routines</span></span>
      <span v-if="activeRoutines" class="routine-count on"
        :aria-label="`${activeRoutines} active ${activeRoutines === 1 ? 'routine' : 'routines'}`">{{ activeRoutines }}</span>
    </button>

    <SidebarSearch ref="search" :mod="mod" :query="query" :page="page" :activity-helps="activityHelps" :unfile="unfile"
      :live="live" @find-messages="findMessages" @new-chat-folder="newChatFolder" @new-chat="newSession" />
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
      <div v-for="group in groups" :key="group.folder ? folderKey(group.folder) : group.name"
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
            selected: s.selected && showingChat,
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
          :aria-current="s.selected && showingChat ? 'true' : undefined"
          :aria-busy="openingId === s.id || undefined"
          :aria-label="renamingHere(s.id) ? undefined : [s.title || chatName('', s.empty), sessionStatus(s, snap), draft(s) && 'Draft', queuedFollowUp(s) && 'Queued'].filter(Boolean).join(', ')"
          @pointerenter="!renamingHere(s.id) && preview?.over($event, s, sessionStatus(s, snap))"
          @pointerleave="preview?.hide()"
          @pointerdown="preview?.hide(); !renamingHere(s.id) && startChatDrag($event, s)"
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
            @keydown.enter="submitRename($event, s.id)"
            @keydown.esc.prevent.stop="ui.renaming = null"
            @blur="finishRename(s.id)"
          />
          <template v-else>
            <span class="name">
              <span class="chat-title truncate">{{ !query && s.empty && draft(s) && (!s.title || s.title === 'Untitled session') ? 'Unsent draft' : (query && s.title) || chatName(s.title, s.empty) }}</span>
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
    <SidebarResize />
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
  transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease);
}
.sidebar:hover .collapse, .collapse:focus-visible { opacity: 1; }
.collapse:hover, .settings-btn:hover, .project :deep(.update-btn:hover), .row-btn:hover,
.pick-action:hover, .search-all:hover, .foot-btn:hover, .foot-btn[aria-expanded="true"] {
  background: var(--hover);
  color: var(--text);
}
.settings-btn, .project :deep(.update-btn) {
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
.project :deep(.update-btn) { color: var(--accent); }
.settings-btn.on { background: var(--active); color: var(--text); }
.message-jump { color: var(--accent); min-height: 24px; }
.message-jump:hover { text-decoration: underline; }
/* Date groups and folders inside Chats: quieter than the section names. */
.label {
  padding: 0 var(--space-sm-md) var(--space-xxs);
  font: var(--text-xs) / 1.4 var(--font-label);
  color: var(--text-faint);
}
.sidebar-content :deep(.rail-head) { color: var(--text-faint); }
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
.list .label { padding-top: var(--space-xs); }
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
.drop-folder::after, .drop-before::after, .drop-after::after {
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
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.session:not(.editing) { user-select: none; }
.list .session:not(.editing) { gap: var(--space-xs-sm); padding-right: var(--space-xs); }
.collab-session:disabled { opacity: var(--disabled); }
/* A dot marks a chat at work; only a chat with more to say (it needs you, it failed, a draft)
   gets a second line. */
.list .session > .activity { margin-inline: var(--space-xs) var(--space-xs-sm); }
.chat-ico { flex: none; color: var(--text-faint); }
.session .name { gap: 3px; }
.session:hover .chat-ico { color: var(--text-muted); }
.session.selected .chat-ico { color: var(--text); }
.name {
  display: flex;
  flex: 1;
  flex-direction: column;
  min-width: 0;
  font-weight: 500;
  color: inherit;
}
/* One line each; the row's tooltip has the whole name. */
.chat-title { line-height: 1.35; }
.session .doing {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.session .doing:empty { display: none; }
.session.waiting .doing { color: var(--warning); }
.session:where(:not(:disabled)):hover,
.session:focus-within {
  background: var(--hover);
  color: var(--text);
}
.session:focus-visible { outline-offset: -2px; }
.session.selected { background: var(--active); color: var(--text-strong); }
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
.picking span { flex: 1; }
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
.pick-action.danger { color: var(--danger); }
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
.activity, .sidebar-content :deep(.chat-activity .activity) {
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
}
.activity.running {
  background: var(--success);
  animation: pulse 1.2s ease-in-out infinite;
}
.activity.waiting, .sidebar-content :deep(.chat-activity .activity.waiting) {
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
.session:is(:hover, :focus-within) .row-btn { opacity: 1; pointer-events: auto; }
/* Out of the flow until shown, so titles get the whole row; still in tab order. */
@media (hover: hover) {
  .session:not(:hover, :focus-within) .row-btn { position: absolute; inset-inline-end: var(--space-xs); }
}
@media (hover: none) {
  .session .row-btn { opacity: 1; pointer-events: auto; }
}
.pop-enter-active, .project :deep(.menu.pop-enter-active),
.pop-leave-active, .project :deep(.menu.pop-leave-active) {
  transition:
    opacity var(--dur-base) var(--ease),
    transform var(--dur-base) var(--ease);
}
.pop-leave-active, .project :deep(.menu.pop-leave-active) { pointer-events: none; transition-duration: var(--dur-fast); }
.pop-enter-from, .project :deep(.menu.pop-enter-from),
.pop-leave-to, .project :deep(.menu.pop-leave-to) {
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
</style>
