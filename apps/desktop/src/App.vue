<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { connect, connecting, engine, folders, showToast, snapshot, startupError } from "./bridge";
import { installEngine, needsEngineInstall, updateEngine, updates } from "./updates";
import { commandKey, escapeStopsTurn, inTerminal, terminalOwnsKey, typingIn } from "./keysGuard";
import { focusComposer, inspectorShown, ui, type InspectorTab } from "./ui";
import { copyText, goToSession, openSession, sessionOrder, startRename, stepSession } from "./sessionActions";
import { addToPrompt, compactSidebar, dismissSidebarDrawer, followAgentApp, followAgentBoards, followAgentBrowser, inspectorFloats, showPanel, showSidebar, sidebarShown, toggleSidebar, trackPreviews } from "./workspace";
import { appearance, zoomBy } from "./appearance";
import { openCollabChat, runMenuCommand, startNewSession } from "./commands";
import { background, hasBackground, preset, restoreImage } from "./backgrounds";
import { onBattery, watchPower } from "./power";
import { stopTurn, syncQueue } from "./queue";
import { linkFollower, type DialLink } from "./links";
import { ask, confirmation } from "./confirmation";
import { awaitingTurn } from "./submissions";
import type { OpenSnapshot } from "./types";
import { layoutName } from "./workspaceLayout";
import { sidebarView, type SidebarView } from "./sidebarView";
import Sidebar from "./components/Sidebar.vue";
import RoutinesDialog from './components/RoutinesDialog.vue';
import ConfirmationDialog from './components/ConfirmationDialog.vue';
import FeedbackDialog from './components/FeedbackDialog.vue';
import { maybeShowFeedbackPrompt } from './feedbackPrompt';
import { loadRecentProjects } from './projects';
import TopBar from "./components/TopBar.vue";
import Timeline from "./components/LiveTimeline.vue";
import Composer from "./components/Composer.vue";
import EmptyStarters from "./components/EmptyStarters.vue";
import Inspector from "./components/Inspector.vue";
import Toasts from "./components/Toasts.vue";
import Logo from "./components/Logo.vue";
import Welcome from "./components/Welcome.vue";
// Settings and the Identity editor are large and rarely open: they load when first shown. Settings
// also loads once the window has settled, so opening it does not stall its own motion.
const loadSettings = () => import("./components/Settings.vue");
const Settings = defineAsyncComponent(loadSettings);
let settingsTimer: ReturnType<typeof setTimeout> | undefined;
onMounted(() => { settingsTimer = setTimeout(() => void loadSettings().catch(() => {}), 3000); });
onBeforeUnmount(() => clearTimeout(settingsTimer));
import Backdrop from "./components/Backdrop.vue";
import CafeArtwork from './features/companion/CafeArtwork.vue';
import ContextMenu from "./components/ContextMenu.vue";
import Palette from "./components/Palette.vue";
import Shortcuts from "./components/Shortcuts.vue";
import ImageViewer from "./components/ImageViewer.vue";
import UpdateBanner from "./components/UpdateBanner.vue";
import { CompanionTabs } from "./features/companion";
import { startUpdateChecks } from "./updates";
import TypeView from "./components/types/TypeView.vue";
import TypePreview from "./components/types/TypePreview.vue";
import { preview as typePreview } from "./typeHost";
import Icon from "./components/Icon.vue";
import { followTypeSession, typeScopedSnapshot } from "./savedTypes";
const IdentityEditor = defineAsyncComponent(() => import("./components/identities/IdentityEditor.vue"));
import { closeIdentityEditor, initIdentities, syncSessionIdentity } from "./identities";
import { startIdentityActions } from "./identityActions";
import { AUTO_RECONNECT_SECONDS, initialReconnect, nextReconnect, retryableOutage } from "./autoReconnect";
import { turnAnnouncement, type TurnView } from "./turnAnnounce";
const companionTabs = ref<InstanceType<typeof CompanionTabs>>();
const companionMemoryRoot = ref<string>();
async function openCompanionMemory(root: string) {
  if (await openCollabChat(root)) companionMemoryRoot.value = root;
}

/** A type stays open while its own conversation is on screen; another session closes it. */
watch(
  () => [snapshot.value?.workspace?.root, snapshot.value?.sessionId ?? null, snapshot.value?.startupDraftKey ?? null] as const,
  ([root, id, startup], [previousRoot, previousId, previousStartup]) => {
    if (root === previousRoot && id === previousId) return;
    followTypeSession(root, id, previousRoot, previousId);
    syncSessionIdentity(root, id, previousRoot, previousId, !!startup?.startsWith('startup:') && startup === previousStartup);
  },
);
/** The type itself is in the middle, not the transcript. */
const showingType = computed(() => !!ui.typeOpen && ui.typeMode === "type");
/**
 * Over a type the composer is a round button until pressed; the transcript and the turn's output
 * stay on the Chat tab. An approval or a question still shows the full composer.
 */
const typeComposerOpen = ref(false);
const composerShown = computed(
  () => !showingType.value || typeComposerOpen.value || !!snapshot.value?.approvals?.length || !!snapshot.value?.question,
);
function openTypeComposer() {
  typeComposerOpen.value = true;
  void nextTick(focusComposer);
}
watch(() => [ui.typeOpen, ui.typeMode], () => (typeComposerOpen.value = false));

// A sheet is modal: what had focus when it opened gets it back when it closes, or the prompt box
// when that control is gone, so the keyboard is never left on nothing.
let beforeSheet: HTMLElement | null = null;
/** The sheet has finished opening. Making the conversation inert restyles all of it, which would
 *  stall the opening motion; until then the sheet covers it and it has no focus. */
