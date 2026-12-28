<script setup lang="ts">
// Health & setup: the terminal's `dial doctor`, plus putting `dial` on the terminal's PATH.
// Works without a project. Nothing installs until the user has seen what would run.
import { computed, onMounted, ref } from "vue";
import { ask } from "../confirmation";
import { files, openExternal, restartWhenIdle, setupApi, showToast, snapshot, type Capability, type CliLink } from "../bridge";
import type { OpenSnapshot } from "../types";
import { capabilitySetup, checkCapabilities, installCapabilities, manualStep, reviewCapabilities } from "../capabilitySetup";
import { copyText } from "../sessionActions";
import SetupProgress from "./SetupProgress.vue";
import { needsEngineInstall, updates } from "../updates";
import { ui } from "../ui";
import Icon from "./Icon.vue";
import SGroup from "./settings/SGroup.vue";
import PiperVoiceSetup from "./PiperVoiceSetup.vue";
import SRow from "./settings/SRow.vue";

const preview = computed(() => snapshot.value?.connection.state === "preview");
const voiceSession = computed(() => {
  const snap = snapshot.value;
  return snap?.workspace && snap.connection.state === 'live' ? { ...snap, workspace: snap.workspace } : null;
});

// ── Capabilities ─────────────────────────────────────────────────────────────

const report = computed(() => capabilitySetup.report);
const loading = computed(() => capabilitySetup.loading);
const error = computed(() => capabilitySetup.error);
const query = ref("");
const load = () => checkCapabilities(true);
const kokoro = computed(() => report.value?.capabilities.find((c) => c.id === "kokoro"));
const shown = (c: Capability) => !query.value.trim() || `${c.name} ${c.id}`.toLowerCase().includes(query.value.trim().toLowerCase());
const installed = computed(() => (report.value?.capabilities ?? []).filter((c) => c.id !== "kokoro" && c.installed && shown(c)));
const missing = computed(() => (report.value?.capabilities ?? []).filter((c) => c.id !== "kokoro" && !c.installed && shown(c)));
/** Nothing to set up on this computer, so these stay out of the counts and the setup list. */
const unavailable = computed(() => missing.value.filter((c) => c.supported === false));
const automatic = computed(() => missing.value.filter((c) => c.supported !== false && !c.setupBlocker));
const manual = computed(() => missing.value.filter((c) => c.supported !== false && c.setupBlocker));
const available = computed(() => [...automatic.value, ...manual.value]
  .map((c) => ({ ...c, manual: c.setupBlocker ? manualStep(c.setupBlocker) : null })));
const total = computed(() => report.value?.capabilities.filter((c) => c.installed || c.supported !== false).length ?? 0);
/** With a matching setup, its own review button or manual step is the fix; otherwise the engine's text is. */
const debuggers = computed(() => (snapshot.value?.workspace ? report.value?.debuggers ?? [] : []).map((d) => {
  const setup = d.installed ? undefined : report.value?.capabilities.find((c) => c.id === d.setupId && !c.installed);
  return { ...d, setup: setup && !setup.setupBlocker ? setup : undefined, step: setup ? setup.setupBlocker || "" : d.fix };
}));

