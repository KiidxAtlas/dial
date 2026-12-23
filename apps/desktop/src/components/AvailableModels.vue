<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { engine, models, runtimeProgress, runtimeSetup, snapshot } from "../bridge";
import { isCurrentConversationModel, useConversationModelChoice } from "../conversationModelChoice";
import { readable } from "../engineTools";
import { discoverImageModels } from "../imageModelDiscovery";
import { imageModelLabel, type ImageRoute, type RoleModel } from "../imageModels";
import { legacyInventoryNotice, libraryRoleOffered, pickerReadinessLabel, readInventory, roleSelectable } from "../roleInventory";
import ModelReadiness from "./ModelReadiness.vue";
import { modelRowName } from "../modelName";
import { buildPickerGroups, usableModels } from "../modelPicker";
import { assignListedRole } from "../roles";
import { typeSessionOnScreen } from "../savedTypes";
import type { ModelOption, OpenSnapshot } from "../types";
import { ui } from "../ui";

const props = defineProps<{ kind: 'chat' | 'image'; query: string; inventoryRevision?: number }>();
const image = computed(() => props.kind === 'image');
const name = computed(() => image.value ? 'image' : 'chat');
const live = computed(() => {
  const snap = snapshot.value;
  return snap?.connection.state === 'live' && snap.workspace ? snap as OpenSnapshot : null;
});
const chatSession = computed(() => {
  const snap = live.value;
  if (image.value || !snap?.sessionId || (ui.typeOpen && (ui.typeMode !== 'chat' || !typeSessionOnScreen()))) return null;
  return snap;
});
const { choose, changingEngine, settingUpEngineLabel } = useConversationModelChoice(() => mounted ? chatSession.value : null);
type ChatRow = RoleModel & { sources?: string[]; context_window?: number; reasoning?: boolean; vision?: boolean; local_engine?: ModelOption['localEngine'] };
const chatInventory = ref<ChatRow[] | null>(null);
const notice = ref('');
const imageRows = ref<RoleModel[]>([]);
const imageRoute = ref<ImageRoute | null>(null);
const selection = ref('');
const loading = ref(false);
const assigning = ref(false);
const error = ref('');
const busy = computed(() => assigning.value || changingEngine.value);
let mounted = false, loadVersion = 0;

async function load(refresh = false) {
  const snap = live.value;
  if (!snap) return;
  const id = ++loadVersion;
  loading.value = true;
  error.value = '';
  const stillHere = () => mounted && id === loadVersion && live.value?.workspace.root === snap.workspace.root && live.value.engineId === snap.engineId;
  try {
    if (image.value) {
      const result = await discoverImageModels(snap.workspace.root, refresh);
      if (stillHere() && image.value) {
        imageRows.value = result.rows;
        imageRoute.value = result.route;
        error.value = result.warning;
        notice.value = result.notice;
      }
    } else {
      const rows = await readInventory<ChatRow>(snap.workspace.root, 'chat', refresh);
      if (!stillHere()) return;
      chatInventory.value = rows?.filter(row => !!row.role_readiness?.chat) ?? null;
      notice.value = rows ? '' : legacyInventoryNotice;
      if (rows || (!refresh && models.value.length)) return;
      if (!await (refresh ? engine.refreshModels() : engine.discoverModels()) && stillHere()) {
        error.value = 'Could not request chat model discovery.';
      }
    }
  } catch (e) {
    if (stillHere()) error.value = readable(e);
  } finally {
    if (id === loadVersion) loading.value = false;
  }
}

onMounted(() => {
  mounted = true;
  watch([
    () => props.kind,
    () => live.value?.workspace.root,
    () => live.value?.engineId,
    () => live.value?.sessionId,
    () => props.inventoryRevision,
  ], ([kind, root, engineId, sessionId], [oldKind, oldRoot, oldEngineId, oldSessionId]) => {
    if (kind !== oldKind || root !== oldRoot || engineId !== oldEngineId || sessionId !== oldSessionId) {
      ++loadVersion;
      loading.value = false;
      error.value = '';
      notice.value = '';
      chatInventory.value = null;
      selection.value = '';
      imageRows.value = [];
      imageRoute.value = null;
    }
    if (root) void load();
  }, { immediate: true });
});
onBeforeUnmount(() => { mounted = false; ++loadVersion; });
watch(() => chatSession.value?.sessionId, () => { selection.value = ''; });