const sheetSettled = ref(false);
watch(() => ui.settingsOpen || !!ui.identityEditorId, (open) => {
  if (open) {
    beforeSheet = document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
    beforeSheet?.blur();
    return;
  }
  sheetSettled.value = false;
  const opener = beforeSheet;
  beforeSheet = null;
  void nextTick(() => {
    // Whatever closed the sheet may have moved focus itself (the model picker, the prompt box).
    const active = document.activeElement;
    if (active instanceof HTMLElement && active !== document.body && !active.closest(".sheet-wrap, .welcome-settings")) return;
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    else focusComposer();
  });
});

const snap = computed(() => snapshot.value);
/** The snapshot once a folder is open; until then the welcome screen shows. */
const opened = computed(() => (snap.value?.workspace ? (snap.value as OpenSnapshot) : null));
/** The sidebar's parts of it, the same object while a streaming answer changes none of them. */
const sidebar = computed<SidebarView | null>((previous) => (opened.value ? sidebarView(opened.value, previous) : null));
// The sidebar unmounts when the window narrows. Keep its open form with the project.
const routinesOpen = ref(false);
watch(() => !!opened.value, active => { if (!active) routinesOpen.value = false; });
/**
 * What the conversation panes show: the open type's own conversation, never another chat's that
 * happens to be on screen until the type has one.
 */
const viewed = computed(() => (opened.value ? typeScopedSnapshot(opened.value) : null));
// Opening a new Companion chat can take a snapshot or two before its panels mount.
watch([companionMemoryRoot, companionTabs, () => opened.value?.workspace.root, () => ui.settingsOpen],
  ([root, tabs, current, settingsOpen]) => {
    if (!root) return;
    if (root !== current || settingsOpen) companionMemoryRoot.value = undefined;
    else if (tabs) {
      tabs.openMemory();
      companionMemoryRoot.value = undefined;
    }
  }, { flush: "post" });
watch(() => viewed.value?.turnRunning, (running) => {
  if (running && showingType.value) typeComposerOpen.value = false;
});
const reviewing = computed(() => inspectorShown() && ui.inspectorTab === "changes" && !!ui.diffPath && ui.diffExpanded);
watch(() => ui.focusSearch, request => {
  if (request && reviewing.value) ui.diffExpanded = false;
});
// Keep Timeline mounted (scroll, selection and find); only animate an actual chat switch.
const switching = ref(false);
watch(() => [opened.value?.workspace.root, opened.value?.sessionId] as const, ([root, id], [previousRoot, previousId]) => {
  if (root !== previousRoot || id !== previousId) {
    // A menu action or search result belongs to the conversation it was opened in.
    ui.menu = null;
    ui.paletteOpen = false;
    ui.filePalette = false;
    switching.value = !!previousRoot && !!root && !showingType.value;
  }
});

/** No conversation yet: skip the additional reading scrim. */
const empty = computed(() => !!opened.value && !opened.value.historyLoading && !opened.value.entries.length && !opened.value.turnRunning);
onBeforeUnmount(watchPower());
const readingHistory = ref(false);
const showCafe = computed(() => !showingType.value && appearance.companionCafe !== 'off' &&
  !!viewed.value?.collabSessionId && viewed.value.sessionId === viewed.value.collabSessionId);
const showBackdrop = computed(
  () => showCafe.value || (hasBackground.value && !showingType.value && (background.placement === "always" || empty.value)),
);
/** A new session on screen: the prompt box sits under the project's name, the starters below it. */
const fresh = computed(() => {
  const snap = viewed.value;
  return !!snap && !showingType.value && !snap.historyLoading && !snap.entries.length && !snap.turnRunning;
});
/** In a conversation the composer floats over the transcript, which scrolls beneath it; the
 *  scroller reserves the dock's measured height (`--dock-h`) so its last line clears the box. */
const dockFloats = computed(() => composerShown.value && !fresh.value && !showingType.value);
const composerRef = ref<{ $el: Element } | null>(null);
const dockHeight = ref(0);
let dockObserver: ResizeObserver | null = null;
watch(() => composerRef.value?.$el, (el) => {
  dockObserver?.disconnect();
  dockObserver = null;
  if (!(el instanceof HTMLElement) || typeof ResizeObserver === "undefined") return;
  dockObserver = new ResizeObserver(() => { dockHeight.value = Math.ceil(el.getBoundingClientRect().height); });
  dockObserver.observe(el);
}, { flush: "post" });
onBeforeUnmount(() => dockObserver?.disconnect());

// A fresh, empty session starts with the side panel out of the way: Plan and Changes have nothing
// to show yet. It comes back on its own once Dial makes a plan or edits a file, unless you opened
// or closed it yourself in between. A parked panel is still saved as open for the next launch.
watch(empty, (now) => {
  if (now && inspectorShown() && !ui.dockedPanel &&
      (ui.inspectorTab === "plan" || ui.inspectorTab === "changes") &&
      !opened.value?.plan.length && !opened.value?.changes.length) {
    ui.inspectorParked = true;
    ui.inspectorOpen = false;
  }
});
watch(() => ui.inspectorOpen, (open) => { if (open) ui.inspectorParked = false; });
watch(
  () => !!opened.value && (opened.value.plan.length > 0 || opened.value.changes.length > 0),
  (has) => {
    if (has && ui.inspectorParked) ui.inspectorOpen = true;
  },
);

// Dev servers Dial starts are offered in (or opened by) the browser panel.
watch(opened, (s) => {
  if (!s) return;
  trackPreviews(s);
  syncQueue(s);
}, { immediate: true });

