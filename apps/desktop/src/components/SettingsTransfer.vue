<script setup lang="ts">
// Settings › Overview › Back up and move settings: export the saved Dial settings (no
// credentials) to a file, and import one after showing what changes (`settingsTransfer`).
import { computed, ref } from "vue";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { ask } from "../confirmation";
import { providerApi, settings, settingsFiles } from "../bridge";
import { applySettingsChange, engineCall, readable, settingsApplyNote } from "../engineTools";
import { buildExport, captureRestorePoint, importPlan, parseImport, preview, programPaths, restorePlan, type ImportItem, type RestorePoint, type TransferAccount } from "../settingsTransfer";
import type { OpenSnapshot, Setting, SettingScope } from "../types";
import { ui } from "../ui";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SSegmented from "./settings/SSegmented.vue";
import SSwitch from "./settings/SSwitch.vue";

const props = defineProps<{ snap: OpenSnapshot; rows: Setting[] }>();
const scopeOptions = [{ value: "global", label: "Everywhere" }, { value: "project", label: "This project" }];

const withProject = ref(false);
const busy = ref(false), error = ref(""), notice = ref("");

/** Providers with a sign-in or saved key on this computer. */
async function connectedAccounts(): Promise<TransferAccount[]> {
  const id = await providerApi.open(props.snap.workspace.root, () => {});
  try {
    const { providers, key_providers = [], endpoint_keys = [] } = await providerApi.list(id);
    return [...providers.filter((p) => p.signed_in), ...[...key_providers, ...endpoint_keys].filter((p) => p.key_saved)]
      .map((p) => ({ id: p.provider, name: p.name }));
  } finally {
    void providerApi.close(id).catch(() => {});
  }
}

async function exportSettings() {
  if (busy.value) return;
  error.value = notice.value = "";
  if (!props.rows.length) { error.value = "Engine settings load with the engine; try again once Dial is connected."; return; }
  busy.value = true;
  try {
    const rows = props.rows, project = withProject.value;
    const accounts = await connectedAccounts().catch(() => null);
    const file = buildExport(rows, project, new Date(), accounts ?? []);
    const count = Object.keys(file.settings).length + Object.keys(file.project ?? {}).length;
    const path = await saveDialog({ title: "Export Dial settings", defaultPath: "dial-settings.json", filters: [{ name: "Dial settings", extensions: ["json"] }] });
    if (!path) return;
    await settingsFiles.write(path, `${JSON.stringify(file, null, 2)}\n`);
    notice.value = `Exported ${count} setting${count === 1 ? "" : "s"} to ${path}. Credentials and hidden values are left out.${accounts ? "" : " The list of accounts to sign in to could not be read, so it is not included."}`;
  } catch (e) {
    error.value = `Could not export: ${readable(e)}`;
  } finally {
    busy.value = false;
  }
}

/** The file being imported, until applied or cancelled. */
const pending = ref<{ path: string; settings: Record<string, unknown>; project: Record<string, unknown> | null } | null>(null);
/** Imported program paths with no file here, and accounts from the file not connected here. */
const missing = ref(new Set<string>());
const signIns = ref<TransferAccount[]>([]);
const missingIn = (item: ImportItem) => programPaths(item.key, item.value).filter((path) => missing.value.has(path));
const part = ref<"settings" | "project">("settings");
const target = ref<SettingScope>("global");
const plan = computed<ImportItem[]>(() => (pending.value ? importPlan((part.value === "project" ? pending.value.project : pending.value.settings) ?? {}, props.rows) : []));
const applicable = computed(() => plan.value.filter((p) => p.kind === "change" || p.kind === "new"));
const KIND_TEXT: Record<ImportItem["kind"], string> = { change: "Changes", same: "Already set", new: "New key", secret: "Skipped: credential" };

async function chooseImport() {
  if (busy.value) return;
  busy.value = true;
  error.value = notice.value = "";
  try {
    const path = await openDialog({ title: "Import Dial settings", multiple: false, directory: false, filters: [{ name: "Dial settings", extensions: ["json"] }] });
    if (typeof path !== "string") return;
    const parsed = parseImport(await settingsFiles.read(path));
    const programs = [parsed.settings, parsed.project ?? {}].flatMap((values) => Object.entries(values).flatMap(([key, value]) => programPaths(key, value)));
    missing.value = new Set(programs.length ? await settingsFiles.missingPrograms([...new Set(programs)]) : []);
    // Unknown is shown as still to do: listing an account that is connected costs less than hiding one that isn't.
    const here = new Set(parsed.accounts.length ? (await connectedAccounts().catch(() => [])).map((a) => a.id) : []);
    signIns.value = parsed.accounts.filter((a) => !here.has(a.id));
    pending.value = { path, settings: parsed.settings, project: parsed.project };
    part.value = "settings";
    target.value = "global";
    if (!Object.keys(parsed.settings).length && parsed.project && Object.keys(parsed.project).length) {
      part.value = "project";
      target.value = "project";
    }
  } catch (e) {
    error.value = `Could not import: ${readable(e)}`;
  } finally {
    busy.value = false;
  }
}
function choosePart(next: "settings" | "project") {
  part.value = next;
  target.value = next === "project" ? "project" : "global";
}

