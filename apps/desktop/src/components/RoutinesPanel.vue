<script setup lang="ts">
// Routines: prompts Dial runs for this project at set times ("weekdays at 8:00"). One panel for
// the sidebar's Routines dialog and Settings → Routines: list every saved schedule, switch
// routines (the project's scheduler) or a single routine on and off, add, edit and remove.
// The engine owns validation and timing (`add_schedule`, `list_schedules.next_run`); editing,
// pausing and resuming replace the saved definition in place (`add_schedule {replace:true}`).
import { computed, ref, watch } from "vue";
import ErrorNotice from "./ErrorNotice.vue";
import LoadingRows from "./LoadingRows.vue";
import { invoke } from "@tauri-apps/api/core";
import Icon from "./Icon.vue";
import SSwitch from "./settings/SSwitch.vue";
import { ask } from "../confirmation";
import { showToast, snapshot } from "../bridge";
import { engineCall, readable } from "../engineTools";
import { openScheduleLog } from "../commandRunner";
import { goToSession, listRoutines, type ListedRoutine } from "../sessionActions";
import { saveSchedule, schedulerHeadline, type SchedulerStatus } from "../schedules";
import { DAY_KEYS, daysLabel, lastRunLabel, nextLabel, normalizeDays, replaceRequest, routineTitle, takeTypeRoutine, timeLabel, upcoming, whenLabel, type DayKey, type ScheduleEntry } from "../routines";

const props = defineProps<{ root: string; live: boolean; active: boolean; revision?: number }>();

const emit = defineEmits<{ close: [] }>();
const routines = ref<ListedRoutine[]>([]);
const loading = ref(false);
const loadError = ref("");
const runner = ref<SchedulerStatus | null>(null);
const engineRunning = ref<boolean>();
const switching = ref(false);
const busyId = ref("");
const now = ref(Date.now());
const view = ref<"list" | "form">("list");
/** The routine being edited; null while creating one. */
const editing = ref<ScheduleEntry | null>(null);
const sourceType = ref("");

const prompt = ref("");
const times = ref<string[]>(["08:00"]);
const days = ref<DayKey[]>(["mon", "tue", "wed", "thu", "fri"]);
const approveAll = ref(false);
const saving = ref(false);

const MAX_TIMES = 8;
const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
const headline = computed(() => (void now.value, schedulerHeadline(runner.value, engineRunning.value)));
const ours = computed(() => headline.value.ours);
const running = computed(() => ours.value || engineRunning.value === true);
const unknown = computed(() => !ours.value && engineRunning.value == null);
const statusTitle = computed(() => {
  if (runner.value?.phase === 'running') return 'Routines are on';
  if (!unknown.value && !running.value && runner.value?.phase === 'stopped') return 'Routines are off';
  return headline.value.title;
});
/** Interval or file-watch schedules made in the terminal: only their prompt and access are edited here. */
const clockForm = computed(() => !editing.value || !!editing.value.at?.length);
const validTimes = computed(() => times.value.length > 0 && times.value.every(t => /^\d\d:\d\d$/.test(t)));
const preview = computed(() => upcoming([...new Set(times.value)], days.value, new Date(now.value)));
const canSave = computed(() => !!prompt.value.trim() && (!clockForm.value || (validTimes.value && days.value.length > 0)) && !saving.value && props.live);
const dayNames: Record<DayKey, string> = { mon: "M", tue: "T", wed: "W", thu: "T", fri: "F", sat: "S", sun: "S" };
const dayFull: Record<DayKey, string> = { mon: "Monday", tue: "Tuesday", wed: "Wednesday", thu: "Thursday", fri: "Friday", sat: "Saturday", sun: "Sunday" };

function runLog(entry: ScheduleEntry) {
  emit("close");
  void openScheduleLog(props.root, entry.id);
}
function viewChat(routine: ListedRoutine) {
  const id = routine.last_session_id;
  if (!id || snapshot.value?.workspace?.root !== props.root) return;
  emit("close");
  void goToSession({ id });
}

// Scope confirmations and late results to one opening, even on a round trip to the same root.
let scope: AbortSignal;
async function load() {
  const root = props.root;
  const signal = scope;
  if (!props.live) return;
  loading.value = true;
  loadError.value = "";
  try {
    const result = await listRoutines(root);
    if (signal.aborted) return;
    routines.value = result.schedules;
    runner.value = result.runner;
    engineRunning.value = result.engineRunning;
  } catch (e) {
    if (!signal.aborted) loadError.value = readable(e);
  } finally { if (!signal.aborted) loading.value = false; }
}

