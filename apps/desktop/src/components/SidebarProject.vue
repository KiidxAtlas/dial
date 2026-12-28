<script setup lang="ts">
import { computed, ref, watch } from "vue";
import type { Workspace } from "../types";
import type { SidebarView } from "../sidebarView";
import { engine, folders } from "../bridge";
import { openMenu, ui } from "../ui";
import { copyText } from "../sessionActions";
import { engineUpdateAvailable, installEngine, needsEngineInstall, updateEngine, updates } from "../updates";
import { clearRecentProjects, forgetProject, loadRecentProjects, projectItems, recentProjects as recent } from "../projects";
import Icon from "./Icon.vue";
import MiddleTruncate from "./MiddleTruncate.vue";

const props = defineProps<{ snap: SidebarView }>();
const emit = defineEmits<{ updates: [] }>();

const connection = computed(() => props.snap.connection);
const status = computed(() => {
  const c = connection.value;
  switch (c.state) {
    case "starting":
      return { tone: "warning", text: "Starting…", retry: false };
    case "live":
      return { tone: "success", text: c.engineVersion ? `dial ${c.engineVersion}` : "Connected", retry: false };
    case "preview":
      return { tone: "violet", text: "Design preview", retry: false };
    case "failed":
      // The banner above the conversation carries the error; no second alarm colour here.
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
const engineAction = computed(() => {
  const c = connection.value;
  if (c.state !== 'failed') return;
  if (needsEngineInstall(c.problem)) return { run: installEngine, label: updates.engineBusy ? 'Installing…' : 'Install Dial engine' };
  if (c.problem === 'incompatible') return { run: updateEngine, label: updates.engineBusy ? 'Updating…' : 'Update Dial engine' };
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

defineExpose({ close: () => { menuOpen.value = false; } });
</script>

<template>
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
      <button v-if="updates.app || engineUpdateAvailable()" class="update-btn" title="Update available" aria-label="Update available" @click="emit('updates')">
        <Icon name="download" :size="16" />
      </button>
    </div>
    <!-- With the conversation showing, its banner carries the engine error and its buttons;
         here they are only offered while settings cover that banner. -->
    <template v-if="ui.settingsOpen">
      <span v-if="connection.state === 'failed' && updates.engineProgress" role="status">{{ updates.engineProgress }}</span>
      <button v-if="engineAction" class="btn btn-primary retry" :disabled="!!updates.engineBusy || updates.appPhase !== 'idle'"
        @click="engineAction.run()">
        <Icon name="download" :size="13" /> {{ engineAction.label }}
      </button>
      <button v-if="connection.state === 'failed' && connection.problem === 'other'" class="btn btn-secondary retry"
        @click="copyText(connection.state === 'failed' ? connection.error : '', 'Error copied')">
        <Icon name="copy" :size="13" /> Copy error
      </button>
      <button v-if="status.retry" class="btn btn-secondary retry" @click="engine.reconnect()">
        <Icon name="refresh" :size="13" /> Reconnect
      </button>
    </template>
    <button
      v-if="connection.state === 'live' && !(snap.model?.modelId || connection.model)"
      class="btn btn-secondary retry"
      @click="ui.settingsTab = 'providers'; ui.settingsOpen = true"
    >Set up a provider</button>
  </div>
</template>

<style scoped>
.project-row { display: flex; align-items: stretch; gap: var(--space-xs-sm); container-type: inline-size; }
.project-row .project-btn { flex: 1; min-width: 0; }
@container (max-width: 210px) {
  .project-btn { gap: 7px; padding-inline: var(--space-sm-md); }
}
.project, .project-text { display: flex; flex-direction: column; }
.project { position: relative; flex: none; gap: var(--space-xs-sm); }
.project-btn, .menu-head, .menu-label, .menu-row, .state { display: flex; align-items: center; }
.project-btn, .menu-row { width: 100%; text-align: left; color: var(--text-muted); }
.project-btn {
  gap: 9px;
  padding: var(--space-sm-md);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-md);
  background: var(--surface);
  transition: background var(--dur-fast) var(--ease);
}
.project-chevron { flex: none; transition: transform var(--dur-base) var(--ease); }
.project-btn[aria-expanded="true"] .project-chevron { transform: rotate(180deg); }
.project-btn .name { font-size: var(--text-lg); font-weight: 650; color: var(--text-strong); }
.menu-version, .menu-path, .menu-label, .menu-label .clear { font-size: var(--text-xs); color: var(--text-faint); }
.menu-version { padding: var(--space-xs) var(--space-sm); font-variant-numeric: tabular-nums; }
.project-text { flex: 1; min-width: 0; line-height: 1.3; }
/* The engine's state can be a short sentence ("Engine could not start"): wrap it, don't cut it. */
.project-text .state {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  line-clamp: 2;
  white-space: normal;
}
.state { gap: var(--space-xs-sm); font-size: var(--text-xs); --tone: var(--text-faint); }
.state i { width: 6px; height: 6px; flex: none; border-radius: 50%; background: var(--tone); }
.state.success { --tone: var(--success); }
.state.warning { --tone: var(--warning); }
.state.warning i { animation: pulse 1.4s ease-in-out infinite; }
.state.violet { --tone: var(--violet); }
.retry { width: 100%; }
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
.menu-head { gap: var(--space-xs); padding: 2px 3px 6px 8px; }
.menu-path { flex: 1; }
.head-btn, .forget {
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
}
.project-btn:is(:hover, [aria-expanded="true"]) { background: var(--hover); }
.head-btn:hover, .menu-label .clear:hover, .menu-row:hover {
  background: var(--hover);
  color: var(--text);
}
.menu-label {
  justify-content: space-between;
  padding: var(--space-xs-sm) var(--space-sm) var(--space-xs);
}
.menu-label .clear { padding: 1px 6px; border-radius: var(--radius-sm); }
.menu-divider { height: 1px; margin: var(--space-xs) var(--space-xs-sm); background: var(--border); }
.menu-row {
  gap: var(--space-sm);
  height: 32px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-base);
}
.menu-item { position: relative; }
.menu-item .menu-row { padding-right: var(--space-xxl); }
.forget {
  position: absolute;
  top: 50%;
  right: 5px;
  opacity: 0;
  transform: translateY(-50%);
  transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.menu-item:hover .forget, .forget:focus-visible { opacity: 1; }
.forget:hover {
  background: color-mix(in srgb, var(--danger) 14%, transparent);
  color: var(--danger);
}
.menu { transform-origin: top left; }
</style>
