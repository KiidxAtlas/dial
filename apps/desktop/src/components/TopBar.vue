<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import type { OpenSnapshot } from '../types';
import { layoutName, layouts, switchLayout } from "../workspaceLayout";
import { openMenu, ui, type MenuItem } from "../ui";
import { useSessionRename, openSession, sessionItems } from "../sessionActions";
import { changeMainCompanionChat, conversationFindOpen } from "../commands";
import { closeType, types } from "../savedTypes";
import { activeIdentitySummary, openIdentityEditor } from "../identities";
import { showPanel, showSidebar, sidebarShown, workspace } from "../workspace";
import Icon from "./Icon.vue";
import { chatName } from "../sidebarView";
import { shortcutLabel } from '../keysGuard';
import GoalPill from "./GoalPill.vue";
import { CompanionSwitch } from "../features/companion";
import CompanionChatControls from '../features/companion/CompanionChatControls.vue';

const props = defineProps<{ snap: OpenSnapshot; reading?: boolean }>();
const shortcut = (keys: string) => shortcutLabel(keys, props.snap.platform === 'macos');

/** The session on screen, once it has a row in the list (a fresh one gets it with its first prompt). */
const session = computed(() => openSession(props.snap));
/** The type open in place of the transcript, if any. */
const type = computed(() => (ui.typeOpen ? types.list.find((t) => t.id === ui.typeOpen) ?? null : null));
const editing = computed(() => !!session.value && ui.renaming?.id === session.value.id && ui.renaming.place === "title");
/** The turn is paused on the user: an approval or a question is waiting. */
const needsYou = computed(() => props.snap.approvals.length > 0 || !!props.snap.question);
const planDone = computed(() => props.snap.plan.filter((t) => t.status === "completed").length);
/** The session's Identity, kept in sight on the bar while it is on. */
const identity = computed(() => activeIdentitySummary(props.snap.workspace.root, props.snap.sessionId));

const companion = computed(() => props.snap.collabSessionId && props.snap.sessionId === props.snap.collabSessionId
  ? props.snap.collabChats : null);

const { renameDraft, finishRename } = useSessionRename('title', () => session.value);
const input = ref<HTMLInputElement | null>(null);
watch(editing, async (now) => {
  if (!now) return;
  await nextTick();
  input.value?.focus();
  input.value?.select();
});

function onKey(event: KeyboardEvent) {
  const s = session.value;
  if (!s) return;
  if (event.key === "Enter" && !event.isComposing) {
    event.preventDefault();
    finishRename(s.id);
  } else if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    ui.renaming = null;
  }
}

const currentLayout = computed(() => layoutName(ui));
const previousLayout = ref<ReturnType<typeof switchLayout>>();
const viewButton = ref<HTMLButtonElement>();
const companionSwitch = ref<InstanceType<typeof CompanionSwitch>>();
function layoutItems() {
  const previous = previousLayout.value;
  const hints = { Chat: "Sidebar", Development: "Tools", Focus: "No panels" };
  const items: MenuItem[] = Object.values(layouts).map(panels => {
    const name = layoutName(panels);
    return {
      label: name,
      hint: hints[name],
      checked: currentLayout.value === name,
      icon: currentLayout.value === name ? "check" : undefined,
      run: () => {
        if (currentLayout.value !== name || ui.inspectorParked) previousLayout.value = switchLayout(ui, panels);
      },
    };
  });
  if (previous && (previous.sidebarOpen !== ui.sidebarOpen || previous.inspectorOpen !== ui.inspectorOpen)) {
    items.push({ divider: true }, {
      label: "Restore previous layout", hint: layoutName(previous),
      run: () => { previousLayout.value = switchLayout(ui, previous); },
    });
  }
  return items;
}
/** View actions share one button; the side panel keeps its own. */
function viewMenu(event: MouseEvent) {
  const items: MenuItem[] = [];
  if (props.snap.entries.length && (!type.value || ui.typeMode === 'chat')) {
    items.push({ label: 'Find in chat', icon: 'search', hint: props.snap.platform === 'macos' ? '⌘F' : 'Ctrl+F',
      run: () => { conversationFindOpen.value = true; } });
  }
  if (companionSwitch.value?.enabled === false) {
    items.push({ label: 'Show Companion', icon: 'chat', run: () => companionSwitch.value?.toggle() });
  }
  items.push({ label: `Layout: ${currentLayout.value}`, icon: 'panelLeft', submenu: layoutItems() });
  openMenu(event, items, viewButton.value);
}

