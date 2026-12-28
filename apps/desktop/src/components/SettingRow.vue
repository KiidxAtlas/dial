<script setup lang="ts">
// One engine setting, drawn with the control that fits it: a switch, a choice, a stepper, a
// model or file picker. Text boxes are left for values no list can offer (URLs, variable names).
import { isExperiment } from "./settings/rowComparison";
import { computed, onMounted, ref, watch } from "vue";
import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Choice, OpenSnapshot, Setting, SettingScope } from "../types";
import { resetScope, resetTitle, sourceBadge } from "../settingScope";
import { models, resetSettingRow, saveSettingRow, settingsPage } from "../bridge";
import { APPROVAL_MODES } from "../approvalModes";
import { defaultModelOptions, textChoices, usableModels } from "../modelPicker";
import { ROW_TEXT, settingFeedback, settingOwner, settingRowKey } from "../settingsFeedback";
import { ui } from "../ui";
import SettingValue from "./SettingValue.vue";
import SRow from "./settings/SRow.vue";
import SSwitch from "./settings/SSwitch.vue";
import SSegmented from "./settings/SSegmented.vue";
import SCombo, { type ComboOption } from "./settings/SCombo.vue";
import SNumber from "./settings/SNumber.vue";
import SContextWindow from "./settings/SContextWindow.vue";
import SChips from "./settings/SChips.vue";
import SPath from "./settings/SPath.vue";

/** `pageScope`: where the page saves edits, so a project override can say it shadows them. */
const props = defineProps<{ setting: Setting; pageScope: SettingScope; resetAt?: SettingScope; snap: OpenSnapshot; foundOn?: string; comparisonOnly?: boolean }>();
const emit = defineEmits<{ locate: [] }>();

const badge = computed(() => sourceBadge(props.setting.source, props.pageScope));

const s = computed(() => props.setting);
const c = computed(() => props.setting.control);

const rowOwner = computed(() => settingOwner(props.snap));
const rowKey = (scope: SettingScope) => settingRowKey(rowOwner.value, scope, props.setting.key);
const lastReset = ref<{ editor: string; target: string }>();
function save(value: unknown, linked?: Record<string, unknown>) {
  const key = rowKey(props.pageScope);
  if (!linked && settingFeedback.rows[key] !== "saving" && JSON.stringify(value) === JSON.stringify(props.setting.value)) return;
  lastReset.value = undefined;
  void saveSettingRow(props.snap, props.setting, value, props.pageScope, linked);
}
function reset() {
  const where = props.resetAt ?? resetScope(props.setting.source, props.pageScope);
  lastReset.value = { editor: rowKey(props.pageScope), target: rowKey(where) };
  void resetSettingRow(props.snap, props.setting, where);
}

/** What happened to the last change of this row (see `settingsFeedback`). */
const status = computed(() => {
  const editor = rowKey(props.pageScope);
  const shown = settingFeedback.rows[lastReset.value?.editor === editor ? lastReset.value.target : editor];
  if (!shown) return null;
  const kind = shown === "failed" ? "bad" : shown === "restart" || shown === "unconfirmed" ? "warn" : shown === "saved" ? "ok" : undefined;
  return { text: ROW_TEXT[shown], kind } as const;
});

/** Credentials are set on the Providers page, not typed into a row. */
function manageProviders() {
  ui.settingsTab = "providers";
}

// ── Choices ──────────────────────────────────────────────────────────────────

/** `auto | on | off` selects store `"auto" | true | false`. */
const autoBool = computed(
  () => c.value.type === "select" && c.value.options.length === 3 && c.value.options.every((o) => ["auto", "on", "off"].includes(o.value)),
);
const selected = computed(() => {
  const v = s.value.value;
  return v === true ? "on" : v === false ? "off" : String(v ?? "");
});
function choose(v: string) {
  save(autoBool.value && v === "on" ? true : autoBool.value && v === "off" ? false : v);
}
/** Plain names for choices the engine lists by value only, the same words the composer uses. */
const NAMES: Record<string, Record<string, string>> = {
  approval: Object.fromEntries(APPROVAL_MODES.map((m) => [m.mode, m.label])),
  "sandbox.mode": { off: "Off", dev: "Dev", strict: "Strict" },
};
const options = computed<Choice[]>(() => {
  if (c.value.type !== "select") return [];
  const names = NAMES[s.value.key];
  const known = names
    ? c.value.options.map((o) => (o.label === o.value && names[o.value] ? { ...o, label: names[o.value] } : o))
    : c.value.options;
  return known.some((o) => o.value === selected.value) || !selected.value ? known : [{ value: selected.value, label: selected.value }, ...known];
});

