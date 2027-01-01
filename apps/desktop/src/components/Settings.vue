<script setup lang="ts">
import { isExperiment, localComparison } from "./settings/rowComparison";
// Settings: a sidebar of pages grouped by purpose, and the page. Desktop pages work without an
// engine; engine pages come from its settings reference and save through `dial config`.
import { DEFAULTS as appearanceDefaults } from "../appearancePrefs";
import { computed, nextTick, onMounted, provide, ref, watch } from "vue";
import LoadingRows from "./LoadingRows.vue";
import { ask } from "../confirmation";
import { appRevealRequest, VM_PROVIDERS } from "../appRunner";
import { BAUDS } from "../boardConsole";
import { boardPrefs, vmPrefs, BOARDS_DEFAULTS, VM_DEFAULTS } from "../panelPreferences";
import { showPanel } from "../workspace";
import { refreshReplay, replayStatus } from "../replay";
import type { OpenSnapshot, Setting, SettingScope, Snapshot } from "../types";
import { resetSettingRow, restartQueued, restartWhenIdle, restoreSettingChange, settings, settingsPage } from "../bridge";
import { appearance, type Theme } from "../appearance";
import { notifications, setNotifications } from "../notifications";
import { canRestore, settingFeedback, settingOwner } from "../settingsFeedback";
import { PAGE_SAVES, PAGE_SCOPE, changedCounts, changedTitle, hasSources, resetScope, saveScope } from "../settingScope";
import { settingMatches } from "../settingSearch";
import { setupAnswers } from '../setupState';
import { APP_ROWS, entryOf, NAV_GROUPS, navGroups as buildNav, pageInfo, pageOfSetting, resolvePage, type NavPage } from "../settingsNav";
import { COMPACTION_GROUPS, compactionSection, isCompactionSetting, isCompactionThreshold, PERCENT_KEY, TOKENS_KEY } from "../compactionSettings";
import { ui } from "../ui";
import { engineUpdateAvailable, updates } from "../updates";
import Icon, { PATHS } from "./Icon.vue";
import SettingRow from "./SettingRow.vue";
import CompactionTrigger from "./settings/CompactionTrigger.vue";
import AppearanceSettings from "./AppearanceSettings.vue";
import UpdatesSettings from "./UpdatesSettings.vue";
import HealthSettings from "./HealthSettings.vue";
import VoiceInputHealth from "./VoiceInputHealth.vue";
import PiperVoiceSetup from "./PiperVoiceSetup.vue";
import HorizonKvSetup from "./HorizonKvSetup.vue";
import MaintenanceSettings from "./MaintenanceSettings.vue";
import NotificationSettings from "./NotificationSettings.vue";
import TypeSettings from "./TypeSettings.vue";
import ModelLibrary from "./ModelLibrary.vue";
import ProviderSettings from "./ProviderSettings.vue";
import WebSearchSettings from "./WebSearchSettings.vue";
import RolesPresets from "./RolesPresets.vue";
import ImageSettings from "./ImageSettings.vue";
import LoraTraining from "./LoraTraining.vue";
import ProjectTools from "./ProjectTools.vue";
import { isProjectTab } from "./projectPage";
import SettingsTransfer from "./SettingsTransfer.vue";
import IntegrationsSettings from "./IntegrationsSettings.vue";
import BrowserExtensionSettings from "./BrowserExtensionSettings.vue";
import ModelProfiles from "./ModelProfiles.vue";
import ComputerUseSettings from "./ComputerUseSettings.vue";
import SetupHome from "./SetupHome.vue";
import SPage from "./settings/SPage.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SDefaultThinking from "./settings/SDefaultThinking.vue";
import SSwitch from "./settings/SSwitch.vue";
import SidebarSectionSetting from "./settings/SidebarSectionSetting.vue";
import IdentitySettings from "./settings/IdentitySettings.vue";
import NudgeThresholds from "./NudgeThresholds.vue";
import CompanionWakeSetting from "./settings/CompanionWakeSetting.vue";
import SSegmented from "./settings/SSegmented.vue";
import RoutinesPanel from "./RoutinesPanel.vue";
import "./settings/settings.css";

type IconName = keyof typeof PATHS;
/** A page from `settingsNav`, or `engine:<tab>` for an engine tab it does not know. */
type PageId = string;

// Without a project (the welcome screen) global pages work directly, including providers and the
// local model library; engine settings and per-project tools open once a project is chosen.
const props = defineProps<{ snap: Snapshot }>();
const emit = defineEmits<{ openCompanionMemory: [root: string] }>();
const project = computed(() => (props.snap.workspace ? (props.snap as OpenSnapshot) : null));
const icon = (p: NavPage) => p.icon as IconName;

const page = computed(() => (project.value ? settingsPage.value : null));
const live = computed(() => props.snap.connection.state === "live");
const query = ref("");
const scope = ref<SettingScope>("global");
const scopeOptions = [{ value: 'global', label: 'Everywhere' }, { value: 'project', label: 'This project' }];
const scopeDestination = computed(() => scope.value === 'global' ? 'every project' : `${props.snap.workspace?.name ?? 'this project'} only`);
const scopeHelp = computed(() => `Saving for ${scopeDestination.value}. A value saved for this project overrides the everywhere value.${sourced.value ? " Resets apply where each value was saved." : ""} Changes apply right away${props.snap.turnRunning ? ", once the running turn ends" : ""}; those marked Restart on the next start.`);
type Listing = 'changed' | 'project' | 'restart';
const listing = ref<Listing | ''>('');
const changedOnly = computed(() => listing.value !== "");
function toggleListing(which: Listing) {
  listing.value = listing.value === which ? "" : which;
  query.value = "";
}
const search = ref<HTMLInputElement | null>(null);
const body = ref<HTMLElement | null>(null);

// Keep the requested entry while the engine loads: a hub's first available tab can change.
const requested = ref<string>(ui.settingsTab);
const current = computed<PageId>(() => {
  const id = resolvePage(requested.value);
  const entry = nav.value.flatMap(g => g.pages).find(e => e.id === requested.value || e.id === id);
  if (entry) return entry.members[0].id;
  return pageInfo(id) ? id : "overview";
});
const info = computed(() => pageInfo(current.value));
// Search results span pages, so they carry no single place.
provide(PAGE_SCOPE, computed(() => {
  if (overlay.value || needsProject.value) return null;
  if (current.value === "voice" && !project.value) return PAGE_SAVES.computer;
  return info.value?.saves ? PAGE_SAVES[info.value.saves] : null;
}));
/** The page needs a project and none is open. */
const needsProject = computed(() => !project.value && !info.value?.noProject);
// A slash command or palette entry can ask for a page while Settings is already open. The request
// is consumed, so asking for the same page again (a row's "Manage in Providers") still moves.
watch(() => ui.settingsTab, (t) => {
  if (!t) return;
  go(t);
  ui.settingsTab = "";
});

onMounted(() => {
  // The page gets focus, not the search box (no ring on open); typing anywhere goes to search.
  sheet.value?.focus();
  ui.settingsTab = "";
});
const sheet = ref<HTMLElement | null>(null);
/** Bumped when the timer form saves, so the list above it reloads. */
const scheduleRevision = ref(0);
/** A printable key pressed outside a field starts a settings search. */
function typeToSearch(event: KeyboardEvent) {
  if (event.metaKey || event.ctrlKey || event.altKey || event.isComposing || event.key.length !== 1 || event.key === " ") return;
  const t = event.target as HTMLElement | null;
  if (t?.closest("input, textarea, select, [contenteditable='true'], [role='textbox']")) return;
  search.value?.focus();
}
// A different worker may already be live, but its page still needs loading.
watch([() => project.value?.workspace.root, () => project.value?.engineId, () => project.value?.sessionId, live, () => props.snap.historyLoading],
  () => { if (project.value && live.value && !props.snap.historyLoading) void settings.load(project.value); }, { immediate: true });