/** The batch covers only setups whose plan this engine can preview (older ones omit the blocker). */
const batch = computed(() => automatic.value.filter((c) => c.setupBlocker === ""));
const open = ref(""), plan = ref(""), planError = ref(""), busy = ref<"" | "preview" | "install">("");
const log = ref(""), notice = ref("");
const verified = ref(false);
const chosen = ref<Capability[]>([]);
const locked = computed(() => !!busy.value || !!capabilitySetup.installing);
const installingName = computed(() => capabilitySetup.report?.capabilities.find((c) => c.id === capabilitySetup.installing)?.name || capabilitySetup.installing);
const kokoroError = ref(""), kokoroNotice = ref("");
async function useKokoro() {
  if (locked.value || !kokoro.value || kokoro.value.setupBlocker) return;
  kokoroError.value = kokoroNotice.value = "";
  try {
    const result = await installCapabilities([kokoro.value], { reapply: true });
    kokoroError.value = result.error;
    if (!result.error) kokoroNotice.value = result.notice || "Kokoro selected. Try Read aloud on a reply, or start a new voice session.";
  } catch (e) {
    kokoroError.value = String(e);
  }
}
async function previewFix(key: string, items: Capability[]) {
  if (locked.value) return;
  if (open.value === key) { open.value = ""; return; }
  open.value = key;
  chosen.value = items;
  plan.value = planError.value = log.value = notice.value = "";
  verified.value = false;
  busy.value = "preview";
  try {
    plan.value = await reviewCapabilities(items);
  } catch (e) {
    planError.value = String(e);
  } finally {
    busy.value = "";
  }
}
function previewFixAgain() {
  const key = open.value;
  open.value = "";
  return previewFix(key, chosen.value);
}
async function install() {
  if (locked.value || !plan.value) return;
  busy.value = "install";
  planError.value = "";
  try {
    const result = await installCapabilities(chosen.value);
    log.value = result.log;
    notice.value = result.notice;
    planError.value = result.cancelled ? "" : result.error;
    if (result.cancelled) notice.value = [result.error, result.notice].filter(Boolean).join(" ");
    verified.value = !result.error;
    if (verified.value) showToast(`${chosen.value.length === 1 ? chosen.value[0].name : "Selected capabilities"} set up and verified`);
  } catch (e) {
    planError.value = String(e);
  } finally {
    plan.value = "";
    busy.value = "";
  }
}

/** Local model servers can run a copy the user already has, instead of an install. */
const choosing = ref(""), choiceNote = ref<{ id: string; text: string; failed: boolean } | null>(null);
async function chooseExecutable(c: Capability, reset = false) {
  if (locked.value || choosing.value) return;
  choosing.value = c.id;
  choiceNote.value = null;
  try {
    const path = reset ? null : await files.chooseExecutable(c.name);
    if (!reset && !path) return;
    const text = await setupApi.useExecutable(c.id, path);
    choiceNote.value = { id: c.id, text, failed: false };
    await load();
  } catch (e) {
    choiceNote.value = { id: c.id, text: String(e), failed: true };
  } finally {
    choosing.value = "";
  }
}

// ── `dial` in the terminal ───────────────────────────────────────────────────

const link = ref<CliLink | null>(null), linkError = ref(""), linking = ref(false);
async function loadLink() {
  if (preview.value) return;
  try {
    link.value = await setupApi.cliLink();
    linkError.value = "";
  } catch (e) {
    linkError.value = String(e);
  }
}
async function setLink(remove: boolean) {
  if (linking.value) return;
  linking.value = true;
  linkError.value = "";
  try {
    link.value = await setupApi.setCliLink(remove);
    showToast(remove ? "Removed the dial command" : "dial now runs Desktop’s engine in new terminals");
  } catch (e) {
    linkError.value = String(e);
  } finally {
    linking.value = false;
  }
}
/** The link exists but new terminals do not look in its folder, and Dial knows the profile to fix. */
const pathFix = computed(() => {
  const l = link.value;
  return l?.linked && !l.onPath && l.shell && !l.shell.present ? l.shell : null;
});
/** Append the PATH line to the shell profile, after showing exactly what is added and where. */
async function addPath() {
  const shell = pathFix.value;
  if (!shell || linking.value) return;
  const ok = await ask(
    `Add this line to the end of ${shell.profile}?\n\n${shell.line}\n\nNew terminals then find the dial command. Nothing else in the file changes, and you can delete the line at any time.`,
    { title: "Add dial to PATH", kind: "info", okLabel: "Add line", cancelLabel: "Cancel" },
  ).catch(() => false);
  if (!ok) return;
  linking.value = true;
  linkError.value = "";
  try {
    link.value = await setupApi.addCliPath();
    showToast("Added. Open a new terminal to use dial.");
  } catch (e) {
    linkError.value = String(e);
  } finally {
    linking.value = false;
  }
}

// ── Shell environment ────────────────────────────────────────────────────────

