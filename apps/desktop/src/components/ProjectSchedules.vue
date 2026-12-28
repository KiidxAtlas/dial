<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { useDocumentVisible } from "../documentVisible";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { ask } from "../confirmation";
import { showToast } from "../bridge";
import { openTaskTerminal } from "../commandRunner";
import { saveSchedule, schedulerHeadline, type SchedulerService, type SchedulerStatus } from "../schedules";
import { engineCall, readable } from "../engineTools";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SSwitch from "./settings/SSwitch.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { useProjectOperation, useProjectPage, type ProjectPageProps } from "./projectPage";

const props = defineProps<ProjectPageProps>();
const emit = defineEmits<{ changed: [] }>();
const { data, load, page, live, current } = useProjectPage(props, async latest => {
  const result = await Promise.all([engineCall("list_schedules"), engineCall("schedule_status").catch(() => null)]);
  if (latest()) [data.value, extra.value] = result;
});
const { operation, releaseOperation } = useProjectOperation("schedules", props.snap.workspace.root, () => refreshRunner(true));
const { phase: servicePhase, error: serviceError } = operation;

const extra = ref<any>(null);
const schedules = computed<any[]>(() => data.value?.schedules ?? []);
const schedulePrompt = ref("");
const trigger = ref<"every" | "watch">("every");
const interval = ref("1h");
const pattern = ref("");
const saving = ref(false);
async function createSchedule() {
  if (saving.value) return;
  const root = props.snap.workspace.root;
  saving.value = true;
  try {
    const draft = { prompt: schedulePrompt.value.trim(), ...(trigger.value === "every" ? { every: interval.value.trim() } : { watch: [pattern.value.trim()] }) };
    if (await saveSchedule(draft, root, summary => ask(summary, { title: "Save schedule", kind: "warning", okLabel: "Save" }), request => engineCall("add_schedule", request, root))) {
      schedulePrompt.value = "";
      showToast("Schedule saved");
      await load();
      emit("changed");
      await offerBackground(root);
      emit("changed");
    }
  } catch (e) { showToast(readable(e)); }
  finally { saving.value = false; }
}
/** The old way: a scheduler in a Terminal tab, which ends with the tab. */
async function startRunner() {
  const root = props.snap.workspace.root;
  if (await ask(`Run this project's saved schedules in ${root}? Due tasks may start immediately, with each schedule's saved tool approvals. The runner stays open in the Terminal panel until ended or the project closes.`, { title: "Start scheduler", kind: "warning", okLabel: "Start" })) {
    openTaskTerminal({ kind: "scheduler" }, root);
  }
}
/** Run whatever is due right now, once, in the Terminal panel; nothing keeps running afterwards. */
async function runDueNow() {
  const root = props.snap.workspace.root;
  if (await ask(`Run this project's due schedules once, now, in ${root}? Each runs with its saved tool approvals, then the runner exits.`, { title: "Run due schedules", kind: "warning", okLabel: "Run now" })) {
    openTaskTerminal({ kind: "scheduler", once: true }, root);
  }
}

