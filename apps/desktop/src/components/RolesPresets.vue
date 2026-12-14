<script setup lang="ts">
// Model roles and presets: the terminal's Roles tab and /modelpreset.
import { computed, ref, watch } from "vue";
import { ask } from "../confirmation";
import type { ModelOption, OpenSnapshot } from "../types";
import { engine, models } from "../bridge";
import { ui } from "../ui";
import { isCurrentConversationModel } from "../conversationModelChoice";
import { chatRoleChoices, chatRoleLabel, rolePickerOptions, savedRoleRoute, type ChatRoleChoice, type RolePickerOption } from "../modelPicker";
import { readable } from "../engineTools";
import { embeddingCatalog, embeddingSetup, isOllamaModelListed, setupEmbeddingModel } from "../embeddingModels";
import { installPercent } from "../modelDownloadProgress";
import { imageModelLabel, type RoleModel } from "../imageModels";
import { readinessLabel, roleOffered, roleSelectable, verifyModelRole, withReadiness, type ModelRole, type Readiness } from "../roleInventory";
import ModelReadiness from "./ModelReadiness.vue";
import ModelPicker from "./ModelPicker.vue";
import { displayModelName, modelRowName } from "../modelName";
import {
  ROLES, applyPreset, assignChatRole, assignDecisionModel, assignListedRole, deletePreset, loadCompanionRoutes, loadRoleModels, presetsIn, readSettings, readinessRole, renamePreset, rolesIn, savePreset, unassignRole, validPresetName,
  isCompanionChatRole,
  type DecisionModel, type ListedRoleModel, type Preset, type Selection,
} from "../roles";
import SPage from "./settings/SPage.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SCombo, { type ComboOption } from "./settings/SCombo.vue";

const props = defineProps<{ snap: OpenSnapshot; companion?: boolean; description?: string }>();
const shownRoles = computed(() => props.companion ? [
  { id: "companion", label: "Conversation model", detail: "Handles Companion replies, status and routing. Falls back to the main model when unassigned.", chat: true },
  { id: "task", label: "Work model", detail: "Handles work Companion delegates to the shared Task role. Falls back to the main model for Companion when unassigned.", chat: true },
] : ROLES);

const live = computed(() => props.snap.connection.state === "live");
const root = computed(() => props.snap.workspace.root);
const loading = ref(false);
const error = ref("");
const roles = ref<Record<string, Selection>>({});
const presets = ref<Preset[]>([]);
const listed = ref<ListedRoleModel[]>([]);
const companionRoutes = ref<ListedRoleModel[]>([]);
const pickers = new Map<string, InstanceType<typeof ModelPicker>>();
const forRole = ref<Record<string, RoleModel[]>>({});
const busy = ref<string | symbol>("");
const decision = ref<{ rows: DecisionModel[]; notice: string; error: string }>({ rows: [], notice: "", error: "" });
const embeddingError = ref("");
const inventoryNotice = ref("");
const verifying = ref("");
/** `id` names the role row that was being assigned, when the check came from picking a model. */
const verificationError = ref<{ role: ModelRole; text: string; id?: string } | null>(null);
const setupReport = ref<{ text: string; failed: boolean } | null>(null);
const downloadId = Symbol("download-embedding");
let loadVersion = 0;

async function load(refresh = false) {
  if (!live.value) return;
  const project = root.value;
  const version = ++loadVersion;
  loading.value = true;
  error.value = "";
  try {
    const [flat, models, exact] = await Promise.all([
      readSettings(project), props.companion ? null : loadRoleModels(refresh, project),
      props.companion ? loadCompanionRoutes(refresh, project) : [],
    ]);
    if (version !== loadVersion) return;
    roles.value = rolesIn(flat);
    presets.value = presetsIn(flat);
    listed.value = models?.listed ?? [];
    companionRoutes.value = exact;
    forRole.value = models?.forRole ?? {};
    decision.value = models?.decision ?? { rows: [], notice: "", error: "" };
    embeddingError.value = models?.embeddingError ?? "";
    inventoryNotice.value = models?.notice ?? "";
    verificationError.value = null;
  } catch (e) {
    if (version === loadVersion) error.value = readable(e);
  } finally {
    if (version === loadVersion) loading.value = false;
  }
}
watch([live, root, () => props.snap.sessionId, () => props.snap.engineId], () => {
  ++loadVersion;
  loading.value = false;
  roles.value = {};
  presets.value = [];
  listed.value = [];
  companionRoutes.value = [];
  forRole.value = {};
  decision.value = { rows: [], notice: "", error: "" };
  embeddingError.value = "";
  inventoryNotice.value = "";
  verificationError.value = null;
  setupReport.value = null;
  void load();
}, { immediate: true });