const reloading = ref(false), shellNotice = ref(""), shellError = ref("");
/** Re-read the profile, then restart this chat's engine: a running engine keeps its environment. */
async function reloadShell() {
  if (reloading.value) return;
  reloading.value = true;
  shellNotice.value = shellError.value = "";
  try {
    const { changed, stale } = await setupApi.reloadShellEnv();
    const kept = stale.length ? ` Reopen Desktop to drop ${stale.join(", ")}.` : "";
    if (!changed.length) {
      shellNotice.value = `Nothing new in your shell profile.${kept}`;
      return;
    }
    const found = `Updated ${changed.join(", ")}.`;
    const snap = snapshot.value;
    if (snap?.workspace && snap.connection.state === "live") {
      shellNotice.value = `${found} ${snap.turnRunning ? "This chat restarts when its turn ends." : "Restarting this chat…"}${kept}`;
      void loadLink();
      const restarted = await restartWhenIdle(snap as OpenSnapshot, 'join');
      shellNotice.value = `${found} ${restarted ? "This chat now uses it." : "This chat did not restart, so it keeps the old values."} Other open chats use it after they restart.${kept}`;
    } else shellNotice.value = `${found} New chats use it.${kept}`;
    void load();
  } catch (e) {
    shellError.value = String(e);
  } finally {
    reloading.value = false;
  }
}
const linkLine = computed(() => {
  const l = link.value;
  if (!l) return linkError.value ? "" : "Checking…";
  if (!l.linked && l.managed) return `Desktop’s terminal command points at a previous engine. Update it to use ${l.engine}, or remove it.`;
  if (l.linked && l.other) return `Added, but your terminal finds ${l.other} first. Remove that one, or choose it as Desktop’s engine in Updates.`;
  if (l.linked && !l.onPath && l.shell?.present) return `Added. ${l.shell.profile} puts its folder on PATH, so open a new terminal to use it.`;
  if (l.linked && !l.onPath && l.shell) return `Added at ${l.link}, but new terminals do not look in that folder yet. Dial can add one line to ${l.shell.profile} to fix that.`;
  if (l.linked && !l.onPath) return `Added at ${l.link}, but that folder is not on your PATH yet. Add it in your shell profile, then open a new terminal.`;
  if (l.linked) return `Typing dial in a new terminal runs the same engine as Desktop.`;
  if (l.other) return `Your terminal already has its own dial at ${l.other}. Desktop uses ${l.engine}.`;
  if (l.blocked) return `${l.link} exists and was not made by Desktop, so it is left alone.`;
  return "Desktop’s engine is private to this app. Add a dial command to use the same engine from a terminal.";
});
const linkStatus = computed(() => {
  const l = link.value;
  if (!l) return null;
  if (l.linked && !l.other && l.onPath) return { text: "On PATH", kind: "ok" as const };
  if (l.linked && !l.other && l.shell?.present) return { text: "Ready in new terminals", kind: "ok" as const };
  if (l.linked) return { text: "Needs attention", kind: "warn" as const };
  return l.other ? { text: "Separate install", kind: "warn" as const } : { text: "Not added" };
});
/** One line at the top: all good, or how many things need a look. Optional capabilities that
 *  are not set up are not problems; a missing engine or a broken terminal command is. */
const summary = computed(() => {
  const issues = [
    needsEngineInstall(updates.engine?.state) && "the engine",
    linkStatus.value?.kind === "warn" && "the terminal command",
    !!error.value && "the capability check",
  ].filter(Boolean) as string[];
  if (issues.length) return { kind: "warn", text: `${issues.length === 1 ? "1 thing needs" : `${issues.length} things need`} a look: ${issues.join(", ")}.` };
  if (!report.value || !link.value) return { kind: "", text: "Checking your setup…" };
  const ready = report.value.capabilities.filter((c) => c.installed).length;
  return { kind: "ok", text: `All good. ${ready} of ${total.value} optional capabilities are set up.` };
});

onMounted(() => { void load(); void loadLink(); });
</script>

