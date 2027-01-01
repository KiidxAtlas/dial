<script setup lang="ts">
// The model switcher in the composer, like `/model` in a terminal agent: search, pick, and set
// how hard the model thinks. The choice applies to this session.
import { computed, nextTick, onUnmounted, ref, toRef, useId, watch } from "vue";
import type { LocalModelRemoval, ModelOption, OpenSnapshot } from "../types";
import { dismissToast, engine, models, runtimeProgress, runtimeSetup, settings, settingsPage, showToast } from "../bridge";
import { changeSession, engineCall, loadModes, modes, READ_ONLY_TOOLS_LABEL } from "../engineTools";
import { focusComposer, ui } from "../ui";
import { transfer, pending as transferPending, progress, cancelTransfer, pollError, cancelError } from "../modelTransfer";
import { buildPickerGroups, chatReadiness, chosenModel, isOnDeviceModel, modelDefault, modelDefaultHint, modelKey, pickerProviders, sessionReasoning, unavailableForChat, usableModels, verifiedChat } from "../modelPicker";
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
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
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

const tuned = ref<ModelOption | null>(null);
/** The row being tuned, re-read from the list so a saved engine choice shows at once. */
const tuning = computed(() => tuned.value && (cleanedModels.value.find(m => modelKey(m) === modelKey(tuned.value!)) ?? tuned.value));
function closeTuning() { tuned.value = null; details.value = null; }
const canTune = computed(() => !props.role && !props.widget && props.snap?.connection.state === "live");
watch([() => props.snap?.workspace.root, () => props.snap?.sessionId], closeTuning);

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
    if (await engine.removeLocalModel(props.snap.workspace.root, selected.row.modelId, selected.plan) && details.value === selected) closeTuning();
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
/** The `model` setting: what new sessions start with (Settings › Home › Default model). */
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
/** Providers in use first, then those with verified chat models, then the rest by name. */
const orderedProviders = computed(() => {
  const recent = new Set(recentModelKeys.value);
  const used = new Set(cleanedModels.value.filter(m => isCurrent(m) || isFavoriteModel(m) || recent.has(modelKey(m))).map(m => m.provider));
  const rank = (p: { provider: string; hasVerifiedChat: boolean }) => used.has(p.provider) ? 0 : p.hasVerifiedChat ? 1 : 2;
  return [...providers.value].sort((a, b) => rank(a) - rank(b));
});
const sources = computed(() => [
  { key: 'all', label: 'All models', icon: 'chip', count: cleanedModels.value.length },
  { key: 'favorites', label: 'Favorites', icon: 'star', count: favoriteCount.value },
  { key: 'on-device', label: 'Local', icon: 'monitor', count: cleanedModels.value.filter(isOnDeviceModel).length },
] as const);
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

const groupTitle = (group: { title: string; provider?: string }) => group.provider ? providerName(group.provider) : group.title === 'Discover' ? 'More models' : group.title;
/** Under one provider's heading, its name on every row says nothing. */
const oneProvider = computed(() => !['all', 'favorites', 'on-device'].includes(filter.value));
function readyNote(m: ModelOption) {
  if (m.catalogOnly || chatReadiness(m)?.state !== 'ready') return '';
  return verifiedChat(m) ? 'Verified chat' : chatReadiness(m)?.evidence === 'declared' ? 'Chat declared · not verified' : 'Chat not verified';
}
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

