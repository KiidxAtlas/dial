<script setup lang="ts">
// Per-model settings, opened from the model picker. The engine supplies the rows, says which can
// take effect and validates each edit; this only draws them, with a real control for every kind.
import { computed, nextTick, onMounted, ref, useId } from "vue";
import LoadingRows from "./LoadingRows.vue";
import type { OpenSnapshot } from "../types";
import { applySettingsChange, engineCall, readable } from "../engineTools";
import { providerName } from "../modelName";
import Icon from "./Icon.vue";
import SChips from "./settings/SChips.vue";
import SCombo from "./settings/SCombo.vue";
import SRow from "./settings/SRow.vue";
import SSegmented from "./settings/SSegmented.vue";
import SSwitch from "./settings/SSwitch.vue";

type Row = {
  path: string; label: string; section: string; help: string;
  kind: "number" | "choice" | "toggle" | "switch" | "text" | "block" | "list" | "arguments";
  options: string[]; optional: boolean; value: string | null;
  range: { min: number; max: number; step: number; integer: boolean } | null;
  unsupported: string | null; needs: string | null;
};

const props = defineProps<{ snap: OpenSnapshot; provider: string; modelId: string; label: string }>();
const emit = defineEmits<{ close: [] }>();
const uid = useId();
const dialog = ref<HTMLDialogElement | null>(null);
const rows = ref<Row[]>([]);
const scope = ref("global");
const query = ref("");
const loading = ref(true);
const loadError = ref("");
const errors = ref<Record<string, string>>({});
const status = ref("");
const opened = ref(new Set<string>());
const argument = ref({ name: "", value: "" });
/** The long-text row being edited. Only Save sends it. */
const draft = ref<{ path: string; text: string } | null>(null);

const EVERYDAY = ["Reasoning", "Length", "Sampling", "Instructions"];
const EFFORTS = "capabilities.reasoning_efforts";
const WORDS: Record<string, string> = {
  xhigh: "Extra high",
  "max-tokens": "max_tokens",
  "max-completion-tokens": "max_completion_tokens",
  "openai-effort": "Effort levels",
  "openai-responses": "Effort levels (Responses API)",
  "anthropic-budget": "Token budget (Claude)",
  "anthropic-adaptive": "Adaptive (Claude)",
  "gemini-budget": "Token budget (Gemini)",
  "gemini-level": "Levels (Gemini)",
  "ollama-think": "Ollama thinking",
};

function sectionOf(row: Row) {
  if (row.section === "Context" || row.section === "Output") return "Length";
  return row.section.charAt(0) + row.section.slice(1).toLowerCase().replace("openrouter", "OpenRouter");
}
function word(row: Row, value: string) {
  if (row.kind === "toggle") return value === "true" ? "On" : "Off";
  const text = WORDS[value] ?? value.replace(/[-_]/g, " ");
  return WORDS[value] ? text : text.charAt(0).toUpperCase() + text.slice(1);
}
const choices = (row: Row) => [
  ...(row.optional ? [{ value: "", label: "Default" }] : []),
  ...row.options.map((value) => ({ value, label: word(row, value) })),
];
const segmented = (row: Row) => row.kind === "toggle" || (row.options.length <= 3 && row.path !== "capabilities.reasoning");
const items = (row: Row) => (row.value ? row.value.split(",").map((s) => s.trim()).filter(Boolean) : []);
// Effort levels describe the model, so a declared list is not a change made here.
const modified = (row: Row) => row.optional && row.value !== null && row.path !== EFFORTS;
const rowId = (path: string) => `${uid}-${path}`;
const nameOf = (path: string) => rows.value.find((r) => r.path === path)?.label ?? "that setting";

function describe(row: Row) {
  if (row.unsupported) return row.unsupported;
  if (row.kind === "arguments") return "Passed to the model's chat template. Numbers, true and false keep their type.";
  if (!row.range) return row.help;
  const { min, max } = row.range;
  return `${row.help} ${min.toLocaleString()} to ${max.toLocaleString()}.`;
}

const groups = computed(() => {
  const terms = query.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const by = new Map<string, Row[]>(EVERYDAY.map((title) => [title, []]));
  for (const row of rows.value) {
    // Nothing the user changes here could make such a row work, so it is only noise.
    if (row.unsupported && !row.needs && row.value === null) continue;
    const title = sectionOf(row);
    const text = `${title} ${row.label} ${row.help} ${row.path}`.toLowerCase();
    if (!terms.every((term) => text.includes(term))) continue;
    by.set(title, [...(by.get(title) ?? []), row]);
  }
  return [...by].filter(([, list]) => list.length).map(([title, list]) => ({
    title, rows: list, changed: list.filter(modified).length,
    fixed: EVERYDAY.includes(title) || terms.length > 0,
  }));
});

