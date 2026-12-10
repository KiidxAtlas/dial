<script setup lang="ts">
// Settings: a sidebar of pages grouped by purpose, and the page. Desktop pages work without an
// engine; engine pages come from its settings reference and save through `dial config`.
import { computed, nextTick, onMounted, ref, watch } from "vue";
import { ask } from "../confirmation";
import { refreshReplay, replayStatus } from "../replay";
import type { OpenSnapshot, Setting, SettingScope, Snapshot } from "../types";
import { resetSettingRow, restartForSettings, settings, settingsPage } from "../bridge";
import { appearance, type Theme } from "../appearance";
import { notifications, setNotifications } from "../notifications";
import { settingFeedback, settingOwner } from "../settingsFeedback";
import { changedCounts, changedTitle, hasSources, resetScope, saveScope } from "../settingScope";
import { settingMatches } from "../settingSearch";
import { engineMenu, menuEntry, pairTabs, pairedTab } from "../settingsNav";
import { COMPACTION_GROUPS, compactionSection, isCompactionSetting, isCompactionThreshold, PERCENT_KEY, TOKENS_KEY } from "../compactionSettings";
import { ui } from "../ui";
import { engineUpdateAvailable, updates } from "../updates";
import Icon, { PATHS } from "./Icon.vue";
import SettingRow from "./SettingRow.vue";
import CompactionTrigger from "./settings/CompactionTrigger.vue";
import AppearanceSettings from "./AppearanceSettings.vue";
import UpdatesSettings from "./UpdatesSettings.vue";
import HealthSettings from "./HealthSettings.vue";
import PiperVoiceSetup from "./PiperVoiceSetup.vue";
import MaintenanceSettings from "./MaintenanceSettings.vue";
import NotificationSettings from "./NotificationSettings.vue";
import TypeSettings from "./TypeSettings.vue";
import ModelLibrary from "./ModelLibrary.vue";
import ProviderSettings from "./ProviderSettings.vue";
import RolesPresets from "./RolesPresets.vue";
import ImageSettings from "./ImageSettings.vue";
import LoraTraining from "./LoraTraining.vue";
import ProjectTools, { PROJECT_TABS, type ProjectTab } from "./ProjectTools.vue";
import SettingsTransfer from "./SettingsTransfer.vue";
import IntegrationsSettings from "./IntegrationsSettings.vue";
import ComputerUseSettings from "./ComputerUseSettings.vue";
import SPage from "./settings/SPage.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SDefaultThinking from "./settings/SDefaultThinking.vue";
import SSwitch from "./settings/SSwitch.vue";
import SidebarSectionSetting from "./settings/SidebarSectionSetting.vue";
import IdentitySettings from "./settings/IdentitySettings.vue";
import CompanionWakeSetting from "./settings/CompanionWakeSetting.vue";
import SSegmented from "./settings/SSegmented.vue";
import "./settings/settings.css";

type IconName = keyof typeof PATHS;
type DesktopPage = "overview" | "appearance" | "companion" | "notifications" | "types" | "identities" | "updates" | "health" | "maintenance" | "library" | "providers" | "roles" | "images" | "training" | "integrations" | ProjectTab;
/** A desktop page, or `engine:<tab>` for one of the engine's tabs. */
type PageId = DesktopPage | `engine:${string}`;

interface PageInfo {
  id: PageId;
  label: string;
  icon: IconName;
  /** One sentence under the title; also searched. */
  about: string;
  /** Extra words search should find this page by. */
  words?: string;
}

type ProjectPage = Exclude<ProjectTab, "usage">;
const PROJECT_ICONS: Record<ProjectPage, IconName> = {
  memory: "pin",
  skills: "sparkle",
  extensions: "chip",
  checks: "check",
  folders: "folder",
  schedules: "refresh",
  permissions: "shield",
};

const DESKTOP: { title: string; pages: PageInfo[] }[] = [
  {
    title: "",
    pages: [
      { id: "overview", label: "Overview", icon: "gear", about: "The settings most people change, in one place." },
      { id: "companion", label: "Companion", icon: "chat", about: "Choose the models Companion uses, customize live voice, and open its project memory.", words: "sidebar conversation model work model task workers voice wake word standby microphone hey dial talk over replies instructions memory" },
      { id: "types", label: "Types", icon: "folder", about: "Choose a model for new Type chats, where Types are saved, and whether they appear in the sidebar.", words: "type default conversation model collection save project folder global location storage" },
      { id: "identities", label: "Identities", icon: "identity", about: "See every Identity, including ones shown only in other projects, and choose whether Identities appear in the sidebar.", words: "persona project scope all projects only this project" },
      { id: "appearance", label: "Appearance", icon: "sun", about: "Theme, zoom, what answers draw, and the background behind sessions, on this computer.", words: "theme dark light system zoom in out size background image wallpaper dim interactive cards diagrams charts mermaid calculator answers" },
      { id: "updates", label: "Updates", icon: "download", about: "Update the app, engine and installed runtimes, or choose which engine Desktop runs.", words: "version upgrade install check runtime engine path binary dial_bin diagnostics warnings shell environment browser tools reconnect desktop copy" },
      { id: "usage", label: "Usage & stats", icon: "activity", about: "Plan limits, tokens and cost.", words: "subscription rate limits spending" },
    ],
  },
  {
    title: "App",
    pages: [
      { id: "notifications", label: "Notifications", icon: "volume", about: "Desktop alerts while Dial works in the background.", words: "alert notify desktop notifications sound finished needs you" },
      { id: "health", label: "Health & setup", icon: "shield", about: "What Dial can use on this computer, what is missing, what it keeps and runs, and safe cleanups.", words: "doctor setup install capability language server lsp voice kokoro read aloud whisper piper ollama llama mlx runtime path terminal command cli fix missing check storage disk space gc garbage clean cleanup cache images purge archive processes ps running stop kill memory local model server rules stream" },
    ],
  },
  {
    title: "",
    // One "Models" entry: providers, the library, roles and image generation are tabs on it.
    pages: [
      { id: "providers", label: "Providers", icon: "globe", about: "Sign in to a model provider or configure an API key.", words: "models login sign in out account authentication credentials api key token subscription hosted setup anthropic openai" },
      { id: "library", label: "Model library", icon: "brain", about: "Discover and select chat, image, embedding, and decision models.", words: "models download language chat image generation diffusion embedding embeddings semantic memory decision judge laya typesafe roles ollama hugging face local delete mlx gguf cache" },
      { id: "roles", label: "Roles & presets", icon: "list", about: "Which model handles which job, and saved setups to switch between.", words: "models role preset profile chat image embedding decision judge laya thinking helper model" },
      { id: "images", label: "Image generation", icon: "image", about: "Which model makes images, and how it renders them.", words: "models image picture flux diffusion steps seed lora strength size quality moderation edit background mlx serve stable" },
      { id: "training", label: "LoRA training", icon: "activity", about: "Train a local adapter from approved examples, then test it against the base model.", words: "models fine tune finetune dataset learn lora mlx gguf adapter training" },
    ],
  },
  {
    title: "This project",
    // Usage has its own entry above; extra folders are shown on the Permissions page.
    pages: PROJECT_TABS.flatMap((t) => t.id === "usage" || t.id === "folders" ? [] : [{ id: t.id, label: t.label, icon: PROJECT_ICONS[t.id], about: "" }]),
  },
  {
    title: "Connections",
    pages: [
      { id: "integrations", label: "Integrations", icon: "terminal", about: "Hooks, SSH hosts, model profiles, computer use and the collaboration relay.", words: "hooks hook lifecycle pre tool use event script ssh remote host server machine key user port profile model profiles computer use screen mouse keyboard relay collaboration collab room" },
    ],
  },
];