watch(() => props.revision, () => void load());

let timer: ReturnType<typeof setInterval> | undefined;
watch(() => [props.active, props.root, props.live] as const, ([active], _, onCleanup) => {
  const controller = new AbortController();
  scope = controller.signal;
  onCleanup(() => {
    controller.abort();
    clearInterval(timer);
  });
  runner.value = null;
  engineRunning.value = undefined;
  loading.value = saving.value = switching.value = false;
  busyId.value = loadError.value = "";
  routines.value = [];
  if (!active) return;
  now.value = Date.now();
  cancelForm();
  const draft = takeTypeRoutine(props.root, props.live);
  if (draft) {
    startCreate();
    sourceType.value = draft.typeId;
    prompt.value = draft.prompt;
  }
  void load();
  timer = setInterval(() => { now.value = Date.now(); }, 30_000);
}, { immediate: true });

function toggleDay(day: DayKey) {
  const next = days.value.includes(day) ? days.value.filter(d => d !== day) : [...days.value, day];
  days.value = DAY_KEYS.filter(d => next.includes(d));
}
function setDays(preset: "daily" | "weekdays" | "weekends") {
  days.value = preset === "daily" ? [...DAY_KEYS] : preset === "weekdays" ? ["mon", "tue", "wed", "thu", "fri"] : ["sat", "sun"];
}
const presetActive = (preset: "daily" | "weekdays" | "weekends") =>
  daysLabel(days.value) === { daily: "Every day", weekdays: "Weekdays", weekends: "Weekends" }[preset];
function addTime() {
  if (times.value.length < MAX_TIMES) times.value = [...times.value, "12:00"];
}
function removeTime(index: number) {
  times.value = times.value.filter((_, i) => i !== index);
}

function startCreate() {
  editing.value = null;
  prompt.value = "";
  times.value = ["08:00"];
  days.value = ["mon", "tue", "wed", "thu", "fri"];
  approveAll.value = false;
  view.value = "form";
}
function startEdit(entry: ScheduleEntry) {
  editing.value = entry;
  prompt.value = entry.prompt;
  times.value = entry.at?.length ? [...entry.at] : ["08:00"];
  days.value = entry.days?.length ? DAY_KEYS.filter(d => entry.days!.includes(d)) : [...DAY_KEYS];
  approveAll.value = entry.approval === "auto";
  view.value = "form";
}
function cancelForm() {
  view.value = "list";
  editing.value = null;
  sourceType.value = "";
}

function consent(root: string, signal: AbortSignal) {
  return ask(`Run this project's saved routines in the background while ${root} is open? Due routines may start immediately, with each one's saved tool approvals. Dial stops them when the project closes or the app quits; Settings → Routines can keep them running after Dial quits.`,
    { title: "Turn on routines", kind: "warning", okLabel: "Turn on", cancelLabel: "Not now" }, signal);
}
/** On runs the project's scheduler now and whenever the project opens; off stops it and stays off. */
async function setRunning(on: boolean) {
  const root = props.root;
  const signal = scope;
  if (switching.value || (on && !(await consent(root, signal))) || signal.aborted) return;
  switching.value = true;
  try {
    const args = { workspaceRoot: root, background: on };
    const result = on ? await invoke<SchedulerStatus>('scheduler_start', args) : await invoke<SchedulerStatus>('scheduler_stop', args);
    if (!signal.aborted) runner.value = result;
  } catch (e) { if (!signal.aborted) showToast(readable(e)); }
  finally { if (!signal.aborted) switching.value = false; }
  if (!signal.aborted) await load();
}