/** Show panel `tab`, or close the inspector when it already shows it. */
function togglePanel(tab: InspectorTab) {
  if (inspectorShown() && ui.inspectorTab === tab) ui.inspectorOpen = false;
  else showPanel(tab);
}

/** In full screen macOS hides the window buttons, so the room kept for them is given back. */
const fullscreen = ref(false);
let fullscreenTimers: ReturnType<typeof setTimeout>[] = [];
async function readFullscreen() {
  try {
    fullscreen.value = await getCurrentWindow().isFullscreen();
  } catch {
    // A window without the permission keeps the windowed layout.
  }
}
/** Track full screen: the state settles only once the system's transition ends, so look again after it. */
async function followFullscreen(): Promise<(() => void) | null> {
  if (!isTauri()) return null;
  await readFullscreen();
  try {
    return await getCurrentWindow().onResized(() => {
      fullscreenTimers.forEach(clearTimeout);
      fullscreenTimers = [0, 400, 1200].map((delay) => setTimeout(readFullscreen, delay));
    });
  } catch {
    return null;
  }
}

/** The engine stopped or could not start: said in the conversation, not only the sidebar footer. */
const disconnect = computed(() => {
  const c = opened.value?.connection;
  if (c?.state === "ended") return { text: "The Dial engine stopped.", detail: "", hint: "Reconnect to resume the chat. Your last prompt won’t be sent again.", problem: "other" as const };
  if (c?.state !== "failed") return null;
  const text = c.problem === "missing" ? "No Dial engine is installed."
    : c.problem === "incompatible" ? "This Dial engine is too old or too new for the app."
    : "The Dial engine could not start.";
  return { text, detail: c.error, hint: c.hint ?? "", problem: c.problem };
});

// One automatic reconnect a few seconds after a live engine goes away (see `autoReconnect.ts`),
// with a countdown in the banner that Cancel stops. The app refuses while work must be kept; the
// banner then says why and Reconnect stays for later.
let reconnectState = initialReconnect;
const reconnectIn = ref<number | null>(null);
const reconnectRefused = ref("");
let reconnectTimer: ReturnType<typeof setInterval> | undefined;
// Invalidate an in-flight refusal as well as a pending timer when the outage changes.
let reconnectGeneration = 0;
function stopCountdown() {
  reconnectGeneration++;
  reconnectRefused.value = "";
  clearInterval(reconnectTimer);
  reconnectTimer = undefined;
  reconnectIn.value = null;
}
function startCountdown() {
  stopCountdown();
  reconnectIn.value = AUTO_RECONNECT_SECONDS;
  reconnectTimer = setInterval(async () => {
    if (reconnectIn.value === null) return stopCountdown();
    if (--reconnectIn.value > 0) return;
    stopCountdown();
    const generation = reconnectGeneration;
    const refused = await engine.reconnectQuietly();
    if (refused && generation === reconnectGeneration) reconnectRefused.value = refused;
  }, 1000);
}
watch(
  () => [opened.value?.connection, opened.value ? `${opened.value.workspace.root}\n${opened.value.sessionId ?? ""}` : null, opened.value?.engineId] as const,
  ([connection, key, engineId], [, previousKey, previousEngineId]) => {
    if (!connection) {
      reconnectState = initialReconnect;
      return stopCountdown();
    }
    const next = nextReconnect(reconnectState, key, connection);
    reconnectState = next.state;
    if (key !== previousKey || engineId !== previousEngineId || !retryableOutage(connection)) stopCountdown();
    if (next.start) startCountdown();
  },
);
function reconnectNow() {
  stopCountdown();
  void engine.reconnect();
}
onBeforeUnmount(stopCountdown);

/** A polite live region says when a turn starts, waits for you or finishes; streamed text is not read. */
const announcement = ref("");
let lastTurn: TurnView | null = null;
watch(viewed, (s) => {
  if (!s) return;
  const now: TurnView = {
    key: `${s.workspace.root}\n${s.sessionId ?? ""}`,
    turnRunning: s.turnRunning,
    approvals: s.approvals.length,
    question: !!s.question,
    lastKind: s.entries.at(-1)?.kind ?? null,
  };
  const said = turnAnnouncement(lastTurn, now);
  lastTurn = now;
  // Cleared first, so the same sentence twice in a row is still read out.
  if (said) {
    announcement.value = "";
    void nextTick(() => (announcement.value = said));
  }
});

// Holding ⌘ (Ctrl elsewhere) alone for a moment shows the sessions' ⌘1–9 numbers.
const mac = navigator.platform.toLowerCase().includes("mac");
let hintTimer: ReturnType<typeof setTimeout> | undefined;
function hideHints() {
  clearTimeout(hintTimer);
  ui.jumpHints = false;
}
function onKeyUp(event: KeyboardEvent) {
  if (event.key === (mac ? "Meta" : "Control")) hideHints();
}