/** Friendlier names and a purpose for the engine's tabs; unknown tabs keep their own name. */
const ENGINE: Record<string, { label: string; icon: IconName; about: string }> = {
  Common: { label: "Essentials", icon: "sparkle", about: "The engine settings most people change." },
  // "Model behavior", not "Model": the App group already has "Models" (providers and the library).
  Model: { label: "Model behavior", icon: "brain", about: "Which model answers, how it reasons, and how much it reads and writes." },
  Compaction: { label: "Compaction", icon: "list", about: "Choose when Dial reduces the history sent to the model and what it keeps." },
  Safety: { label: "Safety", icon: "shield", about: "When Dial asks first, what the sandbox allows, and what stays secret." },
  Tools: { label: "Tools", icon: "terminal", about: "The tools Dial uses: shell, browser, search, language servers and more." },
  Memory: { label: "Memory", icon: "pin", about: "How Dial remembers facts across sessions." },
  Learning: { label: "Learning", icon: "activity", about: "How Dial improves from your sessions over time." },
  Connections: { label: "Connections", icon: "globe", about: "Providers, MCP servers, remote hosts and integrations." },
  Appearance: { label: "Terminal & voice", icon: "monitor", about: "How the terminal looks, read-aloud and dictation." },
  Keys: { label: "Keyboard & input", icon: "keyboard", about: "Shortcuts, the mouse, and what Enter does while Dial works." },
  Advanced: { label: "Advanced", icon: "gear", about: "Rarely changed engine settings." },
  Experimental: { label: "Experimental", icon: "chip", about: "Features still being tried out. They may change or go away." },
};
const ENGINE_ORDER = ["Common", "Model", "Compaction", "Safety", "Tools", "Memory", "Learning", "Connections", "Appearance", "Keys", "Advanced", "Experimental"];
const engineInfo = (tab: string) => ENGINE[tab] ?? { label: tab, icon: "gear" as IconName, about: "" };

const PROJECT_ABOUT: Record<ProjectPage, string> = {
  memory: "Facts Dial remembers for this project and for you.",
  skills: "Reusable procedures for bigger tasks.",
  extensions: "MCP servers and other add-ons.",
  checks: "Commands run after Dial edits files.",
  folders: "Folders outside the project Dial may use.",
  schedules: "Prompts that run on a timer or on file changes.",
  permissions: "What Dial may do without asking, what it must never do, and folders outside the project it may use.",
};
for (const p of DESKTOP[3].pages) p.about = PROJECT_ABOUT[p.id as ProjectPage];

/** The pages under the one "Models" entry, shown as tabs. */
const MODEL_PAGES = DESKTOP[2].pages;
const isModelPage = (id: PageId) => MODEL_PAGES.some((p) => p.id === id);

// Without a project (the welcome screen) global pages work directly, including providers and the
// local model library; engine settings and per-project tools open once a project is chosen.
const props = defineProps<{ snap: Snapshot }>();
const emit = defineEmits<{ openCompanionMemory: [root: string] }>();
const project = computed(() => (props.snap.workspace ? (props.snap as OpenSnapshot) : null));
/** Pages that work without a project. */
const NO_PROJECT = new Set<PageId>(["overview", "companion", "types", "identities", "usage", "appearance", "notifications", "updates", "health", "providers", "library"]);
const groupsShown = computed(() =>
  project.value ? DESKTOP : DESKTOP.map((g) => ({ ...g, pages: g.pages.filter((p) => NO_PROJECT.has(p.id)) })).filter((g) => g.pages.length),
);
/** Model pages collapse into one entry under App that opens the last model page used. */
const lastModelPage = ref<PageId>("providers");
const navGroups = computed(() => {
  const groups = groupsShown.value.filter((g) => !g.pages.some((p) => isModelPage(p.id)));
  if (groups.length === groupsShown.value.length) return groups;
  const models: PageInfo = { id: lastModelPage.value, label: "Models", icon: "brain", about: "" };
  return groups.map((g) => g.title === "App" ? { ...g, pages: [models, ...g.pages] } : g);
});
const modelTabs = computed(() => groupsShown.value.flatMap((g) => g.pages).filter((p) => isModelPage(p.id)));