async function save() {
  if (!canSave.value) return;
  const root = props.root;
  const signal = scope;
  const entry = editing.value;
  saving.value = true;
  try {
    const at = [...new Set(times.value)];
    const chosen = normalizeDays(days.value);
    if (entry) {
      const request = clockForm.value
        ? replaceRequest(entry, { prompt: prompt.value.trim(), at, days: chosen, approve_all: approveAll.value })
        : replaceRequest(entry, { prompt: prompt.value.trim(), approve_all: approveAll.value });
      // Same consent summary as a new routine: an edit can change what runs unattended and with which access.
      const saved = await saveSchedule(request, root,
        summary => ask(summary.replace("Save this schedule", "Save changes to this routine"), { title: "Save routine", kind: "warning", okLabel: "Save changes" }, signal),
        () => engineCall("add_schedule", request, root));
      if (!saved || signal.aborted) return;
      showToast("Routine updated");
    } else {
      const draft = { prompt: prompt.value.trim(), at, ...(chosen.length ? { days: chosen } : {}), ...(approveAll.value ? { approve_all: true } : {}) };
      const saved = await saveSchedule(draft, root,
        summary => ask(summary, { title: "Save routine", kind: "warning", okLabel: "Save routine" }, signal),
        request => engineCall("add_schedule", request, root));
      if (!saved || signal.aborted) return;
      showToast("Routine saved");
    }
    cancelForm();
    await load();
    if (!signal.aborted && !loadError.value && !entry && !unknown.value && !running.value && runner.value?.background == null) await setRunning(true);
  } catch (e) { if (!signal.aborted) showToast(readable(e)); }
  finally { if (!signal.aborted) saving.value = false; }
}

/** Switch one routine off or back on; it keeps its definition, history and log. */
async function setPaused(entry: ScheduleEntry, paused: boolean) {
  const root = props.root;
  const signal = scope;
  if (busyId.value) return;
  busyId.value = entry.id;
  try {
    await engineCall("add_schedule", replaceRequest(entry, { paused }), root);
    if (!signal.aborted) await load();
  } catch (e) { if (!signal.aborted) showToast(readable(e)); }
  finally { if (!signal.aborted) busyId.value = ""; }
}

async function remove(entry: ScheduleEntry) {
  const root = props.root;
  const signal = scope;
  if (!(await ask(`Remove the routine “${routineTitle(entry.prompt)}” from ${root}? It stops running; its past results are kept in the run log.`, { title: "Remove routine", kind: "warning", okLabel: "Remove" }, signal)) || signal.aborted) return;
  try {
    await engineCall("remove_schedule", { id: entry.id, confirm: true }, root);
    if (!signal.aborted) await load();
  } catch (e) { if (!signal.aborted) showToast(readable(e)); }
}

const previewText = computed(() => preview.value.map(d => d.toLocaleString(undefined, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })).join(" · "));
const timesLabel = computed(() => [...new Set(times.value)].filter(t => /^\d\d:\d\d$/.test(t)).sort().map(t => timeLabel(t)).join(", "));
</script>