const imageChoices = computed(() => c.value.type === "text" ? c.value.suggestions : []);
const imageOptions = computed(() => imageChoices.value.map((o) => ({ value: o.id ?? o.value, label: o.label, detail: o.value })));
function chooseImage(id: string) {
  const choice = imageChoices.value.find((o) => o.id === id);
  if (choice) save(choice.value, choice.with);
  else save(id);
}
/** Few short choices read best side by side. */
const segmented = computed(() => options.value.length <= 4 && options.value.reduce((n, o) => n + o.label.length, 0) <= 36);

// ── Numbers ──────────────────────────────────────────────────────────────────

const isAuto = computed(() => s.value.value === "auto");
const numeric = computed(() => {
  const v = Number(s.value.value);
  if (Number.isFinite(v) && s.value.value !== null && s.value.value !== "") return v;
  const d = Number(s.value.default);
  return Number.isFinite(d) && s.value.default !== "auto" ? d : c.value.type === "number" ? (c.value.min ?? 0) : 0;
});
/** Settings drawn as a slider: a level you set by ear rather than a count you type. */
const SLIDERS = new Set(["voice.tts.volume", "voice.stt.input_volume", "voice.stt.input_sensitivity"]);
const slider = computed(() => c.value.type === "number" && !c.value.auto && SLIDERS.has(s.value.key));
const sliding = ref<number | null>(null);
function slide(event: Event, commit: boolean) {
  const v = Number((event.target as HTMLInputElement).value);
  sliding.value = commit ? null : v;
  if (commit) save(v);
}
function autoMode(mode: string) {
  if (mode === "auto") save("auto");
  else save(numeric.value);
}

// ── Text ─────────────────────────────────────────────────────────────────────

const hint = computed(() => (c.value.type === "text" ? c.value.hint : "plain"));
const text = computed(() => (s.value.value == null ? "" : String(s.value.value)));
const defaultText = computed(() => (s.value.default == null ? "" : String(s.value.default)));
const emptyLabel = computed(() => (defaultText.value ? `Default (${defaultText.value})` : "Not set"));

/** Audio inputs as the engine's recorder names them; the browser list needs microphone access. */
const microphones = ref<ComboOption[]>([]);
const systemMicrophone = ref<string | null>(null);
onMounted(async () => {
  if (hint.value !== "microphone") return;
  try {
    if (isTauri()) {
      const found = await invoke<{ names: string[]; default: string | null }>("list_microphones");
      systemMicrophone.value = found.default;
      microphones.value = found.names.map((name) => ({ value: name, label: name, detail: name === found.default ? "System default" : undefined }));
      return;
    }
    const devices = await navigator.mediaDevices?.enumerateDevices();
    microphones.value = (devices ?? [])
      .filter((d) => d.kind === "audioinput" && d.label)
      .map((d) => ({ value: d.label, label: d.label }));
  } catch {
    /* The list stays empty; a typed name still works. */
  }
});
const choices = computed(() => textChoices(imageChoices.value, emptyLabel.value));
const mainOptions = computed(() => defaultModelOptions(models.value));
const mainValue = computed(() => {
  const matches = mainOptions.value.filter((m) => m.modelId === text.value);
  const provider = settingsPage.value?.settings.find((s) => s.key === "provider")?.value;
  return (provider ? matches.find((m) => m.provider === provider) : matches.length === 1 ? matches[0] : null)?.value ?? text.value;
});
function chooseText(value: string) {
  const model = s.value.key === "model" && mainOptions.value.find((m) => m.value === value);
  if (model) save(model.modelId, { provider: model.provider });
  else save(value);
}
const textEmptyLabel = computed(() => {
  if (hint.value === "microphone") return systemMicrophone.value ? `System default (${systemMicrophone.value})` : "System default";
  if (s.value.key === "model") return "Automatic";
  return choices.value.empty;
});