/** Plainer words for the recording switches on Privacy. */
const REPLAY_WORDS: Record<string, { label: string; description: string }> = {
  "replay.enabled": { label: "Screen replay", description: "Keep the last few minutes of your screen in memory, never on disk, so you can ask an agent about something that already happened. Needs screen recording permission." },
  "replay.audio": { label: "Replay sound", description: "Keep computer audio in memory. Ask “What was that sound?” or attach the replay with sound. Sending it shares audio or a transcript with your model." },
  "replay.microphone": { label: "Replay microphone", description: "Record nearby voices continuously during Screen replay, including in replay attachments. Get permission first. Turning this off clears microphone history." },
};
// The engine owns the schema and values. Give its compaction keys their own page even when
// the connected engine files them under Model or another tab, then file each on its page.
const all = computed(() => (page.value?.settings ?? []).map(s => {
  const row = isCompactionSetting(s.key) ? { ...s, tab: "Compaction", section: compactionSection(s.key) } : s;
  return { ...row, ...REPLAY_WORDS[row.key], page: pageOfSetting(row) };
}));
const piperSelected = computed(() => all.value.some(s => s.key === "voice.tts.backend" && s.value === "piper"));
const horizonKvEnabled = computed(() => all.value.some(s => s.key === "experimental.horizon_kv" && s.value === true));
/** The pages the engine's settings land on, or `null` until they load. */
const engineIds = computed(() => (page.value ? new Set(all.value.map((s) => s.page)) : null));
const nav = computed(() => buildNav({ project: !!project.value, engineIds: engineIds.value }));
/** The menu entry holding the current page, and the pages it shows as tabs. */
const currentEntry = computed(() => nav.value.flatMap((g) => g.pages).find((e) => e.id === entryOf(current.value)));
const tabs = computed(() => (!overlay.value && (currentEntry.value?.members.length ?? 0) > 1 ? currentEntry.value!.members : []));
/** Changed engine settings across an entry's tabs, for its menu badge. */
const entryChanged = (e: { members: NavPage[] }) => e.members.reduce((n, m) => n + (changedOn.value.get(m.id) ?? 0), 0);
const collapsed = ref(new Set<string>(NAV_GROUPS.filter(g => g.folded).map(g => g.id)));
function toggleGroup(id: string, label: HTMLElement) {
  if (!collapsed.value.delete(id)) { collapsed.value.add(id); return; }
  // The last group opens below the fold: bring its pages up, or the click seems to do nothing.
  void nextTick(() => {
    const items: Element[] = [];
    for (let el = label.nextElementSibling; el?.classList.contains("item"); el = el.nextElementSibling) items.push(el);
    items.at(-1)?.scrollIntoView({ block: "nearest" });
    label.scrollIntoView({ block: "nearest" });
  });
}

const percentTrigger = computed(() => all.value.find(s => s.key === PERCENT_KEY));
const tokenTrigger = computed(() => all.value.find(s => s.key === TOKENS_KEY));
const triggerRows = computed(() => [percentTrigger.value, tokenTrigger.value].filter(s => s !== undefined));
const hasTriggerPicker = computed(() => triggerRows.value.length === 2 && triggerRows.value.every(s =>
  s.control.type === "number" && s.control.auto && !s.redacted));
const changedOn = computed(() => {
  const totals = new Map<string, number>();
  for (const s of all.value) if (s.modified) totals.set(s.page, (totals.get(s.page) ?? 0) + 1);
  return totals;
});
/** The engine reports which layer sets each value (older engines do not). */
const sourced = computed(() => hasSources(all.value));
const counts = computed(() => changedCounts(all.value));
const changedTotal = computed(() => counts.value.total);
const projectTotal = computed(() => all.value.filter((s) => s.source === "project").length);
const answers = computed(() => setupAnswers(props.snap));
const restartTotal = computed(() => all.value.filter(s => s.restart).length);

/** A whole-table setting that other settings already show field by field. */
function isRawTable(s: Setting) {
  return s.control.type === "table" && all.value.some((o) => o.key !== s.key && o.key.startsWith(`${s.key}.`));
}

// ── Search ───────────────────────────────────────────────────────────────────

const terms = computed(() => query.value.trim().toLowerCase().split(/\s+/).filter(Boolean));
const searching = computed(() => terms.value.length > 0);
const has = (hay: string) => terms.value.every((t) => hay.toLowerCase().includes(t));
const computerHit = computed(() => searching.value && !changedOnly.value && live.value && !!project.value && has("computer use desktop control mouse keyboard screenshots"));
const pageLabel = (id: PageId) => pageInfo(id)?.label ?? id;

const pageHits = computed(() => {
  if (!searching.value || changedOnly.value) return [];
  return nav.value.flatMap((g) => g.pages.flatMap((e) => (e.hub ? [e, ...e.members] : e.members).map((p) => ({ ...p, category: g.title })))).filter((p) => has(`${p.category} ${p.label} ${p.about} ${p.words ?? ""}`) || (
    p.id === "compaction" && hasTriggerPicker.value && triggerRows.value.some(s => settingMatches(terms.value, s, "Compaction"))
  ));
});

/** The app's own rows that match, on pages listed now. */
const appRowHits = computed(() => {
  if (!searching.value || changedOnly.value) return [];
  const listed = new Set(nav.value.flatMap((g) => g.pages.flatMap((e) => e.members.map((m) => m.id))));
  return APP_ROWS.filter((r) => listed.has(r.page) && (project.value || pageInfo(r.page)?.noProject) && has(`${r.label} ${r.words}`));
});

/** The engine files leftovers under "Configuration"; on a page that reads as "General". */
const sectionName = (s: Setting) => !s.section || s.section === "Configuration" || s.section === s.tab ? "General" : s.section;

/** Settings shown on the current page, or found by search, grouped by section. */
const groups = computed(() => {
  const out: { id: string; title: string; items: (Setting & { page: string })[] }[] = [];
  for (const s of all.value) {
    if (listing.value === "project" && s.source !== "project") continue;
    if (listing.value === "changed" && !s.modified) continue;
    if (listing.value === 'restart' && !s.restart) continue;
    if (searching.value) {
      if (!changedOnly.value && hasTriggerPicker.value && isCompactionThreshold(s.key)) continue;
      if (!settingMatches(terms.value, s, pageLabel(s.page))) continue;
    } else if (!changedOnly.value && (s.page !== current.value || isRawTable(s))) continue;
    const section = sectionName(s);
    const title = searching.value || changedOnly.value
      ? section === "General" ? pageLabel(s.page) : `${pageLabel(s.page)} · ${section}`
      : section;
    let g = out.find((x) => x.title === title);
    if (!g) out.push((g = { id: `sec-${out.length}`, title, items: [] }));
    g.items.push(s);
  }
  return out;
});
const experimentNote = computed(() => groups.value.some(g => g.items.some(isExperiment))
  ? 'Experimental · Benefits are unproven. These settings can change or disappear, and may affect quality, speed or cost. Try one in This project. Reset removes the saved value; another layer may still apply.' : '');
const orderedGroups = computed(() => current.value === "compaction" && !overlay.value
  ? [...groups.value].sort((a, b) => COMPACTION_GROUPS.indexOf(a.title) - COMPACTION_GROUPS.indexOf(b.title))
  : groups.value);
/** Whole tables on this page that other rows already cover; kept reachable but out of the way. */
const rawTables = computed(() => all.value.filter((s) => s.page === current.value && isRawTable(s)));

const overlay = computed(() => searching.value || changedOnly.value);
/** The engine's settings lead the page: engine-only pages, Voice (its wake word follows them),
 *  and Safety (approvals and the sandbox come before the permission rules). */
const engineFirst = computed(() => !!info.value?.engineOnly || current.value === "voice" || current.value === "safety");
/** The engine's settings for this page, drawn after the page's own controls (or alone). The
 *  overview draws its essentials inside Quick settings instead. */
const engineHere = computed(() => !overlay.value && !!project.value && current.value !== "overview"
  && (engineFirst.value || groups.value.length > 0 || rawTables.value.length > 0));
/** An engine-led page whose settings are not here yet. */
const engineWaiting = computed(() => !overlay.value && !!project.value && engineFirst.value && !page.value);

// ── Navigation ───────────────────────────────────────────────────────────────