const engineStatus = computed(() => runtimeSetup.value ? `Setting up ${settingUpEngineLabel.value || engineName(runtimeSetup.value)}… ${runtimeProgress.value}`
  : changingEngine.value ? 'Preparing the engine choice…' : '');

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
        <header class="dialog-head picker-head">
          <div>
            <h2 :id="titleId">{{ page === 'voice' ? 'Voice' : page === 'modes' ? 'Chat modes' : 'Choose a model' }}</h2>
            <p>{{ role?.label ?? (page === 'voice' ? voiceHint : page === 'modes' ? 'How Dial works in this chat.' : (widget?.working ?? snap?.turnRunning) ? 'Applies next turn.' : widget ? 'For this Companion chat only.' : 'This chat only.') }}</p>
          </div>
          <div v-if="!role && snap?.connection.state === 'live'" class="segmented" role="group" aria-label="Picker tabs">
            <button :class="{ on: page === 'model' }" :aria-pressed="page === 'model'" @click="page = 'model'; nextTick(() => search?.focus())">Model</button>
            <button :class="{ on: page === 'modes' }" :aria-pressed="page === 'modes'" @click="showModes">Chat modes</button>
            <button :class="{ on: page === 'voice' }" :aria-pressed="page === 'voice'" @click="page = 'voice'">Voice</button>
          </div>
          <button class="icon-btn dismiss" aria-label="Close picker" @click="close()"><Icon name="cross" :size="16" /></button>
        </header>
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
        <div class="search">
          <Icon name="search" :size="15" />
          <input ref="search" v-model="query" aria-label="Search models" placeholder="Search models" spellcheck="false" @keydown="onKey" />
          <select v-model="ui.modelPickerSort" class="s-select sort" aria-label="Sort models" title="Newest uses dates reported by providers">
            <option value="grouped">Grouped</option>
            <option value="newest">Newest</option>
          </select>
          <button class="refresh" title="Reload the model list" aria-label="Reload the model list" :disabled="widget?.loading" @click="refreshModels">
            <Icon name="refresh" :size="13" />
          </button>
        </div>
        <div class="picker-body">
        <nav class="rail" aria-label="Model sources">
          <div class="sources" role="group" aria-label="Show models from">
            <button v-for="source in sources" :key="source.key" class="source" :aria-pressed="filter === source.key" @click="filter = source.key">
              <Icon :name="source.icon" :size="14" /><span class="truncate">{{ source.label }}</span><span v-if="source.count" class="count">{{ source.count }}</span>
            </button>
            <span v-if="orderedProviders.length" class="rail-label">Providers</span>
            <button v-for="p in orderedProviders" :key="p.provider" class="source" :aria-pressed="filter === p.provider"
              :title="p.hasVerifiedChat ? 'Has verified chat models' : undefined" @click="filter = filter === p.provider ? 'all' : p.provider">
              <span class="truncate">{{ providerName(p.provider) }}</span> <span class="count">{{ p.count }}</span>
            </button>
          </div>
          <div v-if="!widget" class="rail-foot">
            <button class="source" title="Download models to run on this computer" @click="openModelSettings('library')"><Icon name="download" :size="14" />Get models…</button>
            <button class="source" title="Sign in or add an API key" @click="openModelSettings('providers')"><Icon name="plus" :size="14" />Add provider…</button>
            <button class="source" title="Choose models for background work" @click="openModelSettings('roles')"><Icon name="gear" :size="14" />Roles &amp; presets…</button>
          </div>
        </nav>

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
            <div v-for="m in group.rows" :key="roleOption(m)?.row?.route_id ?? `${m.provider}/${m.modelId}`" class="model-line">
              <button
                class="row"
                :aria-current="isCurrent(m) || undefined"
                :class="{ active: flat[active] === m, current: isCurrent(m) }"
                :title="readyNote(m) || undefined"
                @mouseenter="active = flat.indexOf(m)"
                @click="choose(m)"
              >
                <span class="name truncate">{{ friendlyModelName(m.label) }}</span>
                <span class="id truncate" :class="{ mono: showsId(m) }" :title="roleOption(m)?.routeLabel ?? `${m.provider}/${m.modelId}`">{{ showsId(m) ? `${m.provider}/${displayModelName(m.modelId)}` : oneProvider ? '' : providerName(m.provider) }}<template v-if="isOnDeviceModel(m) && filter !== 'on-device'"> · On-device</template><template v-if="roleOption(m)?.routeLabel"> · {{ roleOption(m)?.routeLabel }}</template></span>
                <span v-if="m.catalogOnly && (!chatReadiness(m) || chatReadiness(m)?.state === 'ready')" class="availability">Catalog only</span>
                <span v-else-if="readyNote(m)" class="ready-note">{{ readyNote(m) }}</span>
                <span v-else-if="chatReadiness(m)" class="availability">
                  {{ unavailableForChat(m) ? 'Unavailable for chat' : pickerReadinessLabel(chatReadiness(m)) }}
                  <span v-if="chatReadiness(m)?.detail" class="reason"> · {{ chatReadiness(m)?.detail }}</span>
                </span>
                <span class="tags">
                  <span v-if="fitBadge(m)" class="tag fit" :class="fitBadge(m)!.tone" :title="fitBadge(m)!.tip">{{ fitBadge(m)!.label }}</span>
                  <span v-if="m.reasoning" class="tag" title="Supports reasoning"><Icon name="brain" :size="11" /></span>
                  <span v-if="m.video" class="tag" title="Takes video files directly"><Icon name="monitor" :size="11" /></span>
                  <span v-if="m.audio" class="tag" title="Takes audio files directly"><Icon name="volume" :size="11" /></span>
                  <span class="tag context" :title="context(m) ? `Reads up to ${context(m)} tokens at once` : undefined">{{ context(m) }}</span>
                </span>
                <Icon v-if="isCurrent(m)" class="tick" name="check" :size="14" />
              </button>
              <button
                v-if="canTune"
                type="button"
                class="fav-btn tune-btn"
                :aria-label="`Settings for ${m.label}`"
                title="Model settings"
                @click.stop="tuned = m"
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
            </div>
            <button v-for="catalog in group.collapsed" :key="catalog.provider" class="expand-row" @click="expandProvider(catalog.provider)">
              Show all {{ catalog.count }} {{ providerName(catalog.provider) }} models…
            </button>
          </template>
        </div>
        </div>
        <p v-if="engineStatus" class="empty" role="status">{{ engineStatus }}</p>
        <div v-if="levels.length || (!role && !widget && applied && snap?.connection.state === 'live')" class="dock">
          <details v-if="!role && !widget && applied && snap?.connection.state === 'live'" class="session-model">
            <summary>Current: {{ friendlyModelName(applied.label) }} · {{ applied.provider ? providerName(applied.provider) : 'unknown provider' }}</summary>
            <div v-if="choiceWaits && current && modelKey(applied) !== modelKey(current)">Next turn: {{ friendlyModelName(current.label) }}</div>
            <div>{{ applied.modelId }} · {{ selectedRoute(applied, models) }} · {{ lastRequestLabel(applied, lastRequest) }}</div>
            <div v-if="appliedReasoning">Reasoning: {{ appliedReasoning.label }} · {{ appliedReasoning.source }}</div>
            <div v-else>Reasoning cannot be adjusted for this model.</div>
            <div v-if="snap.context?.window || snap.context?.loadedWindow || snap.context?.requestedWindow">
              Context (tokens):
              <span v-if="snap.context.window">{{ snap.context.window.toLocaleString() }} limit </span>
              <span v-if="snap.context.loadedWindow">{{ snap.context.loadedWindow.toLocaleString() }} loaded </span>
              <span v-if="snap.context.requestedWindow">{{ snap.context.requestedWindow.toLocaleString() }} requested</span>
            </div>
            <div>
              <template v-if="defaultModel">New chats start with <span :title="defaultModel.route ?? undefined">{{ defaultName ?? 'a model chosen by Dial' }}</span><template v-if="defaultModel.source"> · {{ defaultModel.source }}</template>. </template>
              <button class="s-link" title="Change the default in Settings" @click="openModelSettings('')">Change default…</button>
            </div>
            <AnthropicBilling v-if="canTune && snap && !snap.historyLoading && applied.provider === 'anthropic'"
              :key="JSON.stringify([snap.workspace.root, snap.engineId, snap.sessionId])" :snap="snap" />
          </details>
          <button v-if="canBeDefault && !role && snap?.connection.state === 'live'" class="s-link" :title="`Start new chats with ${current!.label}`" @click="useForNewChats(snap, current!)">Use for new chats</button>
          <div v-if="levels.length" class="thinking" role="group" aria-label="Reasoning" :title="`${role ? 'This role' : 'This chat'}. Higher effort can take longer and use more tokens.`">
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
        </div>
        </template>
      </dialog>
    <ModelSettings v-if="tuning && snap" :key="modelKey(tuning)" :snap="snap" :provider="tuning.provider" :model-id="tuning.modelId" :label="tuning.label" @close="closeTuning">
      <SGroup v-if="tuning.local && snap.connection.state === 'live'" title="On this computer">
        <SRow v-if="tuning.localEngine" label="Runs with" description="The engine that runs this model. Choosing one that isn’t installed sets it up first. Saved everywhere.">
          <select class="s-select" :aria-label="`Inference engine for ${tuning.label}`" :value="tuning.localEngine.choices.includes(tuning.localEngine.selected) ? tuning.localEngine.selected : ''" :disabled="changingEngine" @change="changeEngine(tuning, $event)">
            <option v-if="!tuning.localEngine.choices.includes(tuning.localEngine.selected)" value="" disabled>Choose an engine…</option>
            <option v-for="id in tuning.localEngine.choices" :key="id" :value="id">{{ engineOptionLabel(tuning.localEngine, id) }}</option>
          </select>
          <template v-if="engineStatus" #below-text><p class="s-desc" role="status">{{ engineStatus }}</p></template>
        </SRow>
        <SRow label="Files" :description="details?.plan ? `${details.plan.source} · ${gib(details.plan.bytes)}` : 'Where the model is stored and how much space it takes.'">
          <button v-if="!details" class="btn btn-secondary" @click="inspectModel(tuning)">Show files</button>
          <button v-else-if="details.plan && !cannotRemove(details.row)" class="btn btn-danger" :disabled="managing" @click="removeModel">Delete from disk…</button>
          <template v-if="details" #below-text>
            <p v-if="details.error" class="s-error" role="alert">{{ details.error }}</p>
            <p v-else-if="!details.plan" class="s-desc" role="status">Looking up model files…</p>
            <template v-if="details.plan">
              <p class="s-desc folder">{{ details.plan.folder }}</p>
              <p v-if="cannotRemove(details.row)" class="s-desc">{{ cannotRemove(details.row) }}</p>
            </template>
          </template>
        </SRow>
        <SRow v-if="fitBadge(tuning)" label="Memory" :description="fitBadge(tuning)!.tip">
          <span class="fit" :class="fitBadge(tuning)!.tone">{{ fitBadge(tuning)!.label }}</span>
        </SRow>
      </SGroup>
    </ModelSettings>
  </div>
