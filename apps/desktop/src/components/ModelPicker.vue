<script setup lang="ts">
// The model switcher in the composer, like `/model` in a terminal agent: search, pick, and set
// how hard the model thinks. The choice applies to this session.
import { computed, nextTick, onUnmounted, ref, toRef, useId, watch } from "vue";
import type { LocalModelRemoval, ModelOption, OpenSnapshot } from "../types";
import { dismissToast, engine, models, runtimeProgress, runtimeSetup, settings, settingsPage, showToast } from "../bridge";
import { changeSession, engineCall, loadModes, modes, READ_ONLY_TOOLS_LABEL } from "../engineTools";
import { focusComposer, ui } from "../ui";
import { transfer, pending as transferPending, progress, cancelTransfer, pollError, cancelError } from "../modelTransfer";
import { buildPickerGroups, chatReadiness, chosenModel, isOnDeviceModel, modelDefault, modelDefaultHint, modelKey, pickerProviders, sessionReasoning, unavailableForChat, usableModels } from "../modelPicker";
import { isFavoriteModel, recentModelKeys, rememberRecentModel, toggleFavoriteModel, useForNewChats } from "../modelPreferences";
import { displayModelName, friendlyModelName, providerName } from "../modelName";
import { engineName, engineOptionLabel, isCurrentConversationModel, useConversationModelChoice } from "../conversationModelChoice";
import { lastRequestLabel, selectedRoute, type RequestObservation } from '../setupState';
import { pickerReadinessLabel } from "../roleInventory";
import { normalizeArrowKey } from "../macKeys";
import Icon from "./Icon.vue";
import LoadingRows from "./LoadingRows.vue";
import AnthropicBilling from "./AnthropicBilling.vue";
import ModelSettings from "./ModelSettings.vue";
import ModesMenu from "./ModesMenu.vue";
import PiperVoiceSetup from "./PiperVoiceSetup.vue";
import SettingRow from "./SettingRow.vue";
import type { RolePickerOption } from "../modelPicker";
const props = defineProps<{ snap?: OpenSnapshot; widget?: {
  options: ModelOption[];
  current: [string, string] | null;
  loading: boolean;
  working: boolean;
  choose: (option: ModelOption) => void;
}; role?: {
  label: string;
  options: RolePickerOption[];
  selected?: RolePickerOption;
  savedLabel?: string;
  thinking?: string | null;
  disabled: boolean;
  choose: (option: RolePickerOption | null, thinking?: string) => Promise<unknown>;
} }>();
const emit = defineEmits<{ refresh: []; close: [] }>();
const titleId = useId();
const roleOpen = ref(false);
const opened = computed({
  get: () => props.widget ? true : props.role ? roleOpen.value : ui.modelPickerOpen,
  set: (value) => { if (props.widget) { if (!value) emit('close'); } else if (props.role) roleOpen.value = value; else ui.modelPickerOpen = value; },
});
const fallback = 'Main model (fallback)';
const savingRole = ref(false);
const trigger = ref<HTMLButtonElement | null>(null);

const dialog = ref<HTMLDialogElement | null>(null);
const search = ref<HTMLInputElement | null>(null);
const query = ref("");
const active = ref(0);
const filter = props.role || props.widget ? ref('all') : toRef(ui, 'modelPickerFilter');
const expandedProviders = ref<Set<string>>(new Set());
const onDeviceOnly = computed(() => filter.value === "on-device");
const favoritesOnly = computed(() => filter.value === "favorites");
const canFavorite = computed(() => !props.role && props.snap?.connection.state === "live");
const details = ref<{ row: ModelOption; plan?: LocalModelRemoval; error?: string } | null>(null);
const managing = ref(false);
const page = ref<"model" | "modes" | "voice">("model");
const speechProgram = computed(() => settingsPage.value?.settings.find(s => s.key === "voice.tts.backend"));
const voiceHint = computed(() => props.snap?.voice.phase === "off"
  ? "Choose how Dial reads replies aloud."
  : "Restart voice mode to hear the new voice.");
function showModes() {
  if (props.snap?.connection.state !== 'live') return;
  page.value = "modes";
  open();
}
defineExpose({ showModes, open });
/** Read-only session modes, named next to the model so it is clear Dial won't change files. */
const activeModes = computed(() => {
  const m = props.snap?.connection.state === "live" ? modes.value : null;
  if (!m) return [];
  return [m.plan && "Plan", m.modes.vibe && READ_ONLY_TOOLS_LABEL].filter((x): x is string => !!x);
});
// Modes can change from the menu, a slash command or another client; re-read between turns.
watch(
  () => [props.snap?.sessionId, props.snap?.connection.state, props.snap?.turnRunning] as const,
  ([, state, running]) => !props.role && state === "live" && !running && void loadModes(),
  { immediate: true },
);

const tuning = ref<ModelOption | null>(null);
const canTune = computed(() => !props.role && !props.widget && props.snap?.connection.state === "live");
watch([() => props.snap?.workspace.root, () => props.snap?.sessionId], () => { tuning.value = null; });

async function inspectModel(row: ModelOption) {
  if (!props.snap) return;
  const root = props.snap.workspace.root;
  details.value = { row };
  const request = details.value;
  try {
    const plan = await engine.localModelDetails(root, row.modelId);
    if (details.value === request) details.value = { row, plan };
  } catch (error) {
    if (details.value === request) details.value = { row, error: String(error) };
  }
}

async function removeModel() {
  const selected = details.value;
  if (!props.snap || !selected?.plan || managing.value || cannotRemove(selected.row)) return;
  managing.value = true;
  try {
    if (await engine.removeLocalModel(props.snap.workspace.root, selected.row.modelId, selected.plan) && details.value === selected) details.value = null;
  } catch (error) {
    if (details.value === selected) details.value = { ...selected, error: String(error) };
  } finally {
    managing.value = false;
  }
}

function cannotRemove(row: ModelOption) {
  if (props.snap?.connection.state !== "live") return "Connect to Dial to remove models.";
  if (props.snap.turnRunning) return "Wait for the running turn to finish.";
  if (isCurrent(row) || isCurrentConversationModel(row, applied.value) || row.configured) return "Switch away from this model and remove it from Dial’s configuration before deleting it.";
  return "";
}

watch([() => props.snap?.workspace.root, () => props.snap?.sessionId, filter, opened], () => { details.value = null; });