watch([query, listing], () => body.value?.scrollTo({ top: 0 }), { flush: 'post' });
watch([current, overlay], () => {
  if (overlay.value || !info.value) return;
  collapsed.value.delete(info.value.group);
  nextTick(() => sheet.value?.querySelector('.nav .active')?.scrollIntoView({ block: 'nearest' }));
}, { immediate: true });
function go(id: string) {
  const fromPage = body.value?.contains(document.activeElement);
  requested.value = id;
  query.value = "";
  listing.value = "";
  nextTick(() => {
    body.value?.scrollTo({ top: 0 });
    // In-page shortcuts disappear on navigation. Continue from the destination, not the window.
    if (fromPage && document.activeElement === document.body) {
      const destination = body.value?.querySelector<HTMLElement>('.subtab.active') ?? sheet.value?.querySelector<HTMLElement>('.nav .active');
      destination?.focus({ preventScroll: true });
    }
  });
}
/** Open a search result where it lives: its page, scrolled to the row, marked and focused. */
async function locate(pageId: string, find: (row: HTMLElement) => boolean) {
  go(pageId);
  await nextTick();
  const row = [...(body.value?.querySelectorAll<HTMLElement>(".s-row") ?? [])].find(find);
  if (!row) return;
  const folded = row.closest("details");
  if (folded) folded.open = true;
  row.scrollIntoView({ block: "center" });
  row.querySelector<HTMLElement>(".s-control :is(button, input, select, textarea):not(:disabled)")?.focus({ preventScroll: true });
  row.classList.add("located");
  setTimeout(() => row.classList.remove("located"), 2400);
}
const locateSetting = (s: { key: string; page: string }) => locate(s.page, (row) => row.dataset.setting === s.key);
const locateAppRow = (r: { page: string; label: string }) => locate(r.page, (row) => row.querySelector(".s-label > span")?.textContent?.trim() === r.label);
function jump(id: string) {
  const target = body.value?.querySelector(`#${id}`);
  if (target instanceof HTMLDetailsElement) target.open = true;
  target?.scrollIntoView({ behavior: "smooth", block: "start" });
}
function close() {
  ui.settingsOpen = false;
  ui.settingsTab = "";
}
function openFeature(panel: "boards" | "vm") {
  if (!project.value) return;
  if (panel === "vm") appRevealRequest.value = { workspaceRoot: project.value.workspace.root, guestTarget: "vm" };
  close();
  showPanel(panel === "vm" ? "app" : "boards");
}

// ── Home ─────────────────────────────────────────────────────────────────

/** The engine settings on the overview, with plainer words than the reference uses. */
const QUICK: Record<string, { label: string; description: string }> = {
  // The row adds its own line about the session picker; a second description would repeat it.
  model: { label: "Default model", description: "" },
  local_context_window: { label: "Local model context window", description: "Default token limit for local models. Auto follows the model or server capacity. A custom current-model limit takes precedence." },
  approval: { label: "Ask before acting", description: "When Dial stops to ask before it edits files or runs commands. It does not limit what a command can reach once it runs; Sandbox does." },
  "sandbox.mode": { label: "Sandbox", description: "What commands can reach once they run, even if you approved them: no limits (Off), project writes only (Dev), or project only with no network (Strict)." },
  "ui.show_thinking": { label: "Preview reasoning", description: "Show a short preview in folded reasoning rows. Click a row to read the full reasoning either way." },
};
const quick = computed(() =>
  Object.entries(QUICK).flatMap(([key, words]) => {
    const s = all.value.find((x) => x.key === key);
    return s ? [{ ...s, ...words }] : [];
  }),
);
/** The engine's own short list of everyday settings, shown with the quick settings. */
const essentials = computed(() => all.value.filter((s) => s.page === "overview" && !Object.hasOwn(QUICK, s.key)));
/** A confirmed settings write refreshes the saved values, even when the worker is busy. */
const replayEnabled = (key: string) => all.value.find((s) => s.key === key)?.value === true;
const replayScreen = computed(() => replayEnabled("replay.enabled"));
const replaySound = computed(() => replayEnabled("replay.audio"));
const replayMic = computed(() => replayEnabled("replay.microphone"));
watch([replayScreen, replaySound, replayMic, () => project.value?.workspace.root, () => project.value?.engineId, live, current],
  ([screen, , , root, , connected, page], _previous, onCleanup) => {
    if (!root || !connected) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    onCleanup(() => { stopped = true; clearTimeout(timer); });
    const update = async () => {
      await refreshReplay(root);
      // Keep the visible history and recorder errors current without polling other pages.
      if (!stopped && screen && page === 'privacy') timer = setTimeout(update, 2000);
    };
    void update();
  }, { immediate: true });