let islandGeneration: number | null = null;
let stopIsland: (() => void) | null = null;
let stopMenu: (() => void) | null = null;
function onKey(event: KeyboardEvent) {
  if (event.key === "Escape" && !event.isComposing && islandGeneration !== null) {
    event.preventDefault();
    if (!event.repeat) void invoke("voice_island_action", { generation: islandGeneration, open: false });
    return;
  }
  const s = opened.value;
  if (!s) {
    // The welcome screen has no project: only Settings (⌘,) and closing it with Esc.
    if (commandKey(event, mac) && !event.shiftKey && !event.altKey && event.key === ",") {
      event.preventDefault();
      ui.settingsOpen = !ui.settingsOpen;
    } else if (event.key === "Escape" && !event.isComposing && ui.settingsOpen) {
      event.preventDefault();
      ui.settingsOpen = false;
    }
    return;
  }
  if (event.key === (mac ? "Meta" : "Control")) {
    if (!event.repeat) {
      clearTimeout(hintTimer);
      hintTimer = setTimeout(() => (ui.jumpHints = true), 450);
    }
    return;
  }
  hideHints();
  // Keys typed in a terminal are the shell's, apart from ⌘ shortcuts on macOS and Ctrl+`.
  if (inTerminal(event.target) && terminalOwnsKey(event, mac)) return;
  // ⌘ on macOS, where Ctrl+letter belongs to text fields and terminals; Ctrl elsewhere.
  const command = commandKey(event, mac);
  const plain = command && !event.shiftKey && !event.altKey;
  const key = event.key.toLowerCase();
  // Native Select All can stall the webview by selecting every mounted transcript row.
  // Leave fields, terminals and shortcuts already handled by the sidebar alone.
  if (key === "a" && (event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey &&
      !event.defaultPrevented && !event.isComposing && !typingIn(event.target)) {
    event.preventDefault();
    return;
  }
  // A modal palette owns navigation; only its own toggle/mode shortcuts belong to the window.
  if (ui.paletteOpen && !(plain && (key === "k" || key === "p"))) return;
  // Settings has no key handling of its own: Esc from any of its controls closes it, below.
  const closesSettings = event.key === "Escape" && ui.settingsOpen && !event.defaultPrevented &&
    event.target instanceof Element && !!event.target.closest('.sheet[aria-label="Settings"]');
  if (event.target instanceof Element && event.target.closest('[aria-modal="true"]') && !closesSettings && !ui.paletteOpen &&
      !(ui.shortcutsOpen && plain && key === '/')) return;
  if (plain && /^Digit[1-9]$/.test(event.code)) {
    const target = sessionOrder(s)[Number(event.code.slice(5)) - 1];
    if (target) {
      event.preventDefault();
      goToSession(target);
    }
    return;
  }
  if (
    (command && event.shiftKey && !event.altKey && (event.code === "BracketLeft" || event.code === "BracketRight")) ||
    (event.ctrlKey && !event.metaKey && !event.altKey && event.key === "Tab")
  ) {
    event.preventDefault();
    stepSession(s, event.code === "BracketLeft" || (event.key === "Tab" && event.shiftKey) ? -1 : 1);
    return;
  }
  if (command && event.shiftKey && !event.altKey && key === "f") {
    event.preventDefault();
    showSidebar();
    ui.focusSearch++;
    return;
  }
  if (plain && key === "l") {
    event.preventDefault();
    ui.settingsOpen = false;
    focusComposer();
    return;
  }
  if (plain && key === "n") {
    event.preventDefault();
    if (!event.repeat) startNewSession(s);
  } else if (plain && key === "k") {
    event.preventDefault();
    ui.menu = null;
    ui.paletteOpen = ui.filePalette || !ui.paletteOpen;
    ui.filePalette = false;
  } else if (plain && key === "p" && !event.defaultPrevented) {
    event.preventDefault();
    ui.menu = null;
    ui.filePalette = true;
    ui.paletteOpen = true;
  } else if (plain && key === "/") {
    event.preventDefault();
    ui.menu = null;
    ui.shortcutsOpen = !ui.shortcutsOpen;
  } else if (plain && key === "b") {
    event.preventDefault();
    toggleSidebar();
  } else if (command && event.altKey && !event.shiftKey && event.code === "KeyI") {
    event.preventDefault();
    ui.inspectorOpen = !ui.inspectorOpen;
  } else if (command && event.shiftKey && !event.altKey && key === "b") {
    event.preventDefault();
    togglePanel("browser");
  } else if (command && event.shiftKey && !event.altKey && key === "e") {
    event.preventDefault();
    togglePanel("files");
  } else if (event.ctrlKey && !event.metaKey && !event.altKey && event.code === "Backquote") {
    event.preventDefault();
    togglePanel("terminal");
  } else if (command && !event.altKey && (key === "=" || key === "+")) {
    event.preventDefault();
    zoomBy(1);
  } else if (plain && key === "-") {
    event.preventDefault();
    zoomBy(-1);
  } else if (plain && key === "0") {
    event.preventDefault();
    zoomBy(0);
  } else if (plain && event.key === ",") {
    event.preventDefault();
    ui.settingsOpen = !ui.settingsOpen;
  } else if (command && event.shiftKey && key === "m") {
    event.preventDefault();
    ui.modelPickerOpen = !ui.modelPickerOpen;
  } else if (command && event.shiftKey && !event.altKey && key === "v") {
    // Start voice, interrupt playback or toggle capture once per key press.
    event.preventDefault();
    if (event.repeat) return;
    void (s.voice.phase === "off" ? engine.voiceStart() : engine.voiceTap());
  } else if (event.key === "F2" && !command && !event.altKey && !event.shiftKey && !event.defaultPrevented && !typingIn(event.target)) {
    // Rename the open session from anywhere but a text field (a focused sidebar row renames itself).
    const session = openSession(s);
    if (session) {
      event.preventDefault();
      startRename(session.id, "title");
    }
  } else if (event.key === "Escape" && !event.isComposing && ui.modelPickerOpen) {
    ui.modelPickerOpen = false;
  } else if (event.key === "Escape" && !event.isComposing && ui.picked.size) {
    event.preventDefault();
    ui.picked.clear();
  } else if (event.key === "Escape" && !event.isComposing && ui.settingsOpen) {
    event.preventDefault();
    ui.settingsOpen = false;
  } else if (event.key === "Escape" && !event.isComposing && ui.identityEditorId) {
    event.preventDefault();
    closeIdentityEditor();
  } else if (event.key === 'Escape' && compactSidebar.value && !event.isComposing && !event.defaultPrevented && !ui.menu && !ui.shortcutsOpen) {
    event.preventDefault();
    dismissSidebarDrawer();
  } else if (event.key === "Escape" && !event.isComposing && inspectorFloats() && !ui.menu && !ui.paletteOpen && !ui.shortcutsOpen) {
    // The narrow-window drawer covers the conversation: Esc puts it away first.
    event.preventDefault();
    ui.inspectorOpen = false;
  } else if (event.key === "Escape" && !event.isComposing && showingType.value && typeComposerOpen.value) {
    event.preventDefault();
    typeComposerOpen.value = false;
  } else if (event.key === "Escape" && !event.isComposing && !event.defaultPrevented && !ui.menu && !ui.paletteOpen && !ui.shortcutsOpen && companionTabs.value?.close()) {
    event.preventDefault();
  } else if (
    event.key === "Escape" && !event.isComposing && !event.repeat && !event.defaultPrevented && (s.turnRunning || awaitingTurn(s)) &&
    escapeStopsTurn(event.target, !!ui.menu || ui.paletteOpen || ui.shortcutsOpen)
  ) {
    event.preventDefault();
    void stopTurn(s);
  }
}

// Keep keyboard navigation on the temporary rail, without stealing a search request.
watch(compactSidebar, async open => {
  const returnFocus = !open && document.activeElement?.closest('.sidebar');
  await nextTick();
  if (open !== compactSidebar.value || ui.settingsOpen || ui.menu || ui.paletteOpen || ui.shortcutsOpen) return;
  if (open && !ui.focusSearch && !document.activeElement?.closest('.sidebar')) {
    document.querySelector<HTMLElement>('.sidebar .collapse')?.focus({ preventScroll: true });
  } else if (returnFocus && (document.activeElement === document.body || document.activeElement?.closest('.sidebar'))) {
    document.querySelector<HTMLElement>('.topbar .show-sidebar')?.focus({ preventScroll: true });
  }
});

/** A press on the conversation beside the narrow-window drawer puts the drawer away; the title
 *  bar keeps its own toggle. */
function dismissDrawer(event: PointerEvent) {
  dismissSidebarDrawer();
  if (inspectorFloats() && event.target instanceof Element && !event.target.closest(".topbar")) ui.inspectorOpen = false;
}
/** Keyboard focus reaching the conversation behind a narrow-window drawer would land on a control
 *  the drawer hides, so the drawer goes away as it does for a press. */
function dismissDrawerOnFocus(event: FocusEvent) {
  dismissSidebarDrawer();
  if (inspectorFloats() && event.target instanceof Element && !event.target.closest(".topbar")) ui.inspectorOpen = false;
}

function scanOnReturn() {
  if (opened.value?.connection.state === "live") void engine.discoverModels();
}

/** Resolves once the first snapshot is in and no other question is open. */
async function canAsk() {
  while (!snapshot.value || confirmation.value)
    await new Promise<void>((resolve) => watch([snapshot, confirmation], () => resolve(), { once: true }));
}
const followLinks = linkFollower({
  take: () => invoke<DialLink[]>("take_links"),
  ready: canAsk,
  ask,
  hasProject: () => !!snapshot.value?.workspace,
  open: (path) => folders.open(path),
  addToPrompt,
  toast: showToast,
});
let stopLinks: (() => void) | null = null;
let unmounted = false;
let stopFollowing: (() => void) | null = null;
let stopFollowingApp: (() => void) | null = null;
let stopFollowingBoards: (() => void) | null = null;
let stopFullscreen: (() => void) | null = null;
let stopIdentityActions: (() => void) | undefined;
function trackStop(promise: Promise<(() => void) | null>, assign: (stop: (() => void) | null) => void) {
  void promise.then((stop) => {
    if (unmounted) stop?.();
    else assign(stop);
  });
}
let feedbackChecked = false;
watch(
  [() => updates.appVersion, () => snapshot.value],
  async ([version, current]) => {
    if (feedbackChecked || !version || !current) return;
    feedbackChecked = true;
    const isPreview = current.connection.state === "preview";
    const hasOpenWorkspace = !!current.workspace;
    const recentCount = !isPreview && !hasOpenWorkspace
      ? (await loadRecentProjects().catch(() => [])).length
      : 0;
    if (unmounted) return;
    maybeShowFeedbackPrompt({
      appVersion: version,
      isPreview,
      hasOpenWorkspace,
      recentProjectCount: recentCount,
    });
  },
  { immediate: true },
);

onMounted(() => {
  if (isTauri()) trackStop(listen<number | null>("voice-island", ({ payload }) => {
    islandGeneration = payload;
  }), stop => (stopIsland = stop));
  if (isTauri()) trackStop(listen<string>("menu-command", ({ payload }) => runMenuCommand(payload)), stop => (stopMenu = stop));
  // Listen first, then collect a link that arrived while the window was loading.
  if (isTauri()) trackStop(listen("dial-link", () => void followLinks()), stop => { stopLinks = stop; void followLinks(); });
  window.addEventListener("keydown", onKey);
  window.addEventListener("keyup", onKeyUp);
  window.addEventListener("blur", hideHints);
  window.addEventListener("focus", scanOnReturn);
  restoreImage();
  initIdentities();
  stopIdentityActions = startIdentityActions();
  startUpdateChecks();
  trackStop(followFullscreen(), (stop) => (stopFullscreen = stop));
  trackStop(followAgentBrowser(), (stop) => (stopFollowing = stop));
  trackStop(followAgentApp(), (stop) => (stopFollowingApp = stop));
  trackStop(followAgentBoards(), (stop) => (stopFollowingBoards = stop));
});
onBeforeUnmount(() => {
  unmounted = true;
  stopIsland?.();
  stopMenu?.();
  stopLinks?.();
  window.removeEventListener("keydown", onKey);
  window.removeEventListener("keyup", onKeyUp);
  window.removeEventListener("blur", hideHints);
  window.removeEventListener("focus", scanOnReturn);
  stopIdentityActions?.();
  fullscreenTimers.forEach(clearTimeout);
  stopFullscreen?.();
  stopFollowing?.();
  stopFollowingApp?.();
  stopFollowingBoards?.();
  stopFullscreen = stopFollowing = stopFollowingApp = stopFollowingBoards = null;
});
</script>

<template>
  <div
    v-if="opened && viewed"
    class="shell"
    :class="{ mac: opened.platform === 'macos', 'no-sidebar': !sidebarShown() || compactSidebar, fullscreen }"
  >
    <Transition name="drawer" @before-leave="el => el.setAttribute('inert', '')">
      <Sidebar v-if="sidebarShown() && !reviewing && sidebar" v-model:routines-open="routinesOpen" :class="{ floating: compactSidebar }" :snap="sidebar" :inert="ui.settingsOpen || !!ui.identityEditorId" />
    </Transition>
    <RoutinesDialog :open="routinesOpen" :root="opened.workspace.root" :live="opened.connection.state === 'live'" @close="routinesOpen = false" />
    <!-- Settings opens as a sheet over the conversation, which stays in view (and keeps its
         scroll and draft) but takes no input until the sheet closes. -->
    <main class="main" :inert="sheetSettled && (ui.settingsOpen || !!ui.identityEditorId)" :class="{ 'has-backdrop': showBackdrop, conversing: showBackdrop && !empty, 'paper-art': showBackdrop && !showCafe && !!preset?.reactive, photo: showBackdrop && !showCafe && background.id === 'custom', orb: !composerShown, 'dock-float': dockFloats }" :style="dockFloats && dockHeight ? { '--dock-h': `${dockHeight}px` } : undefined" @pointerdown="dismissDrawer" @focusin="dismissDrawerOnFocus">
      <Backdrop v-if="showBackdrop" :dimmed="!empty" :snap="viewed">
        <CafeArtwork v-if="showCafe" :animated="appearance.companionCafe === 'animated' && !onBattery" />
      </Backdrop>
      <TopBar :snap="viewed" :reading="readingHistory" />
      <UpdateBanner />
      <CompanionTabs
        v-if="!showingType && viewed.collabSessionId && viewed.sessionId === viewed.collabSessionId && viewed.collabMind"
        :key="JSON.stringify([viewed.workspace.root, viewed.sessionId])"
        ref="companionTabs"
        :snap="viewed"
        :mind="viewed.collabMind"
      />
      <div v-if="disconnect" class="disconnect" role="alert">
        <Icon name="shield" :size="15" />
        <span class="disconnect-text">
          <strong>{{ disconnect.text }}</strong>
          <span v-if="reconnectIn !== null" class="disconnect-detail" role="status">Reconnecting in {{ reconnectIn }} s…</span>
          <span v-else-if="reconnectRefused" class="disconnect-detail" :title="reconnectRefused">Not reconnected automatically: {{ reconnectRefused }}</span>
          <span v-if="disconnect.hint" class="disconnect-hint">{{ disconnect.hint }}</span>
          <span v-if="disconnect.detail" class="disconnect-detail" :title="disconnect.detail">{{ disconnect.detail }}</span>
          <span v-if="updates.engineProgress" class="disconnect-detail" role="status">{{ updates.engineProgress }}</span>
        </span>
        <button
          v-if="needsEngineInstall(disconnect.problem)"
          class="btn btn-primary"
          :disabled="!!updates.engineBusy || updates.appPhase !== 'idle'"
          @click="installEngine()"
        >{{ updates.engineBusy ? "Installing…" : "Install Dial engine" }}</button>
        <button
          v-else-if="disconnect.problem === 'incompatible'"
          class="btn btn-primary"
          :disabled="!!updates.engineBusy || updates.appPhase !== 'idle'"
          @click="updateEngine()"
        >{{ updates.engineBusy ? "Updating…" : "Update Dial engine" }}</button>
        <button v-if="disconnect.detail" class="btn btn-secondary" @click="copyText(disconnect.detail, 'Error copied')">Copy error</button>
        <button v-if="reconnectIn !== null" class="btn btn-secondary" @click="stopCountdown">Cancel</button>
        <button class="btn btn-secondary" @click="reconnectNow"><Icon name="refresh" :size="13" /> {{ reconnectIn !== null ? "Reconnect now" : "Reconnect" }}</button>
      </div>
      <!-- Kept mounted behind an open type, so the transcript keeps its scroll. Timeline has several
           root nodes, so it is hidden through this wrapper. -->
      <div v-show="!showingType" class="transcript" :class="{ fresh, switching, 'reading-focus': layoutName(ui) === 'Focus' }" @animationend.self="switching = false">
        <Timeline :snap="viewed" @reading="readingHistory = $event" />
      </div>
      <TypeView v-if="showingType && ui.typeOpen" :id="ui.typeOpen" :key="ui.typeOpen" :snap="viewed" />
      <Composer v-if="composerShown" ref="composerRef" :snap="viewed" />
      <div v-else class="type-compose">
        <button
          class="compose-orb"
          :class="{ working: viewed.turnRunning }"
          :title="viewed.turnRunning ? 'Dial is working on it' : 'Ask Dial to change this'"
          :aria-label="viewed.turnRunning ? 'Dial is working on it' : 'Ask Dial to change this'"
          @click="openTypeComposer"
        >
          <Icon name="arrowUp" :size="19" />
        </button>
      </div>
      <!-- After the v-if/v-else pair above, which must stay adjacent. -->
      <EmptyStarters v-if="fresh && viewed" :snap="viewed" />
    </main>
    <Transition name="sheet" appear @after-enter="sheetSettled = true">
      <div v-if="ui.settingsOpen" class="sheet-wrap" @pointerdown.self="ui.settingsOpen = false; ui.settingsTab = ''">
        <div class="sheet" role="dialog" aria-modal="true" aria-label="Settings">
          <Settings :snap="opened" @open-companion-memory="openCompanionMemory" />
        </div>
      </div>
    </Transition>
    <Transition name="sheet" appear @after-enter="sheetSettled = true">
      <div v-if="ui.identityEditorId" class="sheet-wrap" @pointerdown.self="closeIdentityEditor()">
        <div class="sheet identity-sheet" role="dialog" aria-modal="true" aria-label="Edit Identity">
          <IdentityEditor :id="ui.identityEditorId" />
        </div>
      </div>
    </Transition>
    <Transition name="slide">
      <Inspector v-show="inspectorShown()" :open="ui.inspectorOpen" :snap="opened" />
    </Transition>
  </div>
  <!-- No project yet: the app's own settings (appearance, notifications, updates). -->
  <div v-else-if="snap && ui.settingsOpen" class="shell welcome-settings" :class="{ mac: snap.platform === 'macos', fullscreen }">
    <Settings :snap="snap" />
  </div>
  <Welcome v-else-if="snap" />
  <div v-else-if="startupError" class="boot">
    <section class="boot-error" aria-labelledby="boot-title">
      <Logo :size="36" />
      <h2 id="boot-title">Couldn’t connect to Dial</h2>
      <p>Reconnect to load the current chat. No prompt will be resent.</p>
      <pre>{{ startupError }}</pre>
      <button class="btn btn-primary" :disabled="connecting" @click="connect">{{ connecting ? 'Reconnecting…' : 'Reconnect' }}</button>
      <button class="btn btn-secondary" @click="copyText(startupError, 'Error copied')">Copy error</button>
    </section>
  </div>
  <div v-else class="boot" data-tauri-drag-region>
    <Logo :size="40" />
  </div>
  <TypePreview v-if="snap && typePreview" :key="typePreview.key" :request="typePreview" :platform="snap.platform" />
  <Toasts />
  <ConfirmationDialog />
  <FeedbackDialog />
  <div class="sr-only" role="status" aria-live="polite" aria-atomic="true">{{ announcement }}</div>
  <ContextMenu />
  <template v-if="opened">
    <Palette :snap="opened" />
    <Shortcuts />
    <ImageViewer />
  </template>
</template>

<style scoped>
.shell {
  position: relative;
  display: flex;
  height: 100%;
  /* A panel sliding in from the edge must not become somewhere the window can scroll to. */
  overflow: clip;
}
/* Settings sheet: a large card over the window, with the conversation dimmed behind it. */
.sheet-wrap {
  position: absolute;
  inset: 0;
  z-index: var(--z-sheet);
  display: grid;
  place-items: center;
  padding: 28px;
  background: var(--scrim);
}
.sheet {
  display: flex;
  width: min(1120px, 100%);
  height: min(820px, 100%);
  border-radius: var(--radius-xl);
  overflow: hidden;
  background: var(--bg);
  border: 1px solid var(--border-strong);
  box-shadow: var(--shadow-pop);
}
.sheet-enter-active,
.sheet-leave-active {
  transition: opacity var(--dur-base) var(--ease);
}
.sheet-enter-active .sheet,
.sheet-leave-active .sheet {
  transition: transform var(--dur-base) var(--ease);
}
.sheet-leave-active, .sheet-leave-active .sheet {
  transition-duration: var(--dur-fast);
}
.sheet-enter-from,
.sheet-leave-to {
  opacity: 0;
}
.sheet-enter-from .sheet,
.sheet-leave-to .sheet {
  transform: translateY(8px) scale(0.99);
}
/* Settings from the welcome screen: no sidebar, so the macOS window buttons sit over its title. */
.welcome-settings.mac:not(.fullscreen) :deep(.settings .head) {
  padding-left: 84px;
}
.main {
  position: relative;
  /* The backdrop sits under the content but above this pane's own colour. */
  isolation: isolate;
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg);
}
.transcript {
  position: relative;
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
/* The composer floats over the transcript (see `dockFloats`). Only the composer itself takes
   pointer input, so the transcript to either side still scrolls and selects. */
.main.dock-float > .dock {
  position: absolute;
  inset: auto 0 0;
  z-index: 5;
  pointer-events: none;
}
.main.dock-float > .dock > :deep(*) { pointer-events: auto; }
.main.dock-float .transcript :deep(.scroller) {
  padding-bottom: var(--dock-h, 132px);
  scroll-padding-bottom: calc(var(--dock-h, 132px) + 12px);
  /* Text runs behind the floating composer, then fades out before the gap below it. */
  --dock-mask: linear-gradient(to bottom, transparent 0, #000 24px, #000 calc(100% - 48px), transparent calc(100% - 20px));
  -webkit-mask-image: var(--dock-mask);
  mask-image: var(--dock-mask);
}
/* The jump buttons float too: a focused control scrolls clear of them, not underneath. */
.main.dock-float .transcript :deep(.scroller.jumping) { margin-bottom: 0; scroll-padding-bottom: calc(var(--dock-h, 132px) + 48px); }
.main.dock-float .transcript :deep(.jump) { bottom: calc(var(--dock-h, 132px) + 8px); z-index: 6; }
.transcript.switching {
  animation: switch-chat var(--dur-base) var(--ease);
}
@keyframes switch-chat {
  from { opacity: 0.55; }
}
/* Give the title and setup card their natural height before sharing space with the
   starters. If they still don't fit, scroll them rather than push Send off screen. */
.transcript.fresh {
  flex-basis: auto;
  overflow: auto;
}
.disconnect {
  flex: none;
  display: flex;
  flex-wrap: wrap;
  max-height: 35vh;
  overflow: auto;
  align-items: center;
  gap: var(--space-sm);
  margin: var(--space-sm) var(--space-xl) 0;
  padding: var(--space-sm) var(--space-sm-md) var(--space-sm) var(--space-md);
  border-radius: var(--radius-lg);
  background: color-mix(in srgb, var(--warning) 7%, transparent);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--warning) 26%, transparent);
  color: var(--text);
  font-size: var(--text-sm);
}
.disconnect > svg { flex: none; color: var(--warning); }
.disconnect-text { flex: 1 1 240px; min-width: 0; display: flex; flex-direction: column; gap: var(--space-xxs); overflow-wrap: anywhere; }
@media (max-width: 799px) {
  .disconnect { margin-inline: var(--space-sm); }
  .disconnect-text { flex-basis: calc(100% - 32px); }
}
/* In a short window the banner shares little height with the transcript: run its lines together
   and slim the buttons, keeping every line and action. */