const downloadable = computed(() => embeddingCatalog.filter(m => !isOllamaModelListed(m.name, forRole.value.embedding ?? [])));
const downloadChoice = ref("");
const downloadModel = computed(() => downloadable.value.find(m => m.name === downloadChoice.value) ?? downloadable.value[0]);

async function downloadEmbedding() {
  const model = downloadModel.value;
  if (!model || busy.value || embeddingSetup.name || loading.value || !live.value) return;
  const { sessionId, engineId } = props.snap;
  const project = root.value;
  const here = () => live.value && root.value === project && props.snap.sessionId === sessionId && props.snap.engineId === engineId;
  busy.value = downloadId;
  setupReport.value = null;
  try {
    const report = await setupEmbeddingModel(model.name, project);
    if (report === null || !here()) return;
    setupReport.value = { text: report, failed: false };
    // The pre-download scan may not contain this model yet.
    await load(true);
  } catch (e) {
    if (here()) setupReport.value = { text: readable(e), failed: true };
  } finally {
    busy.value = "";
  }
}

function browseEmbeddings() {
  ui.modelLibrarySection = "Embedding models";
  ui.settingsTab = "library";
}

const key = (provider: string, model: string) => JSON.stringify([provider, model]);
/** Only models that suit the role and are reachable now: downloaded, installed or provider-listed. */
const offered = <T extends RoleModel>(role: string, rows: T[]) => rows.filter(row => roleOffered(row, readinessRole(role)));
/**
 * Chat helper roles offer the composer's models. The role listing adds exact routes and
 * thinking levels for Companion without requiring a live probe on selection.
 */
const isConversation = (m: ModelOption) => isCurrentConversationModel(m, props.snap.model);
const companionOptions = computed(() => rolePickerOptions(models.value, companionRoutes.value, isConversation));
const companionSelection = (id: string) => savedRoleRoute(companionOptions.value, id, roles.value[id]);
const companionLabel = (id: string) => {
  const saved = roles.value[id];
  const { selected } = companionSelection(id);
  return saved ? [selected?.label ?? displayModelName(saved.model), saved.provider, selected?.routeLabel].filter(Boolean).join(' · ') : undefined;
};
const pickerDisabled = computed(() => !!busy.value || loading.value || !!verifying.value);
async function refreshCompanion() {
  const destination = props.snap;
  await load(true);
  if (root.value === destination.workspace.root && live.value) void engine.refreshModels(destination);
}
async function pickCompanion(id: string, option: RolePickerOption | null, level?: string) {
  const project = root.value;
  if (pickerDisabled.value) return;
  verificationError.value = null;
  if (!option) return roles.value[id] && busyWith(id, () => unassignRole(id, project));
  const row = helperRow({ option, row: option.row });
  const keep = roles.value[id]?.thinking;
  const thinking = level === 'default' ? null : level ?? (keep && row.thinking_levels.includes(keep) ? keep : null);
  return busyWith(id, () => assignChatRole(id, row, thinking ?? null, project));
}
const helperChoices = computed(() => chatRoleChoices(models.value, listed.value, isConversation));
const helperRow = (c: Pick<ChatRoleChoice<ListedRoleModel>, 'option' | 'row'>): ListedRoleModel =>
  c.row ?? { provider: c.option.provider, model_id: c.option.modelId, label: c.option.label, thinking_levels: [], sources: [] };
