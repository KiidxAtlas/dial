<script setup lang="ts">
// Shown when no folder is open: pick a project, like starting a terminal agent in one.
import { computed, onMounted, ref } from "vue";
import { folders } from "../bridge";
import { checkEngine, installEngine, needsEngineInstall, updates } from "../updates";
import { openMenu, ui } from "../ui";
import { clearRecentProjects, forgetProject, loadRecentProjects, projectItems, recentProjects as recent } from "../projects";
import { welcomeSteps } from "../setupState";
import Icon from "./Icon.vue";
import MiddleTruncate from "./MiddleTruncate.vue";
import Logo from "./Logo.vue";

onMounted(() => {
  void loadRecentProjects();
  if (!updates.engine) void checkEngine();
});
const sampling = ref(false);
async function trySample() {
  if (sampling.value) return;
  sampling.value = true;
  try { await folders.sample(); } finally { sampling.value = false; }
}
function openSettings(tab: "providers" | "health" | "updates") {
  ui.settingsTab = tab;
  ui.settingsOpen = true;
}
/** First run only: once there are recent projects the user has been through it. */
const steps = computed(() => welcomeSteps(updates.engine));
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
      <ol v-if="showSteps" class="steps" aria-label="Getting started">
        <li v-for="(s, i) in steps" :key="s.id" :class="s.state">
          <span class="num" aria-hidden="true">
            <Icon v-if="s.state === 'done'" name="check" :size="12" />
            <template v-else>{{ i + 1 }}</template>
          </span>
          <div class="step-text">
            <span class="step-title">{{ s.title }}</span>
            <span class="step-detail" :role="s.id === 'engine' ? 'status' : undefined">{{ s.detail }}</span>
            <template v-if="s.id === 'engine'">
              <template v-if="needsEngineInstall(updates.engine?.state)">
                <span class="step-detail">On macOS and Linux, this copy stays private to Desktop. Dial then offers to add a <code>dial</code> command to your terminal.</span>
                <div class="step-actions">
                  <button class="btn btn-primary" :disabled="!!updates.engineBusy || updates.appPhase !== 'idle'" @click="installEngine()">
                    <Icon name="download" :size="14" /> {{ updates.engineBusy ? "Installing…" : "Install Desktop copy" }}
                  </button>
                  <button class="btn btn-secondary" title="Settings › Updates › Use a different engine…" @click="openSettings('updates')">
                    Already installed? Choose it…
                  </button>
                </div>
                <span v-if="updates.engineProgress" class="step-detail" role="status">{{ updates.engineProgress }}</span>
                <span v-if="updates.engineError" class="error" role="alert">{{ updates.engineError }}</span>
              </template>
              <div v-else-if="s.state === 'problem'" class="step-actions">
                <button class="btn btn-secondary" :disabled="updates.engineChecking" @click="checkEngine()">{{ updates.engineChecking ? "Checking…" : "Check again" }}</button>
              </div>
            </template>
            <div v-else-if="s.id === 'folder'" class="step-actions">
              <button class="btn" :class="s.state === 'next' ? 'btn-primary' : 'btn-secondary'" @click="folders.choose()"><Icon name="folder" :size="14" /> Open folder…</button>
              <button class="btn btn-secondary" :disabled="sampling" title="Creates a small project named dial-sample in your home folder and opens it" @click="trySample">{{ sampling ? "Creating…" : "Try a sample project" }}</button>
            </div>
            <div v-else class="step-actions">
              <button class="btn btn-secondary" title="Sign in to a provider or add an API key; no project needed" @click="openSettings('providers')"><Icon name="globe" :size="14" /> Connect a model</button>
            </div>
          </div>
        </li>
      </ol>
      <button v-else class="btn btn-primary open" @click="folders.choose()">
        <Icon name="folder" :size="16" /> Open folder…
      </button>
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
      <div class="quick">
        <button v-if="!showSteps" title="Sign in to a provider or add an API key; no project needed" @click="openSettings('providers')">Connect a model</button>
        <button title="What Dial can use on this computer, and the dial command for your terminal" @click="openSettings('health')">Check setup</button>
        <button title="Appearance, notifications and updates" @click="ui.settingsOpen = true">Settings</button>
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
  gap: var(--space-xs);
}
.quick button {
  padding: var(--space-xs) var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.quick button:hover {
  background: var(--hover);
  color: var(--text);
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
  gap: var(--space-lg);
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
.step-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-sm);
  margin-top: var(--space-sm);
}
.step-text code {
  font-family: var(--font-mono);
}
.error {
  color: var(--danger);
  white-space: pre-wrap;
}
</style>