@media (max-height: 520px) {
  .disconnect { padding-block: var(--space-xs); row-gap: var(--space-xs); }
  .disconnect-text { flex-direction: row; flex-wrap: wrap; column-gap: var(--space-sm); }
  .disconnect-detail { max-width: 100%; }
  .disconnect .btn { padding-block: var(--space-xxs); }
}
.disconnect-text strong { font-weight: 600; }
.disconnect-detail {
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  user-select: text;
  -webkit-user-select: text;
}
.disconnect-hint { color: var(--text); }
.disconnect .btn { flex: none; }
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
/* Room under the type for the round composer button. */
.main.orb :deep(.type-view) {
  padding-bottom: 80px;
}
/* Over a type: the composer as one round button, floating at the bottom centre. */
.type-compose {
  position: absolute;
  left: 50%;
  bottom: 22px;
  z-index: 6;
  transform: translateX(-50%);
}
.compose-orb {
  position: relative;
  display: grid;
  place-items: center;
  width: 46px;
  height: 46px;
  border-radius: 50%;
  background: var(--accent);
  color: var(--on-accent);
  box-shadow: 0 6px 22px rgb(0 0 0 / 0.28), 0 0 0 1px rgb(255 255 255 / 0.08) inset;
  transition: transform var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease);
}
.compose-orb:hover {
  background: var(--accent-hover);
  transform: translateY(-1px) scale(1.04);
}
.compose-orb:active {
  transform: scale(0.94);
}
/* Dial is working on the type: a ring runs round the button. */
.compose-orb.working::after {
  content: "";
  position: absolute;
  inset: -5px;
  border-radius: 50%;
  border: 2px solid transparent;
  border-top-color: var(--accent);
  animation: orb-spin 0.9s linear infinite;
}
@keyframes orb-spin {
  to {
    transform: rotate(360deg);
  }
}
.boot {
  height: 100%;
  display: grid;
  place-items: center;
}
.boot-error { max-width: min(38rem, 90vw); padding: var(--space-xl); }
.boot-error pre { max-height: 30vh; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; }
.boot-error button + button { margin-left: var(--space-sm); }
.boot > :only-child:not(.boot-error) {
  animation: pulse 1.6s ease-in-out infinite;
}
/* A docked rail gives its space back to the conversation as it closes. Keep
   the transition off the resting panels so resize drags follow the pointer. */