const replayNote = computed(() => {
  const root = project.value?.workspace.root;
  if (!replayScreen.value) return '';
  const status = root && live.value ? replayStatus.value[root] : undefined;
  if (!status) return 'Screen replay status unknown. Reconnect to verify capture.';
  if (status.capture_paused) return 'Paused in Capture privacy. Replay history cleared. Resume from the composer lock button.';
  const retention = `Keeps up to ${status.seconds}s in memory. Turn off Screen replay to clear history. Existing attachments stay in chats and drafts.`;
  if (status.error) return `Screen replay: ${status.error} ${retention}`;
  if (!status.enabled || !status.recording) return `Screen replay is not recording. ${retention}`;
  const sound = !status.audio ? '' : status.audio_error ? ` Sound: ${status.audio_error}` : ` With sound (${status.audio_secs ?? 0}s).`;
  return `Screen replay is recording: ${status.span_secs}s of history so far.${sound} ${retention}`;
});
const replayMicNote = computed(() => {
  const root = project.value?.workspace.root;
  const status = root && live.value ? replayStatus.value[root] : undefined;
  if (!replayScreen.value || !replayMic.value || !status?.enabled || !status.microphone) return "";
  if (status.microphone_error) return `Replay microphone: ${status.microphone_error}`;
  return status.microphone_secs
    ? `Replay microphone is recording (${status.microphone_secs}s in history).`
    : "Replay microphone: waiting for microphone audio.";
});
const THEMES: { value: Theme; label: string }[] = [
  { value: "system", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];
/** What needs a look, for the overview: the menu on the left already lists every page. */
const attention = computed(() => {
  const out: { id: PageId; icon: IconName; title: string; detail: string }[] = [];
  const c = props.snap.connection;
  if (updates.app) out.push({ id: "updates", icon: "download",
    title: `Dial ${updates.app.version} ${updates.appInstalled ? 'is installed' : 'is available'}`,
    detail: updates.appStatus || (updates.appInstalled ? "Restart to finish." : "Install the new version of the app.") });
  if (engineUpdateAvailable()) out.push({ id: "updates", icon: "download", title: "A newer Dial engine is available", detail: updates.engineProgress || updates.engineError || "Update the engine this app runs." });
  if (c.state === "failed" || c.state === "ended") out.push({ id: "updates", icon: "refresh", title: "The Dial engine isn't running", detail: "See which engine Desktop runs and what went wrong at startup." });
  return out;
});
/** What this setup is running, for the overview. */
const setup = computed(() => {
  const c = props.snap.connection;
  const engine = c.state === "live" ? (c.engineVersion ? `Engine ${c.engineVersion}` : "Engine connected")
    : c.state === "preview" ? "Design preview, no engine"
    : c.state === "starting" ? (project.value ? "Engine starting…" : "Engine starts when you open a project") : "Engine not running";
  return {
    versions: [updates.appVersion && `Dial Desktop ${updates.appVersion}`, engine].filter(Boolean).join(" · "),
    changed: (changedTotal.value ? `${changedTotal.value} changed from the default.` : "Every engine setting is at its default.")
      + (projectTotal.value ? ` ${projectTotal.value} saved for this project only.` : ""),
  };
});

/** The changed list: put every row shown back to its default, after asking. */
const shownChanged = computed(() => groups.value.flatMap((g) => g.items).filter((s) => (listing.value === "project" ? s.source === "project" : s.modified) && !s.redacted));
async function resetShown() {
  const list = shownChanged.value;
  const destination = project.value;
  if (!destination) return;
  const resets = list.map(s => ({ s, where: resetScope(s.source, scope.value) }));
  if (!list.length) return;
  const names = list.slice(0, 8).map((s) => `• ${s.label}`).join("\n") + (list.length > 8 ? `\n…and ${list.length - 8} more` : "");
  const where = sourced.value
    ? `Each is reset where it was saved (this project or everywhere).`
    : `Resets apply to ${scopeDestination.value}. A value set for the other scope (${scope.value === "global" ? "this project" : "everywhere"}) stays and may still apply.`;
  const ok = await ask(
    `Reset ${list.length} setting${list.length === 1 ? "" : "s"}?\n\n${names}\n\n${where}`,
    { title: "Reset settings?", kind: "warning", okLabel: "Reset all", cancelLabel: "Cancel" },
  ).catch(() => false);
  if (ok) for (const { s, where } of resets) {
    if (!await resetSettingRow(destination, s, where)) break;
  }
}

// ── Restart ──────────────────────────────────────────────────────────────────

const restarting = ref(false);
const restartLabels = computed(() => project.value ? [...settingFeedback.restart.get(settingOwner(project.value))?.values() ?? []] : []);
const recent = computed(() => {
  const owner = project.value && settingOwner(project.value);
  return owner ? settingFeedback.history.filter(item => item.owner === owner).map(item => ({
    item, undo: live.value && canRestore(item, owner, all.value.find(s => s.key === item.key)),
    detail: [new Date(item.time).toLocaleTimeString(), item.scope === 'global' ? 'Everywhere' : 'This project',
      item.delta ? `${item.delta.before} → ${item.delta.after}` : item.action === 'save' ? 'Saved' : 'Reset',
      item.restart && 'Restart needed'].filter(Boolean).join(' · '),
  })) : [];
});
/** Restart-tagged settings changed since this worker started. */
async function restartEngine() {
  if (!project.value) return;
  restarting.value = !project.value.turnRunning;
  try { await restartWhenIdle(project.value); }
  finally { restarting.value = false; }
}
</script>

<template>
  <section ref="sheet" class="settings" tabindex="-1" @keydown="typeToSearch">
    <header class="head" data-tauri-drag-region>
      <h1 data-tauri-drag-region>Settings</h1>
      <button class="icon-btn" title="Close settings (Esc)" aria-label="Close settings" @click="close">
        <Icon name="cross" :size="15" />
      </button>
    </header>

    <div class="layout">
      <nav class="nav" aria-label="Settings pages">
        <!-- Search and the cross-page lists stay in reach while the pages scroll under them. -->
        <div class="nav-top">
          <label class="find">
            <Icon name="search" :size="13" />
            <input ref="search" v-model="query" aria-label="Search settings" :placeholder="listing === 'changed' ? 'Search changed settings' : listing === 'project' ? 'Search project settings' : listing === 'restart' ? 'Search restart settings' : 'Search settings'" spellcheck="false" @keydown.esc.stop="query = ''" />
            <button v-if="query" class="clear" aria-label="Clear search" @click="query = ''"><Icon name="cross" :size="11" /></button>
          </label>
          <span v-if="changedTotal || (sourced && projectTotal)" class="filters">
            <button
              v-if="changedTotal"
              class="changed"
              :class="{ on: listing === 'changed' }"
              :aria-pressed="listing === 'changed'"
              :title="listing === 'changed' ? 'Show every page' : changedTitle(counts, sourced)"
              @click="toggleListing('changed')"
            >
              {{ listing === 'changed' ? 'Show all pages' : `Show ${changedTotal} changed` }}
            </button>
            <button
              v-if="sourced && projectTotal"
              class="changed"
              :class="{ on: listing === 'project' }"
              :aria-pressed="listing === 'project'"
              :title="listing === 'project' ? 'Show every page' : `Show the ${projectTotal} setting${projectTotal === 1 ? '' : 's'} saved for this project only`"
              @click="toggleListing('project')"
            >
              {{ listing === 'project' ? 'Show all pages' : `Show ${projectTotal} for this project` }}
            </button>
          </span>
        </div>

        <div class="entries">
          <template v-for="g in nav" :key="g.id">
            <button class="nav-label" :aria-label="`${g.title} group`" :aria-expanded="!collapsed.has(g.id)" @click="toggleGroup(g.id, $event.currentTarget as HTMLElement)">
              <span class="truncate">{{ g.title }}</span>
              <Icon :name="collapsed.has(g.id) ? 'chevronRight' : 'chevronDown'" :size="12" />
            </button>
            <button
              v-for="p in g.pages"
              v-show="!collapsed.has(g.id)"
              :key="p.id"
              class="item"
              :class="{ active: entryOf(current) === p.id && !overlay, off: !project && !p.noProject }"
              :aria-current="entryOf(current) === p.id && !overlay ? 'page' : undefined"
              :aria-label="p.shortLabel ? p.label : undefined"
              :title="!project && !p.noProject ? 'Open a project to change these settings' : p.members.length > 1 ? p.members.map((m) => m.label).join(' · ') : p.about"
              :aria-description="entryChanged(p) ? `${entryChanged(p)} changed from the default` : undefined"
              @click="go(p.id)"
            >
              <Icon :name="icon(p)" :size="15" />
              <span class="truncate" :class="{ 'full-name': p.shortLabel }">{{ p.label }}</span>
              <span v-if="p.shortLabel" class="short-name truncate">{{ p.shortLabel }}</span>
              <!-- Hidden from the button's name, so "Appearance" stays "Appearance"; described instead. -->
              <i v-if="entryChanged(p)" class="mark" aria-hidden="true" :title="`${entryChanged(p)} changed from the default`">{{ entryChanged(p) }}</i>
            </button>
          </template>
        </div>
        <p v-if="!project" class="nav-hint">Dimmed pages need an open project.</p>
        <span v-else-if="!page" class="nav-hint">{{ snap.connection.state === "preview" ? "Engine settings need the engine" : live ? "Loading engine settings…" : "Engine settings load with the engine" }}</span>
      </nav>

      <div ref="body" class="body">
        <!-- Restart-tagged settings changed: they apply once the engine restarts. -->
        <div v-if="restartLabels.length && live" class="restart-wrap">
          <div class="s-banner" role="status">
            <span>
              {{ restartLabels.length === 1 ? `“${restartLabels[0]}” applies` : `${restartLabels.length} changed settings apply` }}
              after the engine restarts.
            </span>
            <button class="btn btn-primary" :disabled="restarting" @click="restartEngine">
              {{ restartQueued(snap) ? "Restarts after this turn · Cancel" : restarting ? "Restarting…" : snap.turnRunning ? "Restart after this turn" : "Restart engine now" }}
            </button>
          </div>
        </div>
        <!-- Pages that share a menu entry, such as Updates and Health. -->
        <nav v-if="tabs.length && currentEntry" class="subtabs" :aria-label="`${currentEntry.label} pages`">
          <button
            v-for="t in tabs"
            :key="t.id"
            type="button"
            class="subtab"
            :class="{ active: current === t.id, off: !project && !t.noProject }"
            :aria-current="current === t.id ? 'page' : undefined"
            :title="!project && !t.noProject ? 'Open a project to change these settings' : t.about"
            @click="go(t.id)"
          >
            {{ t.label }}
            <i v-if="changedOn.get(t.id)" class="mark" aria-hidden="true">{{ changedOn.get(t.id) }}</i>
          </button>
        </nav>
        <!-- Sign-in may be awaiting a browser or code. Cache only this page, and only for
             this project's lifetime in Settings; unmounting still closes its auth process. -->
        <KeepAlive :key="project?.workspace.root ?? ''">
          <SPage v-if="current === 'providers' && !overlay && info" :title="info.label" :description="info.about">
            <ProviderSettings :snap="snap" />
          </SPage>
        </KeepAlive>
        <!-- Search results and the changed-settings list, across every page. -->
        <SPage
          v-if="overlay"
          :title="searching ? `“${query.trim()}”` : listing === 'project' ? 'Saved for this project' : listing === 'restart' ? 'Requires restart' : 'Changed settings'"
          :description="listing === 'project' ? 'Project values override Everywhere, even when they match the default. Reset to inherit again.' : listing === 'changed' ? 'Engine settings that differ from their defaults. Reset removes the saved value; another layer may still apply.' : listing === 'restart' ? 'Edits here take effect after an engine restart. This is not a list of pending changes.' : undefined"
        >
          <template #actions>
            <button v-if="!searching && listing !== 'restart' && shownChanged.length" class="btn btn-secondary" @click="resetShown">Reset all shown</button>
            <button class="btn btn-secondary" @click="query = ''; listing = ''">Done</button>
          </template>
          <ComputerUseSettings v-if="computerHit && project" :key="project.workspace.root" :root="project.workspace.root" />
          <div v-if="groups.length" class="result-scope">
            <SSegmented v-model="scope" :options="scopeOptions" label="Save changes for" />
            <span class="s-note" :title="scopeHelp">Edits apply to {{ scopeDestination }}.</span>
          </div>
          <p v-if="experimentNote" class="scope-note">{{ experimentNote }}</p>
          <SGroup v-for="g in groups" :key="g.id" :title="g.title">
            <template v-for="s in g.items" :key="`${snap.workspace?.root}:${scope}:${s.key}`">
              <SettingRow
                v-if="project"
                :setting="s"
                :snap="project"
                :page-scope="scope"
                :found-on="pageLabel(s.page)"
                @locate="locateSetting(s)"
              />
              <HorizonKvSetup v-if="project && s.key === 'experimental.horizon_kv' && horizonKvEnabled" :snap="project" />
            </template>
          </SGroup>
          <SGroup v-if="appRowHits.length" title="App settings">
            <button v-for="r in appRowHits" :key="`${r.page}:${r.label}`" class="s-row link-row" @click="locateAppRow(r)">
              <div class="s-row-text"><div class="s-label">{{ r.label }} <span class="s-tag">{{ pageLabel(r.page) }}</span></div></div>
              <Icon name="chevronRight" :size="12" class="go" />
            </button>
          </SGroup>
          <SGroup v-if="pageHits.length" title="Pages">
            <button v-for="p in pageHits" :key="p.id" class="s-row link-row" @click="go(p.id)">
              <Icon :name="icon(p)" :size="15" />
              <div class="s-row-text">
                <div class="s-label">{{ p.label }} <span v-if="p.category !== p.label" class="s-tag">{{ p.category }}</span></div>
                <p v-if="p.about" class="s-desc">{{ p.about }}</p>
              </div>
              <Icon name="external" :size="12" class="go" />
            </button>
          </SGroup>
          <p v-if="!computerHit && !pageHits.length && !appRowHits.length && !groups.length" class="nothing">{{ searching ? 'Nothing matches. Try a shorter word.' : listing === 'project' ? 'No project overrides remain.' : listing === 'restart' ? 'No settings require a restart.' : 'No settings differ from the default.' }}</p>
          <p v-if="searching && project && !page" class="s-note">Engine settings are searchable once the engine is connected.</p>
          <p v-else-if="searching && !project" class="s-note">Open a project to search engine settings.</p>
        </SPage>

        <!-- A page that needs a project, from the welcome screen. -->
        <SPage v-else-if="needsProject && info" :title="info.label" :description="info.about">
          <SGroup><div class="s-empty">Open a project to change these settings.</div></SGroup>
        </SPage>

        <!-- Home -->
        <SPage v-else-if="current === 'overview' && info" :title="info.label" :description="info.about">
          <SGroup v-if="attention.length" title="Needs a look" plain>
            <div class="tiles">
              <button v-for="a in attention" :key="a.title" class="tile" @click="go(a.id)">
                <span class="tile-icon"><Icon :name="a.icon" :size="16" /></span>
                <span class="tile-text">
                  <span class="tile-title">{{ a.title }}</span>
                  <span class="tile-about">{{ a.detail }}</span>
                </span>
              </button>
            </div>
          </SGroup>
          <SetupHome :snap="snap" @go="go" />
          <SGroup title="Quick settings">
            <template v-if="quick.length || essentials.length" #aside>
              <SSegmented v-model="scope" :options="scopeOptions" label="Save changes for" :title="scopeHelp" />
            </template>
            <SRow label="App theme"
              v-bind="localComparison(appearance.theme, appearanceDefaults.theme, v => appearance.theme = v, 'System')"
              :badge="PAGE_SAVES.computer" description="Light, dark, or follow the system.">
              <SSegmented :model-value="appearance.theme" :options="THEMES" label="App theme" @update:model-value="appearance.theme = $event as Theme" />
            </SRow>
            <template v-for="s in quick" :key="`${snap.workspace?.root}:${scope}:${s.key}`">
              <SettingRow
                :setting="s"
                v-if="project"
                :snap="project"
                :page-scope="saveScope(s.source, scope)"
              />
              <SDefaultThinking v-if="s.key === 'model' && live && project"
                :key="`${s.value}:${all.find(row => row.key === 'provider')?.value}:${s.source}`"
                :root="project.workspace.root" :scope="saveScope(s.source, scope)" />
            </template>
            <template v-if="project">
              <SettingRow v-for="s in essentials" :key="`${snap.workspace?.root}:${scope}:${s.key}`"
                :setting="s" :snap="project" :page-scope="saveScope(s.source, scope)" />
            </template>
            <SRow label="Desktop notifications"
              v-bind="localComparison(notifications.enabled, false, setNotifications)"
              :badge="PAGE_SAVES.computer" description="An alert when Dial needs you or finishes in the background.">
              <SSwitch
                :model-value="notifications.enabled"
                :disabled="notifications.busy"
                label="Desktop notifications"
                @update:model-value="setNotifications"
              />
            </SRow>
            <template v-if="project && (quick.length || essentials.length)" #after>
              <p class="s-note model-link">
                Engine changes apply to {{ scopeDestination }}. Rows marked This project always save to this project here.
                <button v-if="quick.some((q) => q.key === 'model')" class="s-link" @click="close(); ui.modelPickerOpen = true">Switch this chat’s model…</button>
              </p>
            </template>
          </SGroup>
          <SGroup title="Versions and changes">
            <SRow label="Versions" :description="setup.versions">
              <button class="btn btn-secondary" @click="go('updates')">Updates</button>
            </SRow>
            <SRow v-if="page" label="Changed settings" :description="setup.changed">
              <button v-if="changedTotal" class="btn btn-secondary" @click="toggleListing('changed')">Review</button>
              <button v-else-if="projectTotal" class="btn btn-secondary" @click="toggleListing('project')">Review project values</button>
            </SRow>
            <SRow v-if="restartTotal" label="Requires restart" :description="`${restartTotal} settings take effect only after restarting the engine.`">
              <button class="btn btn-secondary" @click="toggleListing('restart')">View settings</button>
            </SRow>
          </SGroup>
          <details v-if="project" class="recent-settings">
            <summary>Ask about this chat</summary>
            <SGroup title="Current status" description="From this window’s state. No model request or connection test.">
              <SRow v-for="answer in answers" :key="answer.question" :label="answer.question" :description="answer.answer" />
            </SGroup>
          </details>
          <details v-if="project && recent.length" class="recent-settings">
            <summary>Recent settings changes ({{ recent.length }})</summary>
            <SGroup title="This chat" description="Kept in this window while the engine is connected. Undo is available for supported single settings with a known previous value.">
              <SRow v-for="{ item, detail, undo } in recent" :key="item.id" :label="item.label" :description="detail">
                <button v-if="undo" class="btn btn-secondary" :aria-label="`Undo ${item.label}`" @click="restoreSettingChange(project, item)">Undo</button>
              </SRow>
            </SGroup>
          </details>
          <p v-if="!project" class="s-note">What you set up here works in every project. Open a project to change the dimmed pages.</p>
        </SPage>

        <!-- Pages that draw their own header. -->
        <SPage v-else-if="!project && current === 'usage' && info" :title="info.label" :description="info.about">
          <SGroup><div class="s-empty">Open a project to view plan limits, chat tokens, and recorded usage.</div></SGroup>
        </SPage>
        <RolesPresets v-else-if="project && current === 'roles'" :snap="project">
          <ModelProfiles :key="project.workspace.root" />
        </RolesPresets>
        <RolesPresets v-else-if="project && current === 'companion'" :snap="project" companion :description="info?.about">
          <SGroup title="Voice and memory">
            <SRow label="Microphone, volume and live voice" description="The microphone, speech volume, barge-in, voice instructions and “Hey Dial” are on the Voice page.">
              <button type="button" class="btn btn-secondary" @click="go('voice')">Voice settings</button>
            </SRow>
            <SRow label="Companion memory" description="Review what Companion remembers for this project.">
              <button type="button" class="btn btn-secondary" :disabled="!live" @click="emit('openCompanionMemory', project.workspace.root)">Open Companion Memory</button>
            </SRow>
          </SGroup>
          <SidebarSectionSetting section="companion" name="Companion chat" />
        </RolesPresets>
        <LoraTraining v-else-if="project && current === 'training'" :key="JSON.stringify([project.workspace.root, project.sessionId, project.connection.state])" :snap="project" @library="go('library')" @settings="go('learning')" />
        <ProjectTools v-else-if="isProjectTab(current) && (project || current === 'extensions' || current === 'skills')" :key="`${current}:${project?.workspace.root ?? ''}`" :which="current" :snap="snap" @providers="go('providers')" />
        <ImageSettings v-else-if="project && current === 'images'" :snap="project" />
        <div v-else-if="current === 'library'" class="s-page own">
          <ModelLibrary :preview="snap.connection.state === 'preview'" />
        </div>

        <!-- Desktop pages. -->
        <SPage v-else-if="info && !engineFirst && current !== 'providers'" :title="info.label" :description="info.about">
          <AppearanceSettings v-if="current === 'appearance'" />
          <NotificationSettings v-else-if="current === 'notifications'" />
          <template v-else-if="current === 'companion'">
            <SidebarSectionSetting section="companion" name="Companion chat" />
            <p class="s-note">Open a project to change Companion’s models or view its memory.</p>
          </template>
          <template v-else-if="current === 'types'">
            <TypeSettings v-if="project" :snap="project" />
            <p v-else class="s-note">Open a project to choose the Types model and where new Types are saved.</p>
            <SidebarSectionSetting section="types" name="Types" />
          </template>
          <template v-else-if="current === 'identities'">
            <IdentitySettings />
            <SidebarSectionSetting section="identities" name="Identities" />
          </template>
          <template v-else-if="current === 'devices'">
            <SGroup title="Serial boards">
              <SRow label="Show Boards in More panels"
                v-bind="localComparison(boardPrefs.showShortcut, BOARDS_DEFAULTS.showShortcut, v => boardPrefs.showShortcut = v)"
                description="You can still open Boards here or from the command palette.">
                <SSwitch v-model="boardPrefs.showShortcut" label="Show Boards in More panels" />
              </SRow>
              <SRow label="Show all serial ports"
                v-bind="localComparison(boardPrefs.allPorts, BOARDS_DEFAULTS.allPorts, v => boardPrefs.allPorts = v)"
                description="Include Bluetooth and built-in ports alongside USB devices.">
                <SSwitch v-model="boardPrefs.allPorts" label="Show all serial ports" />
              </SRow>
            </SGroup>
            <SGroup title="Defaults for boards without a profile">
              <SRow label="Baud rate"
                v-bind="localComparison(boardPrefs.baud, BOARDS_DEFAULTS.baud, v => boardPrefs.baud = v)"
                description="Saved settings for individual boards take priority.">
                <select class="s-select" aria-label="Default baud rate" v-model.number="boardPrefs.baud">
                  <option v-for="rate in BAUDS" :key="rate" :value="rate">{{ rate }}</option>
                </select>
              </SRow>
              <SRow label="Line ending"
                v-bind="localComparison(boardPrefs.ending, BOARDS_DEFAULTS.ending, v => boardPrefs.ending = v, 'LF (newline)')"
                description="Appended to text commands in the console.">
                <select class="s-select" aria-label="Default line ending" v-model="boardPrefs.ending">
                  <option value="lf">LF (newline)</option><option value="crlf">CR + LF</option><option value="cr">CR</option><option value="none">None</option>
                </select>
              </SRow>
            </SGroup>
            <SGroup v-if="project">
              <SRow label="Serial console" description="Opening Boards lists devices without connecting. Connecting can reset some boards.">
                <button type="button" class="btn btn-secondary" @click="openFeature('boards')">Open Boards</button>
              </SRow>
            </SGroup>
            <SGroup title="Virtual machines">
              <SRow label="Show VM in the App panel"
                v-bind="localComparison(vmPrefs.showShortcut, VM_DEFAULTS.showShortcut, v => vmPrefs.showShortcut = v)"
                description="You can still open the picker here. Active chats stay accessible.">
                <SSwitch v-model="vmPrefs.showShortcut" label="Show VM in the App panel" />
              </SRow>
              <SRow label="List first"
                v-bind="localComparison(vmPrefs.firstProvider, VM_DEFAULTS.firstProvider, v => vmPrefs.firstProvider = v, VM_PROVIDERS.find(p => p.value === VM_DEFAULTS.firstProvider)?.label)"
                description="Changes the order of providers without selecting a machine.">
                <select class="s-select" aria-label="List first" v-model="vmPrefs.firstProvider">
                  <option v-for="provider in VM_PROVIDERS" :key="provider.value" :value="provider.value">{{ provider.label }}</option>
                </select>
              </SRow>
              <SRow label="Expand provider checks"
                v-bind="localComparison(vmPrefs.expandReadiness, VM_DEFAULTS.expandReadiness, v => vmPrefs.expandReadiness = v)"
                description="Show setup details by default, even when machines are available.">
                <SSwitch v-model="vmPrefs.expandReadiness" label="Expand provider checks" />
              </SRow>
            </SGroup>
            <SGroup v-if="project">
              <SRow label="VM picker" description="Check setup and choose a machine. Opening the list does not start a VM or grant agent access.">
                <button type="button" class="btn btn-secondary" @click="openFeature('vm')">Open VM picker</button>
              </SRow>
            </SGroup>
            <p v-else class="s-note">Open a project to view serial devices and virtual machines, and to configure sandbox access.</p>
          </template>
          <template v-else-if="current === 'routines'">
            <SGroup v-if="project">
              <div class="s-row routines-row"><RoutinesPanel :root="project.workspace.root" :live="live" :active="true" :revision="scheduleRevision" /></div>
            </SGroup>
            <ProjectTools v-if="project && live" :key="`schedules:${project.workspace.root}`" class="continued" which="schedules" :snap="project" embedded @changed="scheduleRevision++" />
            <p v-if="!project" class="s-note">Open a project to see, add and edit its routines.</p>
            <SidebarSectionSetting section="routines" name="Routines" />
          </template>
          <WebSearchSettings v-else-if="current === 'websearch'" :key="project?.workspace.root ?? ''" :snap="snap" />
          <HealthSettings v-else-if="current === 'health'" />
          <MaintenanceSettings v-else-if="current === 'storage'" />
          <template v-else-if="current === 'transfer'">
            <SettingsTransfer v-if="project && page" :key="settingOwner(project)" :snap="project" :rows="all" />
            <SGroup v-else><div class="s-empty">{{ live ? "Loading settings…" : "Import and export need the Dial engine." }}</div></SGroup>
          </template>
          <IntegrationsSettings v-else-if="current === 'integrations'" />
          <template v-else-if="current === 'computer'">
            <template v-if="project && live">
              <ComputerUseSettings :key="project.workspace.root" :root="project.workspace.root" />
              <BrowserExtensionSettings :key="`chrome:${project.workspace.root}`" :root="project.workspace.root" />
            </template>
            <p v-else class="s-note">These load once Dial is connected.</p>
          </template>
          <UpdatesSettings v-else-if="current === 'updates'" />
        </SPage>
        <!-- Voice without a project: only the wake word is the app's own. -->
        <SPage v-else-if="current === 'voice' && !project && info" :title="info.label" :description="info.about">
          <CompanionWakeSetting />
          <p class="s-note">Open a project to change read-aloud, dictation and live voice.</p>
        </SPage>

        <!-- The engine's settings for this page: the whole page, or after the page's own controls. -->
        <div v-if="engineWaiting" class="state">
          <template v-if="snap.connection.state === 'preview'">
            <Icon name="gear" :size="22" />
            <p>{{ info?.label }} comes from the Dial engine.</p>
            <span>The design preview has no engine. Start the app normally to edit these settings.</span>
          </template>
          <template v-else-if="live">
            <LoadingRows label="Loading settings" :rows="5" />
          </template>
          <template v-else>
            <Icon name="gear" :size="22" />
            <p>The engine is not running.</p>
            <span>Settings load once Dial is connected.</span>
          </template>
        </div>
        <SPage
          v-else-if="engineHere && info"
          :class="{ continued: !engineFirst }"
          :title="engineFirst ? info.label : ''"
          :description="engineFirst ? info.about : undefined"
        >
          <template v-if="engineFirst" #actions>
            <SSegmented v-model="scope" :options="scopeOptions" label="Save changes for" :title="scopeHelp" />
          </template>
          <div v-if="!engineFirst" class="engine-head">
            <h3>{{ info.engineTitle ?? "Engine settings" }}</h3>
            <SSegmented v-model="scope" :options="scopeOptions" label="Save changes for" :title="scopeHelp" />
          </div>
          <p class="scope-note" :title="scopeHelp">Edits save for {{ scopeDestination }}. Project values override Everywhere.</p>
          <p v-if="experimentNote" class="scope-note">{{ experimentNote }}</p>
          <div v-if="groups.length > 2" class="jump" aria-label="Sections">
            <button v-for="g in orderedGroups" :key="g.id" @click="jump(g.id)">{{ g.title }}</button>
          </div>
          <template v-for="g in orderedGroups" :key="g.id">
            <details v-if="project && current === 'compaction' && g.title === COMPACTION_GROUPS[3]" :id="g.id" class="raw">
              <summary>{{ g.title }}</summary>
              <div class="s-card">
                <SettingRow v-for="s in g.items" :key="`${snap.workspace?.root}:${scope}:${s.key}`"
                  :setting="s" :snap="project" :page-scope="scope" />
              </div>
            </details>
            <SGroup v-else :id="g.id" :title="g.title">
              <template v-for="s in g.items" :key="`${snap.workspace?.root}:${project?.engineId}:${project?.sessionId}:${scope}:${s.key}`">
                <template v-if="project && hasTriggerPicker && s.key === PERCENT_KEY && percentTrigger && tokenTrigger">
                  <CompactionTrigger :percent="percentTrigger" :tokens="tokenTrigger" :snap="project" :scope="scope" />
                  <details v-if="triggerRows.some(row => row.source || row.modified)" class="raw trigger-values">
                    <summary>Saved trigger values and resets</summary>
                    <SettingRow v-for="row in triggerRows" :key="row.key" :setting="row" :snap="project" :page-scope="scope" comparison-only />
                  </details>
                </template>
                <SettingRow v-else-if="project && !(hasTriggerPicker && isCompactionThreshold(s.key))"
                  :setting="s" :snap="project" :page-scope="scope" />
                <PiperVoiceSetup v-if="project && s.key === 'voice.tts.backend' && piperSelected" :snap="project" />
                <HorizonKvSetup v-if="project && s.key === 'experimental.horizon_kv' && horizonKvEnabled" :snap="project" />
              </template>
            </SGroup>
            <VoiceInputHealth v-if="project && current === 'voice' && g.items.some((s) => s.key === 'voice.stt.input_device')"
              :key="`${project.engineId}:${project.sessionId}`" :voice="project.voice" />
          </template>
          <template v-if="current === 'privacy'">
            <p v-if="replayNote" class="s-note">{{ replayNote }}</p>
            <p v-if="replayMicNote" class="s-note">{{ replayMicNote }}</p>
            <SGroup title="Always listening">
              <SRow label="“Hey Dial” wake word" description="When it is on, the microphone stays open to hear the wake word.">
                <button type="button" class="btn btn-secondary" @click="locateAppRow({ page: 'voice', label: 'Wake word' })">Voice settings</button>
              </SRow>
            </SGroup>
          </template>
          <template v-if="current === 'voice'">
            <p class="scope-note">Wake word · {{ PAGE_SAVES.computer.label }}</p>
            <CompanionWakeSetting />
          </template>
          <NudgeThresholds v-if="project && current === 'model' && !overlay" :snap="project" />
          <p v-if="!groups.length && !rawTables.length && current !== 'voice'" class="nothing">This page has no settings.</p>
          <details v-if="rawTables.length" class="raw">
            <summary>Full configuration tables ({{ rawTables.length }})</summary>
            <p class="s-note">The same settings as above, as whole tables, for entries the rows above do not cover.</p>
            <div class="s-card">
              <SettingRow
                v-for="s in rawTables"
                :key="`${snap.workspace?.root}:${scope}:${s.key}`"
                :setting="s"
                v-if="project"
                :snap="project"
                :page-scope="scope"
              />
            </div>
          </details>
        </SPage>
        <!-- Safety: the permission rules and extra folders follow approvals and the sandbox. -->
        <template v-if="project && current === 'safety' && !overlay">
          <ProjectTools key="permissions" class="continued" which="permissions" :snap="project" embedded @providers="go('providers')" />
          <ProjectTools key="folders" class="continued" which="folders" :snap="project" embedded />
        </template>
      </div>
    </div>
  </section>
</template>

<style scoped>
.settings {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg);
}
.head {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: var(--topbar);
  padding: 0 14px 0 22px;
  border-bottom: 1px solid var(--border);
}
h1 {
  margin: 0;
  font-size: var(--text-md);
  font-weight: 600;
}
.layout {
  flex: 1;
  min-height: 0;
  display: flex;
}