const key = (provider: string, id: string) => `${provider}\u0000${id}`;
const isCurrent = (row: (typeof models.value)[number]) => isCurrentConversationModel(row, chatSession.value?.model);
// The composer picker's model set; the role inventory only adds readiness to the routes it shows.
const chatModels = computed(() => usableModels(models.value, isCurrent).map((row): ModelOption => {
  const wire = chatByKey.value.get(key(row.provider, row.modelId));
  return wire?.role_readiness ? { ...row, roleReadiness: wire.role_readiness } : row;
}));
const chatGroups = computed(() => buildPickerGroups(chatModels.value, {
  query: props.query, filter: 'all', inlineLimit: Infinity, isCurrent,
}));
const availableImages = computed(() => imageRows.value.filter(row => libraryRoleOffered(row, 'image')));
const imageGroups = computed(() => {
  const words = props.query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const groups = new Map<string, RoleModel[]>();
  for (const row of availableImages.value) {
    const provider = row.provider_label ?? row.provider;
    const text = `${row.label} ${row.model_id} ${row.provider} ${provider}`.toLowerCase();
    if (!words.every(word => text.includes(word))) continue;
    if (!groups.has(provider)) groups.set(provider, []);
    groups.get(provider)!.push(row);
  }
  return [...groups].sort(([a], [b]) => a.localeCompare(b));
});
const chatByKey = computed(() => new Map(chatInventory.value?.map(row => [key(row.provider, row.model_id), row])));
const chatWire = (id: string) => chatByKey.value.get(id);
const groups = computed(() => image.value
  ? imageGroups.value.map(([title, rows]) => ({ title, choices: rows.map(row => ({ key: key(row.provider, row.model_id), label: [imageModelLabel(row), pickerReadinessLabel(row.role_readiness?.image)].filter(Boolean).join(" · "), disabled: false })) }))
  : chatGroups.value.map(({ title, rows }) => ({ title, choices: rows.map(row => {
    const id = key(row.provider, row.modelId);
    const wire = chatWire(id);
    const label = `${row.label} · ${row.provider}`;
    const state = pickerReadinessLabel(row.roleReadiness?.chat);
    return { key: id, label: state ? `${label} · ${state}` : label, disabled: wire ? !roleSelectable(wire, 'chat') : false };
  }) })));
const selectedReady = computed(() => groups.value.some(group => group.choices.some(row => row.key === selection.value && !row.disabled)));
const statusRows = computed(() => image.value ? [] : chatGroups.value
  .flatMap(group => group.rows.flatMap(row => chatWire(key(row.provider, row.modelId)) ?? []))
  .filter(row => row.role_readiness?.chat || row.setup_hint));

watch(groups, list => {
  if (!list.some(group => group.choices.some(row => row.key === selection.value))) selection.value = '';
});
const currentImage = computed(() => {
  const role = imageRoute.value?.role;
  if (!role) return '';
  return imageRows.value.find(row => key(row.provider, row.model_id) === key(role.provider, role.model))?.label || role.model;
});
const hasModels = computed(() => image.value ? availableImages.value.length > 0 : chatModels.value.length > 0);
const canSelect = computed(() => image.value ? !!live.value : !!chatSession.value);

async function useSelected() {
  if (!selectedReady.value || !canSelect.value || busy.value || loading.value) return;
  if (!image.value) {
    const row = chatGroups.value.flatMap(group => group.rows).find(row => key(row.provider, row.modelId) === selection.value);
    if (row) await choose(row);
    return;
  }
  const row = imageGroups.value.flatMap(([, rows]) => rows).find(row => key(row.provider, row.model_id) === selection.value);
  const snap = live.value;
  if (!row || !snap) return;
  const id = loadVersion;
  const here = () => mounted && image.value && id === loadVersion && live.value?.workspace.root === snap.workspace.root && live.value.engineId === snap.engineId && live.value.sessionId === snap.sessionId;
  assigning.value = true;
  error.value = '';
  try {
    if (await assignListedRole('image', row, snap.workspace.root) && here()) await load();
  } catch (e) {
    if (here()) error.value = readable(e);
  } finally {
    assigning.value = false;
  }
}
</script>