/** The list a text setting picks from, or `null` when it can only be typed. */
const textOptions = computed<ComboOption[] | null>(() => {
  if (c.value.type !== "text") return null;
  if (s.value.key === "model") return mainOptions.value;
  const given: ComboOption[] = choices.value.options.map((o) => ({ value: o.value, label: o.label, detail: o.label !== o.value ? o.value : undefined }));
  if (hint.value === "model") {
    const seen = new Set(given.map((o) => o.value));
    // The composer picker's list: catalog rows for providers that are not set up are left out.
    for (const m of usableModels(models.value, (m) => m.modelId === text.value)) {
      if (seen.has(m.modelId)) continue;
      seen.add(m.modelId);
      given.push({ value: m.modelId, label: m.label, group: m.configured ? "Yours" : m.provider, detail: m.label !== m.modelId ? m.modelId : undefined });
    }
    given.sort((a, b) => Number(b.group === "Yours") - Number(a.group === "Yours") || (a.group ?? "").localeCompare(b.group ?? ""));
    return given;
  }
  if (hint.value === "provider") {
    const names = [...new Set(models.value.map((m) => m.provider))].sort();
    return [...given, ...names.filter((n) => !given.some((g) => g.value === n)).map((n) => ({ value: n, label: n }))];
  }
  if (hint.value === "microphone") return [...microphones.value];
  return given.length ? given : null;
});