/* Sidebar */
.nav {
  flex: none;
  width: clamp(164px, 22vw, 236px);
  container-type: inline-size;
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 0 var(--space-sm-md) var(--space-xl);
  overflow-y: auto;
  /* overflow-y alone makes x auto too; WebKit then scrolls the right padding sideways once a
     classic scrollbar narrows the box. No entry is wider than the nav. */
  overflow-x: hidden;
  scroll-padding-top: 88px;
  background: color-mix(in srgb, var(--sidebar) 70%, var(--bg));
  border-right: 1px solid var(--border);
}
.entries { display: contents; }
/* The row a search result opened. */
.body :deep(.s-row.located) {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  box-shadow: inset 2px 0 0 var(--accent);
}
.body :deep(.s-row) { transition: background var(--dur-slow) var(--ease); }
.nav > *, .entries > * {
  flex-shrink: 0;
}
/* Search and the changed filters stay in reach while the page list scrolls under them. */
.nav-top {
  position: sticky;
  top: 0;
  z-index: 1;
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
  padding: var(--space-md) 0 var(--space-xs);
  background: color-mix(in srgb, var(--sidebar) 70%, var(--bg));
}
.find {
  display: flex;
  align-items: center;
  gap: 7px;
  height: 32px;
  padding: 0 var(--space-sm) 0 var(--space-sm-md);
  border-radius: var(--radius-md);
  background: var(--hover);
  border: 1px solid var(--border);
  color: var(--text-faint);
  cursor: text;
  transition: border-color var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease);
}
.find:focus-within {
  background: var(--surface);
  border-color: var(--focus-border);
}
.find input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: none;
  color: var(--text);
  font: inherit;
  font-size: var(--text-sm);
}
.find input::placeholder {
  color: var(--text-faint);
}
.find .clear {
  display: grid;
  place-items: center;
  width: 18px;
  height: 18px;
  border-radius: var(--radius-xs);
  color: var(--text-faint);
}
.nav-label {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-top: var(--space-sm);
  padding: var(--space-xs) var(--space-sm-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-faint);
}
.nav-label:hover {
  color: var(--text);
  background: var(--hover);
}
/* Needs a project: still listed so it can be found, but quieter. */
.item.off { opacity: 0.55; }
/* The engine's settings after a page's own controls: a heading with the save scope beside it. */
.engine-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  justify-content: space-between;
  gap: var(--space-md);
  margin-bottom: var(--space-md);
}
.engine-head h3 {
  margin: 0;
  font-size: var(--text-md);
  font-weight: 600;
}
.body > :deep(.s-page:has(+ .s-page.continued)) { padding-bottom: 0; }
.body > .s-page.continued { padding-top: var(--space-xl); }
/* A shared section drawn inside a page lines up with that page's own cards. */
.body :deep(.s-page .s-page.continued) { max-width: none; margin: 0; padding: var(--space-xl) 0; }
.filters {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs);
}
.changed {
  white-space: nowrap;
  padding: 0 7px;
  border-radius: 999px;
  font-size: var(--text-xs);
  font-weight: 500;
  line-height: 18px;
  color: var(--accent);
  background: color-mix(in srgb, var(--accent) 12%, transparent);
}
.changed.on,
.changed:hover {
  background: var(--accent);
  color: var(--on-accent);
}
.item {
  display: flex;
  align-items: center;
  gap: 9px;
  height: var(--control-height);
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-base);
  color: var(--text-muted);
  text-align: left;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.item :deep(svg) {
  flex: none;
  color: var(--text-faint);
}
.item span {
  flex: 1;
}
.short-name { display: none; }
/* Short names below about 1027px, where the nav (clamp(164px, 22vw, 236px), border-box with 10px
   padding a side and a 1px border) has a content box under 205px; 1022px is used. A viewport query,
   not a container query: a classic scrollbar (WebKit, Windows) also takes 10px from the content
   box, which shortened labels in a full-size window. With that scrollbar, full names get 194-204px
   between 1023px and 1072px; ui-audit-visual checks that no label is cut at 1023px. */