.shell > .slide-enter-active, .shell > .slide-leave-active,
.shell > .drawer-enter-active, .shell > .drawer-leave-active {
  transition: margin-left var(--dur-move) var(--move), margin-right var(--dur-move) var(--move),
    opacity var(--dur-slow) var(--ease);
}
.slide-enter-from, .slide-leave-to {
  margin-right: calc(-1 * var(--inspector-width));
  opacity: 0;
}
.drawer-enter-from, .drawer-leave-to {
  margin-left: calc(-1 * var(--sidebar-width));
  opacity: 0;
}
/* Below SIDEBAR_DOCK_MIN, release the column even before the resize handler runs.
   An explicitly opened floating drawer still has its normal transition. */
@media (width < 748px) {
  .shell > .sidebar:not(.floating) { display: none; }
}
.shell > .sidebar.floating {
  position: absolute;
  inset: 0 auto 0 0;
  z-index: var(--z-popover);
  box-shadow: 8px 0 24px rgb(0 0 0 / 14%);
  transition-property: transform, opacity;
}
.floating.drawer-enter-from, .floating.drawer-leave-to {
  margin-left: 0;
  transform: translateX(-100%);
}
/* Below the docking breakpoint (styles.css) the inspector floats and may
   be a different width from the saved preference. Slide by its own width. */
@media (max-width: 799px) {
  .shell > .slide-enter-active, .shell > .slide-leave-active {
    transition: transform var(--dur-slow) var(--ease), opacity var(--dur-base) var(--ease);
  }
  .slide-enter-from, .slide-leave-to {
    margin-right: 0;
    transform: translateX(100%);
  }
}
.shell > .slide-leave-active, .shell > .drawer-leave-active {
  pointer-events: none;
}
</style>