function more(event: MouseEvent) {
  if (session.value) openMenu(event, sessionItems(props.snap, session.value, "title"), event.currentTarget as HTMLElement);
}
</script>

<template>
  <header class="topbar" data-tauri-drag-region>
    <button
      v-if="!sidebarShown()"
      class="icon-btn show-sidebar"
      :title="`Show sidebar (${shortcut('⌘B')})`"
      aria-label="Show sidebar"
      @click="showSidebar()"
    >
      <Icon name="panelLeft" :size="16" />
    </button>
    <h1 v-if="type" class="truncate type-name" data-tauri-drag-region><span class="type-icon">{{ type.icon }}</span>{{ type.name }}</h1>
    <CompanionChatControls
      v-else-if="companion"
      :key="snap.workspace.root"
      :chats="companion"
      :change="change => changeMainCompanionChat(snap.workspace.root, change)"
      :opening="snap.historyLoading"
    />
    <input
      v-else-if="editing && session"
      ref="input"
      class="rename"
      v-model="renameDraft"
      spellcheck="false"
      aria-label="Chat name"
      @keydown="onKey"
      @blur="finishRename(session.id)"
    />
    <button v-else-if="session" class="title" title="Rename, pin, export and more" @click="more">
      <Icon class="title-icon" name="chat" :size="15" />
      <span :key="session.id" class="truncate session-name" :title="snap.title">{{ chatName(snap.title, session.empty) }}</span>
      <Icon name="chevronDown" :size="13" />
    </button>
    <h1 v-else class="truncate" data-tauri-drag-region :title="snap.title">{{ chatName(snap.title, true) }}</h1>
    <span v-if="snap.connection.state === 'preview'" class="pill preview" data-tauri-drag-region>Preview</span>
    <span
      v-if="snap.turnRunning && (needsYou || reading || (type && ui.typeMode !== 'chat'))"
      class="pill working"
      :class="{ waiting: needsYou }"
      role="status"
      :title="needsYou ? 'Dial is waiting for your answer' : 'Dial is working'"
      data-tauri-drag-region
    ><span class="live-dot" /><span class="pill-label">{{ needsYou ? "Needs you" : "Running" }}</span></span>
    <!-- Plan progress stays in sight with the side panel closed; a click opens the plan. -->
    <button
      v-if="snap.turnRunning && snap.plan.some(t => !['completed', 'cancelled', 'abandoned'].includes(t.status)) && !(ui.inspectorOpen && ui.inspectorTab === 'plan')"
      class="plan-chip"
      :title="`Plan: ${planDone} of ${snap.plan.length} done. Show the plan`"
      @click="showPanel('plan')"
    >
      <Icon name="list" :size="12" /> {{ planDone }}/{{ snap.plan.length }}
    </button>
    <GoalPill v-if="!type || ui.typeMode === 'chat'" :snap="snap" />
    <div v-if="type" class="switch" role="tablist" aria-label="Type or its chat">
      <button role="tab" :aria-selected="ui.typeMode === 'type'" :class="{ on: ui.typeMode === 'type' }" @click="ui.typeMode = 'type'">
        <span class="switch-icon">{{ type.icon }}</span><span class="truncate">{{ type.name }}</span>
      </button>
      <button role="tab" :aria-selected="ui.typeMode === 'chat'" :class="{ on: ui.typeMode === 'chat' }" @click="ui.typeMode = 'chat'">
        <Icon name="chat" :size="13" /> Chat
      </button>
    </div>
    <div class="spacer" data-tauri-drag-region />
    <!-- The session's Identity sits at the right end of the bar, like a badge on the page. -->
    <button
      v-if="identity && (!type || ui.typeMode === 'chat')"
      class="identity-chip"
      :style="{ '--id-accent': identity.accent || 'var(--accent)' }"
      :title="`${identity.name} is on for this chat. Edit it`"
      :aria-label="companion ? `Customize Companion Identity: ${identity.name}` : `Edit Identity: ${identity.name}`"
      @click="openIdentityEditor(identity.id)"
    >
      <span class="glyph">{{ identity.icon || "✦" }}</span><span class="truncate">{{ identity.name }}</span>
      <Icon v-if="companion" name="pencil" :size="12" />
    </button>
    <CompanionSwitch ref="companionSwitch" :root="snap.workspace.root" />
    <button
      ref="viewButton"
      type="button"
      class="icon-btn"
      aria-haspopup="menu"
      :aria-expanded="!!ui.menu && ui.menu.anchor === viewButton"
      aria-label="View options"
      title="Find, layout and Companion"
      @click="viewMenu"
    >
      <Icon name="more" :size="16" />
    </button>
    <button
      class="icon-btn"
      :class="{ on: ui.inspectorOpen, 'agent-used': workspace.agentBrowserUnseen }"
      :title="workspace.agentBrowserUnseen ? 'Dial used the browser: open it in the panel' : `${ui.inspectorOpen ? 'Hide' : 'Show'} plan and changes (${shortcut('⌥⌘I')})`"
      :aria-label="workspace.agentBrowserUnseen ? 'Plan and changes, Dial used the browser' : 'Plan and changes'"
      :aria-pressed="ui.inspectorOpen"
      @click="ui.inspectorOpen = !ui.inspectorOpen"
    >
      <Icon name="sidebar" :size="16" />
    </button>
    <button v-if="type" class="icon-btn" title="Close the type" aria-label="Close the type" @click="closeType()">
      <Icon name="cross" :size="15" />
    </button>
  </header>