async function applyImport() {
  const items = applicable.value, where = target.value;
  if (!items.length || busy.value) return;
  const destination = props.snap;
  const root = destination.workspace.root;
  const scope = { engineId: destination.engineId, sessionId: destination.sessionId };
  busy.value = true;
  error.value = notice.value = "";
  const failed: string[] = [];
  for (const item of items) {
    try {
      const reply = await engineCall("set_setting", { key: item.key, value: item.value, scope: where }, root, scope);
      if (reply?.saved !== true) throw new Error("Dial did not confirm the save");
    } catch (e) {
      failed.push(`${item.label}: ${readable(e)}`);
    }
  }
  const done = items.length - failed.length;
  const applied = done ? await applySettingsChange(destination) : null;
  const refreshed = done ? await settings.refresh(destination) : null;
  busy.value = false;
  notice.value = `Confirmed ${done} of ${items.length} setting${items.length === 1 ? "" : "s"} saved ${where === "project" ? `for ${destination.workspace.name}` : "for every project"}.${applied ? settingsApplyNote(applied) : ""}${refreshed === false ? " The settings page could not be refreshed." : ""}`;
  if (failed.length) error.value = `Saves not confirmed:\n${failed.join("\n")}`;
  else pending.value = null;
}

const RESTORE_STORAGE_PREFIX = "dial.settings.restorePoint.";
const restoreScope = ref<SettingScope>("global");
const restoreKey = computed(() => `${RESTORE_STORAGE_PREFIX}${restoreScope.value === "project" ? props.snap.workspace.root : "global"}`);
const restoreVersion = ref(0);
const savedRestorePoint = computed<RestorePoint | null>(() => {
  void restoreVersion.value;
  try {
    const raw = localStorage.getItem(restoreKey.value);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as RestorePoint;
    return parsed?.version === 1 && parsed.values && typeof parsed.values === "object" ? parsed : null;
  } catch {
    return null;
  }
});

function markRestorePoint() {
  if (busy.value) return;
  error.value = notice.value = "";
  if (!props.rows.length) { error.value = "Engine settings load with the engine; try again once Dial is connected."; return; }
  const point = captureRestorePoint(props.rows, restoreScope.value);
  const count = Object.keys(point.values).length;
  try {
    localStorage.setItem(restoreKey.value, JSON.stringify(point));
    restoreVersion.value++;
    notice.value = `Marked ${count} safe setting${count === 1 ? "" : "s"} as a restore point. Credentials, approvals and replay settings are excluded.`;
  } catch (e) {
    error.value = `Could not save restore point: ${readable(e)}`;
  }
}

async function previewRestorePoint() {
  const point = savedRestorePoint.value;
  if (!point || busy.value) return;
  error.value = notice.value = "";
  const items = restorePlan(point, props.rows).filter((p) => p.kind === "change" || p.kind === "new");
  if (!items.length) {
    notice.value = "Current settings already match this restore point.";
    return;
  }
  const summary = items.slice(0, 6).map((item) => `• ${item.label}: ${preview(item.current, 28)} → ${preview(item.value, 28)}`).join("\n");
  const extra = items.length > 6 ? `\n…and ${items.length - 6} more.` : "";
  const ok = await ask(
    `Restore ${items.length} setting${items.length === 1 ? "" : "s"} for ${point.scope === "project" ? props.snap.workspace.name : "every project"}?\n\n${summary}${extra}\n\nCredentials, approvals and replay settings are never changed.`,
    { title: "Restore saved settings?", kind: "warning", okLabel: `Restore ${items.length} setting${items.length === 1 ? "" : "s"}` },
  ).catch(() => false);
  if (!ok) return;
  pending.value = {
    path: `restore-point (${point.savedAt.slice(0, 10)})`,
    settings: point.scope === "global" ? point.values : {},
    project: point.scope === "project" ? point.values : null,
  };
  part.value = point.scope === "project" ? "project" : "settings";
  target.value = point.scope;
}
</script>