@media (max-width: 1022px) {
  .full-name { display: none; }
  .short-name { display: block; }
  .item, .nav-label { padding-inline: var(--space-xs); gap: var(--space-xs-sm); }
  .item { font-size: var(--text-sm); }
}
.item:hover {
  background: var(--hover);
  color: var(--text);
}
.item.active {
  background: var(--active);
  color: var(--text);
  font-weight: 500;
}
.item.active :deep(svg) {
  color: var(--accent);
}
/* Counts correspond to the Changed filter, not to pending writes. */
.mark {
  flex: none;
  padding: 0 var(--space-xs-sm);
  color: var(--text-muted);
  background: var(--active);
  font-size: var(--text-xs);
  font-style: normal;
  line-height: 1.5;
  border-radius: 999px;
}
.model-link {
  margin: var(--space-sm) var(--space-xs) 0;
}
.nav-hint {
  padding: var(--space-xs) var(--space-sm-md);
  font-size: var(--text-xs);
  color: var(--text-faint);
}

/* At phone widths a side-by-side menu leaves less than a control's width for forms. */
@media (max-width: 540px) {
  .layout { flex-direction: column; }
  .nav { min-width: 100%; padding-bottom: var(--space-xs); border-right: none; border-bottom: 1px solid var(--border); }
  /* Whole columns keep both edges aligned after scrolling, even with change badges. */
  .entries {
    display: grid;
    grid-auto-flow: column;
    /* A gap keeps fractional pixels of the next button from counting as visible on Tab. */
    column-gap: var(--space-xs);
    grid-auto-columns: calc((100% - var(--space-xs)) / 2);
    overflow-x: auto;
    scroll-snap-type: x mandatory;
    align-items: center;
    padding-block: var(--space-xs);
  }
  .entries > button {
    min-width: 0;
    scroll-snap-align: start;
    justify-content: center;
    outline-offset: -2px;
  }
  .item span { flex: 0 1 auto; }
  .nav-label { margin-top: 0; gap: var(--space-xs); }
  @container (min-width: 375px) {
    .entries { grid-auto-columns: calc((100% - 2 * var(--space-xs)) / 3); }
  }
  @container (min-width: 375px) and (max-width: 449px) {
    .item :deep(svg) { display: none; }
  }
  .nav-hint { padding-block: 0; }
  .body { min-height: 0; }
}