<template>
  <p v-if="preview" class="s-note">The design preview has no engine, so there is nothing to check.</p>
  <template v-else>
    <p class="health-summary" :class="summary.kind" role="status"><span class="dot" aria-hidden="true" />{{ summary.text }}</p>
    <div v-if="needsEngineInstall(updates.engine?.state)" class="s-banner" role="status">
      <span>Desktop needs a working Dial engine. Install or choose one in Updates.</span>
      <button class="btn btn-primary" @click="ui.settingsTab = 'updates'">Open Updates</button>
    </div>

    <SGroup v-if="kokoro || voiceSession" title="Local voice">
      <SRow v-if="kokoro" label="Kokoro-82M" description="English speech for read-aloud and Companion replies. Runs offline after setup; no API key or Python. This does not set up your microphone.">
        <button v-if="kokoro.supported !== false && !kokoro.setupBlocker" class="btn btn-primary" :disabled="locked || loading" @click="useKokoro">
          <Icon name="download" :size="14" /> {{ capabilitySetup.installing === 'kokoro' ? 'Setting up…' : kokoro.installed ? 'Use Kokoro' : 'Download and use' }}
        </button>
        <template #below-text>
          <p v-if="kokoro.supported === false || kokoro.setupBlocker" class="s-desc">
            {{ kokoro.setupBlocker || 'Kokoro is not available on this computer.' }}
            {{ voiceSession ? 'Check Piper below for offline speech.' : 'Open a connected project to check Piper voices.' }}
          </p>
          <p v-else-if="!kokoro.installed" class="s-desc">About 130 MB · Apache-2.0 model</p>
          <p v-if="capabilitySetup.installing === 'kokoro'" role="status" class="s-desc">Downloading, verifying and testing the local voice…</p>
          <p v-if="kokoroError" role="alert" class="s-error">{{ kokoroError }}</p>
          <p v-if="kokoroNotice" role="status" class="s-desc">{{ kokoroNotice }}</p>
        </template>
      </SRow>
      <PiperVoiceSetup v-if="voiceSession" :snap="voiceSession" :disabled="locked" />
    </SGroup>

    <SGroup title="Terminal command" description="Use the engine Desktop runs from your own terminal.">
      <SRow label="dial command" :description="linkLine" :status="linkStatus">
        <button v-if="pathFix" class="btn btn-primary" :disabled="linking" @click="addPath">
          <Icon name="terminal" :size="14" /> {{ linking ? "Adding…" : "Add to PATH…" }}
        </button>
        <button v-if="link && !link.linked && !link.blocked" class="btn btn-primary" :disabled="linking" @click="setLink(false)">
          <Icon name="terminal" :size="14" /> {{ linking ? "Saving…" : link.managed ? "Update command" : "Add to PATH" }}
        </button>
        <button v-if="link?.managed" class="btn btn-secondary" :disabled="linking" @click="setLink(true)">Remove</button>
        <template v-if="link || linkError" #below-text>
          <code v-if="link" class="path" :title="link.link">{{ link.link }} → {{ link.engine }}</code>
          <p v-if="linkError" role="alert" class="s-error">{{ linkError }}</p>
        </template>
      </SRow>
      <SRow v-if="snapshot && snapshot.platform !== 'windows'" label="Shell environment" description="Desktop reads PATH and API keys from your shell profile when it opens. Reload after you edit the profile.">
        <button class="btn btn-secondary" :disabled="reloading" @click="reloadShell"><Icon name="refresh" :size="14" /> {{ reloading ? "Reloading…" : "Reload" }}</button>
        <template v-if="shellNotice || shellError" #below-text>
          <p v-if="shellNotice" role="status" class="s-desc">{{ shellNotice }}</p>
          <p v-if="shellError" role="alert" class="s-error">{{ shellError }}</p>
        </template>
      </SRow>
      <SRow v-else-if="snapshot" label="Environment variables" description="After changing PATH or API keys in Windows, quit Desktop and reopen it from the Start menu. If you launch from a terminal, open a new terminal first." />
    </SGroup>

    <SGroup v-if="debuggers.length && !error" title="Debuggers for this project" description="Dial picks a debugger from the project's files. These are the languages it found here.">
      <SRow v-for="d in debuggers" :key="d.adapter" :label="d.adapter" :hint="d.fileTypes.join(' ')" :description="d.step || undefined" :status="d.installed ? { text: 'Ready', kind: 'ok' } : { text: 'Not set up' }">
        <button v-if="d.setup" class="btn btn-secondary" :disabled="locked || loading" :aria-label="`Review setup for the ${d.adapter} debugger`" @click="previewFix(d.setup.id, [d.setup])">Review setup</button>
      </SRow>
    </SGroup>

    <SGroup title="Optional capabilities" :description="report ? `${report.capabilities.filter((c) => c.installed).length} of ${total} set up. Language servers, voice, local runtimes and helpers Dial uses when they exist.` : 'Language servers, voice, local runtimes and helpers Dial uses when they exist.'">
      <div class="capability-actions">
        <input v-if="total > 8" v-model="query" class="s-input find" placeholder="Filter" aria-label="Filter capabilities" spellcheck="false" />
        <button class="btn btn-secondary" :disabled="loading" @click="load"><Icon name="refresh" :size="14" /> {{ loading ? "Checking…" : "Check again" }}</button>
        <button v-if="batch.length > 1" class="btn btn-primary" :disabled="locked || loading" @click="previewFix('batch', batch)">Review {{ batch.length }} {{ query.trim() ? 'matching' : 'available' }} setups</button>
        <p v-if="batch.length > 1 && manual.length" class="s-desc batch-note">{{ manual.length }} more {{ manual.length === 1 ? 'needs' : 'need' }} a manual step and {{ manual.length === 1 ? 'is' : 'are' }} not included.</p>
      </div>
      <SRow v-if="error" label="Could not run the check" :description="error">
        <button class="btn btn-secondary" @click="load">Try again</button>
      </SRow>
      <SRow v-else-if="!report" label="Checking what is installed…" />
      <section v-if="!open && capabilitySetup.installing" class="plan">
        <SetupProgress :id="capabilitySetup.installing" :name="installingName" :line="capabilitySetup.progress" label="Capability setup" />
      </section>
      <section v-if="open" class="plan" aria-label="Capability setup">
        <div class="plan-actions">
          <strong>{{ chosen.map((c) => c.name).join(', ') }}</strong>
          <button class="btn btn-secondary" :disabled="locked" @click="open = ''">Close review</button>
        </div>
        <p v-if="busy === 'preview'" role="status" class="s-desc">Checking what setup would do…</p>
        <SetupProgress v-if="busy === 'install' && capabilitySetup.installing" :id="capabilitySetup.installing" :name="installingName" :line="capabilitySetup.progress" label="Capability setup" />
        <progress v-else-if="busy" max="100" aria-label="Capability setup" />
        <pre v-if="plan">{{ plan }}</pre>
        <div v-if="plan && busy !== 'install'" class="plan-actions">
          <span class="s-desc">Optional. Nothing installs until you confirm.</span>
          <button class="btn btn-primary" :disabled="locked" @click="install">{{ chosen.length > 1 ? `Install ${chosen.length} capabilities` : 'Install' }}</button>
        </div>
        <p v-if="planError" role="alert" class="s-error pre">{{ planError }}</p>
        <button v-if="planError && !busy && !plan" class="btn btn-secondary" :disabled="locked" @click="previewFixAgain">Review and retry</button>
        <p v-if="notice" role="status" class="s-desc">{{ notice }}</p>
        <details v-if="log"><summary>Setup output</summary><pre>{{ log }}</pre></details>
      </section>
      <p v-if="open && verified" role="status" class="s-desc">Setup complete. Dial verified the selected capabilities are ready.</p>
      <template v-if="report && !error">
        <SRow v-for="c in available" :key="c.id" class="capability-row" :label="c.name" :hint="c.id" :description="c.setupBlocker ?? undefined" :status="{ text: c.status ?? (c.setupBlocker ? 'Manual step needed' : 'Not set up') }">
          <button v-if="!c.setupBlocker" class="btn btn-secondary" :disabled="locked || loading" :aria-expanded="open === c.id" @click="previewFix(c.id, [c])">Review setup</button>
          <template v-else-if="c.manual">
            <button v-if="c.manual.url" class="btn btn-secondary" :title="c.manual.url" :aria-label="`Open instructions for ${c.name}`" @click="openExternal(c.manual.url)">Open instructions</button>
            <button v-if="c.manual.command" class="btn btn-secondary" :title="c.manual.command" :aria-label="`Copy setup command for ${c.name}`" @click="copyText(c.manual.command, 'Command copied')">Copy command</button>
            <button v-if="!c.manual.url && !c.manual.command" class="btn btn-secondary" :aria-label="`Copy instructions for ${c.name}`" @click="copyText(c.setupBlocker, 'Instructions copied')">Copy instructions</button>
          </template>
          <button v-if="c.chosenExecutable" class="btn btn-secondary" :disabled="locked || !!choosing" :aria-label="`Stop using the chosen ${c.name} executable`" @click="chooseExecutable(c, true)">Stop using it</button>
          <button v-if="c.takesExecutable" class="btn btn-secondary" :disabled="locked || !!choosing" :aria-label="`Choose an existing ${c.name} executable`" @click="chooseExecutable(c)">{{ choosing === c.id ? 'Checking…' : 'Choose existing…' }}</button>
          <template v-if="choiceNote?.id === c.id" #below-text><p :role="choiceNote.failed ? 'alert' : 'status'" :class="choiceNote.failed ? 's-error' : 's-desc'">{{ choiceNote.text }}</p></template>
        </SRow>
        <SRow v-for="c in installed" :key="c.name" :label="c.name" :status="{ text: 'Ready', kind: 'ok' }">
          <button v-if="c.chosenExecutable" class="btn btn-secondary" :disabled="locked || !!choosing" :aria-label="`Stop using the chosen ${c.name} executable`" @click="chooseExecutable(c, true)">Stop using it</button>
          <button v-if="c.takesExecutable" class="btn btn-secondary" :disabled="locked || !!choosing" :aria-label="`Choose another ${c.name} executable`" @click="chooseExecutable(c)">{{ choosing === c.id ? 'Checking…' : 'Change…' }}</button>
          <template v-if="c.path || choiceNote?.id === c.id" #below-text>
            <code v-if="c.path" class="path" :title="c.path">{{ c.path }}</code>
            <p v-if="choiceNote?.id === c.id" :role="choiceNote.failed ? 'alert' : 'status'" :class="choiceNote.failed ? 's-error' : 's-desc'">{{ choiceNote.text }}</p>
          </template>
        </SRow>
        <details v-if="unavailable.length" class="unavailable" :open="!!query.trim()">
          <summary>Not available on this computer ({{ unavailable.length }})</summary>
          <SRow v-for="c in unavailable" :key="c.id" :label="c.name" :hint="c.id" :description="c.setupBlocker?.replace(/^Not available on this computer: /, '')" />
        </details>
        <SRow v-if="!available.length && !installed.length && !unavailable.length" label="Nothing matches" description="Try a shorter word." />
      </template>
    </SGroup>

    <SGroup v-if="report?.notes.length" title="Memory and services" description="What the engine reports about its optional services.">
      <pre class="notes">{{ report.notes.join("\n") }}</pre>
    </SGroup>
  </template>