const helperRows = computed(() => helperChoices.value.map(helperRow));
const chatChoices = (role: string): ListedRoleModel[] => role === "decision" ? offered(role, decision.value.rows) : helperRows.value;
function findChat(role: string, s?: Selection | null) {
  return s ? chatChoices(role).find(m => m.provider === s.provider && m.model_id === s.model) : undefined;
}
const levels = (role: string, s?: Selection | null) => {
  const row = findChat(role, s);
  return row && (isCompanionChatRole(role) || roleSelectable(row, readinessRole(role))) ? (row.thinking_levels ?? []) : [];
};
const shortName = (s?: Selection | null) => (s ? findChat("", s)?.label ?? findChat("decision", s)?.label ?? findFor(s)?.label ?? s.model : "");
const statusRows = (role: string) => (role === 'image' || role === 'embedding' ? choicesFor(role) : chatChoices(role))
  .filter(row => row.role_readiness?.[readinessRole(role)] || row.setup_hint);
const showStatus = (id: string) => ['small', 'decision', 'image', 'embedding'].includes(id);

async function verify(role: ModelRole, row: RoleModel): Promise<Readiness | null> {
  if (verifying.value || loading.value || busy.value) return null;
  const version = loadVersion;
  verifying.value = key(row.provider, row.model_id);
  verificationError.value = null;
  try {
    const result = await verifyModelRole(role, row, root.value);
    if (!result || version !== loadVersion) return null;
    if (role === 'chat' && props.companion) companionRoutes.value = withReadiness(companionRoutes.value, row, role, result);
    else if (role === 'chat') listed.value = withReadiness(listed.value, row, role, result);
    else if (role === 'decision') decision.value.rows = withReadiness(decision.value.rows, row, role, result);
    else forRole.value[role] = withReadiness(forRole.value[role] ?? [], row, role, result);
    return result;
  } catch (e) {
    if (version === loadVersion) verificationError.value = { role, text: readable(e) };
    return null;
  } finally {
    verifying.value = "";
  }
}

/** A compatible model that has not been checked on its route is verified when picked. */
async function readyToAssign<T extends RoleModel>(id: string, row: T): Promise<T | null> {
  const role = readinessRole(id);
  if (roleSelectable(row, role)) return row;
  if (row.role_readiness?.[role]?.state !== "unverified") {
    const detail = row.role_readiness?.[role]?.detail ?? row.setup_hint;
    verificationError.value = { role, id, text: `${modelRowName(row)} needs setup before it can be the ${role} model${detail ? `: ${detail}` : "."}` };
    return null;
  }
  const result = await verify(role, row);
  if (!result) {
    if (verificationError.value?.role === role) verificationError.value.id = id;
    return null;
  }
  if (result.state !== "ready") {
    verificationError.value = { role, id, text: `${modelRowName(row)} didn't pass the ${role} check${result.detail ? `: ${result.detail}` : "."}` };
    return null;
  }
  return { ...row, role_readiness: { ...row.role_readiness, [role]: result } };
}

function groups<T extends RoleModel>(rows: T[]) {
  const by = new Map<string, T[]>();
  for (const m of rows) by.set(m.provider_label ?? m.provider, [...(by.get(m.provider_label ?? m.provider) ?? []), m]);
  return [...by.entries()].sort(([a], [b]) => a.localeCompare(b));
}
const choicesFor = (role: string) => offered(role, forRole.value[role] ?? []);
function groupsFor(role: string) {
  return groups(choicesFor(role));
}
function findFor(s: Selection) {
  return Object.values(forRole.value).flat().find((m) => m.provider === s.provider && m.model_id === s.model);
}
/** Whether the assigned model is missing from the role's list, so the dropdown still shows it. */
const offList = (role: string) => {
  const s = roles.value[role];
  return !!s && !choicesFor(role).some((m) => m.provider === s.provider && m.model_id === s.model);
};

async function busyWith(id: string, work: () => Promise<unknown>) {
  if (busy.value) return;
  busy.value = id;
  try {
    await work();
    await load();
  } finally {
    busy.value = "";
  }
}

