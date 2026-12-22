<script setup lang="ts">
// Shown when no folder is open: pick a project, like starting a terminal agent in one.
import { computed, onMounted } from "vue";
import { folders } from "../bridge";
import { installEngine, needsEngineInstall, updates } from "../updates";
import { openMenu, ui } from "../ui";
import { clearRecentProjects, forgetProject, loadRecentProjects, projectItems, recentProjects as recent } from "../projects";
import { welcomeSteps } from "../setupState";
import Icon from "./Icon.vue";
import MiddleTruncate from "./MiddleTruncate.vue";
import Logo from "./Logo.vue";

onMounted(loadRecentProjects);
/** First run only: once there are recent projects the user has been through it. */
const steps = computed(() => welcomeSteps(updates.engine, updates.engineChecking));
const showSteps = computed(() => !recent.value.length || steps.value[0].state !== "done");
</script>

<template>
  <div class="welcome" data-tauri-drag-region>
    <div class="panel">
      <div class="hero">
        <Logo :size="56" />
        <h1>Welcome to Dial</h1>
        <p>Choose a project folder. Dial starts its engine there and works on that code.</p>
      </div>
      <button class="btn btn-primary open" @click="folders.choose()">
        <Icon name="folder" :size="16" /> Open folder…
      </button>
      <div class="quick">
        <button class="btn btn-secondary" title="Sign in to a provider or add an API key; no project needed" @click="ui.settingsTab = 'providers'; ui.settingsOpen = true">
          <Icon name="globe" :size="14" /> Connect a model
        </button>
        <button class="btn btn-secondary" title="What Dial can use on this computer, and the dial command for your terminal" @click="ui.settingsTab = 'health'; ui.settingsOpen = true">
          <Icon name="shield" :size="14" /> Check setup
        </button>
        <button class="btn btn-secondary" title="Appearance, notifications and updates (⌘,)" @click="ui.settingsOpen = true">
          <Icon name="gear" :size="14" /> Settings
        </button>
      </div>
      <ol v-if="showSteps" class="steps" aria-label="Getting started">
        <li v-for="(s, i) in steps" :key="s.id" :class="s.state">
          <span class="num" aria-hidden="true">
            <Icon v-if="s.state === 'done'" name="check" :size="12" />
            <template v-else>{{ i + 1 }}</template>
          </span>
          <span class="step-text">
            <span class="step-title">{{ s.title }}</span>
            <span class="step-detail">{{ s.detail }}</span>
          </span>
        </li>
      </ol>
      <div v-if="needsEngineInstall(updates.engine?.state)" class="engine-missing">
        <p>
          Install a signed engine for Desktop to use, or choose an existing one.
          On macOS and Linux, this copy stays private to Desktop; Settings › Health &amp; setup can add it to your terminal’s PATH afterwards.
        </p>
        <button class="btn btn-secondary" :disabled="!!updates.engineBusy || updates.appPhase !== 'idle'" @click="installEngine()">
          <Icon name="download" :size="14" /> {{ updates.engineBusy ? "Installing…" : "Install Desktop copy" }}
        </button>
        <button class="btn btn-secondary" title="Settings › Updates › Use a different engine…" @click="ui.settingsTab = 'updates'; ui.settingsOpen = true">
          Already installed? Choose it…
        </button>
        <p v-if="updates.engineProgress" role="status">{{ updates.engineProgress }}</p>
        <p v-if="updates.engineError" class="error">{{ updates.engineError }}</p>
      </div>
      <div v-if="recent.length" class="recent">
        <div class="section-label head">
          <span>Recent</span>
          <button class="clear" title="Remove every project from this list (folders stay on disk)" @click="clearRecentProjects()">Clear</button>
        </div>
        <div v-for="w in recent" :key="w.root" class="item" @contextmenu="openMenu($event, projectItems(w))">
          <button class="row" :title="w.root" @click="folders.open(w.root)">
            <Icon name="folder" :size="15" />
            <MiddleTruncate class="name" :text="w.name" />
            <span class="path truncate">{{ w.display }}</span>
          </button>
          <button class="forget" :aria-label="`Remove ${w.name} from recent projects`" title="Remove from this list (the folder stays on disk)" @click="forgetProject(w.root)">
            <Icon name="cross" :size="13" />
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.welcome {
  height: 100%;
  display: grid;
  place-items: center;
  grid-template-columns: minmax(0, 1fr);
  overflow: auto;
  padding: var(--space-xxl);
}
.panel {
  width: min(460px, 100%);
  display: flex;
  flex-direction: column;
  gap: var(--space-lg);
  overflow-wrap: anywhere;
}
.hero {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
}
h1 {
  margin: 18px 0 8px;
  font: 400 32px/1.2 var(--font-display);
  letter-spacing: -0.01em;
}
.hero p {
  margin: 0;
  color: var(--text-muted);
}
.open {
  justify-content: center;
  height: 40px;
  font-size: var(--text-md);
}
.quick {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: var(--space-sm);
}
.recent {
  display: flex;
  flex-direction: column;
  gap: var(--space-xxs);
}
.recent .section-label {
  padding: 0 var(--space-sm-md) var(--space-xs-sm);
}
.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.clear {
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  color: var(--text-faint);
  text-transform: none;
  letter-spacing: 0;
}
.clear:hover {
  background: var(--hover);
  color: var(--text);
}
.row {
  display: grid;
  grid-template-columns: auto minmax(0, auto) minmax(0, 1fr);
  align-items: center;
  gap: var(--space-sm-md);
  padding: 9px 10px;
  border-radius: var(--radius-md);
  text-align: left;
  color: var(--text-faint);
}
.row:hover {
  background: var(--hover);
}
.item {
  position: relative;
}
.item .row {
  width: 100%;
  padding-right: 40px;
}
.forget {
  position: absolute;
  top: 50%;
  right: 8px;
  display: grid;
  place-items: center;
  width: 26px;
  height: 26px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  opacity: 0;
  transform: translateY(-50%);
  transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.item:hover .forget,
.forget:focus-visible {
  opacity: 1;
}
.forget:hover {
  background: color-mix(in srgb, var(--danger) 14%, transparent);
  color: var(--danger);
}
.name {
  color: var(--text);
}
.path {
  font: var(--text-sm) / 1.4 var(--font-mono);
}
.steps {
  display: flex;
  flex-direction: column;
  gap: var(--space-sm-md);
  margin: 0;
  padding: var(--space-md) var(--space-md-lg);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  list-style: none;
}
.steps li {
  display: flex;
  align-items: flex-start;
  gap: var(--space-sm-md);
  font-size: var(--text-sm);
}
.num {
  display: grid;
  flex: none;
  place-items: center;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  border: 1px solid var(--border-strong);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.steps li.done .num {
  border-color: transparent;
  background: color-mix(in srgb, var(--success) 18%, transparent);
  color: var(--success);
}
.steps li.next .num {
  border-color: var(--accent);
  color: var(--accent);
}
.steps li.problem .num {
  border-color: var(--danger);
  color: var(--danger);
}
.step-text {
  display: flex;
  flex-direction: column;
  gap: 1px;
  min-width: 0;
}
.step-title {
  color: var(--text);
}
.steps li.later .step-title {
  color: var(--text-muted);
}
.step-detail {
  color: var(--text-faint);
  line-height: 1.45;
}
.engine-missing {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: var(--space-sm-md);
  padding: var(--space-md-lg);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.engine-missing p {
  margin: 0;
  line-height: 1.5;
}
.engine-missing code {
  font-family: var(--font-mono);
}
.engine-missing .error {
  color: var(--danger);
  white-space: pre-wrap;
}
</style>