/** What the engine runs now. `current` is the user's choice, which may wait for the turn to end. */
const applied = computed(() => props.snap?.model ?? null);
const current = computed(() => chosenModel(props.snap, models.value));
const choiceWaits = computed(() => !!props.snap?.turnRunning && !!(props.snap.pendingChanges?.model || props.snap.pendingChanges?.thinking));
/** The `model` setting: what new sessions start with (Settings › Overview › Default model). */
const defaultModel = computed(() => modelDefault(settingsPage.value?.settings.find(s => s.key === "model")));
const canBeDefault = computed(() => !!current.value && !!defaultModel.value &&
  ![modelKey(current.value), current.value.modelId].includes(defaultModel.value.route ?? ''));
watch(() => ui.modelPickerOpen, (open) => {
  if (!props.role && open && !settingsPage.value && props.snap?.connection.state === "live" && !props.snap.historyLoading) void settings.load(props.snap);
});
function openModelSettings(tab: "" | "providers" | "library" | "roles") {
  close(false);
  if (tab === "library") ui.modelLibrarySection = "Language models";
  ui.settingsTab = tab;
  ui.settingsOpen = true;
}
function manageModels(event: Event) {
  const tab = (event.currentTarget as HTMLSelectElement).value;
  if (tab === "providers" || tab === "library" || tab === "roles") openModelSettings(tab);
}
const lastRequest = ref<RequestObservation | null>(null);
watch([
  () => props.snap?.workspace.root, () => props.snap?.sessionId, () => props.snap?.engineId,
  () => applied.value?.provider, () => applied.value?.modelId, () => props.snap?.connection.state,
  () => ui.modelPickerOpen, () => props.snap?.turnRunning,
], async ([root, sessionId, engineId, provider, modelId, state, open], old, cleanup) => {
  const [oldRoot, oldSession, oldEngine, oldProvider, oldModel, oldState] = old ?? [];
  // The title stays useful after the picker closes, but must not show another session's evidence.
  if (root !== oldRoot || sessionId !== oldSession || engineId !== oldEngine || provider !== oldProvider || modelId !== oldModel || state !== oldState) lastRequest.value = null;
  if (props.role || !root || !sessionId || !open || state !== 'live') return;
  let active = true;
  cleanup(() => { active = false; });
  try {
    const data = await engineCall<{session_id: string; last_request: RequestObservation | null}>('evidence', {action: 'model_request'}, root, { sessionId, engineId });
    if (active && data.session_id === sessionId) lastRequest.value = data.last_request;
  } catch { /* Older engines have no request evidence. */ }
}, { immediate: true });
const usable = computed(() => props.snap?.connection.state === "live" || props.snap?.connection.state === "preview");
const isCurrent = (m: ModelOption) => props.widget
  ? m.provider === props.widget.current?.[0] && m.modelId === props.widget.current?.[1]
  : props.role ? m === props.role.selected : isCurrentConversationModel(m, current.value);
const roleOption = (m: ModelOption) => props.role ? m as RolePickerOption : undefined;

const cleanedModels = computed(() => props.role?.options ?? usableModels(props.widget?.options ?? models.value, isCurrent));
function refreshModels() {
  if (props.role || props.widget) emit('refresh');
  else void engine.refreshModels();
}
const providers = computed(() => pickerProviders(cleanedModels.value));
const hasOnDeviceModels = computed(() => cleanedModels.value.some(isOnDeviceModel));
const favoriteCount = computed(() => cleanedModels.value.filter(isFavoriteModel).length);

watch(providers, (list) => {
  if (filter.value !== "all" && !onDeviceOnly.value && !favoritesOnly.value && !list.some((p) => p.provider === filter.value)) {
    filter.value = "all";
  }
});

function expandProvider(provider: string) {
  const next = new Set(expandedProviders.value);
  next.add(provider);
  expandedProviders.value = next;
}

const groups = computed(() =>
  buildPickerGroups(cleanedModels.value, {
    query: query.value,
    filter: filter.value,
    sort: ui.modelPickerSort,
    expandedProviders: expandedProviders.value,
    isCurrent,
    isFavorite: isFavoriteModel,
    recentKeys: props.role ? [] : recentModelKeys.value,
  }),
);
const flat = computed(() => [...(props.role ? [null] : []), ...groups.value.flatMap((g) => g.rows)]);
const levels = computed(() => props.role ? props.role.selected?.row?.thinking_levels ?? [] : (current.value?.thinkingSettable ? current.value.levels : []));
const selectedThinking = computed(() => props.role ? props.role.thinking : current.value?.thinking);
const reasoning = computed(() => sessionReasoning(current.value));
const appliedReasoning = computed(() => sessionReasoning(applied.value));
const thinkingHint = computed(() => reasoning.value ? `\nReasoning: ${reasoning.value.label} (${reasoning.value.source}).` : "");

function context(m: ModelOption) {
  const n = m.contextWindow;
  if (!n) return "";
  return n >= 1_000_000 ? `${+(n / 1_000_000).toFixed(1)}M` : `${Math.round(n / 1000)}K`;
}

const groupTitle = (group: { title: string; provider?: string }) => group.provider ? providerName(group.provider) : group.title;
/** Name and provider together, as a row shows them. */
const shownName = (m: ModelOption) => `${friendlyModelName(m.label)} ${providerName(m.provider)}`.toLowerCase();
const repeatedNames = computed(() => {
  const seen = new Set<string>(), repeated = new Set<string>();
  for (const m of cleanedModels.value) {
    const name = shownName(m);
    if (seen.has(name)) repeated.add(name);
    seen.add(name);
  }
  return repeated;
});
/** The raw ID appears only when it is what the search found, or what tells two rows apart. */
function showsId(m: ModelOption) {
  const name = shownName(m);
  return repeatedNames.value.has(name) || query.value.trim().toLowerCase().split(/\s+/).some(word => !name.includes(word));
}
const defaultName = computed(() => {
  const route = defaultModel.value?.route;
  if (!route) return null;
  const known = models.value.find(m => modelKey(m) === route) ?? models.value.find(m => m.modelId === route);
  return known ? friendlyModelName(known.label) : displayModelName(route);
});