</template>

<style scoped>
.topbar {
  position: relative;
  height: var(--topbar);
  flex: none;
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  padding: 0 var(--space-sm-md) 0 var(--space-md-lg);
  background: color-mix(in srgb, var(--bg) 84%, transparent);
  -webkit-backdrop-filter: blur(16px);
  backdrop-filter: blur(16px);
  container: topbar / inline-size;
}
/* In a narrow bar the title comes first, but "Needs you" keeps its words: the plan chip and the
 * Working label give way before it, and the title truncates before it shrinks. */
@container topbar (max-width: 640px) {
  .pill.preview { display: none; }
  .working:not(.waiting) { padding: 0 7px; }
  .working:not(.waiting) .pill-label {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
}
@container topbar (max-width: 300px) {
  /* Limit decoration rather than reducing the title to a single letter beside a decision. */
  .topbar .title { overflow: hidden; gap: var(--space-xxs); padding-inline: var(--space-xxs); }
  .working.waiting { padding-inline: var(--space-xs); }
  .working.waiting .live-dot { display: none; }
  .icon-btn { width: 26px; }
}
.working.waiting { flex: none; }
h1,
.title {
  min-width: 0;
  margin: 0;
  font: var(--text-sm) / 1.3 var(--font-label);
  color: var(--text-muted);
}
.title .title-icon { opacity: 1; color: var(--text-muted); }
h1 {
  padding: 0 var(--space-sm);
}
.title {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  height: 30px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  transition:
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease);
}
.title svg {
  color: var(--text-faint);
  opacity: 0.6;
  transition: opacity var(--dur-fast) var(--ease);
}
.title:hover {
  background: var(--hover);
  color: var(--text);
}
.title:hover svg {
  opacity: 1;
}
.plan-chip, .identity-chip, .working {
  transition: background-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease),
    box-shadow var(--dur-fast) var(--ease);
}
.rename {
  width: min(420px, 50%);
  height: 30px;
  padding: 0 var(--space-sm);
  border: 1px solid var(--accent);
  border-radius: var(--radius-sm);
  outline: none;
  background: var(--bg);
  color: var(--text);
  font: inherit;
  font-size: var(--text-md);
  font-weight: 500;
}
.spacer {
  flex: 1;
  align-self: stretch;
}
/* Status pills in the bar stand as tall as the chips beside them (24px; 20px elsewhere). */
.pill {
  height: 24px;
}
.plan-chip {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: var(--space-xs);
  height: 24px;
  margin-left: var(--space-xs-sm);
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  color: var(--text-muted);
  box-shadow: inset 0 0 0 1px var(--border);
}
.plan-chip:hover { background: var(--hover); color: var(--text); }
.identity-chip {
  display: inline-flex;
  flex: 0 1 auto;
  min-width: 0;
  max-width: 180px;
  align-items: center;
  gap: 5px;
  height: 24px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font: 700 var(--text-xs) / 1 var(--font-label);
  color: var(--text);
  background: color-mix(in srgb, var(--id-accent) 24%, transparent);
  animation: rise var(--dur-slow) var(--ease) both;
}
.identity-chip:hover { background: color-mix(in srgb, var(--id-accent) 26%, transparent); }
.identity-chip .glyph { flex: none; color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade)); }
/* Title-bar buttons match the 30px title; chips in the bar are 24px. The shared button look is
   `.icon-btn` in styles.css. */