const page = computed(() => (project.value ? settingsPage.value : null));
const live = computed(() => props.snap.connection.state === "live");
const query = ref("");
const scope = ref<SettingScope>("global");
const scopeOptions = [{ value: 'global', label: 'Everywhere' }, { value: 'project', label: 'This project' }];
const scopeDestination = computed(() => scope.value === 'global' ? 'every project' : `${props.snap.workspace?.name ?? 'this project'} only`);
/** The cross-page list: settings changed from the default, or saved for this project. */
const listing = ref<"" | "changed" | "project">("");
const changedOnly = computed(() => listing.value !== "");
function toggleListing(which: "changed" | "project") {
  listing.value = listing.value === which ? "" : which;
  query.value = "";
}
const search = ref<HTMLInputElement | null>(null);
const body = ref<HTMLElement | null>(null);

function fromUi(t: string): PageId {
  if (!t) return "overview";
  if (t === "background") return "appearance";
  return t as PageId;
}
/** A page this window can show: without a project, one of the app's own. Pages folded into
 *  another (storage into Health, extra folders into Permissions) open that page. */
const MERGED: Partial<Record<PageId, PageId>> = { maintenance: "health", folders: "permissions" };
const allowed = (asked: PageId): PageId => {
  const id = MERGED[asked] ?? asked;
  return project.value || NO_PROJECT.has(id) ? id : "overview";
};
const current = ref<PageId>(allowed(fromUi(ui.settingsTab)));
if (isModelPage(current.value)) lastModelPage.value = current.value;
// A slash command or palette entry can ask for a page while Settings is already open. The request
// is consumed, so asking for the same page again (a row's "Manage in Providers") still moves.
watch(() => ui.settingsTab, (t) => {
  if (!t) return;
  go(fromUi(t));
  ui.settingsTab = "";
});

onMounted(() => {
  // The page gets focus, not the search box (no ring on open); typing anywhere goes to search.
  sheet.value?.focus();
  ui.settingsTab = "";
});
const sheet = ref<HTMLElement | null>(null);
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

// The engine owns the schema and values. Give its compaction keys their own page even when
// the connected engine files them under Model or another tab.
const all = computed(() => (page.value?.settings ?? []).map(s => isCompactionSetting(s.key)
  ? { ...s, tab: "Compaction", section: compactionSection(s.key) }
  : s));
const companionVoice = computed(() => ["voice.live.barge_in", "voice.live.instructions"]
  .flatMap(key => all.value.find(s => s.key === key) ?? []));
const piperSelected = computed(() => all.value.some(s => s.key === "voice.tts.backend" && s.value === "piper"));
const engineTabs = computed(() => {
  const tabs = [...new Set(all.value.map(s => s.tab))];
  const rank = (t: string) => (ENGINE_ORDER.includes(t) ? ENGINE_ORDER.indexOf(t) : ENGINE_ORDER.length);
  return tabs.sort((a, b) => rank(a) - rank(b));
});
const engineTab = computed(() => (current.value.startsWith("engine:") ? current.value.slice(7) : null));
const desktopPage = computed(() => DESKTOP.flatMap((g) => g.pages).find((p) => p.id === current.value) ?? null);

const percentTrigger = computed(() => all.value.find(s => s.key === PERCENT_KEY));
const tokenTrigger = computed(() => all.value.find(s => s.key === TOKENS_KEY));
const hasTriggerPicker = computed(() => [percentTrigger.value, tokenTrigger.value].every(s =>
  s?.control.type === "number" && s.control.auto && !s.redacted));
const changedIn = (t: string) => all.value.filter((s) => s.tab === t && s.modified).length;
/** The engine's tabs as the menu lists them: Memory and Connections are a second tab on the
 *  desktop page of the same name, and the rarely opened ones sit under "More". */
const menu = computed(() => engineMenu(engineTabs.value));
const moreOpen = ref(false);
const moreShown = computed(() => moreOpen.value || (!!engineTab.value && menu.value.more.includes(engineTab.value)));
const moreChanged = computed(() => menu.value.more.reduce((n, t) => n + changedIn(t), 0));
/** The menu entry the page on screen belongs to, and the tabs across a paired page. */
const entry = computed(() => menuEntry(current.value, engineTabs.value));
const pair = computed(() => pairTabs(current.value, engineTabs.value));
/** Changed engine settings behind a desktop page's second tab. */
const changedUnder = (id: PageId) => {
  const tab = pairedTab(id, engineTabs.value);
  return tab ? changedIn(tab) : 0;
};
/** The engine reports which layer sets each value (older engines do not). */
const sourced = computed(() => hasSources(all.value));
const counts = computed(() => changedCounts(all.value));
const changedTotal = computed(() => counts.value.total);
const projectTotal = computed(() => all.value.filter((s) => s.source === "project").length);

/** A whole-table setting that other settings already show field by field. */
function isRawTable(s: Setting) {
  return s.control.type === "table" && all.value.some((o) => o.key !== s.key && o.key.startsWith(`${s.key}.`));
}

// ── Search ───────────────────────────────────────────────────────────────────

const terms = computed(() => query.value.trim().toLowerCase().split(/\s+/).filter(Boolean));
const searching = computed(() => terms.value.length > 0);
const has = (hay: string) => terms.value.every((t) => hay.toLowerCase().includes(t));
const computerHit = computed(() => searching.value && live.value && !!project.value && has("computer use desktop control mouse keyboard screenshots"));