function gib(bytes: number) {
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

function fitBadge(m: ModelOption): { label: string; tone: string; tip: string } | null {
  const f = m.memoryFit;
  if (!f || f.fit === "unknown") return null;
  const ctxK = f.maxContextTokens >= 1000 ? `${Math.round(f.maxContextTokens / 1000)}K` : String(f.maxContextTokens);
  const ram = f.memoryBytes ? ` of ${gib(f.memoryBytes)} RAM` : "";
  const tip = `Est. ${gib(f.residentBytes)} resident (${gib(f.weightsBytes)} weights + ${gib(f.kvBytes)} KV)${ram} · comfortable up to ${ctxK} context`;
  if (f.fit === "fits") return { label: "Fits", tone: "fits", tip };
  if (f.fit === "tight") return { label: "Tight", tone: "tight", tip };
  return { label: "Won't fit", tone: "wont", tip };
}

const unloading = ref(false);
const unloadWaits = computed(() => !!props.snap?.pendingChanges?.changes.some(c => c.method === "restart_model"));
async function unloadCurrentModel() {
  const model = applied.value;
  if (!props.snap || unloading.value || unloadWaits.value || !model?.managedLocal) return;
  unloading.value = true;
  try {
    if (await changeSession(props.snap, "restart_model", {}, "Could not unload the model")) showToast(`Unloaded ${model.label}. Memory freed.`);
  } finally {
    unloading.value = false;
  }
}
const warming = ref(false);
async function warmCurrentModel() {
  if (!props.snap || warming.value || props.snap.turnRunning || !applied.value?.managedLocal || applied.value.resident) return;
  warming.value = true;
  try {
    const res = await engineCall<{ warmed?: boolean; resident?: boolean }>("warm_local_model", {}, props.snap.workspace.root);
    if (res?.resident || res?.warmed) showToast(`${applied.value.label} is loaded and ready.`);
  } catch (error) {
    showToast(String(error));
  } finally {
    warming.value = false;
  }
}
function open(initialQuery = '') {
  if (!usable.value || props.role?.disabled) return;
  if (initialQuery) filter.value = 'all';
  query.value = initialQuery;
  opened.value = true;
}

function close(refocus = true) {
  dialog.value?.close();
  opened.value = false;
  query.value = "";
  expandedProviders.value = new Set();
  if (props.widget) return;
  if (props.role) {
    if (refocus) nextTick(() => trigger.value?.focus());
  } else if (refocus) focusComposer();
}

const { choose: chooseConversationModel, changingEngine, settingUpEngineLabel, ensureRuntimeInstalled } =
  useConversationModelChoice(() => props.snap ?? null);

async function changeEngine(m: ModelOption, event: Event) {
  const select = event.target as HTMLSelectElement;
  const choice = select.value;
  const pin = m.localEngine;
  if (!pin) return;
  select.value = pin.choices.includes(pin.selected) ? pin.selected : '';
  if (!props.snap || changingEngine.value || !pin.choices.includes(choice)) return;
  const root = props.snap.workspace.root;
  changingEngine.value = true;
  try {
    if (!await ensureRuntimeInstalled(pin, choice)) return;
    if (props.snap?.workspace.root !== root) return;
    await engineCall('set_setting', { key: pin.setting, value: choice, scope: 'global' }, root);
    if (props.snap?.workspace.root === root) {
      await engine.refreshModels();
      showToast(`${m.label} will use ${engineName(choice)} on load. Saved everywhere.`);
    }
  } catch (error) { showToast(String(error)); }
  finally { changingEngine.value = false; }
}

async function chooseRole(option: RolePickerOption | null, level?: string) {
  if (!props.role || savingRole.value || props.role.disabled) return;
  savingRole.value = true;
  if (level === undefined) close();
  try { await props.role.choose(option, level); }
  finally { savingRole.value = false; }
}

let suggestDefault = modelDefaultHint();
let hintToast: number | undefined;
let hintContext = 0;
function clearHint() {
  hintContext++;
  if (hintToast !== undefined) dismissToast(hintToast);
  hintToast = undefined;
}
watch(() => props.snap?.workspace.root, () => { suggestDefault = modelDefaultHint(); });
watch([() => props.snap?.workspace.root, () => props.snap?.sessionId, () => props.snap?.engineId,
  () => props.snap?.connection.state], clearHint);
onUnmounted(clearHint);

async function switchModel(m: ModelOption) {
  const snap = props.snap;
  const session = snap?.sessionId;
  const initial = hintContext;
  const eligible = session && snap.connection.state === 'live' && !snap.turnRunning && !snap.historyLoading &&
    !ui.typeOpen && !snap.collabMind && !isCurrent(m);
  if (!await chooseConversationModel(m, close) || !eligible || initial !== hintContext) return;
  if (!settingsPage.value?.settings.some(s => s.key === 'model') || !suggestDefault(session, m, defaultModel.value?.route ?? null)) return;
  hintToast = showToast(`You chose ${modelKey(m)} in two chats. Use it for new chats too?`, {
    ms: 12000,
    action: { label: 'Use for new chats', run: () => { if (hintContext === initial) void useForNewChats(snap, m); } },
  });
}

function choose(m: ModelOption | null) {
  if (props.widget && m) { rememberRecentModel(m); props.widget.choose(m); close(); }
  else if (props.role) void chooseRole(m ? roleOption(m)! : null);
  else if (m) void switchModel(m);
}
function toggleFavorite(m: ModelOption) {
  if (!canFavorite.value) return;
  void toggleFavoriteModel(props.snap, m);
}
function think(level: string) {
  if (props.role) void chooseRole(props.role.selected ?? null, level);
  else if (props.snap) void engine.setThinking(props.snap, level);
}

function onKey(event: KeyboardEvent) {
  if (event.target instanceof HTMLSelectElement) return; // Let the native engine menu handle arrows and Enter.
  const key = normalizeArrowKey(event.key);
  const n = flat.value.length;
  if (key === "ArrowDown" && n) {
    event.preventDefault();
    active.value = (active.value + 1) % n;
    scrollActive();
  } else if (key === "ArrowUp" && n) {
    event.preventDefault();
    active.value = (active.value - 1 + n) % n;
    scrollActive();
  } else if (key === "Enter" && n) {
    event.preventDefault();
    const pick = flat.value[active.value];
    if (pick !== undefined) choose(pick);
  } else if (canFavorite.value && event.ctrlKey && !event.metaKey && !event.altKey && event.key.toLowerCase() === "f" && n) {
    event.preventDefault();
    const pick = flat.value[active.value];
    if (pick) toggleFavorite(pick);
  } else if (key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    close();
  }
}

function scrollActive() {
  nextTick(() => dialog.value?.querySelector(".row.active")?.scrollIntoView({ block: "nearest" }));
}

function backdropClick(event: MouseEvent) {
  const panel = dialog.value;
  if (!panel || event.target !== panel) return;
  const { top, bottom, left, right } = panel.getBoundingClientRect();
  if (event.clientX < left || event.clientX >= right || event.clientY < top || event.clientY >= bottom) close();
}

// A native dialog stays above the conversation as the composer moves at turn start.
watch(dialog, (panel) => {
  if (!panel) {
    page.value = "model";
    return;
  }
  panel.showModal();
  if (!props.role && !props.widget && !props.snap?.models.length) void engine.discoverModels();
  active.value = Math.max(0, (query.value || ui.modelPickerSort === 'newest'
    ? flat.value.findIndex(Boolean) : flat.value.findIndex(m => !!m && isCurrent(m))));
  search.value?.focus({ preventScroll: true });
  scrollActive();
}, { flush: 'post' });
watch([query, filter, () => ui.modelPickerSort], () => {
  active.value = props.role && (query.value || ui.modelPickerSort === 'newest') && flat.value.length > 1 ? 1 : 0;
  if (dialog.value) scrollActive();
});
</script>

<template>
  <div class="picker">
    <button v-if="role" ref="trigger" type="button" class="s-select role-trigger"
      :aria-label="role.label" aria-haspopup="dialog" :aria-expanded="opened" :disabled="role.disabled || savingRole"
      @click.stop="open()">
      <span class="truncate">{{ role.savedLabel ?? fallback }}</span>
    </button>
    <button v-else-if="snap"
      class="trigger"
      aria-haspopup="dialog"
      :disabled="!usable"
      :title="snap.loadingLocalModel ? `Loading ${snap.loadingLocalModel}` : current && snap.connection.state === 'live' ? `${friendlyModelName(current.label)} · ${current.provider || 'unknown provider'}/${current.modelId}\n${choiceWaits ? 'Applies when this turn ends' : `${selectedRoute(current, models)}. ${lastRequestLabel(current, lastRequest)}`}.${thinkingHint}` : `Model and chat modes · ${current?.label ?? 'Choose model'}`" :aria-expanded="ui.modelPickerOpen"
      @click.stop="ui.modelPickerOpen ? close() : open()"
    >
      <span v-if="transfer?.running" class="download-badge" :aria-label="`Model download: ${progress?.detail ?? 'Status unavailable'}`">↓{{ progress?.percent != null ? `${progress.percent}%` : '' }}</span>
      <Icon v-else name="chip" :size="14" />
      <span v-if="applied?.horizonKv" class="hkv-badge" :title="applied.managedLocal ? 'HorizonKV NVMe offload is on' : 'HorizonKV NVMe offload is on (applies to local MLX models)'">hkv</span>
      <span class="truncate" aria-live="polite">{{ snap.loadingLocalModel ? `Loading ${snap.loadingLocalModel}…` : current ? friendlyModelName(current.label) : 'Model' }}</span>
      <span v-if="reasoning && !snap.loadingLocalModel" class="level">· {{ reasoning.label }}</span>
      <Icon name="chevronDown" :size="12" />
    </button>
    <button
      v-for="name in role ? [] : activeModes"
      :key="name"
      class="mode-chip"
      :title="`${name} mode is on: Dial explores and plans without changing files. Click to change.`"
      @click.stop="showModes"
    >
      {{ name }}
    </button>

      <dialog v-if="opened" ref="dialog" class="menu" :class="{ compact: widget }" :aria-labelledby="titleId" @click.stop="backdropClick" @cancel.prevent="close()" @keydown.esc.stop.prevent="close()">
        <header class="picker-head">
          <div>
            <h2 :id="titleId">{{ page === 'voice' ? 'Voice' : page === 'modes' ? 'Chat modes' : 'Choose a model' }}</h2>
            <p>{{ role?.label ?? (page === 'voice' ? voiceHint : page === 'modes' ? 'How Dial works in this chat.' : (widget?.working ?? snap?.turnRunning) ? 'Your choice applies to the next turn.' : widget ? 'For this Companion chat only.' : 'Model choice is for this chat only.') }}</p>
          </div>
          <button class="refresh dismiss" aria-label="Close picker" @click="close()"><Icon name="cross" :size="16" /></button>
        </header>
        <div v-if="!role && snap?.connection.state === 'live'" class="filters tabs" role="group" aria-label="Picker tabs">
          <button :aria-pressed="page === 'model'" @click="page = 'model'; nextTick(() => search?.focus())">Model</button>
          <button :aria-pressed="page === 'modes'" @click="showModes">Chat modes</button>
          <button :aria-pressed="page === 'voice'" @click="page = 'voice'">Voice</button>
        </div>
        <div v-if="!role && !widget && transfer?.running" class="transfer">
          <div>
            <strong>Downloading {{ transfer.file || transfer.repo }}</strong>
            <div v-if="cancelError || pollError" role="alert">{{ cancelError || `Status unavailable. Retrying… ${pollError}` }}</div>
            <div v-else role="status">{{ transferPending ? 'Stopping download…' : progress?.detail }}</div>
          </div>
          <button class="btn btn-secondary" :disabled="transferPending" @click="cancelTransfer">Stop download</button>
        </div>
        <ModesMenu v-if="page === 'modes' && snap?.connection.state === 'live'" :snap="snap" />
        <div v-else-if="page === 'voice' && snap" class="voice-page">
          <div v-if="speechProgram && snap.connection.state === 'live' && !snap.historyLoading" class="s-card">
            <SettingRow :setting="speechProgram" :snap="snap" page-scope="project" />
            <PiperVoiceSetup v-if="speechProgram.value === 'piper'" :snap="snap" />
          </div>
          <LoadingRows v-else-if="snap.connection.state === 'live' && (!settingsPage || snap.historyLoading)" label="Loading voice settings" />
          <p v-else class="s-desc">Voice settings aren’t available from this engine.</p>
        </div>
        <template v-else>
        <details v-if="!role && !widget && applied && snap?.connection.state === 'live'" class="session-model">
          <summary>Current: {{ friendlyModelName(applied.label) }} · {{ applied.provider ? providerName(applied.provider) : 'unknown provider' }}</summary>
          <div>{{ applied.modelId }} · {{ selectedRoute(applied, models) }} · {{ lastRequestLabel(applied, lastRequest) }}</div>
          <div v-if="appliedReasoning">Reasoning: {{ appliedReasoning.label }} · {{ appliedReasoning.source }}</div>
          <div v-else>Reasoning cannot be adjusted for this model.</div>
          <div v-if="snap.context?.window || snap.context?.loadedWindow || snap.context?.requestedWindow">
            Context (tokens):
            <span v-if="snap.context.window">{{ snap.context.window.toLocaleString() }} limit </span>
            <span v-if="snap.context.loadedWindow">{{ snap.context.loadedWindow.toLocaleString() }} loaded </span>
            <span v-if="snap.context.requestedWindow">{{ snap.context.requestedWindow.toLocaleString() }} requested</span>
          </div>
          <div v-if="defaultModel">New chats: {{ defaultModel.route ?? 'Engine default' }}<template v-if="defaultModel.source"> · {{ defaultModel.source }}</template></div>
          <AnthropicBilling v-if="canTune && snap && !snap.historyLoading && applied.provider === 'anthropic'"
            :key="JSON.stringify([snap.workspace.root, snap.engineId, snap.sessionId])" :snap="snap" />
        </details>
        <div v-if="levels.length" class="thinking">
          <span class="section-label">Reasoning</span>
          <div class="chips">
            <button
              class="chip"
              :class="{ on: !selectedThinking }"
              :aria-pressed="!selectedThinking"
              :disabled="savingRole"
              :title="!role && current?.local ? 'Adaptive local effort: medium for planning, low for routine tool steps, minimal on recovery' : undefined"
              @click="think('default')"
            >
              {{ !role && current?.local ? 'Auto' : 'Default' }}<span v-if="!role && !current?.local && current?.defaultThinking" class="faint"> ({{ current.defaultThinking }})</span>
            </button>
            <button
              v-for="level in levels"
              :key="level"
              class="chip"
              :class="{ on: selectedThinking === level }"
              :aria-pressed="selectedThinking === level"
              :disabled="savingRole"
              @click="think(level)"
            >
              {{ level }}
            </button>
          </div>
        </div>
        <p v-if="levels.length" class="effort-help">{{ role ? 'This role' : 'This chat' }} · Higher effort can take longer and use more tokens.</p>
        <div v-if="!role && applied?.managedLocal && snap?.connection.state === 'live'" class="resident-bar">
          <span class="resident-status">
            <span class="dot" :class="{ on: applied.resident }" aria-hidden="true" />
            {{ applied.resident ? 'Loaded in memory' : 'Idle (loads on next turn)' }}
            <template v-if="applied.systemMemoryBytes"> · {{ Math.round(applied.systemMemoryBytes / 1024 ** 3) }} GB RAM</template>
          </span>
          <button v-if="applied.resident" class="btn btn-secondary unload-btn" :disabled="unloading || unloadWaits" @click="unloadCurrentModel">
            {{ snap.turnRunning && (unloading || unloadWaits) ? 'Unloads after this turn' : unloading ? 'Unloading…' : 'Unload' }}
          </button>
          <button v-else class="btn btn-secondary unload-btn" :disabled="warming || snap.turnRunning" title="Load weights into memory now so your first message starts immediately" @click="warmCurrentModel">
            {{ warming ? 'Loading…' : 'Pre-warm' }}
          </button>
        </div>
        <div class="search">
          <Icon name="search" :size="15" />
          <input ref="search" v-model="query" aria-label="Search models" placeholder="Search models" spellcheck="false" @keydown="onKey" />
          <select v-model="ui.modelPickerSort" class="sort" aria-label="Sort models" title="Newest uses dates reported by providers">
            <option value="grouped">Grouped</option>
            <option value="newest">Newest</option>
          </select>
          <button class="refresh" title="Reload the model list" aria-label="Reload the model list" :disabled="widget?.loading" @click="refreshModels">
            <Icon name="refresh" :size="13" />
          </button>
        </div>
        <!-- Filters + list: stacked on narrow windows, two-pane sidebar + list on wide windows. -->
        <div class="picker-body">
        <div class="providers" role="group" aria-label="Show models from">
          <button :aria-pressed="filter === 'all'" @click="filter = 'all'">All</button>
          <button :aria-pressed="favoritesOnly" @click="filter = favoritesOnly ? 'all' : 'favorites'">
            <Icon name="star" :size="11" :filled="favoritesOnly || favoriteCount > 0" />
            Favorites <span v-if="favoriteCount" class="count">{{ favoriteCount }}</span>
          </button>
          <button :aria-pressed="onDeviceOnly" @click="filter = 'on-device'">On-device</button>
          <template v-if="providers.length > 1">
            <button
              v-for="p in providers"
              :key="p.provider"
              :aria-pressed="filter === p.provider"
              @click="filter = filter === p.provider ? 'all' : p.provider"
            >
              {{ providerName(p.provider) }} <span class="count">{{ p.count }}</span>
            </button>
          </template>
        </div>

        <div class="list">
          <button v-if="role" type="button" class="row" :class="{ active: active === 0, current: !role.savedLabel }"
            :aria-current="!role.savedLabel || undefined" @mouseenter="active = 0" @click="choose(null)">
            <span class="name">{{ fallback }}</span>
            <Icon v-if="!role.savedLabel" class="tick" name="check" :size="14" />
          </button>
          <p v-if="favoritesOnly && cleanedModels.length && !favoriteCount" class="empty">
            No favorite models yet. Click the star on any model or press Ctrl+F to pin it here.
          </p>
          <p v-else-if="onDeviceOnly && cleanedModels.length && !hasOnDeviceModels" class="empty">
            No on-device models found by Dial. After adding a local model, reload this list.
          </p>
          <LoadingRows v-else-if="widget?.loading && !cleanedModels.length" label="Loading models" />
          <div v-else-if="!cleanedModels.length" class="empty none">
            <span>Couldn’t find any models yet. Sign in to a provider or download a model, then reload.</span>
            <button class="btn btn-secondary" @click="refreshModels"><Icon name="refresh" :size="13" /> Reload</button>
          </div>
          <p v-else-if="!groups.length" class="empty">No model matches “{{ query }}”.</p>
          <template v-for="group in groups" :key="group.title">
            <div class="group">{{ groupTitle(group) }}</div>
            <button
              v-if="group.hiddenCount && group.provider"
              class="expand-row"
              @click="expandProvider(group.provider)"
            >
              Show all {{ group.hiddenCount }} {{ groupTitle(group) }} models…
            </button>
            <div v-for="m in group.rows" :key="roleOption(m)?.row?.route_id ?? `${m.provider}/${m.modelId}`" class="model-line">
              <button
                class="row"
                :aria-current="isCurrent(m) || undefined"
                :class="{ active: flat[active] === m, current: isCurrent(m) }"
                @mouseenter="active = flat.indexOf(m)"
                @click="choose(m)"
              >
                <span class="name truncate">{{ friendlyModelName(m.label) }}</span>
                <span class="id truncate" :class="{ mono: showsId(m) }" :title="roleOption(m)?.routeLabel ?? `${m.provider}/${m.modelId}`">{{ showsId(m) ? `${m.provider}/${displayModelName(m.modelId)}` : providerName(m.provider) }}<template v-if="isOnDeviceModel(m)"> · On-device</template><template v-if="roleOption(m)?.routeLabel"> · {{ roleOption(m)?.routeLabel }}</template></span>
                <span v-if="chatReadiness(m) || m.catalogOnly" class="availability">
                  {{ unavailableForChat(m) ? 'Unavailable for chat' : pickerReadinessLabel(chatReadiness(m)) || 'Catalog only' }}
                  <span v-if="chatReadiness(m)?.state !== 'ready' && chatReadiness(m)?.detail" class="reason"> · {{ chatReadiness(m)?.detail }}</span>
                </span>
                <span class="tags">
                  <span v-if="fitBadge(m)" class="tag fit" :class="fitBadge(m)!.tone" :title="fitBadge(m)!.tip">{{ fitBadge(m)!.label }}</span>
                  <span v-if="m.reasoning" class="tag" title="Supports reasoning"><Icon name="brain" :size="11" /></span>
                  <span v-if="m.video" class="tag" title="Takes video files directly"><Icon name="monitor" :size="11" /></span>
                  <span v-if="m.audio" class="tag" title="Takes audio files directly"><Icon name="volume" :size="11" /></span>
                  <span v-if="context(m)" class="tag">{{ context(m) }}</span>
                </span>
                <Icon v-if="isCurrent(m)" class="tick" name="check" :size="14" />
              </button>
              <button
                v-if="canTune"
                type="button"
                class="fav-btn tune-btn"
                :aria-label="`Settings for ${m.label}`"
                title="Model settings"
                @click.stop="tuning = m"
              >
                <Icon name="gear" :size="13" />
              </button>
              <button
                v-if="canFavorite"
                type="button"
                class="fav-btn"
                :class="{ on: isFavoriteModel(m) }"
                :aria-pressed="isFavoriteModel(m)"
                :aria-label="isFavoriteModel(m) ? `Remove ${m.label} from favorites` : `Favorite ${m.label}`"
                :title="isFavoriteModel(m) ? 'Remove from favorites (Ctrl+F)' : 'Add to favorites (Ctrl+F)'"
                @click.stop="toggleFavorite(m)"
              >
                <Icon name="star" :size="13" :filled="isFavoriteModel(m)" />
              </button>
              <select v-if="!role && m.local && m.localEngine && snap?.connection.state === 'live'" class="engine-select" :aria-label="`Inference engine for ${m.label}`" title="Choose an inference engine for this model (uninstalled runtimes download on select)" :value="m.localEngine.choices.includes(m.localEngine.selected) ? m.localEngine.selected : ''" :disabled="changingEngine" @change="changeEngine(m, $event)">
                <option v-if="!m.localEngine.choices.includes(m.localEngine.selected)" value="" disabled>Choose an engine…</option>
                <option v-for="id in m.localEngine.choices" :key="id" :value="id">{{ engineOptionLabel(m.localEngine, id) }}</option>
              </select>
              <button v-if="!role && onDeviceOnly && m.local && snap?.connection.state === 'live'" class="refresh" :aria-label="`Details for ${m.label}`" title="Model details" @click="inspectModel(m)">···</button>
            </div>
          </template>
        </div>
        </div>
        <p v-if="changingEngine || runtimeSetup" class="empty" role="status">{{ runtimeSetup ? `Setting up ${settingUpEngineLabel || engineName(runtimeSetup)}… ${runtimeProgress}` : 'Preparing the engine choice…' }}</p>
        <div v-if="snap && !role && onDeviceOnly && cleanedModels.some((m) => m.local)" class="model-details">
          <p v-if="!details">Choose a model above to load it, or get more from the model library.</p>
          <template v-else>
            <strong>{{ details.row.label }}</strong>
            <p v-if="details.error" role="alert">{{ details.error }}</p>
            <p v-else-if="!details.plan" role="status">Looking up model details…</p>
            <template v-if="details.plan">
              <p>{{ details.plan.source }} · {{ (details.plan.bytes / 1024 ** 3).toFixed(2) }} GiB</p>
              <p v-if="details.row.memoryFit && details.row.memoryFit.fit !== 'unknown'">
                Est. {{ gib(details.row.memoryFit.residentBytes) }} resident ({{ gib(details.row.memoryFit.weightsBytes) }} weights + {{ gib(details.row.memoryFit.kvBytes) }} KV) · comfortable up to {{ Math.round(details.row.memoryFit.maxContextTokens / 1000) }}K context
              </p>
              <p class="mono" :title="details.plan.folder">{{ details.plan.folder }}</p>
              <p v-if="cannotRemove(details.row)">{{ cannotRemove(details.row) }}</p>
              <button v-else class="btn btn-danger" :disabled="managing" @click="removeModel">Delete from disk…</button>
            </template>
          </template>
        </div>

        <div class="foot">
          <template v-if="!role && snap?.connection.state === 'live'">
            <span class="default-model">
              <template v-if="defaultModel">Default model: <span :title="defaultModel.route ?? undefined">{{ defaultName ?? "chosen by Dial" }}</span><template v-if="defaultModel.source"> · {{ defaultModel.source }}</template></template>
            </span>
            <button v-if="canBeDefault" class="link" :title="`Start new chats with ${current!.label}`" @click="useForNewChats(snap, current!)">Use for new chats</button>
            <button class="link" title="Change the default in Settings" @click="openModelSettings('')">Change default…</button>
          </template>
          <select v-if="!widget" class="manage-models" aria-label="Manage models" @change="manageModels">
            <option value="" disabled selected>Manage models…</option>
            <option value="providers">Providers…</option>
            <option value="library">Get models…</option>
            <option value="roles">Roles &amp; presets…</option>
          </select>
          <span class="keys"><kbd>↑↓</kbd> <kbd>↵</kbd> <kbd v-if="canFavorite" title="Toggle favorite">^F</kbd> <kbd>esc</kbd></span>
        </div>
        </template>
      </dialog>
    <ModelSettings v-if="tuning && snap" :snap="snap" :provider="tuning.provider" :model-id="tuning.modelId" :label="tuning.label" @close="tuning = null" />
  </div>
</template>

<style scoped>
.role-trigger { width: 240px; max-width: 100%; text-align: left; }
.role-trigger .truncate { display: block; }
.engine-select { max-width: 9em; align-self: center; height: 24px; padding-left: var(--space-xs-sm); font-size: var(--text-xs); }
.session-model { font-size: var(--text-xs); color: var(--text-muted); padding: var(--space-xs) var(--space-lg) var(--space-sm); overflow-wrap: anywhere; }
.session-model summary { cursor: pointer; }
.session-model:not([open]) summary { white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.session-model[open] { max-height: 22vh; overflow-y: auto; }
.availability { grid-column: 1 / -1; grid-row: 2; font-size: var(--text-xs); color: var(--text-muted); overflow-wrap: anywhere; }
.row:not(:focus, :hover, .active) .reason { display: none; }
.resident-bar { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); padding: var(--space-xs-sm) var(--space-sm-md); border-bottom: 1px solid var(--border); font-size: var(--text-xs); color: var(--text-muted); }
.resident-status { display: inline-flex; align-items: center; gap: var(--space-xs-sm); min-width: 0; }
.resident-status .dot { width: 7px; height: 7px; border-radius: 999px; background: var(--border-strong); flex: none; }
.resident-status .dot.on { background: var(--success, #2ea043); }
.unload-btn { padding: var(--space-xxs) var(--space-sm); font-size: var(--text-xs); height: 22px; }
.tag.fit.fits { color: var(--success, #2ea043); }
.tag.fit.tight { color: var(--warning); }
.tag.fit.wont { color: var(--danger); }
.picker {
  position: relative;
  display: flex;
  align-items: center;
  min-width: 0;
}
.trigger {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  max-width: min(320px, 100%);
  overflow: hidden;
  height: 28px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
  transition:
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease);
}
.trigger:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}
.trigger[aria-expanded="true"] { background: var(--active); color: var(--text); }
.trigger > :deep(svg:last-child) { transition: transform var(--dur-base) var(--ease); }
.trigger[aria-expanded="true"] > :deep(svg:last-child) {
  transform: rotate(180deg);
}
.trigger:disabled {
  opacity: var(--disabled);
}
.hkv-badge {
  flex: none;
  padding: 0 var(--space-xs);
  border-radius: 999px;
  border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
  background: color-mix(in srgb, var(--accent) 12%, transparent);
  color: var(--accent);
  font-size: var(--text-xs);
  font-weight: 600;
  line-height: 1.4;
  white-space: nowrap;
}
.level {
  color: var(--text-faint);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  min-width: 0;
  flex-shrink: 3;
}
/* The level shows whole or not at all: below the width where the bar's other controls leave it
   room, it goes first, so the model name keeps its room rather than both clipping. The tooltip
   still names it. */
@container composer-bar (max-width: 640px) {
  .level { display: none; }
}
.mode-chip {
  height: 22px;
  margin-left: var(--space-xxs);
  padding: 0 var(--space-sm);
  border-radius: 999px;
  border: 1px solid var(--border-strong);
  color: var(--text);
  font-size: var(--text-xs);
  font-weight: 600;
  white-space: nowrap;
}
.mode-chip:hover {
  background: var(--hover);
}
.trigger > :deep(svg) {
  flex: none;
}
.menu {
  position: fixed;
  inset: 0;
  margin: auto;
  width: min(760px, calc(100vw - 32px));
  max-height: min(640px, calc(100dvh - 64px));
  padding: 0;
  border: 1px solid var(--border);
  color: var(--text);
}
.menu.compact { width: calc(100vw - 24px); max-height: calc(100dvh - 24px); }
.menu[open] {
  display: flex;
  flex-direction: column;
  border-radius: var(--radius-xl);
  background: color-mix(in srgb, var(--raised) 94%, transparent);
  -webkit-backdrop-filter: blur(22px);
  backdrop-filter: blur(22px);
  box-shadow: var(--shadow-pop);
  overflow: hidden;
  overscroll-behavior: contain;
}
.menu::backdrop {
  background: var(--scrim);
}
@media (prefers-reduced-motion: no-preference) {
  .menu[open] { animation: picker-in var(--dur-base) var(--ease); }
  .menu[open]::backdrop { animation: fade-in var(--dur-base) var(--ease); }
  .voice-page, .modes-list { animation: fade-in var(--dur-fast) var(--ease); }
}
@keyframes picker-in {
  from { opacity: 0; transform: translateY(5px) scale(.99); }
}
@keyframes fade-in { from { opacity: 0; } }
.menu > * { flex: none; }
/* The filter rail and list share one fixed-height body, so the list never stops short. */
.menu > .picker-body { flex: 0 1 auto; min-height: 0; }
.menu > .modes-list { flex: 0 1 auto; }
.voice-page { padding: var(--space-md); }
.picker-head { display: flex; align-items: center; gap: var(--space-sm-md); padding: var(--space-md-lg) var(--space-lg) var(--space-sm); }
.picker-head h2 { margin: 0; font-size: var(--text-lg); line-height: 1.3; }
.picker-head p { margin: var(--space-xxs) 0 0; font-size: var(--text-sm); color: var(--text-muted); }
.dismiss { margin-left: auto; }
.search {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  margin: var(--space-xs) var(--space-md) var(--space-sm);
  padding: var(--space-xs) var(--space-sm);
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  color: var(--text-faint);
  transition: border-color var(--dur-fast) var(--ease);
}
.search:focus-within { border-color: var(--composer-focus); }
.search input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: none;
  color: var(--text);
  font: inherit;
  font-size: var(--text-ui);
}
.sort, .manage-models {
  max-width: 42%;
  height: 24px;
  padding: 0 24px 0 var(--space-xs-sm);
  color: var(--text-muted);
  background-color: transparent;
  border-color: transparent;
  font-size: var(--text-sm);
}
.sort:hover, .manage-models:hover { background-color: var(--hover); color: var(--text); }
.refresh {
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: var(--radius-sm);
}
.refresh:hover {
  background: var(--hover);
  color: var(--text);
}
.filters {
  display: flex;
  gap: var(--space-xs);
  padding: var(--space-xs-sm) var(--space-sm);
  border-bottom: 1px solid var(--border);
}
.filters button {
  padding: var(--space-xs) var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.filters button:hover,
.filters button[aria-pressed="true"] {
  color: var(--text);
  background: var(--hover);
}
/* Model / Session modes: one segmented switch, the only navigation in the menu. */
.filters.tabs {
  margin: var(--space-xs) var(--space-md) var(--space-sm);
  padding: var(--space-xxs);
  border-bottom: 0;
  border-radius: var(--radius-sm);
  background: var(--active);
}
.filters.tabs button {
  flex: 1;
  padding: 5px 8px;
}
.filters.tabs button[aria-pressed="true"] {
  background: var(--raised);
  box-shadow: var(--shadow-lift);
  font-weight: 500;
}
.picker-body {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
}
.providers {
  display: flex;
  flex: none;
  gap: var(--space-xs);
  padding: 6px 12px 9px;
  border-bottom: 1px solid var(--border);
  overflow-x: auto;
  scrollbar-width: none;
}
.providers::-webkit-scrollbar { display: none; }
.providers button {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  padding: 2px 7px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  font-size: var(--text-xs);
  color: var(--text-muted);
  white-space: nowrap;
}
.providers button:hover,
.providers button[aria-pressed="true"] {
  color: var(--text);
  background: var(--hover);
  border-color: var(--border-strong);
}
/* Chosen filter: the same grey fill as the chosen tab, model row and reasoning level. */
.providers button[aria-pressed="true"] { background: var(--active); }
.providers .count { color: var(--text-faint); }
@media (min-width: 720px) {
  .picker-body {
    display: grid;
    grid-template-columns: 188px minmax(0, 1fr);
    height: min(440px, calc(100dvh - 300px));
    min-height: 240px;
    border-top: 1px solid var(--border);
  }
  .providers {
    flex-direction: column;
    gap: 1px;
    padding: var(--space-sm);
    border-bottom: none;
    border-right: 1px solid var(--border);
    overflow-y: auto;
    overflow-x: hidden;
    background: color-mix(in srgb, var(--sidebar) 35%, transparent);
  }
  .providers button {
    width: 100%;
    min-height: 28px;
    padding: 0 var(--space-sm-md);
    border: none;
    border-radius: var(--radius-sm);
    font-size: var(--text-sm);
    justify-content: flex-start;
  }
  .providers .count {
    margin-left: auto;
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .picker-body > .list {
    min-height: 0;
    max-height: none;
  }
}
.expand-row {
  display: block;
  width: 100%;
  padding: var(--space-xs-sm) var(--space-sm);
  border-radius: var(--radius-sm);
  text-align: left;
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.expand-row:hover {
  background: var(--hover);
  color: var(--text);
}
/* The line is the row: hover, current and the favorite star share one rounded surface. */
.model-line {
  display: flex;
  align-items: center;
  gap: 0;
  padding-right: var(--space-xs);
  border-radius: var(--radius-sm);
  transition: background-color var(--dur-fast) var(--ease);
}
.model-line:has(.row.active) { background: var(--hover); }
.model-line:has(.row.current) { background: var(--active); }
.model-line .row { flex: 1; min-width: 0; background: none; }
.fav-btn {
  display: grid;
  place-items: center;
  width: 26px;
  height: 26px;
  flex: none;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  opacity: 0;
  transition:
    opacity var(--dur-fast) var(--ease),
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease);
}
.model-line:hover .fav-btn,
.model-line:has(.row.active) .fav-btn,
.fav-btn:focus-visible,
.fav-btn.on {
  opacity: 1;
}
@media (hover: none) { .fav-btn { opacity: 0.5; } }
/* Unlike the favorite star, settings stays visible so it can be found without hovering. */
.fav-btn.tune-btn { opacity: 0.7; }
.model-line:hover .tune-btn, .model-line:has(.row.active) .tune-btn, .fav-btn.tune-btn:focus-visible { opacity: 1; }
.fav-btn:hover {
  background: var(--hover);
  color: var(--text);
}
.fav-btn.on {
  color: var(--accent);
}
.fav-btn.on:hover {
  color: var(--accent);
}
.model-details { border-top: 1px solid var(--border); padding: var(--space-sm) var(--space-md); font-size: var(--text-sm); overflow-wrap: anywhere; }
.model-details p { margin: var(--space-xs) 0; color: var(--text-faint); }
.list {
  flex: 0 1 auto;
  min-height: min(96px, 20dvh);
  overscroll-behavior: contain;
  max-height: 340px;
  overflow-y: auto;
  padding: var(--space-xs) var(--space-sm) var(--space-md);
  -webkit-mask-image: linear-gradient(to bottom, transparent 0, #000 6px, #000 calc(100% - 20px), transparent 100%);
  mask-image: linear-gradient(to bottom, transparent 0, #000 6px, #000 calc(100% - 20px), transparent 100%);
}
.empty {
  margin: var(--space-md-lg) var(--space-sm);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.empty.none {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: var(--space-sm-md);
  line-height: 1.5;
}
/* Section labels read like the command palette's: small, faint, sentence case. */
.group {
  padding: var(--space-sm-md) var(--space-sm) var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.row {
  position: relative;
  display: grid;
  grid-template-columns: fit-content(62%) minmax(0, 1fr) auto auto;
  align-items: baseline;
  column-gap: var(--space-sm);
  row-gap: 1px;
  width: 100%;
  padding: 7px var(--space-sm-md);
  border-radius: var(--radius-sm);
  text-align: left;
}
/* A role's fallback row has no surrounding line. */
.list > .row.active { background: var(--hover); }
.list > .row.current { background: var(--active); }
.name {
  font-size: var(--text-ui);
}
.current .name {
  color: var(--text);
  font-weight: 500;
}
.id {
  grid-column: 2;
  font-size: var(--text-xs);
  line-height: 1.4;
  color: var(--text-faint);
}
.id.mono { font-family: var(--font-mono); }
.tags {
  grid-row: 1;
  grid-column: 3;
  align-self: center;
  display: flex;
  align-items: center;
  gap: var(--space-xs);
}
.tag {
  display: inline-flex;
  align-items: center;
  height: 18px;
  padding: 0 var(--space-xs);
  border-radius: 999px;
  font-size: var(--text-xs);
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
}
.tick {
  grid-row: 1;
  grid-column: 4;
  align-self: center;
  color: var(--text);
}
.download-badge { flex: none; color: var(--accent); }
.transfer, .effort-help {
  margin: 0 var(--space-lg) var(--space-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.transfer { display: flex; align-items: center; gap: var(--space-sm); }
.transfer > div { min-width: 0; flex: 1; overflow-wrap: anywhere; }
.transfer strong { display: block; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.thinking {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  padding: 0 var(--space-lg) var(--space-sm);
}
/* Reasoning belongs to the model named just above it: a segmented control, like every other
   one-of-several choice. */
.chips {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xxs);
  padding: var(--space-xxs);
  border-radius: var(--radius-sm);
  background: var(--active);
}
.chip {
  height: 24px;
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
  text-transform: capitalize;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.chip:hover {
  color: var(--text);
}
.chip.on {
  background: var(--surface);
  box-shadow: var(--shadow-lift);
  color: var(--text);
}
.faint {
  color: var(--text-faint);
  text-transform: none;
}
.foot {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  padding: 6px var(--space-md);
  border-top: 1px solid var(--border);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.foot .default-model {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.foot .mono {
  font-family: var(--font-mono);
  color: var(--text-muted);
}
.foot .link {
  padding: 2px var(--space-xs);
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  font: inherit;
}
.foot .link:hover {
  background: var(--hover);
  color: var(--text);
}
.foot .manage-models { font-size: var(--text-xs); }
.foot .keys {
  flex: none;
  margin-left: auto;
  opacity: 0.6;
}
@media (max-width: 540px) {
  .foot .keys { display: none; }
  .row .name { grid-column: 1 / 3; }
  .row .id { grid-row: 2; grid-column: 1 / -1; }
  .row .availability { grid-row: 3; }
  .thinking { gap: var(--space-sm); }
  .chip { padding-inline: 7px; }
  .engine-select { max-width: 6em; }
}
.foot kbd {
  padding: 0 2px;
  background: none;
  box-shadow: none;
  border: none;
  font: inherit;
}
</style>