const draft = ref("");
watch(text, (v) => (draft.value = v), { immediate: true });
function commitText() {
  const v = draft.value.trim();
  if (hint.value === "url" && v && !/^[a-z][a-z\d+.-]*:\/\//i.test(v)) return (urlError.value = "Start with http:// or https://");
  urlError.value = "";
  save(v);
}
const urlError = ref("");

// ── Lists and tables ─────────────────────────────────────────────────────────

const list = computed(() => (Array.isArray(s.value.value) ? s.value.value.map(String) : []));
const editing = ref(false);
const structured = ref<unknown>(null);
const editorKey = computed(() => rowKey(props.pageScope));
const submission = ref<{ key: string; value: string }>();
const feedback = computed(() => settingFeedback.rows[editorKey.value]);
const submitted = computed(() => submission.value?.key === editorKey.value && feedback.value === "saving");
const entries = computed(() => {
  const v = s.value.value;
  if (Array.isArray(v)) return v.length;
  return v && typeof v === "object" ? Object.keys(v).length : 0;
});
function startEditing() {
  submission.value = undefined;
  structured.value = JSON.parse(JSON.stringify(s.value.value ?? (Array.isArray(s.value.default) ? [] : {})));
  editing.value = true;
}
function saveStructure() {
  if (submitted.value) return;
  if (JSON.stringify(structured.value) === JSON.stringify(s.value.value)) { editing.value = false; return; }
  submission.value = { key: editorKey.value, value: JSON.stringify(structured.value) };
  save(structured.value);
}
// Feedback and refreshed values can arrive in either order. Unlock immediately on
// settlement, but never dismiss a failed, unconfirmed or subsequently edited draft.
watch([editorKey, feedback, () => s.value.value], ([key, state, value]) => {
  const pending = submission.value;
  if (!pending) return;
  if (pending.key !== key || !state || state === "failed" || state === "unconfirmed") {
    submission.value = undefined;
  } else if (state !== "saving" && JSON.stringify(value) === pending.value) {
    submission.value = undefined;
    if (JSON.stringify(structured.value) === pending.value) editing.value = false;
  }
}, { flush: "post" });

const rawDefault = computed(() => !s.value.redacted && typeof s.value.default !== 'object' ? defaultText.value : '');
/** The default in the words the row's own control uses ("On", an option's label). */
const defaultHint = computed(() => {
  if (s.value.redacted) return '';
  const value = s.value.default;
  if (value == null || value === '') return 'Not set';
  if (typeof value === 'object') {
    const count = Object.keys(value).length;
    return count ? `${count} ${count === 1 ? 'entry' : 'entries'}` : 'None';
  }
  if (c.value.type === 'toggle' || typeof s.value.default === 'boolean') return rawDefault.value === 'true' ? 'On' : 'Off';
  if (rawDefault.value === 'auto') return 'Auto';
  return options.value.find((o) => o.value === rawDefault.value)?.label ?? rawDefault.value;
});
const showDefault = computed(() => !s.value.redacted && (s.value.modified || !!s.value.source || !!props.comparisonOnly));
const experiment = computed(() => {
  if (!isExperiment(s.value)) return null;
  // Describe the engine's shipped policy, not the user's current override.
  if (s.value.key === 'experimental.batch_approvals') return 'Experimental · Interactive runs only';
  if (s.value.key === 'experimental.horizon_kv') return 'Experimental · Apple Silicon MLX-LM only';
  if (s.value.default === true) return 'Experimental · On by default';
  if (s.value.default === false) return 'Experimental · Opt-in';
  return 'Experimental · May change or disappear';
});
const expandedDefault = computed(() => {
  if (!showDefault.value) return '';
  const value = s.value.default;
  if (value && typeof value === 'object' && Object.keys(value).length) return JSON.stringify(value, null, 2);
  return defaultHint.value.length > 32 ? defaultHint.value : '';
});
const keyHint = computed(() => `${s.value.key}${rawDefault.value ? ` · default ${rawDefault.value}` : ''}`);
const multiline = computed(() => s.value.key === "voice.live.instructions" && c.value.type === "text");
const stacked = computed(() => multiline.value || c.value.type === "list" || (c.value.type === "table" && editing.value));
/** Table descriptions go on about the raw editor, so the first sentence says what it is; lists
 *  are edited as chips, not comma-separated text. */
const description = computed(() => {
  const d = s.value.description;
  if (c.value.type === "list") return d.replace(/,? comma[- ]separated/gi, "");
  if (c.value.type !== "table") return d;
  return d.match(/^.*?[.;](?=\s|$)/)?.[0].replace(/;$/, ".") ?? d;
});
/** Lists of paths get a folder picker beside the text box. */
const folderList = computed(() => /(write|paths|dirs|folders|roots)$/.test(s.value.key));
</script>

<template>
  <SRow
    :label="s.label"
    :description="experiment ? undefined : description"
    :modified="!s.redacted && s.modified"
    :comparison="showDefault && defaultHint.length <= 32 ? `Default: ${defaultHint}` : undefined"
    :restart="s.restart"
    :stacked="stacked"
    :hint="keyHint"
    :status="status"
    :badge="badge"
    :reset-title="s.redacted ? undefined : resetTitle(s.source)"
    :found-on="foundOn"
    :data-setting="s.key"
    @reset="reset"
    @locate="emit('locate')"
  >
    <span v-if="comparisonOnly && !s.redacted" class="s-muted">{{ s.value === 'auto' ? 'Auto' : s.value }}</span>
    <button v-else-if="s.redacted" class="btn btn-secondary" title="Credentials are added, replaced and removed on the Providers page" @click="manageProviders">
      Manage in Providers
    </button>

    <SSwitch v-else-if="c.type === 'toggle'" :model-value="s.value === true" :label="s.label" @update:model-value="save" />

    <SCombo v-else-if="s.key === 'image.model' && c.type === 'text'"
      :model-value="selected" :options="imageOptions" :label="s.label" custom @update:model-value="chooseImage" />

    <template v-else-if="c.type === 'select'">
      <SSegmented v-if="segmented" :model-value="selected" :options="options" :label="s.label" @update:model-value="choose" />
      <SCombo v-else-if="options.length > 24" :model-value="selected" :options="options" :label="s.label" @update:model-value="choose" />
      <select v-else class="s-select" :value="selected" :aria-label="s.label" @change="choose(($event.target as HTMLSelectElement).value)">
        <option v-for="o in options" :key="o.value" :value="o.value">{{ o.label }}</option>
      </select>
    </template>

    <label v-else-if="slider && c.type === 'number'" class="slider">
      <input
        type="range"
        :min="c.min ?? 0"
        :max="c.max ?? 100"
        :step="c.step ?? 1"
        :value="sliding ?? numeric"
        :aria-label="s.label"
        :aria-valuetext="`${sliding ?? numeric}${c.unit ?? ''}`"
        @input="slide($event, false)"
        @change="slide($event, true)"
      />
      <span class="mono">{{ sliding ?? numeric }}{{ c.unit ?? "" }}</span>
    </label>

    <SContextWindow v-else-if="c.type === 'number' && c.auto && ['context_window', 'local_context_window', 'cloud_context_window'].includes(s.key)"
      :value="s.value" :min="c.min" :max="c.max" :label="s.label" @save="save" />

    <template v-else-if="c.type === 'number'">
      <SSegmented
        v-if="c.auto"
        :model-value="isAuto ? 'auto' : 'set'"
        :options="[{ value: 'auto', label: 'Auto' }, { value: 'set', label: 'Custom' }]"
        :label="`${s.label} mode`"
        @update:model-value="autoMode"
      />
      <SNumber
        v-if="!isAuto"
        :model-value="numeric"
        :min="c.min"
        :max="c.max"
        :step="c.step"
        :integer="c.integer"
        :unit="c.unit"
        :label="s.label"
        @update:model-value="save"
      />
    </template>

    <template v-else-if="c.type === 'text'">
      <SPath
        v-if="hint === 'program' || hint === 'file' || hint === 'folder'"
        :model-value="text"
        :kind="hint"
        :label="s.label"
        :empty-label="hint === 'program' ? 'Find automatically' : emptyLabel"
        @update:model-value="save"
      />
      <SCombo
        v-else-if="textOptions"
        :model-value="s.key === 'model' ? mainValue : text"
        :options="textOptions"
        :label="s.label"
        :empty-label="textEmptyLabel"
        custom
        @update:model-value="chooseText"
      />
      <textarea
        v-else-if="multiline"
        v-model="draft"
        class="s-input instructions"
        rows="3"
        :aria-label="s.label"
        placeholder="Use the built-in spoken style"
        @change="commitText"
      />
      <div v-else class="typed">
        <input
          v-model="draft"
          class="s-input"
          :class="{ mono: hint !== 'plain' }"
          spellcheck="false"
          :placeholder="hint === 'url' ? 'https://…' : hint === 'envVar' ? 'VARIABLE_NAME' : defaultText || 'Not set'"
          :aria-label="s.label"
          @change="commitText"
          @keydown.enter="commitText"
        />
        <p v-if="urlError" class="s-error">{{ urlError }}</p>
      </div>
    </template>

    <SChips v-else-if="c.type === 'list'" :model-value="list" :label="s.label" :folders="folderList" @update:model-value="save" />

    <template v-else-if="c.type === 'table' && !editing">
      <span class="s-muted count">{{ entries ? `${entries} ${entries === 1 ? "entry" : "entries"}` : "None" }}</span>
      <button class="btn btn-secondary" @click="startEditing">Edit…</button>
    </template>
    <form v-else class="table-edit" @submit.prevent="saveStructure">
      <fieldset :disabled="submitted">
        <SettingValue :value="structured" :label="s.label" @change="structured = $event" />
        <div class="actions">
          <button class="btn btn-secondary" type="button" @click="editing = false">Cancel</button>
          <button class="btn btn-primary" type="submit">{{ submitted ? 'Saving…' : 'Save' }}</button>
        </div>
      </fieldset>
    </form>
    <template #below-text>
      <p v-if="experiment" class="s-desc experiment"><strong>{{ experiment }}</strong><br>{{ s.description }}</p>
      <details v-if="expandedDefault" class="s-desc default-value">
        <summary>Default value</summary>{{ expandedDefault }}
      </details>
      <p v-if="badge?.hint" class="s-desc override">{{ badge.hint }}</p>
      <p v-if="s.key === 'model' && hint === 'model'" class="s-desc">The default for new chats. The model picker under the message box switches only the chat you are in.</p>
    </template>
  </SRow>
</template>

<style scoped>
.default-value, .experiment { overflow-wrap: anywhere; white-space: pre-wrap; }
.typed {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: var(--space-xs);
}
.typed .s-input {
  width: 240px;
}
.instructions {
  width: 100%;
  height: auto;
  padding: var(--space-sm) var(--space-sm-md);
  resize: vertical;
}
.slider {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.slider input {
  width: 180px;
  accent-color: var(--accent);
}
.slider span {
  width: 40px;
  text-align: right;
}
.count {
  font-size: var(--text-sm);
  white-space: nowrap;
}
.override {
  color: var(--accent);
}
.table-edit { width: 100%; }
.table-edit fieldset {
  min-width: 0;
  margin: 0;
  border: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: var(--space-sm-md);
  width: 100%;
}
.actions {
  display: flex;
  justify-content: flex-end;
  gap: var(--space-sm);
}
</style>