</template>

<style scoped>
.role-trigger { width: 240px; max-width: 100%; text-align: left; }
.role-trigger .truncate { display: block; }
.session-model { flex: 1 1 200px; min-width: 0; font-size: var(--text-sm); color: var(--text-muted); overflow-wrap: anywhere; }
.session-model summary { cursor: pointer; }
.session-model:not([open]) summary { white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.session-model[open] { flex-basis: 100%; max-height: 30vh; overflow-y: auto; line-height: 1.6; }
.session-model > div { font-size: var(--text-xs); }
.session-model > div, .session-model > :deep(.billing) { padding: 0 0 0 var(--space-md); }
.folder { font-family: var(--font-mono); overflow-wrap: anywhere; }
.availability { grid-column: 2 / -1; grid-row: 2; font-size: var(--text-xs); color: var(--text-muted); overflow-wrap: anywhere; }
/* A working model needs no note on screen; its state stays in the tooltip and accessible name. */
.ready-note { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
.row:not(:focus, :hover, .active) .reason { display: none; }
.resident-bar { flex: 1 1 100%; display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); font-size: var(--text-xs); color: var(--text-muted); }
.resident-status { display: inline-flex; align-items: center; gap: var(--space-xs-sm); min-width: 0; }
.resident-status .dot { width: 7px; height: 7px; border-radius: 999px; background: var(--border-strong); flex: none; }
.resident-status .dot.on { background: var(--success, #2ea043); }
.unload-btn { padding: var(--space-xxs) var(--space-sm); font-size: var(--text-xs); height: 22px; }
.fit.fits { color: var(--success, #2ea043); }
.fit.tight { color: var(--warning); }
.fit.wont { color: var(--danger); }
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
  /* One size for every tab and filter, so nothing jumps while choosing. */
  height: min(620px, calc(100dvh - 64px));
  max-height: none;
  padding: 0;
  border: 1px solid var(--border);
  color: var(--text);
}
.menu.compact { width: calc(100vw - 24px); height: calc(100dvh - 24px); }
.menu[open] {
  display: flex;
  flex-direction: column;
  border-radius: var(--radius-xl);
  background: var(--raised);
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
.menu > .picker-body { flex: 1 1 0; min-height: 0; }
.menu > .modes-list, .menu > .voice-page { flex: 0 1 auto; min-height: 0; overflow-y: auto; }
.voice-page { padding: var(--space-md); }
.picker-head { align-items: center; gap: var(--space-md); padding: var(--space-md-lg) var(--space-lg) var(--space-md); }
.dismiss { flex: none; }
.search {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  margin: 0 var(--space-lg) var(--space-md);
  padding: var(--space-xs-sm) var(--space-xs-sm) var(--space-xs-sm) var(--space-md);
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
.sort {
  max-width: 42%;
  height: 24px;
  padding: 0 24px 0 var(--space-xs-sm);
  color: var(--text-muted);
  background-color: transparent;
  border-color: transparent;
  font-size: var(--text-sm);
}
.sort:hover { background-color: var(--hover); color: var(--text); }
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
.picker-body {
  display: grid;
  grid-template-columns: 184px minmax(0, 1fr);
  border-top: 1px solid var(--border);
}
.rail {
  display: flex;
  flex-direction: column;
  min-height: 0;
  border-right: 1px solid var(--border);
}
.sources { flex: 1; min-height: 0; overflow-y: auto; overscroll-behavior: contain; padding: var(--space-sm); }
.rail-foot { flex: none; padding: var(--space-sm); border-top: 1px solid var(--border); }
.rail-label { display: block; padding: var(--space-md) var(--space-sm) var(--space-xs); font-size: var(--text-xs); color: var(--text-faint); }
.source {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  width: 100%;
  height: 28px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
  text-align: left;
  white-space: nowrap;
}
.source > :deep(svg) { flex: none; }
.source:hover { background: var(--hover); color: var(--text); }
.source[aria-pressed="true"] { background: var(--active); color: var(--text); font-weight: 500; }
.source .count { margin-left: auto; font-size: var(--text-xs); font-weight: 400; color: var(--text-faint); font-variant-numeric: tabular-nums; }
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
.fav-btn.tune-btn { opacity: 0.55; }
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
.list {
  min-height: 0;
  overscroll-behavior: contain;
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
  padding: var(--space-md) var(--space-sm-md) var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.row {
  position: relative;
  display: grid;
  /* The check has its own column, so every name starts on one line. */
  grid-template-columns: 14px fit-content(62%) minmax(0, 1fr) auto;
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
.name {
  grid-column: 2;
  font-size: var(--text-ui);
}
.current .name {
  grid-column: 2;
  color: var(--text);
  font-weight: 500;
}
.id {
  grid-column: 3;
  font-size: var(--text-xs);
  line-height: 1.4;
  color: var(--text-faint);
}
.id.mono { font-family: var(--font-mono); }
.tags {
  grid-row: 1;
  grid-column: 4;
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
.tag.context { justify-content: flex-end; min-width: 44px; }
.tick {
  grid-row: 1;
  grid-column: 1;
  align-self: center;
  color: var(--text);
}
.download-badge { flex: none; color: var(--accent); }
.transfer {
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
  flex: none;
  max-width: 100%;
  gap: var(--space-sm-md);
}
/* Reasoning belongs to the current model named beside it. */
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
.dock {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: var(--space-sm) var(--space-md);
  padding: var(--space-sm-md) var(--space-lg);
  border-top: 1px solid var(--border);
  font-size: var(--text-sm);
}
/* Narrow windows and Companion: sources become one strip that scrolls sideways. */
@media (max-width: 640px) {
  .menu { height: calc(100dvh - 24px); }
  .picker-head { flex-wrap: wrap; gap: var(--space-sm); padding: var(--space-md); }
  .picker-head .segmented { order: 1; flex: 1 0 100%; }
  .picker-head .segmented button { flex: 1; }
  .search { margin: 0 var(--space-md) var(--space-sm); }
  .picker-body { grid-template: auto minmax(0, 1fr) / minmax(0, 1fr); border-top: 0; }
  .rail { flex-direction: row; overflow-x: auto; border-right: 0; border-bottom: 1px solid var(--border); padding: 0 var(--space-md) var(--space-sm); }
  .sources, .rail-foot { display: flex; flex: none; overflow: visible; padding: 0; border: 0; }
  .rail-label { display: none; }
  .source { width: auto; }
  .row .id { grid-row: 2; grid-column: 2 / -1; }
  .row .name { grid-column: 2 / 4; }
  .row .availability { grid-row: 3; }
  .dock { padding: var(--space-sm) var(--space-md); }
  .thinking .faint { display: none; }
  .thinking { gap: var(--space-sm); }
  .chip { padding-inline: 7px; }
}
</style>