const pageHits = computed(() => {
  if (!searching.value) return [];
  const pages: PageInfo[] = [
    ...groupsShown.value.flatMap((g) => g.pages),
    ...engineTabs.value.map((t) => ({ id: `engine:${t}` as PageId, ...engineInfo(t), words: t })),
  ];
  return pages.filter((p) => has(`${p.label} ${p.about} ${p.words ?? ""}`) || (
    p.id === "engine:Compaction" && hasTriggerPicker.value && [percentTrigger.value, tokenTrigger.value].some(s => s && settingMatches(terms.value, s, "Compaction"))
  ));
});

/** The engine files leftovers under "Configuration"; on a page that reads as "General". */
const sectionName = (s: Setting) => (!s.section || s.section === "Configuration" || s.section === s.tab ? "General" : s.section);

/** Settings shown on the current engine page, or found by search, grouped by section. */
const groups = computed(() => {
  const out: { id: string; title: string; items: Setting[] }[] = [];
  for (const s of all.value) {
    if (listing.value === "changed" && !s.modified) continue;
    if (listing.value === "project" && s.source !== "project") continue;
    if (searching.value) {
      if (hasTriggerPicker.value && isCompactionThreshold(s.key)) continue;
      if (!settingMatches(terms.value, s, engineInfo(s.tab).label)) continue;
    } else if (!changedOnly.value && (s.tab !== engineTab.value || isRawTable(s))) continue;
    const title = searching.value || changedOnly.value ? [engineInfo(s.tab).label, sectionName(s)].filter((x) => x !== "General").join(" · ") || "General" : sectionName(s);
    let g = out.find((x) => x.title === title);
    if (!g) out.push((g = { id: `sec-${out.length}`, title, items: [] }));
    g.items.push(s);
  }
  return out;
});
const orderedGroups = computed(() => engineTab.value === "Compaction" && !overlay.value
  ? [...groups.value].sort((a, b) => COMPACTION_GROUPS.indexOf(a.title) - COMPACTION_GROUPS.indexOf(b.title))
  : groups.value);
/** Whole tables on this page that other rows already cover; kept reachable but out of the way. */
const rawTables = computed(() => (engineTab.value ? all.value.filter((s) => s.tab === engineTab.value && isRawTable(s)) : []));

const overlay = computed(() => searching.value || changedOnly.value);

// ── Navigation ───────────────────────────────────────────────────────────────

function go(id: PageId) {
  current.value = allowed(id);
  if (isModelPage(current.value)) lastModelPage.value = current.value;
  query.value = "";
  listing.value = "";
  nextTick(() => body.value?.scrollTo({ top: 0 }));
}
function jump(id: string) {
  const target = body.value?.querySelector(`#${id}`);
  if (target instanceof HTMLDetailsElement) target.open = true;
  target?.scrollIntoView({ behavior: "smooth", block: "start" });
}
function close() {
  ui.settingsOpen = false;
  ui.settingsTab = "";
}

// ── Overview ─────────────────────────────────────────────────────────────────

/** The engine settings on the overview, with plainer words than the reference uses. */
const QUICK: Record<string, { label: string; description: string }> = {
  model: { label: "Default model", description: "The model new sessions start with. The model picker in the composer (⇧⌘M) switches only the session you are in." },
  local_context_window: { label: "Local model context window", description: "Default token limit for local models. Auto follows the model or server capacity. A custom current-model limit takes precedence." },
  approval: { label: "Ask before acting", description: "When Dial stops to ask before it edits files or runs commands." },
  "sandbox.mode": { label: "Sandbox", description: "Off, project writes only (Dev), or project only with no network (Strict)." },
  "ui.show_thinking": { label: "Preview reasoning", description: "Show a short preview in folded reasoning rows. Click a row to read the full reasoning either way." },
  "replay.enabled": { label: "Screen replay", description: "Keep the last few minutes of your screen in memory, never on disk, so you can ask an agent about something that already happened. Needs screen recording permission." },
  "replay.audio": { label: "Replay sound", description: "Also keep what the computer played. Agents can use a transcript, and a saved replay attaches the sound." },
  "replay.microphone": { label: "Replay microphone", description: "Records your microphone continuously while Screen replay is on and includes it in replay audio. Turning this off clears microphone history." },
};
const quick = computed(() =>
  Object.entries(QUICK).flatMap(([key, words]) => {
    const s = all.value.find((x) => x.key === key);
    return s ? [{ ...s, ...words }] : [];
  }),
);
/** A confirmed settings write refreshes the saved values, even when the worker is busy. */
const replayEnabled = (key: string) => all.value.find((s) => s.key === key)?.value === true;
const replayScreen = computed(() => replayEnabled("replay.enabled"));
const replaySound = computed(() => replayEnabled("replay.audio"));
const replayMic = computed(() => replayEnabled("replay.microphone"));
watch([replayScreen, replaySound, replayMic, () => project.value?.workspace.root, () => project.value?.engineId, live],
  ([screen, , mic, root, , connected], _previous, onCleanup) => {
    if (!root || !connected) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    onCleanup(() => { stopped = true; clearTimeout(timer); });
    const update = async () => {
      await refreshReplay(root);
      // Microphone startup and permission errors can arrive after the first status reply.
      if (!stopped && screen && mic) timer = setTimeout(update, 2000);
    };
    void update();
  }, { immediate: true });