// The app-owned background scheduler: live through the `scheduler` event plus light polling.
const runner = ref<SchedulerStatus | null>(null);
const runnerBusy = ref(false);
const showLog = ref(false);
const now = ref(Date.now());
const runnerActive = computed(() => runner.value?.phase === "running" || runner.value?.phase === "restarting");
const headline = computed(() => (void now.value, schedulerHeadline(runner.value, extra.value?.running)));
const canStartRunner = computed(() => !runnerActive.value && extra.value?.running === false && schedules.value.length > 0);
const runnerExit = computed(() => {
  const exit = runner.value?.lastExit;
  if (!exit || runner.value?.phase === "running") return "";
  return `Last exit ${exit.code == null ? "without a code" : `code ${exit.code}`} at ${new Date(exit.atMs).toLocaleTimeString()}${runner.value?.restarts ? ` · ${runner.value.restarts} restarts` : ""}`;
});
async function refreshRunner(withEngine = false) {
  const root = props.snap.workspace.root;
  try {
    const status = await invoke<SchedulerStatus>("scheduler_status", { workspaceRoot: root });
    if (props.snap.workspace.root === root) runner.value = status;
  } catch { /* an older app build: the card shows the engine's view only */ }
  try {
    const svc = await invoke<SchedulerService>("scheduler_service_status", { workspaceRoot: root });
    if (props.snap.workspace.root === root) service.value = svc;
  } catch { service.value = null; }
  // The engine's lease probe also sees schedulers this app does not own (a Terminal tab).
  if (withEngine && live.value) {
    const [status, list] = await Promise.all([engineCall("schedule_status", {}, root).catch(() => undefined), engineCall("list_schedules", {}, root).catch(() => undefined)]);
    if (props.snap.workspace.root !== root) return;
    extra.value = status ?? null;
    if (list !== undefined && data.value) data.value = list;
  }
}
async function callRunner(action: "scheduler_start" | "scheduler_stop", background?: boolean) {
  const root = props.snap.workspace.root;
  runnerBusy.value = true;
  try {
    runner.value = await invoke<SchedulerStatus>(action, { workspaceRoot: root, background: background ?? null });
    await refreshRunner(true);
  } catch (e) { showToast(readable(e)); }
  finally { runnerBusy.value = false; }
}
function consent(root: string, title: string) {
  return ask(`Run this project's saved schedules in the background while ${root} is open? Due tasks may start immediately, with each schedule's saved tool approvals. No terminal is needed; Dial stops them when the project closes or the app quits.`, { title, kind: "warning", okLabel: "Run in background", cancelLabel: "Not now" });
}
/** The first saved schedule asks once whether to keep schedules running with the project. */
async function offerBackground(root: string) {
  await refreshRunner(true);
  if (props.snap.workspace.root !== root || runner.value?.background != null || runnerActive.value || extra.value?.running !== false) return;
  const yes = await consent(root, "Run schedules in the background");
  if (props.snap.workspace.root === root) await callRunner(yes ? "scheduler_start" : "scheduler_stop", yes);
}
// A scheduler registered with launchd / systemd keeps running after the app quits.
const service = ref<SchedulerService | null>(null);
watch(() => props.snap.workspace.root, () => { serviceError.value = servicePhase.value = ""; });
async function setService(on: boolean) {
  if (runnerBusy.value || servicePhase.value) return;
  const root = props.snap.workspace.root;
  if (on && !(await ask(`Keep running ${root}'s saved schedules after Dial quits? Dial registers a background service that starts at login and runs due tasks with each schedule's saved tool approvals. A sleeping computer runs nothing; due tasks run when it wakes. Turn this off here to remove the service.`, { title: "Keep running after Dial quits", kind: "warning", okLabel: "Keep running", cancelLabel: "Not now" }))) return;
  if (runnerBusy.value || servicePhase.value || !current(root)) return;
  serviceError.value = "";
  servicePhase.value = on ? "Installing the scheduler service…" : "Removing the scheduler service…";
  runnerBusy.value = true;
  try {
    const result = await invoke<SchedulerService>("scheduler_service_set", { workspaceRoot: root, on });
    if (!current(root)) return;
    service.value = result;
    servicePhase.value = "Checking scheduler status…";
    await refreshRunner(true);
  } catch (e) {
    if (props.snap.workspace.root === root) serviceError.value = `Could not ${on ? 'install' : 'remove'} the scheduler service: ${readable(e)}`;
  } finally {
    servicePhase.value = "";
    runnerBusy.value = false;
    releaseOperation();
  }
}
const visible = useDocumentVisible();
let ticks = 0;
watch(visible, (shown, wasShown, cleanup) => {
  if (!shown) return;
  now.value = Date.now();
  void refreshRunner(wasShown === false);
  const timer = setInterval(() => {
    now.value = Date.now();
    // Local status every 5s; the engine's lease and last runs every 15s.
    void refreshRunner(++ticks % 3 === 0);
  }, 5000);
  cleanup(() => clearInterval(timer));
}, { immediate: true });
let unlisten: UnlistenFn | null = null;
void listen<SchedulerStatus>("scheduler", (e) => {
  if (e.payload.root !== props.snap.workspace.root) return;
  runner.value = e.payload;
  if (visible.value) void refreshRunner(true);
}).then((stop) => (!current() ? stop() : (unlisten = stop)), () => {});
onBeforeUnmount(() => unlisten?.());
</script>