/* Page */
.body {
  container: settings-body / inline-size;
  /* Reserve the scrollbar before WebKit sizes container-query children. */
  overflow-y: scroll;
  flex: 1;
  min-width: 0;
}
.own {
  padding-top: 26px;
}
.state {
  height: 100%;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--space-xs-sm);
  color: var(--text-faint);
}
.state p {
  margin: var(--space-sm) 0 0;
  color: var(--text);
}
.state span {
  font-size: var(--text-sm);
}
.subtabs {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs);
  max-width: 760px;
  margin: 0 auto;
  padding: var(--space-lg) 40px 0;
}
.subtabs + :deep(.s-page), .subtabs + .s-page { padding-top: 18px; }
.subtab {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 30px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
  background: transparent;
}
.subtab:hover { background: var(--hover); color: var(--text); }
.subtab.active { color: var(--text); background: var(--active); font-weight: 600; }
@container settings-body (max-width: 620px) {
  .body > :deep(.s-page), .subtabs, .body > .restart-wrap { padding-inline: var(--space-lg); }
  .body .jump { margin-inline: calc(-1 * var(--space-lg)); padding-inline: var(--space-lg); }
  .body :deep(.s-head), .body :deep(.s-head-actions) { flex-wrap: wrap; gap: var(--space-sm); max-width: 100%; }
  .body :deep(.s-head h2) { overflow-wrap: anywhere; }
}
.subtab.off { opacity: .6; }
.recent-settings summary { cursor: pointer; font-weight: 600; padding-block: 10px; }
.restart-wrap {
  max-width: 760px;
  margin: 0 auto;
  padding: 20px 40px 0;
}
.restart-wrap .s-banner {
  margin: 0;
}
.result-scope { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm) var(--space-md); margin-bottom: var(--space-md); }
.result-scope.after { margin-top: 26px; }
.result-scope.after + .s-group { margin-top: 0; }
/* The hint sits on the switch's centre line; its own top margin is for notes under a card. */
.result-scope .s-note { margin: 0; }
.overview-end { margin: 18px 4px 0; }