const replayNote = computed(() => {
  const root = project.value?.workspace.root;
  const status = root ? replayStatus.value[root] : undefined;
  if (!status?.enabled) return "";
  if (status.error) return `Screen replay: ${status.error}`;
  if (!status.recording) return "";
  const sound = !status.audio ? "" : status.audio_error ? ` Sound: ${status.audio_error}` : ` With sound (${status.audio_secs ?? 0}s).`;
  return `Screen replay is recording: ${status.span_secs}s of history so far (keeps ${status.seconds}s).${sound} Use the replay button in the composer, or just ask about something that happened on screen.`;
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
  if (updates.app) out.push({ id: "updates", icon: "download", title: `Dial ${updates.app.version} is available`, detail: "Install the new version of the app." });
  if (engineUpdateAvailable()) out.push({ id: "updates", icon: "download", title: "A newer Dial engine is available", detail: "Update the engine this app runs." });
  if (c.state === "failed" || c.state === "ended") out.push({ id: "updates", icon: "refresh", title: "The Dial engine isn't running", detail: "See which engine Desktop runs and what went wrong at startup." });
  if (project.value && c.state === "live" && !(project.value.model?.modelId || c.model)) out.push({ id: "providers", icon: "globe", title: "No model is set up", detail: "Sign in to a provider or add an API key." });
  return out;
});
/** What this setup is running, for the overview. */
const setup = computed(() => {
  const c = props.snap.connection;
  const engine = c.state === "live" ? (c.engineVersion ? `Engine ${c.engineVersion}` : "Engine connected")
    : c.state === "preview" ? "Design preview, no engine"
    : c.state === "starting" ? "Engine starting…" : "Engine not running";
  return {
    model: project.value?.model?.label || (c.state === "live" ? c.model : ""),
    versions: [updates.appVersion && `Dial Desktop ${updates.appVersion}`, engine].filter(Boolean).join(" · "),
    changed: changedTotal.value
      ? `${changedTotal.value} changed from the default${sourced.value && projectTotal.value ? `, ${projectTotal.value} saved for this project only` : ""}.`
      : "Every engine setting is at its default.",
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
/** Restart-tagged settings changed since this worker started. */
async function restartEngine() {
  if (!project.value) return;
  restarting.value = true;
  try { await restartForSettings(project.value); }
  finally { restarting.value = false; }
}
</script>

<template>
  <section ref="sheet" class="settings" tabindex="-1" @keydown="typeToSearch">
    <header class="head" data-tauri-drag-region>
      <h1 data-tauri-drag-region>Settings</h1>
      <button class="close" title="Close settings (Esc)" aria-label="Close settings" @click="close">
        <Icon name="cross" :size="15" />
      </button>
    </header>

    <div class="layout">
      <nav class="nav" aria-label="Settings pages">
        <label class="find">
          <Icon name="search" :size="13" />
          <input ref="search" v-model="query" placeholder="Search settings" spellcheck="false" @keydown.esc.stop="query = ''" />
          <button v-if="query" class="clear" aria-label="Clear search" @click="query = ''"><Icon name="cross" :size="11" /></button>
        </label>

        <template v-for="(g, gi) in navGroups" :key="g.title || `g${gi}`">
          <div v-if="g.title" class="nav-label">{{ g.title }}</div>
          <div v-else-if="gi" class="nav-gap" />
          <button
            v-for="p in g.pages"
            :key="p.id"
            class="item"
            :class="{ active: (entry === p.id || (isModelPage(p.id) && isModelPage(current))) && !overlay }"
            :aria-current="(entry === p.id || (isModelPage(p.id) && isModelPage(current))) && !overlay ? 'page' : undefined"
            @click="go(p.id)"
          >
            <Icon :name="p.icon" :size="15" />
            <span class="truncate" :title="p.label">{{ p.label }}</span>
            <i v-if="changedUnder(p.id)" class="mark" role="img" :aria-label="`${changedUnder(p.id)} changed from the default`" :title="`${changedUnder(p.id)} of its settings changed from the default`" />
          </button>
        </template>

        <p v-if="!project" class="nav-hint">Open a project for engine settings and models. Providers and Health &amp; setup work without one.</p>
        <div v-if="project" class="nav-label engine-heading">
          Engine
          <span v-if="changedTotal || (sourced && projectTotal)" class="filters">
            <button
              v-if="changedTotal"
              class="changed"
              :class="{ on: listing === 'changed' }"
              :title="listing === 'changed' ? 'Show every page' : changedTitle(counts, sourced)"
              @click="toggleListing('changed')"
            >
              {{ changedTotal }} changed
            </button>
            <button
              v-if="sourced && projectTotal"
              class="changed"
              :class="{ on: listing === 'project' }"
              :title="listing === 'project' ? 'Show every page' : `Show the ${projectTotal} setting${projectTotal === 1 ? '' : 's'} saved for this project only`"
              @click="toggleListing('project')"
            >
              {{ projectTotal }} this project
            </button>
          </span>
        </div>
        <button
          v-for="t in menu.main"
          :key="t"
          class="item"
          :class="{ active: engineTab === t && !overlay }"
          :aria-current="engineTab === t && !overlay ? 'page' : undefined"
          @click="go(`engine:${t}`)"
        >
          <Icon :name="engineInfo(t).icon" :size="15" />
          <span class="truncate">{{ engineInfo(t).label }}</span>
          <i v-if="changedIn(t)" class="mark" :title="`${changedIn(t)} changed from the default`" />
        </button>
        <template v-if="menu.more.length">
          <button class="item" :aria-expanded="moreShown" title="Learning, advanced and experimental settings" @click="moreOpen = !moreShown">
            <Icon :name="moreShown ? 'chevronDown' : 'chevronRight'" :size="15" />
            <span class="truncate">More</span>
            <i v-if="!moreShown && moreChanged" class="mark" :title="`${moreChanged} changed from the default`" />
          </button>
          <template v-if="moreShown">
            <button
              v-for="t in menu.more"
              :key="t"
              class="item sub"
              :class="{ active: engineTab === t && !overlay }"
              :aria-current="engineTab === t && !overlay ? 'page' : undefined"
              @click="go(`engine:${t}`)"
            >
              <Icon :name="engineInfo(t).icon" :size="15" />
              <span class="truncate">{{ engineInfo(t).label }}</span>
              <i v-if="changedIn(t)" class="mark" :title="`${changedIn(t)} changed from the default`" />
            </button>
          </template>
        </template>
        <span v-if="!page && project" class="nav-hint">{{ snap.connection.state === "preview" ? "Needs the engine" : live ? "Loading…" : "Loads with the engine" }}</span>
      </nav>

      <div ref="body" class="body">
        <!-- Restart-tagged settings changed: they apply once the engine restarts. -->
        <div v-if="restartLabels.length && live" class="restart-wrap">
          <div class="s-banner" role="status">
            <span>
              {{ restartLabels.length === 1 ? `“${restartLabels[0]}” applies` : `${restartLabels.length} changed settings apply` }}
              after the engine restarts.<template v-if="snap.turnRunning"> Wait for the running turn to finish.</template>
            </span>
            <button class="btn btn-primary" :disabled="snap.turnRunning || restarting" @click="restartEngine">
              {{ restarting ? "Restarting…" : "Restart engine now" }}
            </button>
          </div>
        </div>
        <!-- Sign-in may be awaiting a browser or code. Cache only this page, and only for
             this project's lifetime in Settings; unmounting still closes its auth process. -->
        <!-- The model pages share one menu entry; tabs move between them. -->
        <div v-if="!overlay && isModelPage(current) && modelTabs.length > 1" class="model-tabs" role="tablist" aria-label="Models">
          <button
            v-for="p in modelTabs"
            :key="p.id"
            role="tab"
            :aria-selected="current === p.id"
            :class="{ on: current === p.id }"
            @click="go(p.id)"
          >{{ p.label }}</button>
        </div>
        <!-- An engine tab that shares a desktop page's name is that page's second tab. -->
        <div v-if="!overlay && pair" class="model-tabs" role="tablist" aria-label="This page and its settings">
          <button
            v-for="p in pair"
            :key="p.id"
            role="tab"
            :aria-selected="current === p.id"
            :class="{ on: current === p.id }"
            @click="go(p.id as PageId)"
          >{{ p.label }}</button>
        </div>
        <KeepAlive :key="project?.workspace.root ?? ''">
          <SPage v-if="current === 'providers' && !overlay && desktopPage" :title="desktopPage.label" :description="desktopPage.about">
            <ProviderSettings :snap="snap" />
          </SPage>
        </KeepAlive>
        <!-- Search results and the changed-settings list, across every page. -->
        <SPage
          v-if="overlay"
          :title="searching ? `“${query.trim()}”` : listing === 'project' ? 'Changed in this project' : 'Changed settings'"
          :description="searching ? undefined : listing === 'project' ? 'Values saved for this project only; they override the everywhere value. Reset one to use the everywhere value again.' : 'Everything changed from its default. Reset one with the arrow beside its name.'"
        >
          <template #actions>
            <button v-if="!searching && shownChanged.length" class="btn btn-secondary" @click="resetShown">Reset all shown</button>
            <button class="btn btn-secondary" @click="query = ''; listing = ''">Done</button>
          </template>
          <ComputerUseSettings v-if="computerHit && project" :key="project.workspace.root" :root="project.workspace.root" />
          <SGroup v-if="pageHits.length" title="Pages">
            <button v-for="p in pageHits" :key="p.id" class="s-row link-row" @click="go(p.id)">
              <Icon :name="p.icon" :size="15" />
              <div class="s-row-text">
                <div class="s-label">{{ p.label }}</div>
                <p v-if="p.about" class="s-desc">{{ p.about }}</p>
              </div>
              <Icon name="external" :size="12" class="go" />
            </button>
          </SGroup>
          <div v-if="groups.length" class="result-scope">
            <SSegmented v-model="scope" :options="scopeOptions" label="Save changes for" />
            <span class="s-note">
              Edits apply to {{ scopeDestination }}. A value saved for this project overrides the everywhere value.
              <template v-if="sourced">Resets apply where each value was saved.</template>
              <template v-else-if="listing">This engine does not report where each value was saved, so resets also apply to {{ scopeDestination }}.</template>
            </span>
          </div>
          <SGroup v-for="g in groups" :key="g.id" :title="g.title">
            <SettingRow
              v-for="s in g.items"
              :key="`${snap.workspace?.root}:${scope}:${s.key}`"
              :setting="listing === 'project' && isCompactionThreshold(s.key) ? { ...s, modified: true } : s"
              v-if="project"
              :snap="project"
              :page-scope="scope"
            />
          </SGroup>
          <p v-if="!computerHit && !pageHits.length && !groups.length" class="nothing">Nothing matches. Try a shorter word.</p>
          <p v-if="searching && project && !page" class="s-note">Engine settings are searchable once the engine is connected.</p>
          <p v-else-if="searching && !project" class="s-note">Open a project to search engine settings.</p>
        </SPage>

        <!-- Overview -->
        <SPage v-else-if="current === 'overview'" title="Overview" description="The settings most people change, in one place.">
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
          <div v-if="quick.length" class="result-scope" :class="{ after: attention.length }">
            <SSegmented v-model="scope" :options="scopeOptions" label="Save changes for" />
            <span class="s-note" :title="`A value saved for this project overrides the everywhere value.${sourced ? ' Values already saved for this project stay project values.' : ''}`">Changes apply to {{ scopeDestination }}.</span>
          </div>
          <SGroup title="Quick settings">
            <SRow label="App theme" description="Light, dark, or follow the system. Applies to this computer.">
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
            <p v-if="replayNote" class="s-note">{{ replayNote }}</p>
            <p v-if="replayMicNote" class="s-note">{{ replayMicNote }}</p>
            <SRow label="Desktop notifications" description="An alert when Dial needs you or finishes in the background.">
              <SSwitch
                :model-value="notifications.enabled"
                :disabled="notifications.busy"
                label="Desktop notifications"
                @update:model-value="setNotifications"
              />
            </SRow>
            <template v-if="project && quick.some((q) => q.key === 'model')" #after>
              <p class="s-note model-link">
                The default model applies to new sessions.
                <button class="link" @click="close(); ui.modelPickerOpen = true">Switch this session’s model…</button>
              </p>
            </template>
          </SGroup>
          <SGroup title="This setup">
            <SRow v-if="project" label="Model in this session" :description="setup.model || 'No model is set up yet.'">
              <button class="btn btn-secondary" @click="go('providers')">Providers</button>
            </SRow>
            <SRow label="Versions" :description="setup.versions">
              <button class="btn btn-secondary" @click="go('updates')">Updates</button>
            </SRow>
            <SRow v-if="page" label="Changed settings" :description="setup.changed">
              <button v-if="changedTotal" class="btn btn-secondary" @click="toggleListing('changed')">Review</button>
            </SRow>
          </SGroup>
          <SettingsTransfer v-if="project && page" :key="settingOwner(project)" :snap="project" :rows="all" />
          <p v-if="!project" class="s-note">Engine settings live with a project’s engine. Sign in to a provider, download local models, and check your setup here; open a project to change the rest.</p>
          <p v-else-if="!attention.length" class="s-note overview-end">Nothing needs your attention. Every other setting is in the list on the left.</p>
        </SPage>

        <!-- Project pages drawn on SPage themselves. -->
        <SPage v-else-if="!project && current === 'usage' && desktopPage" :title="desktopPage.label" :description="desktopPage.about">
          <SGroup><div class="s-empty">Open a project to view plan limits, session tokens, and recorded usage.</div></SGroup>
        </SPage>
        <RolesPresets v-else-if="project && current === 'roles'" :snap="project" />
        <RolesPresets v-else-if="project && current === 'companion'" :snap="project" companion :description="desktopPage?.about">
          <template #before-roles>
            <SidebarSectionSetting section="companion" name="Companion chat" />
          </template>
          <SGroup title="Live voice">
            <template v-if="companionVoice.length" #aside>
              <SSegmented v-model="scope" :options="scopeOptions" label="Save voice settings for" />
            </template>
            <SettingRow v-for="s in companionVoice" :key="`${settingOwner(project)}:${scope}:${s.key}`"
              :setting="s" :snap="project" :page-scope="scope" />
            <div v-if="!companionVoice.length" class="s-empty">{{ page ? "This engine does not expose Companion voice settings." : live ? "Loading voice settings…" : "Connect to the Dial engine to change voice settings." }}</div>
            <template v-if="companionVoice.length" #after>
              <p class="s-note">Voice edits apply to {{ scopeDestination }}. Project settings override everywhere settings.</p>
            </template>
          </SGroup>
          <CompanionWakeSetting />
          <SGroup title="Memory">
            <SRow label="Companion memory" description="Review what Companion remembers for this project.">
              <button type="button" class="btn btn-secondary" :disabled="!live" @click="emit('openCompanionMemory', project.workspace.root)">Open Companion Memory</button>
            </SRow>
          </SGroup>
        </RolesPresets>
        <LoraTraining v-else-if="project && current === 'training'" :key="JSON.stringify([project.workspace.root, project.sessionId, project.connection.state])" :snap="project" @library="go('library')" @settings="go('engine:Learning')" />
        <template v-else-if="project && PROJECT_TABS.some((t) => t.id === current)">
          <ProjectTools :key="current" :which="current as ProjectTab" :snap="project" @providers="go('providers')" />
          <ProjectTools v-if="current === 'permissions'" key="folders" which="folders" :snap="project" embedded />
        </template>

        <!-- Pages that draw their own header. -->
        <div v-else-if="current === 'library' || (project && current === 'images')" class="s-page own">
          <ModelLibrary v-if="current === 'library'" :preview="snap.connection.state === 'preview'" />
          <ImageSettings v-else-if="project" :snap="project" />
        </div>

        <!-- Desktop pages. -->
        <SPage v-else-if="desktopPage && current !== 'providers'" :title="desktopPage.label" :description="desktopPage.about">
          <AppearanceSettings v-if="current === 'appearance'" />
          <NotificationSettings v-else-if="current === 'notifications'" />
          <template v-else-if="current === 'companion'">
            <SidebarSectionSetting section="companion" name="Companion chat" />
            <CompanionWakeSetting />
            <p class="s-note">Open a project to change Companion’s models and voice settings or view its memory.</p>
          </template>
          <template v-else-if="current === 'types'">
            <SidebarSectionSetting section="types" name="Types" />
            <TypeSettings v-if="project" :snap="project" />
            <p v-else class="s-note">Open a project to choose the Types model and where new Types are saved.</p>
          </template>
          <template v-else-if="current === 'identities'">
            <SidebarSectionSetting section="identities" name="Identities" />
            <IdentitySettings />
          </template>
          <template v-else-if="current === 'health'">
            <HealthSettings />
            <details class="advanced">
              <summary>Advanced: storage, running processes and stream rules</summary>
              <MaintenanceSettings />
            </details>
          </template>
          <IntegrationsSettings v-else-if="current === 'integrations'" />
          <UpdatesSettings v-else />
        </SPage>

        <!-- Engine pages. -->
        <div v-else-if="engineTab && !page" class="state">
          <template v-if="snap.connection.state === 'preview'">
            <Icon name="gear" :size="22" />
            <p>Engine settings come from the Dial engine.</p>
            <span>The design preview has no engine. Start the app normally to edit them.</span>
          </template>
          <template v-else-if="live">
            <div class="spinner" />
            <p>Loading settings…</p>
          </template>
          <template v-else>
            <Icon name="gear" :size="22" />
            <p>The engine is not running.</p>
            <span>Settings load once Dial is connected.</span>
          </template>
        </div>

        <SPage v-else-if="engineTab" :title="engineInfo(engineTab).label" :description="engineInfo(engineTab).about">
          <template #actions>
            <SSegmented
              v-model="scope"
              :options="scopeOptions"
              label="Save changes for"
            />
          </template>
          <p class="scope-note">
            Saving for {{ scopeDestination }}; a value saved for this project overrides the everywhere value.<template v-if="sourced"> Resets apply where each value was saved.</template> Changes apply right
            away<template v-if="snap.turnRunning">, once the running turn ends</template>; those marked
            <span class="s-tag">Restart</span> on the next start.
          </p>
          <div v-if="groups.length > 2" class="jump" aria-label="Sections">
            <button v-for="g in orderedGroups" :key="g.id" @click="jump(g.id)">{{ g.title }}</button>
          </div>
          <template v-for="g in orderedGroups" :key="g.id">
            <details v-if="project && engineTab === 'Compaction' && g.title === COMPACTION_GROUPS[3]" :id="g.id" class="raw">
              <summary>{{ g.title }}</summary>
              <div class="s-card">
                <SettingRow v-for="s in g.items" :key="`${snap.workspace?.root}:${scope}:${s.key}`"
                  :setting="s" :snap="project" :page-scope="scope" />
              </div>
            </details>
            <SGroup v-else :id="g.id" :title="g.title">
              <template v-for="s in g.items" :key="`${snap.workspace?.root}:${project?.engineId}:${project?.sessionId}:${scope}:${s.key}`">
                <CompactionTrigger v-if="project && hasTriggerPicker && s.key === PERCENT_KEY && percentTrigger && tokenTrigger"
                  :percent="percentTrigger" :tokens="tokenTrigger" :snap="project" :scope="scope" />
                <SettingRow v-else-if="project && !(hasTriggerPicker && isCompactionThreshold(s.key))"
                  :setting="s" :snap="project" :page-scope="scope" />
                <PiperVoiceSetup v-if="project && s.key === 'voice.tts.backend' && piperSelected" :snap="project" />
              </template>
            </SGroup>
          </template>
          <p v-if="!groups.length && !rawTables.length" class="nothing">This page has no settings.</p>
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
.close {
  display: grid;
  place-items: center;
  width: var(--control-height);
  height: var(--control-height);
  border-radius: var(--radius-sm);
  color: var(--text-muted);
}
.close:hover {
  background: var(--hover);
  color: var(--text);
}
.layout {
  flex: 1;
  min-height: 0;
  display: flex;
}

/* Sidebar */
.nav {
  flex: none;
  width: 220px;
  display: flex;
  flex-direction: column;
  gap: 1px;
  padding: var(--space-md) var(--space-sm-md) var(--space-xl);
  overflow-y: auto;
  border-right: 1px solid var(--border);
}
.nav > * {
  flex-shrink: 0;
}
/* Search stays in reach while the page list scrolls under it. */
.find {
  position: sticky;
  top: 0;
  z-index: 1;
  display: flex;
  align-items: center;
  gap: 7px;
  height: var(--control-height);
  margin-bottom: var(--space-sm);
  padding: 0 var(--space-sm) 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  background: linear-gradient(var(--active), var(--active)), var(--bg);
  box-shadow: 0 -12px 0 var(--bg), 0 8px 0 var(--bg);
  color: var(--text-faint);
  cursor: text;
}
.find:focus-within {
  box-shadow: 0 0 0 1px var(--accent), 0 -12px 0 var(--bg), 0 8px 0 var(--bg);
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
  border-radius: 4px;
  color: var(--text-faint);
}
.nav-label {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin: var(--space-md-lg) var(--space-sm-md) var(--space-xs);
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-faint);
}
.engine-heading {
  flex-direction: column;
  align-items: flex-start;
  gap: var(--space-xs);
}
.filters {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs);
}
.changed {
  white-space: nowrap;
  padding: 0 7px;
  border-radius: 999px;
  font-size: 10.5px;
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
/* Changed from the default. A hollow neutral ring: a filled accent dot means "needs you"
   elsewhere in the app. */
.mark {
  flex: none;
  width: 7px;
  height: 7px;
  border: 1.5px solid var(--text-muted);
  border-radius: 50%;
}
.model-link {
  margin: var(--space-sm) var(--space-xs) 0;
}
.model-link .link {
  color: var(--accent);
  font: inherit;
}
.model-link .link:hover {
  text-decoration: underline;
}
.nav-hint {
  padding: var(--space-xs) var(--space-sm-md);
  font-size: 12px;
  color: var(--text-faint);
}

/* Page */
.body {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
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
/* Pages under "More" sit a step in. */
.item.sub { padding-left: 22px; }
.scope-note {
  margin: -10px 0 18px;
  font-size: 12px;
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
  font-size: 12px;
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
  font-size: 12px;
  line-height: 1.45;
  color: var(--text-faint);
}
.nav-gap { height: 12px; }
/* Tabs across the model pages, which share one menu entry. */
.model-tabs {
  display: flex;
  gap: var(--space-xxs);
  width: min(680px, 100%);
  margin: var(--space-lg-xl) auto 0;
  padding: var(--space-xxs);
  border-radius: var(--radius-sm);
  background: var(--hover);
}
.model-tabs button {
  flex: 1;
  height: 28px;
  border-radius: calc(var(--radius-sm) - 2px);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.model-tabs button:hover { color: var(--text); }
.model-tabs button.on { background: var(--raised); color: var(--text); box-shadow: 0 1px 2px rgb(0 0 0 / 0.15); }
/* Storage, processes and stream rules: kept on Health & setup, folded away. */
.advanced { margin-top: var(--space-lg); }
.advanced > summary {
  cursor: pointer;
  padding: var(--space-xs-sm) 0;
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.advanced > summary:hover { color: var(--text); }
.advanced[open] > summary { margin-bottom: var(--space-md); }
.settings:focus { outline: none; }
</style>