<template>
  <SGroup title="Back up and move settings" description="Export your saved Dial settings to a file, or import one on another computer or project. API keys, tokens and other hidden values are never exported or imported.">
    <SRow label="Restore point" :description="savedRestorePoint ? `Marked ${new Date(savedRestorePoint.savedAt).toLocaleString()} (${Object.keys(savedRestorePoint.values).length} safe settings). Credentials and permissions are never included.` : 'Mark your current working settings so you can preview and restore them later. Credentials and permissions are excluded.'">
      <SSegmented v-model="restoreScope" :options="scopeOptions" label="Restore point scope" :disabled="busy" />
      <button class="btn btn-secondary" :disabled="busy" @click="markRestorePoint">Mark restore point</button>
      <button v-if="savedRestorePoint" class="btn btn-secondary" :disabled="busy" @click="previewRestorePoint">Preview restore…</button>
    </SRow>
    <SRow label="Export" description="Values saved for every project, as a JSON file.">
      <span class="also"><SSwitch v-model="withProject" label="Include this project's settings" /> Include {{ snap.workspace.name }}</span>
      <button class="btn btn-secondary" :disabled="busy" @click="exportSettings">Export…</button>
    </SRow>
    <SRow v-if="!pending" label="Import" description="Shows what changes before anything is saved.">
      <button class="btn btn-secondary" :disabled="busy" @click="chooseImport">Import…</button>
    </SRow>
    <SRow v-else :label="`Import ${pending.path.split(/[\\/]/).pop()}`" stacked>
      <div class="import">
        <div class="controls">
          <SSegmented
            v-if="pending.project && Object.keys(pending.project).length"
            :model-value="part"
            :options="[{ value: 'settings', label: 'Everywhere values' }, { value: 'project', label: 'Project values' }]"
            label="Values to import"
            :disabled="busy"
            @update:model-value="choosePart($event as 'settings' | 'project')"
          />
          <span class="s-note">Save for</span>
          <SSegmented v-model="target" :options="scopeOptions" label="Save imported values for" :disabled="busy" />
        </div>
        <ul v-if="plan.length" class="plan">
          <li v-for="item in plan" :key="item.key" :class="item.kind">
            <span class="name" :title="item.key">{{ item.label }}</span>
            <span class="kind">{{ KIND_TEXT[item.kind] }}</span>
            <span v-if="item.kind === 'change'" class="values"><code>{{ preview(item.current) }}</code> → <code>{{ preview(item.value) }}</code></span>
            <span v-else-if="item.kind === 'new'" class="values"><code>{{ preview(item.value) }}</code></span>
            <span v-if="missingIn(item).length" class="missing">Program not found on this computer: {{ missingIn(item).join(", ") }}</span>
          </li>
        </ul>
        <p v-else class="s-note">This file has no settings to import.</p>
        <div class="actions">
          <button class="btn btn-secondary" :disabled="busy" @click="pending = null">Cancel</button>
          <button class="btn btn-primary" :disabled="busy || !applicable.length" @click="applyImport">
            {{ busy ? "Importing…" : `Import ${applicable.length} setting${applicable.length === 1 ? "" : "s"}` }}
          </button>
        </div>
      </div>
    </SRow>
    <SRow v-if="signIns.length" label="Accounts to connect" :description="`${signIns.map((a) => a.name).join(', ')}. Credentials are never in a settings file, so connect these again on this computer.`">
      <button class="btn btn-secondary" @click="signIns = []">Dismiss</button>
      <button class="btn btn-secondary" @click="ui.settingsTab = 'providers'">Open Providers</button>
    </SRow>
    <template #after>
      <p v-if="error" role="alert" class="s-note s-note-error">{{ error }}</p>
      <p v-if="notice" role="status" class="s-note">{{ notice }}</p>
    </template>
  </SGroup>
</template>

<style scoped>
.also { display: flex; align-items: center; gap: var(--space-xs-sm); font-size: var(--text-sm); color: var(--text-muted); }
.import { display: flex; flex-direction: column; gap: var(--space-sm-md); width: 100%; }
.controls { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm); }
.plan { margin: 0; padding: 0; list-style: none; max-height: 260px; overflow: auto; border: 1px solid var(--border); border-radius: var(--radius-sm); }
.plan li { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: var(--space-xxs) var(--space-sm-md); padding: 7px 10px; font-size: var(--text-sm); border-top: 1px solid var(--border); }
.plan li:first-child { border-top: none; }
.plan .name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text); }
.plan .kind { color: var(--text-faint); }
.plan .values { grid-column: 1 / -1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-muted); }
.plan .missing { grid-column: 1 / -1; overflow-wrap: anywhere; color: var(--text); }
.plan li.same, .plan li.secret { opacity: 0.6; }
.plan code { font-family: var(--font-mono); font-size: var(--text-xs); }
.actions { display: flex; justify-content: flex-end; gap: var(--space-sm); }
</style>