<template>
  <section class="available-models" :aria-label="`Available ${name} models`">
    <div class="heading">
      <h3>Available {{ name }} models</h3>
      <button v-if="live" class="btn btn-secondary" type="button" :aria-label="`Refresh ${name} models`" :disabled="loading || busy" @click="load(true)">
        {{ loading ? 'Refreshing…' : 'Refresh' }}
      </button>
    </div>
    <p v-if="!live">Open a project with a connected Dial engine to discover and select {{ name }} models.</p>
    <template v-else>
      <p v-if="image">{{ currentImage ? `Image role: ${currentImage}` : 'No image role assigned. Choose a model to use it for image generation.' }}</p>
      <p v-else-if="!chatSession">Open a conversation to select its chat model.</p>
      <p v-else>{{ chatSession.model?.label ? `Current chat model: ${chatSession.model.label} · ${chatSession.model.provider || "unknown provider"}. ` : '' }}{{ chatSession.turnRunning ? 'Your choice applies to the next turn.' : 'Your choice applies to this conversation only.' }}</p>
      <p v-if="notice">{{ notice }}</p>
      <p v-if="!image && runtimeSetup" role="status">Setting up {{ settingUpEngineLabel || runtimeSetup }}… {{ runtimeProgress }}</p>
      <p v-if="error" role="alert">{{ error }}</p>
      <p v-if="loading" role="status">{{ image ? 'Loading image models…' : 'Loading chat models…' }}</p>
      <p v-else-if="!hasModels && !error">{{ image ? 'No usable image generators found. Refresh to check your connected providers and local models.' : 'No chat models listed yet. Start a configured provider or download a model below, then click Refresh.' }}</p>
      <template v-if="hasModels">
        <div class="controls">
          <select v-model="selection" :aria-label="`Available ${name} model`" :disabled="!canSelect || loading || busy || !groups.length">
            <option value="" disabled>Choose a model…</option>
            <optgroup v-for="group in groups" :key="group.title" :label="group.title">
              <option v-for="row in group.choices" :key="row.key" :value="row.key" :disabled="row.disabled">{{ row.label }}</option>
            </optgroup>
          </select>
          <button class="btn btn-secondary" type="button" :disabled="!selectedReady || !canSelect || loading || busy" @click="useSelected">
            {{ settingUpEngineLabel ? `Setting up ${settingUpEngineLabel}…` : busy ? 'Applying…' : image ? 'Use for images' : 'Use in this chat' }}
          </button>
        </div>
        <p v-if="!groups.length">No available {{ name }} models match.</p>
        <details v-if="statusRows.length" class="status-list">
          <summary>{{ image ? 'Image' : 'Chat' }} model status</summary>
          <ul>
            <li v-for="row in statusRows" :key="key(row.provider, row.model_id)">
              <strong :title="row.model_id">{{ modelRowName(row) }}</strong> · {{ row.provider_label ?? row.provider }}
              <span v-if="row.role_readiness?.chat?.state === 'unverified'"> · Unverified<template v-if="row.role_readiness.chat.detail"> · {{ row.role_readiness.chat.detail }}</template></span>
              <ModelReadiness :model="row" :role="name" />
            </li>
          </ul>
        </details>
      </template>
    </template>
  </section>
</template>

<style scoped>
.available-models { display: grid; gap: var(--space-sm); margin: 12px 0 18px; }
.heading, .controls { display: flex; align-items: center; flex-wrap: wrap; gap: var(--space-sm); }
h3, p { margin: 0; }
h3 { font-size: var(--text-md); font-weight: 600; }
p { color: var(--text-muted); overflow-wrap: anywhere; }
p[role='alert'] { color: var(--danger); }
select {
  min-width: 0;
  color: var(--text);
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  padding: 6px 9px;
  font: inherit;
}
select { flex: 2 1 210px; }
.status-list { min-width: 0; overflow-wrap: anywhere; }
.status-list summary { color: var(--text-muted); cursor: pointer; }
.status-list ul { list-style: none; padding: 0; margin: var(--space-xs-sm) 0 0; max-height: 16rem; overflow: auto; }
.status-list li { padding: var(--space-xs-sm) 0; border-top: 1px solid var(--border); }
</style>