<template>
  <ProjectToolPage which="schedules" v-bind="page">
    <SGroup title="Run on a timer or when files change" description="Read-only: it can look things up, but not change anything. For set times, use New routine.">
      <form class="s-row stacked" @submit.prevent="createSchedule">
        <label class="form-field">Prompt <textarea v-model="schedulePrompt" class="s-input prompt" rows="3" required placeholder="Summarize recent changes" /></label>
        <div class="inline">
          <select v-model="trigger" class="s-select" aria-label="Trigger"><option value="every">Repeat every</option><option value="watch">When files change</option></select>
          <input v-if="trigger === 'every'" v-model="interval" class="s-input grow" aria-label="Interval" required placeholder="30s, 5m, 2h or 1d" />
          <input v-else v-model="pattern" class="s-input grow" aria-label="File pattern" required placeholder="src/**/*.ts" />
          <button class="btn btn-primary" :disabled="saving || !schedulePrompt.trim() || !(trigger === 'every' ? interval : pattern).trim()">Save schedule</button>
        </div>
      </form>
    </SGroup>
    <SGroup title="Running in the background" description="All schedules appear under Routines. Keep the project open in Dial unless a separate scheduler or background service is running.">
      <div v-if="runnerExit || runner?.phase === 'restarting' || runner?.phase === 'failed'" class="s-row">
        <div class="s-row-text">
          <div class="s-label"><span class="dot warn" /><b>{{ headline.title }}</b></div>
          <p class="s-desc">{{ headline.detail }}</p>
          <p v-if="runnerExit" class="s-desc">{{ runnerExit }}</p>
        </div>
      </div>
      <SRow v-if="service" label="Keep running after Dial quits" :description="[service.detail, service.installed && service.log && `Log: ${service.log}`].filter(Boolean).join(' ')">
        <SSwitch :model-value="service.installed" label="Keep running after Dial quits" :disabled="runnerBusy || !!servicePhase || !service.supported || (!service.installed && !schedules.length)" @update:model-value="setService" />
      </SRow>
      <div v-if="servicePhase" class="s-row" role="status"><span class="spinner" aria-hidden="true" /> {{ servicePhase }}</div>
      <div v-if="serviceError" class="s-row s-error" role="alert">{{ serviceError }}</div>
      <div class="s-row stacked">
        <div class="inline">
          <button class="s-link" :disabled="!runner?.log.length" @click="showLog = !showLog">{{ showLog ? "Hide log" : "Show log" }}</button>
          <button class="s-link" :disabled="!canStartRunner" title="A scheduler in a Terminal tab; it ends when the tab closes" @click="startRunner">Open in Terminal instead</button>
          <button class="s-link" :disabled="!canStartRunner" title="Run the schedules that are due right now, once, then stop" @click="runDueNow">Run due now</button>
        </div>
        <pre v-if="showLog" class="log">{{ runner?.log.join("\n") || "No output yet." }}</pre>
      </div>
    </SGroup>
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
<style scoped>
.prompt { height: auto; padding-block: 7px; resize: vertical; }
.dot { flex: none; display: inline-block; width: 7px; height: 7px; border-radius: 50%; background: var(--text-faint); }
.dot.on { background: var(--success); }
.dot.warn { background: var(--warning); }
.log { max-height: 220px; overflow: auto; margin: 0; padding: var(--space-sm) var(--space-sm-md); border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg); font-family: var(--font-mono); font-size: var(--text-xs); white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