function toggleGroup(title: string) {
  const next = new Set(opened.value);
  if (!next.delete(title)) next.add(title);
  opened.value = next;
}

/** Shows the setting another one waits for, and puts the keyboard on it. */
async function goTo(path: string) {
  const row = rows.value.find((r) => r.path === path);
  if (!row) return;
  query.value = "";
  opened.value = new Set([...opened.value, sectionOf(row)]);
  await nextTick();
  const element = document.getElementById(rowId(path));
  element?.scrollIntoView({ block: "center" });
  element?.querySelector<HTMLElement>(".s-control :is(input, select, button)")?.focus();
}

// Fixed at open: a save must never follow the composer to another project.
const root = props.snap.workspace.root;
const target = () => ({ provider: props.provider, model_id: props.modelId });

async function load() {
  rows.value = (await engineCall<{ settings: Row[] }>("get_model_settings", target(), root)).settings;
}

// Edits show at once and save in order, so quick changes are neither dropped nor overwritten.
let queue = Promise.resolve();
let waiting = 0;
// An earlier edit in the queue still needs applying when a later one fails.
let unapplied = false;
const same = (a: string | null, b: string | null) =>
  a === b || (a !== null && b !== null && a.trim() !== "" && Number(a) === Number(b));

function save(path: string, text: string | null, exact = false) {
  const value = text?.trim() ? (exact ? text : text.trim()) : null;
  const row = rows.value.find((r) => r.path === path);
  if (row && same(value, row.value)) return;
  if (row) row.value = value;
  const label = row?.label ?? path.split(".").pop()!;
  const where = scope.value;
  delete errors.value[path];
  status.value = "Saving…";
  waiting += 1;
  queue = queue.then(() => commit(path, value, label, where));
}

async function commit(path: string, value: string | null, label: string, where: string) {
  let saved = false;
  try {
    await engineCall("set_model_setting", { ...target(), path, value, scope: where }, root);
    saved = unapplied = true;
  } catch (e) {
    errors.value[path] = readable(e);
  }
  waiting -= 1;
  if (waiting) return;
  try {
    await load();
    const now = rows.value.find((r) => r.path === path)?.value ?? null;
    status.value = !saved ? `${label} was not saved.`
      : where === "global" && value !== null && !same(now, value)
        ? `${label} saved everywhere, but this project keeps its own value.`
        : `${label} saved.`;
    if (!unapplied) return;
    const outcome = await applySettingsChange(props.snap);
    if (outcome === "unconfirmed") status.value = `${label} saved, but could not be applied yet.`;
    else {
      unapplied = false;
      if (outcome === "queued" && saved) status.value += " It applies after the current turn.";
    }
  } catch (e) {
    status.value = saved ? `${label} saved, but could not be applied yet: ${readable(e)}` : readable(e);
  }
}

function saveNumber(row: Row, event: Event) {
  const field = event.target as HTMLInputElement;
  const text = field.value.replace(/[,\s]/g, "");
  if (text) {
    const n = Number(text);
    const { min, max, integer } = row.range ?? { min: -Infinity, max: Infinity, integer: false };
    const problem = !Number.isFinite(n) ? "Enter a number"
      : integer && !Number.isInteger(n) ? "Enter a whole number"
      : n < min || n > max ? `Enter ${min.toLocaleString()} to ${max.toLocaleString()}` : "";
    if (problem) {
      errors.value[row.path] = problem;
      return;
    }
  }
  delete errors.value[row.path];
  save(row.path, text);
}

async function edit(row: Row) {
  draft.value = { path: row.path, text: row.value ?? "" };
  delete errors.value[row.path];
  await nextTick();
  document.getElementById(rowId(row.path))?.querySelector("textarea")?.focus();
}
async function closeDraft(path: string) {
  draft.value = null;
  await nextTick();
  document.getElementById(rowId(path))?.querySelector<HTMLElement>(".edit")?.focus();
}
/** Keeps the text open when the engine refuses it, so nothing typed is lost. */
async function saveDraft(row: Row) {
  const mine = draft.value;
  if (!mine) return;
  save(row.path, mine.text, true);
  await queue;
  if (!errors.value[row.path] && draft.value === mine) await closeDraft(row.path);
}
function resetRow(row: Row) {
  if (draft.value?.path === row.path) draft.value = null;
  save(row.path, null);
}
/** Escape leaves the text editor first, and never throws away changed text. */
function escape() {
  const row = rows.value.find((r) => r.path === draft.value?.path);
  if (!row || !draft.value) emit("close");
  else if (draft.value.text === (row.value ?? "")) void closeDraft(row.path);
  else status.value = `Save or cancel your changes to ${row.label} first.`;
}