.scope-note {
  margin: 0 0 var(--space-md);
  overflow-wrap: anywhere;
  font-size: var(--text-xs);
  line-height: 1.6;
  color: var(--text-faint);
}
.jump {
  position: sticky;
  top: 0;
  z-index: 5;
  display: flex;
  gap: var(--space-xs-sm);
  margin: 0 -40px 18px;
  padding: 10px 40px;
  overflow-x: auto;
  background: var(--bg);
  scrollbar-width: none;
}
.jump button {
  flex: none;
  height: 26px;
  padding: 0 11px;
  border: 1px solid var(--border-strong);
  border-radius: 999px;
  font-size: var(--text-xs);
  color: var(--text-muted);
}
.jump button:hover {
  border-color: var(--focus-border);
  color: var(--text);
}
.nothing {
  margin: 48px 0;
  text-align: center;
  font-size: var(--text-base);
  color: var(--text-faint);
}
.raw {
  margin-top: 30px;
}
.raw.trigger-values { margin: var(--space-sm) var(--space-md); }
.raw summary {
  margin: 0 var(--space-xs) var(--space-sm);
  font-size: var(--text-sm);
  color: var(--text-faint);
  cursor: pointer;
}
.raw summary:hover {
  color: var(--text);
}
.link-row {
  width: 100%;
  text-align: left;
}
.link-row:hover {
  background: var(--hover);
}
.link-row > :deep(svg:first-child) {
  color: var(--text-faint);
}
.go {
  color: var(--text-faint);
}

/* Overview tiles */
.tiles {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: var(--space-sm-md);
}
.tile {
  display: flex;
  align-items: flex-start;
  gap: var(--space-md);
  padding: 13px 14px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--surface);
  text-align: left;
  transition: border-color var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease);
}
.tile:hover {
  border-color: var(--border-strong);
  background: var(--raised);
}
.tile-icon {
  display: grid;
  flex: none;
  place-items: center;
  width: 30px;
  height: 30px;
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--accent) 12%, transparent);
  color: var(--accent);
}
.tile-text {
  display: flex;
  flex-direction: column;
  gap: var(--space-xxs);
  min-width: 0;
}
.tile-title {
  font-size: var(--text-ui);
  color: var(--text);
}
.tile-about {
  font-size: var(--text-xs);
  line-height: 1.45;
  color: var(--text-faint);
}
.settings:focus { outline: none; }
.routines-row { display: block; padding: var(--space-md, 12px) 16px; }
</style>