<template>
  <div class="routines-panel">
    <p v-if="!live" class="note" role="status">Connect to the project to see and change its routines.</p>
    <ErrorNotice v-else-if="loadError" title="Could not load routines" :error="loadError" safe="Saved routines are unchanged." :busy="loading" @retry="load" />

    <template v-if="live">
      <!-- Routines on or off: the project's scheduler. -->
      <div v-if="!loadError && !loading" class="status" :class="{ on: running }">
        <span class="dot" aria-hidden="true" />
        <span class="status-text" role="status">
          <b>{{ statusTitle }}</b>
          <span>{{ headline.detail }}</span>
        </span>
        <button v-if="unknown" type="button" class="link" @click="load">Retry</button>
        <SSwitch v-else :model-value="running" label="Run routines" :disabled="switching || (running && !ours)" @update:model-value="setRunning" />
      </div>

      <!-- Every saved routine. -->
      <section v-if="view === 'list' && !loadError" aria-label="Saved routines" class="list">
        <LoadingRows v-if="loading && !routines.length" label="Loading routines" />
        <p v-else-if="!routines.length" class="empty">No routines yet. Add one to have Dial do something at a set time, like a morning briefing.</p>
        <ul v-else class="cards">
          <li v-for="r in routines" :key="r.entry.id" class="card" :class="{ paused: r.entry.paused }">
            <div class="card-main">
              <span class="card-title" :title="r.entry.prompt">{{ routineTitle(r.entry.prompt) }}</span>
              <span class="card-when">{{ whenLabel(r.entry) }}</span>
              <span class="card-meta">
                <span v-if="r.entry.paused">Off</span>
                <span v-else-if="running && r.next_run != null">Next {{ nextLabel(r.next_run, now) }}</span>
                <span>{{ lastRunLabel(r.last_run, now) }}</span>
                <span>{{ r.access }}</span>
              </span>
            </div>
            <div class="card-actions">
              <button type="button" class="link" :disabled="!r.last_session_id" :title="r.last_session_id ? 'Open latest routine chat' : 'No chat available for this run'" @click="viewChat(r)">View</button>
              <button type="button" class="icon-btn" :aria-label="`Run log for ${routineTitle(r.entry.prompt)}`" title="Run log" @click="runLog(r.entry)"><Icon name="list" :size="14" /></button>
              <button type="button" class="icon-btn" :aria-label="`Edit ${routineTitle(r.entry.prompt)}`" title="Edit" @click="startEdit(r.entry)"><Icon name="pencil" :size="14" /></button>
              <button type="button" class="icon-btn" :aria-label="`Remove ${routineTitle(r.entry.prompt)}`" title="Remove" @click="remove(r.entry)"><Icon name="trash" :size="14" /></button>
              <SSwitch :model-value="!r.entry.paused" :label="`Run ${routineTitle(r.entry.prompt)}`" :disabled="busyId === r.entry.id" @update:model-value="on => setPaused(r.entry, !on)" />
            </div>
          </li>
        </ul>
        <button type="button" class="btn btn-primary add" @click="startCreate"><Icon name="plus" :size="14" /> New routine</button>
      </section>

      <!-- New or edited routine. -->
      <form v-if="view === 'form'" class="create" :aria-label="editing ? 'Edit routine' : 'New routine'" @submit.prevent="save">
        <p v-if="sourceType" class="note">Suggested by Type <b>{{ sourceType }}</b>. Review the prompt, timing and access before saving. This runs a project prompt, not the Type’s buttons.</p>
        <label class="field">
          <span>What should Dial do?</span>
          <textarea v-model="prompt" rows="4" required placeholder="Read my email and tell me the important ones, then today's news." />
        </label>

        <template v-if="clockForm">
          <div class="when">
            <fieldset class="field times">
              <legend>At</legend>
              <div v-for="(_, i) in times" :key="i" class="time-row">
                <input v-model="times[i]" type="time" required :aria-label="times.length > 1 ? `Time ${i + 1}` : 'Time'" />
                <button v-if="times.length > 1" type="button" class="icon-btn" :aria-label="`Remove time ${i + 1}`" title="Remove time" @click="removeTime(i)"><Icon name="cross" :size="12" /></button>
              </div>
              <button v-if="times.length < MAX_TIMES" type="button" class="link add-time" @click="addTime"><Icon name="plus" :size="12" /> Add time</button>
            </fieldset>
            <fieldset class="field days">
              <legend>On</legend>
              <div class="presets">
                <button v-for="p in (['weekdays', 'daily', 'weekends'] as const)" :key="p" type="button" class="chip" :aria-pressed="presetActive(p)" @click="setDays(p)">
                  {{ p === 'daily' ? 'Every day' : p === 'weekdays' ? 'Weekdays' : 'Weekends' }}
                </button>
              </div>
              <div class="daypicker">
                <button v-for="d in DAY_KEYS" :key="d" type="button" class="day" :aria-pressed="days.includes(d)" :aria-label="dayFull[d]" :title="dayFull[d]" @click="toggleDay(d)">{{ dayNames[d] }}</button>
              </div>
            </fieldset>
          </div>

          <p class="preview" role="status" aria-live="polite">
            <template v-if="!days.length">Pick at least one day.</template>
            <template v-else-if="!validTimes">Enter a time.</template>
            <template v-else>
              <b>{{ daysLabel(days) }} at {{ timesLabel }}</b> · {{ zone }}<br />
              <span class="muted">Next: {{ previewText }}</span>
            </template>
          </p>
        </template>
        <p v-else-if="editing" class="preview">Runs <b>{{ whenLabel(editing) }}</b>. Change this schedule's interval or file patterns with <code>/schedule</code> in the terminal.</p>

        <label class="check">
          <input v-model="approveAll" type="checkbox" />
          <span>Let it use every tool without asking
            <small>Off: it can read and search, but can't send, edit or delete anything. Connect your mail in Settings → Connectors so it can read email.</small>
          </span>
        </label>

        <div class="foot">
          <button type="button" class="btn btn-secondary" @click="cancelForm">Cancel</button>
          <button type="submit" class="btn btn-primary" :disabled="!canSave">{{ saving ? "Saving…" : editing ? "Save changes" : "Save routine" }}</button>
        </div>
      </form>
    </template>
  </div>
</template>