function addArgument(row: Row) {
  const { name, value } = argument.value;
  if (!name.trim() || !value.trim()) {
    errors.value[row.path] = "Enter a name and a value";
    return;
  }
  if (!/^[\w-]+$/.test(name.trim())) {
    errors.value[row.path] = "Use letters, numbers, - and _ in the name";
    return;
  }
  delete errors.value[row.path];
  save(`${row.path}.${name.trim()}`, value);
  argument.value = { name: "", value: "" };
}

onMounted(async () => {
  dialog.value?.showModal();
  try {
    await load();
  } catch (e) {
    loadError.value = readable(e);
  } finally {
    loading.value = false;
  }
});
</script>

<template>
  <dialog ref="dialog" class="model-settings" :aria-labelledby="uid" @click.stop @cancel.prevent="escape" @keydown.esc.stop.prevent="escape">
    <header>
      <div>
        <h2 :id="uid">{{ label }}</h2>
        <p :title="`${provider}/${modelId}`">{{ providerName(provider) }}</p>
      </div>
      <button class="close" aria-label="Close model settings" @click="emit('close')"><Icon name="cross" :size="16" /></button>
    </header>
    <div class="bar">
      <input v-model="query" class="s-input find" type="search" aria-label="Find a setting" placeholder="Find a setting" spellcheck="false" />
      <div class="scope">
        <span>Save for</span>
        <SSegmented v-model="scope" label="Save for" :options="[{ value: 'global', label: 'Everywhere' }, { value: 'project', label: 'This project' }]" />
      </div>
    </div>
    <div class="body">
      <LoadingRows v-if="loading" label="Loading settings" :rows="5" />
      <p v-else-if="loadError" class="note error" role="alert">{{ loadError }}</p>
      <p v-else-if="!groups.length" class="note">No setting matches “{{ query }}”.</p>
      <section v-for="group in groups" :key="group.title" class="s-group" :aria-label="group.title">
        <h3 v-if="group.fixed">{{ group.title }}</h3>
        <h3 v-else>
          <button class="fold" :aria-expanded="opened.has(group.title)" @click="toggleGroup(group.title)">
            <Icon :name="opened.has(group.title) ? 'chevronDown' : 'chevronRight'" :size="13" />
            {{ group.title }}
            <span v-if="group.changed" class="s-tag">{{ group.changed }} changed</span>
          </button>
        </h3>
        <div v-if="group.fixed || opened.has(group.title)" class="s-card">
          <SRow
            v-for="row in group.rows" :id="rowId(row.path)" :key="row.path"
            :label="row.kind === 'arguments' ? 'Add a template argument' : row.label" :description="describe(row)" :modified="modified(row)"
            :reset-title="modified(row) ? `Reset ${row.label}` : undefined"
            :stacked="row.kind === 'list' || row.kind === 'arguments' || draft?.path === row.path"
            @reset="resetRow(row)"
          >
            <template #below-text>
              <button v-if="row.needs" class="s-link go" @click="goTo(row.needs)">Go to {{ nameOf(row.needs) }}</button>
              <p v-if="errors[row.path]" class="s-error" role="alert">{{ errors[row.path] }}</p>
            </template>
            <template v-if="!row.unsupported" #default>
              <SSwitch v-if="row.kind === 'switch'" :label="row.label" :model-value="row.value === 'true'" @update:model-value="save(row.path, String($event))" />
              <input
                v-else-if="row.kind === 'number'" class="s-input number" :aria-label="row.label" :inputmode="row.range?.integer ? 'numeric' : 'decimal'"
                placeholder="Default" :value="row.value ?? ''" :aria-invalid="!!errors[row.path]" @change="saveNumber(row, $event)"
              />
              <template v-else-if="row.kind === 'choice' || row.kind === 'toggle'">
                <SSegmented v-if="segmented(row)" :label="row.label" :model-value="row.value ?? ''" :options="choices(row)" @update:model-value="save(row.path, $event)" />
                <select v-else class="s-select" :aria-label="row.label" :value="row.value ?? ''" @change="save(row.path, ($event.target as HTMLSelectElement).value)">
                  <option v-for="option in choices(row)" :key="option.value" :value="option.value">{{ option.label }}</option>
                </select>
              </template>
              <div v-else-if="row.kind === 'list'" class="list">
                <SChips :model-value="items(row)" :label="row.label" :placeholder="row.path === 'tools' ? 'All tools. Add one to allow only those listed' : 'Add a name…'" @update:model-value="save(row.path, $event.join(', '))" />
                <div v-if="row.options.some((o) => !items(row).includes(o))" class="suggest">
                  <button v-for="option in row.options.filter((o) => !items(row).includes(o))" :key="option" :aria-label="`Add ${option} to ${row.label}`" @click="save(row.path, [...items(row), option].join(', '))">
                    <Icon name="plus" :size="10" /> {{ option }}
                  </button>
                </div>
              </div>
              <template v-else-if="row.kind === 'block'">
                <form v-if="draft?.path === row.path" class="long" @submit.prevent="saveDraft(row)">
                  <textarea v-model="draft.text" class="s-input" :aria-label="row.label" :aria-invalid="!!errors[row.path]" rows="6" />
                  <div class="actions">
                    <button class="add" type="button" @click="closeDraft(row.path)">Cancel</button>
                    <button class="add" type="submit">Save</button>
                  </div>
                </form>
                <button v-else class="add edit" :aria-label="`Edit ${row.label}`" @click="edit(row)">{{ row.value === null ? "Add" : "Edit" }}</button>
              </template>
              <form v-else-if="row.kind === 'arguments'" class="argument" @submit.prevent="addArgument(row)">
                <input v-model="argument.name" class="s-input" aria-label="Argument name" placeholder="Name" spellcheck="false" />
                <input v-model="argument.value" class="s-input" aria-label="Argument value" placeholder="Value" spellcheck="false" />
                <button class="add" type="submit">Add</button>
              </form>
              <SCombo v-else-if="row.options.length" custom :label="row.label" :model-value="row.value ?? ''" empty-label="Default" :options="row.options.map((value) => ({ value, label: value }))" @update:model-value="save(row.path, $event)" />
              <input v-else class="s-input" :aria-label="row.label" placeholder="Default" spellcheck="false" :value="row.value ?? ''" @change="save(row.path, ($event.target as HTMLInputElement).value)" />
            </template>
          </SRow>
        </div>
      </section>
    </div>
    <p class="note status" role="status">{{ status || "Changes save as you make them." }}</p>
  </dialog>