function savedModelKey(role: string) {
  const assigned = roles.value[role];
  return assigned ? key(assigned.provider, assigned.model) : "";
}
/** One role's choices, folded by provider; an assignment no longer offered stays visible. */
function roleOptions(role: string, chat: boolean): ComboOption[] {
  const s = roles.value[role];
  const missing = s && (chat ? !findChat(role, s) : offList(role));
  const state = readinessRole(role);
  const detail = (m: RoleModel) => {
    if (isCompanionChatRole(role)) return undefined;
    const label = readinessLabel(m.role_readiness?.[state]);
    return label === "Unverified" ? "Checks when picked" : label || undefined;
  };
  const helper = chat && role !== "decision";
  return [
    ...(missing ? [{ value: savedModelKey(role), label: `${displayModelName(s.model)} (${s.provider}, not listed)` }] : []),
    ...(helper ? helperChoices.value.map((c) => ({
      value: key(c.option.provider, c.option.modelId),
      label: chatRoleLabel(c.option),
      group: c.group,
      detail: c.row ? detail(c.row) : undefined,
    })) : (chat ? groups(chatChoices(role)) : groupsFor(role)).flatMap(([group, list]) => list.map((m: RoleModel) => ({
      value: key(m.provider, m.model_id),
      label: role === "image" ? imageModelLabel(m) : modelRowName(m),
      group,
      detail: detail(m),
    })))),
  ];
}
/** The combo keeps showing the saved choice until the write and reload succeed. */
function pickRole(role: string, value: string, chat: boolean) {
  if (value === savedModelKey(role)) return;
  return chat ? pickModel(role, value) : pickFor(role, value);
}

async function pickModel(role: string, value: string) {
  const project = root.value;
  if (!value) return busyWith(role, () => unassignRole(role, project));
  const [provider, model] = JSON.parse(value) as [string, string];
  const found = findChat(role, { provider, model });
  const row = found && (isCompanionChatRole(role) ? found : await readyToAssign(role, found));
  const current = roles.value[role];
  // A level only carries over when the new model offers it.
  if (!row || root.value !== project) return;
  const keep = current?.thinking && row.thinking_levels?.includes(current.thinking) ? current.thinking : null;
  return busyWith(role, () => role === "decision" ? assignDecisionModel(row, keep, project) : assignChatRole(role, row, keep, project));
}
async function pickFor(role: string, value: string) {
  if (role === "embedding") setupReport.value = null;
  const project = root.value;
  if (!value) return busyWith(role, () => unassignRole(role, project));
  if (role !== "embedding" && role !== "image") return;
  const found = choicesFor(role).find((m) => key(m.provider, m.model_id) === value);
  const row = found && await readyToAssign(role, found);
  if (row && root.value === project) return busyWith(role, () => assignListedRole(role, row, project));
}
function pickLevel(role: string, level: string) {
  const s = roles.value[role];
  if (role === "decision") {
    const row = findChat(role, s);
    if (row) return busyWith(role, () => assignDecisionModel(row, level || null, root.value));
    return;
  }
  const row = findChat(role, s);
  if (row) return busyWith(role, () => assignChatRole(role, row, level || null, root.value));
}

// ── Presets ──
const main = computed<Selection | null>(() => {
  const m = props.snap.model;
  return m ? { provider: m.provider, model: m.modelId, ...(m.thinking ? { thinking: m.thinking } : {}) } : null;
});
const newName = ref("");
const nameProblem = computed(() => {
  const n = newName.value.trim();
  if (!n) return "";
  if (!validPresetName(n)) return "Start with a letter; use letters, digits, - or _ (no spaces)";
  if (presets.value.some((p) => p.name === n)) return "A preset with this name exists; use Update on it instead";
  return "";
});
function saveNew() {
  const n = newName.value.trim();
  if (!n || nameProblem.value || !main.value) return;
  return busyWith("save", async () => {
    if (await savePreset(n, main.value!, roles.value)) newName.value = "";
  });
}
async function update(p: Preset) {
  if (!main.value) return;
  if (!(await ask(`Replace ${p.name} with the current conversation model and roles?`, { title: "Update preset", okLabel: "Update" }))) return;
  return busyWith(p.name, () => savePreset(p.name, main.value!, roles.value));
}
async function remove(p: Preset) {
  if (!(await ask(`Delete the preset ${p.name}?`, { title: "Delete preset", kind: "warning", okLabel: "Delete" }))) return;
  return busyWith(p.name, () => deletePreset(p.name));
}
const renaming = ref("");
const renameTo = ref("");
function startRename(p: Preset) {
  renaming.value = p.name;
  renameTo.value = p.name;
}
function finishRename(p: Preset) {
  const to = renameTo.value.trim();
  renaming.value = "";
  if (!to || to === p.name) return;
  if (!validPresetName(to) || presets.value.some((x) => x.name === to)) return void ask(`“${to}” is not a free preset name.`, { title: "Rename preset" });
  return busyWith(p.name, () => renamePreset(p, to));
}
function use(p: Preset) {
  const { workspace, sessionId, engineId } = props.snap;
  if (sessionId && engineId != null) return busyWith(p.name, () => applyPreset(p, workspace.root, sessionId, engineId));
}
/** Whether the preset matches what is in use now. */
function inUse(p: Preset) {
  const same = (a?: Selection | null, b?: Selection | null) => !!a && !!b && a.provider === b.provider && a.model === b.model;
  const ids = new Set([...Object.keys(p.roles), ...Object.keys(roles.value)]);
  return same(p.main, main.value) && [...ids].every((id) => same(p.roles[id], roles.value[id]));
}
</script>