<style scoped>
.routines-panel { display: flex; flex-direction: column; gap: var(--space-md, 12px); }
.note, .empty { margin: 0; color: var(--text-muted); font-size: var(--text-sm); }
.note.error { color: var(--danger); overflow-wrap: anywhere; }
.status { display: flex; align-items: center; gap: var(--space-sm); padding: var(--space-sm) var(--space-sm-md, 10px); border-radius: var(--radius-md); background: color-mix(in srgb, var(--warning) 12%, transparent); font-size: var(--text-sm); }
.status.on { background: color-mix(in srgb, var(--accent) 10%, transparent); }
.status .dot { flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--warning); }
.status.on .dot { background: var(--accent); }
.status-text { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 1px; color: var(--text-muted); }
.status-text b { color: var(--text); font-weight: 600; }
.list { display: flex; flex-direction: column; gap: var(--space-sm); }
.cards { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: var(--space-xs-sm, 6px); }
.card { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm); padding: var(--space-sm) var(--space-sm-md, 10px); border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--surface); }
.card.paused .card-main { opacity: .6; }
.card-main { flex: 1 1 240px; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
.card-title { color: var(--text); font-weight: 500; overflow-wrap: anywhere; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
.card-when { color: var(--accent); font-size: var(--text-sm); }
.card-meta { display: flex; flex-wrap: wrap; gap: 2px var(--space-sm); color: var(--text-faint); font-size: var(--text-xs); }
.card-actions { display: flex; align-items: center; gap: var(--space-xs); margin-inline-start: auto; }
.card-actions .s-switch { margin-left: var(--space-xs); }
.add { align-self: flex-start; display: inline-flex; align-items: center; gap: var(--space-xs); }
.link { display: inline-flex; align-items: center; gap: 4px; padding: 2px 4px; border-radius: var(--radius-sm); color: var(--accent); font-size: var(--text-sm); background: none; }
.link:hover:not(:disabled) { text-decoration: underline; }
.link:disabled { color: var(--text-faint); }
.create { display: flex; flex-direction: column; gap: var(--space-md, 12px); }
fieldset { margin: 0; padding: 0; border: 0; min-width: 0; }
legend, .field > span { padding: 0; margin-bottom: 6px; color: var(--text-muted); font-size: var(--text-sm); font-weight: 500; }
.chip { display: inline-flex; align-items: center; gap: 5px; height: 28px; padding: 0 10px; border: 1px solid var(--border); border-radius: 999px; color: var(--text-muted); font-size: var(--text-sm); background: transparent; }
.chip:hover { background: var(--hover); color: var(--text); }
.chip[aria-pressed="true"] { border-color: var(--accent); color: var(--accent); background: color-mix(in srgb, var(--accent) 10%, transparent); }
.field { display: flex; flex-direction: column; }
textarea, input[type="time"] { width: 100%; box-sizing: border-box; padding: 8px 10px; border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--surface); color: var(--text); font: inherit; }
textarea { resize: vertical; min-height: 84px; line-height: 1.45; }
textarea:focus, input[type="time"]:focus { outline: 2px solid color-mix(in srgb, var(--accent) 50%, transparent); outline-offset: 0; border-color: var(--accent); }
.when { display: flex; gap: var(--space-md, 12px); align-items: flex-start; flex-wrap: wrap; }
.times { width: 160px; gap: 6px; }
.time-row { display: flex; align-items: center; gap: 4px; }
.add-time { align-self: flex-start; }
.days { flex: 1; min-width: 240px; }
.presets { display: flex; gap: 6px; margin-bottom: 8px; }
.daypicker { display: flex; gap: 6px; }
.day { width: 32px; height: 32px; border-radius: 50%; border: 1px solid var(--border); color: var(--text-muted); font-size: var(--text-sm); font-weight: 600; background: transparent; }
.day:hover { background: var(--hover); }
.day[aria-pressed="true"] { border-color: var(--accent); background: var(--accent); color: var(--on-accent); }
.preview { margin: 0; padding: var(--space-sm) var(--space-sm-md, 10px); border-radius: var(--radius-md); background: var(--surface); font-size: var(--text-sm); color: var(--text); line-height: 1.5; }
.muted { color: var(--text-muted); }
.check { display: flex; gap: var(--space-sm); align-items: flex-start; font-size: var(--text-sm); color: var(--text); }
.check input { margin-top: 3px; }
.check small { display: block; margin-top: 2px; color: var(--text-faint); font-size: var(--text-xs); }
.foot { display: flex; justify-content: flex-end; gap: var(--space-sm); }
button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
</style>