</template>

<style scoped>
.model-settings { position: fixed; inset: 0; margin: auto; width: min(720px, calc(100vw - 32px)); height: min(760px, calc(100dvh - 48px)); padding: 0; border: 1px solid var(--border); border-radius: 16px; background: var(--raised); color: var(--text); box-shadow: var(--shadow-pop); }
.model-settings[open] { display: flex; flex-direction: column; }
.model-settings::backdrop { background: var(--scrim); }
header { display: flex; align-items: flex-start; justify-content: space-between; gap: var(--space-sm); padding: var(--space-lg) var(--space-lg) var(--space-md); }
h2 { margin: 0; font-size: var(--text-lg); }
header p { margin: var(--space-xxs) 0 0; font-size: var(--text-xs); color: var(--text-muted); overflow-wrap: anywhere; }
.bar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: var(--space-sm); padding: 0 var(--space-lg) var(--space-md); border-bottom: 1px solid var(--border); }
.find { flex: 1 1 180px; max-width: 280px; }
.scope { display: flex; align-items: center; gap: var(--space-sm); font-size: var(--text-sm); color: var(--text-muted); }
.body { flex: 1; min-height: 0; overflow-y: auto; overscroll-behavior: contain; padding: var(--space-lg); container: settings-body / inline-size; }
.s-group { margin-top: var(--space-lg); }
.s-group:first-child { margin-top: 0; }
h3 { margin: 0 0 var(--space-sm); font-size: var(--text-sm); font-weight: 600; color: var(--text); }
.fold { display: flex; align-items: center; gap: var(--space-xs-sm); width: 100%; padding: var(--space-xs) 0; font: inherit; color: inherit; text-align: left; }
.go { margin-top: var(--space-xxs); color: var(--accent); }
.number { width: 120px; text-align: right; }
.number[aria-invalid="true"] { border-color: var(--danger); }
.list { width: 100%; }
.suggest { display: flex; flex-wrap: wrap; gap: var(--space-xs); margin-top: var(--space-sm); }
.suggest button { display: inline-flex; align-items: center; gap: var(--space-xxs); height: 24px; padding: 0 var(--space-sm); border: 1px dashed var(--border-strong); border-radius: var(--radius-sm); font-size: var(--text-xs); color: var(--text-muted); }
.suggest button:hover { background: var(--hover); color: var(--text); }
.argument { display: flex; gap: var(--space-sm); width: 100%; }
.argument input { flex: 1; }
.long { width: 100%; }
.long textarea { display: block; width: 100%; height: auto; padding: var(--space-sm); line-height: 1.5; resize: vertical; }
.actions { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: var(--space-sm); margin-top: var(--space-sm); }
.add { min-height: 28px; padding: 0 var(--space-md); border: 1px solid var(--border-strong); border-radius: var(--radius-sm); font-size: var(--text-sm); }
.add:hover { background: var(--hover); }
.note { margin: 0; font-size: var(--text-sm); color: var(--text-muted); }
.status { padding: var(--space-sm) var(--space-lg); border-top: 1px solid var(--border); }
.error { color: var(--danger); }
</style>