.icon-btn {
  width: 30px;
  height: 30px;
}
/* Dial used the browser out of sight: the panel's button turns the theme's accent, with one
   soft pulse as it changes, until the Browser panel is opened. */
.icon-btn.agent-used {
  color: var(--accent);
  animation: agent-used 900ms var(--ease) 1;
}
.icon-btn.agent-used:hover { color: var(--accent-hover); }
@keyframes agent-used {
  0% { color: inherit; box-shadow: 0 0 0 0 color-mix(in srgb, var(--accent) 55%, transparent); }
  60% { box-shadow: 0 0 0 6px color-mix(in srgb, var(--accent) 0%, transparent); }
  100% { color: var(--accent); box-shadow: none; }
}
@media (prefers-reduced-motion: reduce) {
  .icon-btn.agent-used { animation: none; }
}
/* Status colours: neutral while working, amber when Dial needs you; red is kept for failures. */
.working {
  gap: var(--space-xs-sm);
  color: var(--text-muted);
  background: var(--hover);
  box-shadow: inset 0 0 0 1px var(--border);
}
.working .live-dot {
  background: var(--success);
}
.working.waiting {
  color: var(--warning);
  background: color-mix(in srgb, var(--warning) 12%, transparent);
  box-shadow: none;
}
.working.waiting .live-dot {
  background: currentColor;
}
.live-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  animation: pulse 1.8s var(--ease-in-out) infinite;
}
.type-name {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  color: var(--text);
}
.type-icon {
  font-size: var(--text-lg);
}
/* Keep both tabs in the layout: a centered overlay can cover status and panel actions. */
.switch {
  min-width: 0;
  display: flex;
  gap: var(--space-xxs);
  padding: 3px;
  border-radius: var(--radius-md);
  background: var(--hover);
  box-shadow: inset 0 0 0 1px var(--border);
}
.switch button {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  max-width: 200px;
  height: 24px;
  padding: 0 var(--space-md-lg);
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  font-size: var(--text-sm);
  font-weight: 500;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.switch button:hover {
  color: var(--text);
}
.switch button.on {
  background: var(--bg);
  color: var(--text);
  box-shadow: 0 1px 3px rgb(0 0 0 / 0.14);
}
.switch-icon {
  flex: none;
  font-size: var(--text-base);
}
@container topbar (max-width: 640px) {
  .title .title-icon, .type-name { display: none; }
  .switch button { padding-inline: var(--space-sm); }
  .switch button:last-child { flex: none; }
}
@container topbar (max-width: 560px) {
  .plan-chip { display: none; }
  .identity-chip { flex: none; padding-inline: var(--space-xs); }
  .identity-chip .truncate { display: none; }
}
@container topbar (max-width: 300px) {
  .title > svg { display: none; }
  .working.waiting { height: auto; }
  .working.waiting .pill-label { width: min-content; white-space: normal; line-height: 1.1; }
}
@media (max-width: 480px) {
  .topbar { gap: var(--space-xxs); padding-right: var(--space-xs); }
  .topbar .icon-btn { width: 26px; }
  .title { padding-inline: var(--space-xs); }
}
</style>
