<script setup lang="ts">
import { computed, defineAsyncComponent, h, nextTick, reactive, ref, watch, watchEffect } from "vue";
import type { OpenSnapshot } from "../types";
import { openMenu, ui, type DockPanel, type InspectorTab } from "../ui";
import { inspectorLimit, inspectorWidth, MIN_WIDTH, setInspectorWidth, showPanel, workspace } from "../workspace";
import { boardPrefs } from "../panelPreferences";
import { useDocumentVisible } from "../documentVisible";
import Icon from "./Icon.vue";
import ActivityWatch from './ActivityWatch.vue';
import InspectorActivity from "./InspectorActivity.vue";
import InspectorChanges from "./InspectorChanges.vue";
import InspectorPlan from "./InspectorPlan.vue";
import InspectorResearch from "./InspectorResearch.vue";

// Each panel (and the terminal emulator, editor and browser code behind it) loads on first visit.
const BrowserPane = defineAsyncComponent(() => import("./workspace/BrowserPane.vue"));
const FilesPane = defineAsyncComponent(() => import("./workspace/FilesPane.vue"));
const TerminalPane = defineAsyncComponent(() => import("./workspace/TerminalPane.vue"));
const BoardsPane = defineAsyncComponent(() => import("./workspace/BoardsPane.vue"));
const AppPane = defineAsyncComponent(() => import("./workspace/AppPane.vue"));

const props = defineProps<{ snap: OpenSnapshot; open: boolean }>();

const pinned = [
  { id: "plan", label: "Plan", icon: "list" },
  { id: "changes", label: "Changes", icon: "diff" },
] as const;
/** Workspace tools: one click each, shown as icons beside the two main tabs. */
const toolTabs = [
  { id: "files", label: "Files", icon: "files" },
  { id: "terminal", label: "Terminal", icon: "terminal" },
  { id: "browser", label: "Browser", icon: "globe" },
  { id: "research", label: "Research", icon: "book" },
] as const;
const workers = { id: "workers", label: "Workers", icon: "workers" } as const;
const peers = { id: "peers", label: "Peers", icon: "chat" } as const;
const dockTabs = [
  { id: "files", label: "Files", icon: "files" },
  { id: "terminal", label: "Terminal", icon: "terminal" },
  { id: "browser", label: "Browser", icon: "globe" },
  workers,
] as const;
const blockTabs = [...dockTabs, peers];
/** Less used panels, in the overflow menu. */
const auxiliary = [
  { id: "work", label: "Work", icon: "activity" },
  peers,
  { id: "app", label: "App", icon: "monitor" },
  { id: "boards", label: "Boards", icon: "chip" },
] as const;
/** What Dial is doing in this chat: its tool calls and background jobs, or its workers. */
const workViews = [
  { id: "activity", label: "Activity" },
  workers,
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
watchEffect(() => {
  if (!props.open) return;
  visited.add(ui.inspectorTab);
  if (ui.dockedPanel) visited.add(ui.dockedPanel);
});
const visiblePanel = (tab: InspectorTab) => ui.inspectorTab === tab || ui.dockedPanel === tab;
const shown = (tab: InspectorTab) => props.open && !ui.settingsOpen && visiblePanel(tab);
const liveRoster = computed(() => props.snap.connection.state === 'live' && props.snap.sessionId);
const documentVisible = useDocumentVisible();
// Key each pane once. Put the dock last in DOM order so keyboard navigation follows the stack.
const blocks = computed(() => blockTabs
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
const dockable = computed(() => dockTabs.find(tab => tab.id === ui.inspectorTab));

const width = computed(inspectorWidth);
const expanded = computed(() => shown("changes") && !!ui.diffPath && ui.diffExpanded);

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
    <div v-if="!expanded" class="resize" role="separator" tabindex="0"
      aria-orientation="vertical" aria-label="Resize the panel"
      :aria-valuenow="width" :aria-valuemin="MIN_WIDTH" :aria-valuemax="inspectorLimit()"
      title="Drag or use the arrow keys to resize" @pointerdown="startResize" @keydown="resizeByKey"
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

    <!-- Keep drafts, activity pagination and inspection requests alive across panel switches. -->
    <InspectorChanges :snap="snap" :active="shown('changes')" :visible="documentVisible && shown('changes')" :expanded="expanded" />
    <InspectorPlan v-if="ui.inspectorTab === 'plan'" :snap="snap" />
    <InspectorActivity :snap="snap" :active="shown('activity')" />
    <InspectorResearch :snap="snap" :active="shown('research')" />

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

<style scoped src="./inspectorBody.css"></style>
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
.inspector.wide-review { width: min(68%, calc(100% - 320px)); }
:global(body.resizing) .inspector { transition: none; }
:global(body.resizing) { cursor: col-resize; user-select: none; }
.resize {
  position: absolute;
  inset: 0 auto 0 -3px;
  width: 6px;
  cursor: col-resize;
  z-index: 2;
}
.resize:hover { background: var(--border-strong); }
.resize:focus-visible { outline: none; background: var(--accent); }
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
.drag { height: 8px; flex: none; }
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
.tabs button:hover { color: var(--text); }
.tabs button.active { background: var(--active); color: var(--text); }
.tabs .grow { flex: 1; }
.tabs button.tool { min-width: 30px; justify-content: center; padding: 0 7px; }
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
@container (width < 360px) {
  .tabs:has(.tool.active .more-icon) button.tool { min-width: 26px; padding: 0 var(--space-xs); }
}
@container (min-width: 360px) {
  .tabs .tool.active .name,
  .tabs .tool.active .more-icon { display: inline; }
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
.badge { font-size: var(--text-xs); color: var(--text-muted); }
</style>