</template>

<style scoped>
.capability-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-sm);
  padding: var(--space-md) var(--space-lg);
}
.batch-note {
  flex-basis: 100%;
  margin: 0;
}
.unavailable > summary {
  padding: var(--space-md) var(--space-lg);
  color: var(--text-muted);
  cursor: pointer;
}
.capability-row {
  flex-wrap: wrap;
}
.capability-row :deep(.s-row-text) {
  flex: 1 1 180px;
}
.capability-row :deep(.s-label) {
  flex-wrap: wrap;
}
.path {
  display: block;
  margin-top: var(--space-xs);
  overflow: hidden;
  font: var(--text-xs) / 1.5 var(--font-mono);
  color: var(--text-faint);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.find {
  width: 140px;
}
.plan {
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
  margin: var(--space-sm) 0 var(--space-lg);
  padding: var(--space-md);
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
}
pre {
  margin: 0;
  padding: var(--space-sm-md) var(--space-md);
  max-height: 220px;
  overflow: auto;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--bg);
  font: var(--text-xs) / 1.55 var(--font-mono);
  color: var(--text-muted);
  white-space: pre-wrap;
  user-select: text;
  -webkit-user-select: text;
}
.notes {
  border: none;
  max-height: none;
  background: none;
}
.plan-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-md);
  flex-wrap: wrap;
}
.pre {
  white-space: pre-wrap;
}
.health-summary {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  margin: 0 0 var(--space-md);
  font-size: var(--text-ui);
  color: var(--text-muted);
}
.health-summary .dot { width: 8px; height: 8px; flex: none; border-radius: 50%; background: var(--text-faint); }
.health-summary.ok .dot { background: var(--success); }
.health-summary.warn { color: var(--text); }
.health-summary.warn .dot { background: var(--warning); }
</style>