<template>
  <SPage :title="companion ? 'Companion' : 'Roles & presets'" :description="companion ? description : 'Dial hands background work to helper models. Pick one per role, then save the whole set as a preset to switch in one click.'">
    <template v-if="live" #actions>
      <button class="btn btn-secondary" :disabled="loading || !!busy || !!verifying" @click="companion ? refreshCompanion() : load(true)">{{ loading ? "Checking…" : "Check & refresh" }}</button>
    </template>
    <slot name="before-roles" />

    <SGroup v-if="!live"><div class="s-empty">Connect to the Dial engine to change roles.</div></SGroup>
    <SGroup v-else-if="error"><div class="s-empty bad">{{ error }}</div></SGroup>
    <template v-else>
      <SGroup v-if="!companion" title="Conversation">
        <SRow label="Main model" description="Chats and writes code with you">
          <span class="current">{{ snap.model?.label ?? "—" }}<span v-if="snap.model?.thinking" class="s-muted"> · {{ snap.model.thinking }}</span></span>
          <button class="btn btn-secondary" @click="ui.modelLibrarySection = 'Language models'; ui.settingsTab = 'library'">Change…</button>
        </SRow>
      </SGroup>

      <SGroup :title="companion ? 'Models' : 'Helper roles'">
        <p v-if="inventoryNotice" class="s-note inventory-notice">{{ inventoryNotice }}</p>
        <SRow v-for="r in shownRoles" :key="r.id" :label="r.label" :description="r.detail" :class="{ busy: busy === r.id }">
          <ModelPicker v-if="companion" :snap="snap" :ref="el => { if (el) pickers.set(r.id, el as InstanceType<typeof ModelPicker>); else pickers.delete(r.id); }"
            :role="{ label: r.label, options: companionOptions, selected: companionSelection(r.id).selected, savedLabel: companionLabel(r.id),
              thinking: roles[r.id]?.thinking, disabled: pickerDisabled, choose: (option, level) => pickCompanion(r.id, option, level) }"
            @refresh="refreshCompanion" />
          <template v-else-if="r.chat">
            <SCombo
              collapsible
              :model-value="savedModelKey(r.id)"
              :options="roleOptions(r.id, true)"
              :empty-label="r.id === 'decision' ? 'Unassigned (Small, then main)' : 'Unassigned'"
              :disabled="!!busy || loading || !!verifying"
              :label="companion ? r.label : `${r.label} model`"
              @update:model-value="pickRole(r.id, $event, true)"
            />
            <select
              v-if="!companion && levels(r.id, roles[r.id]).length"
              class="s-select level"
              :value="roles[r.id]?.thinking ?? ''"
              :disabled="!!busy || !!verifying"
              :aria-label="`${r.label} thinking`"
              @change="pickLevel(r.id, ($event.target as HTMLSelectElement).value)"
            >
              <option value="">Default thinking</option>
              <option v-for="l in levels(r.id, roles[r.id])" :key="l" :value="l">{{ l }}</option>
            </select>
          </template>
          <template v-else-if="r.id === 'embedding' || choicesFor(r.id).length">
            <SCombo
              collapsible
              :model-value="savedModelKey(r.id)"
              :options="roleOptions(r.id, false)"
              :empty-label="r.id === 'image' ? 'Unassigned (main model, when it makes images)' : 'Unassigned'"
              :disabled="!!busy || loading || !!verifying"
              :label="`${r.label} model`"
              @update:model-value="pickRole(r.id, $event, false)"
            />
          </template>
          <template v-else>
            <span class="current">{{ roles[r.id] ? `${shortName(roles[r.id])} · ${roles[r.id].provider}` : "Unassigned" }}</span>
            <button v-if="roles[r.id]" class="s-link danger" :disabled="!!busy || loading" @click="busyWith(r.id, () => unassignRole(r.id, root))">Clear</button>
          </template>
          <template v-if="showStatus(r.id) || verificationError?.id === r.id || (companion && companionSelection(r.id).ambiguous)" #below-text>
            <p v-if="companion && companionSelection(r.id).ambiguous" class="s-desc bad" role="alert">
              This saved model matches more than one provider, endpoint or account.
              <button class="s-link" :disabled="pickerDisabled" @click="pickers.get(r.id)?.open(roles[r.id]?.model)">Choose exact route</button>
            </p>
            <p v-if="r.id === 'embedding' && embeddingError" class="s-desc bad">Could not list embedding models: {{ embeddingError }}</p>
            <p v-if="r.id === 'decision' && decision.error" class="s-desc bad">Could not list decision models: {{ decision.error }}</p>
            <p v-if="r.id === 'decision' && decision.notice && decision.notice !== inventoryNotice" class="s-desc">{{ decision.notice }}</p>
            <p v-if="!r.chat && !loading && !choicesFor(r.id).length" class="s-desc">No compatible {{ r.id }} models downloaded or offered by your providers. Check &amp; refresh to discover them.</p>
            <details v-if="showStatus(r.id) && statusRows(r.id).length" class="role-status">
              <summary>{{ r.id === 'small' ? 'Chat model status (all chat helper roles)' : `${r.label} model status` }}</summary>
              <ul>
                <li v-for="m in statusRows(r.id)" :key="key(m.provider, m.model_id)">
                  <strong :title="m.model_id">{{ modelRowName(m) }}</strong> · {{ m.provider_label ?? m.provider }}
                  <ModelReadiness :model="m" :role="readinessRole(r.id)" :disabled="loading || !!busy || !!verifying"
                    :verifying="verifying === key(m.provider, m.model_id)" @verify="verify(readinessRole(r.id), m)" />
                </li>
              </ul>
            </details>
            <p v-if="verificationError && (verificationError.id ? verificationError.id === r.id : verificationError.role === readinessRole(r.id))" class="s-desc bad" role="alert">{{ verificationError.text }}</p>
            <button v-if="r.id === 'decision'" class="s-link" @click="ui.modelLibrarySection = 'Decision models'; ui.settingsTab = 'library'">Browse decision models</button>
          </template>
        </SRow>
        <SRow v-if="!companion" label="Local embedding models" description="Download a model through Ollama and assign it to the Embedding role.">
          <template #below-text>
            <button class="s-link" :disabled="busy === downloadId" @click="browseEmbeddings">Browse embedding models</button>
            <p v-if="embeddingSetup.name" class="s-desc" role="status">{{ embeddingSetup.name }} · {{ embeddingSetup.phase }}</p>
            <progress v-if="embeddingSetup.name" aria-label="Embedding model setup" :value="installPercent(embeddingSetup.phase)" max="100" />
            <p v-if="setupReport" class="s-desc setup-report" :class="{ bad: setupReport.failed }" role="status">{{ setupReport.text }}</p>
          </template>
          <template v-if="downloadModel">
            <select class="s-select" :value="downloadModel.name" aria-label="Embedding model to download" :disabled="!!busy || loading" @change="downloadChoice = ($event.target as HTMLSelectElement).value">
              <option v-for="m in downloadable" :key="m.name" :value="m.name">{{ m.name }} · {{ m.dims }} dims · {{ m.sizeMb }} MB</option>
            </select>
            <button class="btn btn-secondary" :disabled="!!busy || !!embeddingSetup.name || loading || !live" @click="downloadEmbedding">{{ embeddingSetup.name ? "Setting up…" : busy === downloadId ? "Refreshing…" : "Download & use" }}</button>
          </template>
          <span v-else class="s-muted">All suggested models are listed above.</span>
        </SRow>
        <template #after>
          <p v-if="companion" class="s-note">Assignments use the same roles as Models › Roles &amp; presets and take effect when the corresponding Companion engine starts.</p>
          <p v-else class="s-note">Roles save globally unless you’re changing an existing project embedding override. Clearing a project override unassigns it only in this project. Changes apply between turns.</p>
        </template>
      </SGroup>

      <SGroup v-if="!companion" title="Presets">
        <div v-if="!presets.length" class="s-empty">No presets yet. Save the current models below.</div>
        <div v-for="p in presets" :key="p.name" class="s-row" :class="{ busy: busy === p.name }">
          <div class="s-row-text">
            <input v-if="renaming === p.name" v-model="renameTo" class="s-input" :aria-label="`Rename ${p.name}`" @keydown.enter="finishRename(p)" @keydown.esc.stop="renaming = ''" @blur="finishRename(p)" />
            <div v-else class="s-label"><b>{{ p.name }}</b><span v-if="inUse(p)" class="s-tag ok">In use</span></div>
            <p class="s-desc">
              <template v-if="p.main">Main {{ shortName(p.main) }}<template v-if="p.main.thinking"> ({{ p.main.thinking }})</template></template>
              <template v-for="(s, id) in p.roles" :key="id"> · {{ id }} {{ shortName(s) }}</template>
            </p>
          </div>
          <div class="s-control">
            <button class="btn btn-primary" :disabled="!!busy || !snap.sessionId || snap.turnRunning" :title="snap.turnRunning ? 'Wait for the turn to end' : 'Use these models'" @click="use(p)">Apply</button>
            <button class="s-link" :disabled="!!busy" title="Replace with the current models" @click="update(p)">Update</button>
            <button class="s-link" :disabled="!!busy" @click="startRename(p)">Rename</button>
            <button class="s-link danger" :disabled="!!busy" @click="remove(p)">Delete</button>
          </div>
        </div>
        <form class="s-row" @submit.prevent="saveNew">
          <input v-model="newName" class="s-input grow" aria-label="New preset name" placeholder="Name, e.g. cheap-and-fast" :disabled="!!busy" :aria-invalid="!!nameProblem" />
          <button class="btn btn-secondary" :disabled="!newName.trim() || !!nameProblem || !!busy || !main">Save current as preset</button>
        </form>
        <template #after>
          <p v-if="nameProblem" class="s-note bad">{{ nameProblem }}</p>
          <p class="s-note">Role defaults are saved for every project. The conversation model and reasoning level change together on supported engines.</p>
        </template>
      </SGroup>
    </template>
    <slot />
  </SPage>
</template>

<style scoped>
/* Cards, rows and controls come from settings.css; only row state and sizes stay here. */
.bad { color: var(--danger); }
.busy { opacity: 0.6; }
.grow { flex: 1; min-width: 0; }
.current { font-size: var(--text-sm); }
.s-select.level { max-width: 150px; }
.setup-report { white-space: pre-line; overflow-wrap: anywhere; }
.inventory-notice { margin: var(--space-md) var(--space-lg); }
.role-status { margin: var(--space-xs-sm) 0; font-size: var(--text-sm); overflow-wrap: anywhere; }
.role-status summary { color: var(--text-muted); cursor: pointer; }
.role-status ul { list-style: none; padding: 0; margin: var(--space-xs-sm) 0 0; }
.role-status li { padding: var(--space-xs-sm) 0; border-top: 1px solid var(--border); }
.s-row:has(.role-status[open]) { align-items: flex-start; }
@media (max-width: 760px) {
  .s-row:has(.role-status[open]) { flex-direction: column; align-items: stretch; gap: var(--space-sm-md); }
  .s-row:has(.role-status[open]) :deep(.s-control) { max-width: none; justify-content: flex-start; }
}
</style>
