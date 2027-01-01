<script setup lang="ts">
// The App panel: the project's guest (Dial's own bundled runner, or a private QEMU/macOS guest) or a
// VirtualBox/VMware machine the user picks (VM mode). The screen is live, like a remote desktop viewer: frames
// arrive as raw bytes and are drawn on a canvas, newest first; moves, drags, the wheel and held keys stream to the
// guest. A blur, a panel switch or Resume lets go of anything held. Stop ends a private run; Disconnect releases
// Dial from a VM and leaves it on.
// Resume hands control back to the agent. Hiding the panel never stops or disconnects the run.
//
// The backend decides what each target can do (`unsupported`, `missing_runtime`, `failed`) and reports a run
// open under another target as `openGuestTarget`; this pane follows those fields and never parses message text.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, useId, watch } from "vue";
import { vmPrefs } from "../../panelPreferences";
import { ask } from "../../confirmation";
import {
  APP_GUEST_TARGETS,
  GUEST_KEY_COMBOS,
  MAX_TYPED_TEXT,
  comboInputs,
  textInputs,
  appHostApi,
  appRevealRequest,
  appRunnerApi,
  appRunnerMessage,
  fetchPreferredTarget,
  isGuestTarget,
  importProgressText,
  missingOf,
  runTargetLabel,
  type AppController,
  type AppFrame,
  type AppGuestTarget,
  type AppImportProgress,
  type AppRunInfo,
  type AppRunTarget,
  type AppRunnerEvent,
  type AppRunnerState,
  type AppVmMachine,
  type AppVmSshLink,
  type AppVmReadiness,
} from "../../appRunner";
import { openMenu, type MenuItem } from "../../ui";
import { useGuestFrames } from "../../guestFrames";
import { useGuestInput } from "../../guestInput";
import { useHostSetup } from "../../hostSetup";
import Icon from "../Icon.vue";
import GuestMissing from "./GuestMissing.vue";
import GuestStart from "./GuestStart.vue";
import HostSetup from "./HostSetup.vue";
import VmPicker from "./VmPicker.vue";
import VmSshLink from "./VmSshLink.vue";

const props = defineProps<{ root: string; active: boolean }>();

const state = shallowRef<AppRunnerState | null>(null);
const run = shallowRef<AppRunInfo | null>(null);
const frame = shallowRef<AppFrame | null>(null);
const controller = ref<AppController | null>(null);
const error = ref<string | null>(null);
const starting = ref(false);
/** Off by default: a snapshot of committed HEAD may include secrets. */
const shareProject = ref(false);
/**
 * What the pane asks about: a private guest the selector picks, or `vm` (VM mode). Null until the user or the
 * backend's preference picks one. Never defaulted silently.
 */
const target = ref<AppRunTarget | null>(null);
const mode = computed<"app" | "vm">(() => (target.value === "vm" ? "vm" : "app"));
/** The last private guest picked; leaving VM mode returns to it. */
const lastGuest = ref<AppGuestTarget | null>(null);
/** The backend's preferred private guest, once it has answered. */
const preferred = ref<AppGuestTarget | null>(null);
const screen = ref<HTMLElement | null>(null);
const canvas = ref<HTMLCanvasElement | null>(null);

// VM mode. The list and the selection belong to one scope; the allowance is the backend's (`state.approvedVmId`).
const vms = shallowRef<AppVmMachine[]>([]);
const vmNotices = ref<string[]>([]);
const vmReadiness = ref<AppVmReadiness[]>([]);
const vmLoading = ref(false);
const vmError = ref<string | null>(null);
/** True once the current scope's list answered; the allowance is only reconciled against a real list. */
const vmLoaded = ref(false);
/** The machine the user picked (exact id). Never chosen for the user. */
const vmSelected = ref<string | null>(null);
/** An allowance change is in flight; the picker is locked so consents cannot race. */
const grantBusy = ref(false);
/** Bumped after an allowance answer so the picker's native inputs re-read the true selection and allowance. */
const syncKey = ref(0);
/** Each listed VM's SSH host, and the SSH config aliases offered when linking one. */
const sshLinks = shallowRef<Record<string, AppVmSshLink>>({});
const sshHosts = shallowRef<string[]>([]);
const sshBusy = ref(false);
/** The user pressed Cancel on the running SSH setup; its resulting error is not shown. */
let sshCancelled = false;
/** Bytes copied of the disk import in flight, from `app_runner_import` events; null when none is running. */
const importProgress = ref<AppImportProgress | null>(null);
/** A guest disk removal (with its native confirmation) is in flight. */
const removing = ref(false);

/** Bumped when the workspace or target changes or the pane unmounts; late answers from an older scope are dropped. */
let scope = 0;
// A status event or a newer state request supersedes an older in-flight state reply.
let revision = 0;
let vmRound = 0;
/** Set once the user or an agent reveal picks a target; the backend's preferred default then never overrides it. */
const chosen = ref(false);
/** Where the backend's preferred guest answer stands: pending, applied (ready), or unknown (needs a choice). */
const preference = ref<"pending" | "ready" | "unknown">("pending");
const preferenceDetail = ref("");
const running = computed(() => run.value?.status === "running");
const live = computed(() => run.value?.status === "starting" || run.value?.status === "running");
/** The guest's screen, pulled and drawn as frames are announced. */
const { want, forgetPicture, frameError } = useGuestFrames({
  active: () => props.active, root: () => props.root, scope: () => scope, run, live, frame, canvas,
  onFailure: () => { releaseAll(); if (fullscreen.value) leaveFullscreen(); },
});
/** Live pointer, wheel and key input to the guest's screen. */
const { send, releaseAll, forgetInput, onPointerDown, onPointerMove, onPointerUp, onWheel, onKeyDown, onKeyUp } = useGuestInput({
  active: () => props.active,
  root: () => props.root,
  scope: () => scope,
  run,
  frame,
  running,
  canvas,
  screen,
  error,
  takeEscape: () => {
    if (!fullscreen.value || nativeFullscreen) return false;
    leaveFullscreen();
    return true;
  },
});
const vmRun = computed(() => run.value?.guestTarget === "vm");
const missing = computed(() => state.value?.status === "missing_runtime");
const need = computed(() => (state.value ? missingOf(state.value) : null));
const unsupported = computed(() => state.value?.status === "unsupported");
/** Another target holds this workspace's one run. Show it, or stop it there, before starting here. */
const openOther = computed<AppRunTarget | null>(() => {
  const other = state.value?.openGuestTarget;
  return other && other !== target.value ? other : null;
});
/** The VM the agent may launch once, as the backend reports it. */
const approvedVm = computed(() => state.value?.approvedVmId ?? null);
const vmLocked = computed(() => starting.value || grantBusy.value);
const canStartVm = computed(() => {
  const id = vmSelected.value;
  return (
    !!id &&
    vms.value.some((machine) => machine.id === id) &&
    !vmLoading.value &&
    !starting.value &&
    !live.value &&
    !grantBusy.value &&
    !openOther.value
  );
});
/** The VM the SSH link editor is for: the connected VM, else the one the user picked. */
const sshVm = computed<AppVmMachine | null>(() => {
  const id = (vmRun.value && run.value?.vmId) || vmSelected.value;
  return (id && vms.value.find((machine) => machine.id === id)) || null;
});

/** The host's built-in hypervisor and its install steps. */
const { host, hostLoading, hostError, hostBusy, hostProgress, hostLog, hostCancelling, loadHost, installStep, cancelHostInstall, importHostDisk, checkHost, recordHostProgress } = useHostSetup({
  locked: () => starting.value || !!openOther.value,
  refresh,
  importDisk,
});
/** The setup card shows for the guest this host runs, until a run is open. */
const showHost = computed(() => mode.value === "app" && !live.value && !!host.value && target.value === host.value.guest);

/** Private runs end with Stop; a VM is only disconnected, so the label says what actually happens. */
const stopLabel = computed(() => (vmRun.value ? "Disconnect" : "Stop"));
const stopTitle = computed(() => (vmRun.value ? "Release Dial from the VM. The VM stays on." : "Stop the guest"));
const label = computed(() => {
  switch (run.value?.status) {
    case "starting":
      return "Starting";
    case "running":
      return "Running";
    case "stopped":
      return "Stopped";
    case "failed":
      return "Failed";
    default:
      return "Not running";
  }
});

function onEvent(event: AppRunnerEvent) {
  const current = run.value;
  if (event.workspaceRoot !== props.root) return;
  if (!current || event.runId !== current.runId) {
    // The agent can launch while this pane is already mounted. Ask the backend which run is
    // current, for the selected target and for any other target that holds the run, rather than
    // binding input to an id from a delayed event.
    if (event.kind === "status" && (event.status === "starting" || event.status === "running")) void refresh();
    return;
  }
  if (event.kind === "frame") {
    if (live.value) want(event.seq);
    return;
  }
  revision++;
  run.value = { ...current, status: event.status };
  controller.value = event.controller;
  if (event.status === "running" && !frame.value) want(1);
  if (event.status !== "running") {
    frame.value = null;
    forgetInput();
  }
  if (event.message && (event.status === "failed" || event.status === "stopped")) error.value = event.message;
}

async function refresh() {
  const mine = scope;
  const root = props.root;
  const guest = target.value;
  if (!guest) return;
  const requested = ++revision;
  try {
    const next = await appRunnerApi.state(root, guest);
    if (mine !== scope || requested !== revision) return;
    state.value = next;
    if (!next.run || next.run.runId !== run.value?.runId) frame.value = null;
    run.value = next.run && next.run.workspaceRoot === root ? next.run : null;
    controller.value = run.value?.controller ?? null;
    // A VM run shows the machine it is connected to, so the picker never offers a different one.
    if (guest === "vm" && run.value?.vmId) vmSelected.value = run.value.vmId;
    if (run.value && (run.value.status === "running" || run.value.status === "starting")) want(1);
    error.value = next.status === "failed" && next.message ? next.message : null;
    reconcileVm();
  } catch (e) {
    if (mine !== scope || requested !== revision) return;
    state.value = null;
    error.value = appRunnerMessage(e);
  }
}

/** Discover the registered VMs. Runs on entering VM mode and on Refresh; never starts or grants anything. */
async function discoverVms() {
  const mine = scope;
  const root = props.root;
  const round = ++vmRound;
  vmLoading.value = true;
  vmError.value = null;
  try {
    const list = await appRunnerApi.vms(root);
    if (mine !== scope || round !== vmRound) return;
    vms.value = list.machines;
    vmNotices.value = list.notices;
    vmReadiness.value = list.readiness;
    sshLinks.value = list.sshLinks;
    sshHosts.value = list.sshHosts;
    vmLoaded.value = true;
    reconcileVm();
  } catch (e) {
    if (mine !== scope || round !== vmRound) return;
    vms.value = [];
    vmNotices.value = [];
    vmReadiness.value = [];
    sshLinks.value = {};
    sshHosts.value = [];
    vmLoaded.value = false;
    vmError.value = appRunnerMessage(e);
  } finally {
    if (mine === scope && round === vmRound) vmLoading.value = false;
  }
}

/**
 * Keep the VM selection and the agent's allowance on machines the list still shows. A machine that vanished
 * loses its selection, and an allowance for it is revoked, so a stale consent cannot reach a different VM.
 * Does nothing until a real list has answered.
 */
function reconcileVm() {
  if (mode.value !== "vm" || !vmLoaded.value || live.value || grantBusy.value) return;
  const listed = (id: string | null | undefined) => !!id && vms.value.some((machine) => machine.id === id);
  if (vmSelected.value && !listed(vmSelected.value)) vmSelected.value = null;
  const granted = state.value?.approvedVmId;
  if (granted && !listed(granted)) void setGrant(null);
}

/** Every allowance change runs after the one before it, so a switch can wait for a change still in flight. */
let grantTask: Promise<unknown> = Promise.resolve();
let grantsInFlight = 0;

/**
 * Set or clear the agent's one-time allowance for this workspace, then re-read the backend's state. Resolves true
 * only when the backend accepted the change and the re-read agrees. A change queued for an old scope is never sent.
 */
function setGrant(vmId: string | null): Promise<boolean> {
  const mine = scope;
  const root = props.root;
  grantsInFlight++;
  grantBusy.value = true;
  const task = grantTask.then(async (): Promise<boolean> => {
    if (mine !== scope) return false;
    let failure: string | null = null;
    try {
      await appRunnerApi.vmGrant(root, vmId);
    } catch (e) {
      failure = appRunnerMessage(e);
    }
    if (mine !== scope) return false;
    // Re-read whether or not the change landed, so the UI shows what the backend holds.
    await refresh();
    if (mine !== scope) return false;
    if (failure) {
      error.value = failure;
      return false;
    }
    return !!state.value && (vmId === null ? !state.value.approvedVmId : state.value.approvedVmId === vmId);
  });
  grantTask = task.catch(() => false).finally(() => {
    grantsInFlight--;
    grantBusy.value = grantsInFlight > 0;
  });
  return task;
}

/**
 * Clear any allowance before the VM view it belongs to is left. Waits for a change in flight first, then reads the
 * backend's state, so a grant that landed during the switch is revoked and never left behind.
 * Resolves false when it could not be cleared; the caller then stays where it is.
 */
async function clearAllowance(): Promise<boolean> {
  const mine = scope;
  await grantTask;
  if (mine !== scope) return false;
  if (state.value && !state.value.approvedVmId) return true;
  return setGrant(null);
}

/** Forget everything tied to the old scope: the run's screen, pending press, sharing, VM choice and any in-flight reply. */
function newScope() {
  scope++;
  revision++;
  state.value = null;
  starting.value = false;
  shareProject.value = false;
  run.value = null;
  frame.value = null;
  controller.value = null;
  error.value = null;
  forgetInput();
  vms.value = [];
  vmNotices.value = [];
  sshLinks.value = {};
  sshHosts.value = [];
  sshBusy.value = false;
  vmLoading.value = false;
  vmError.value = null;
  vmLoaded.value = false;
  vmSelected.value = null;
}

/** Ask for the state of the current target, and for the VM list when VM mode is shown. */
function refreshScope() {
  if (target.value === "vm") void discoverVms();
  void refresh();
}

/** Workspace changed: a new scope. The run itself is left alone. */
watch(
  () => props.root,
  () => {
    newScope();
    refreshScope();
  },
);

/**
 * The target changed (selector, mode or an agent reveal): a new scope. The new target's state is asked for,
 * which reattaches any run the backend reports for it, or names the other target that holds the run.
 */
watch(target, (next) => {
  if (next && next !== "vm") lastGuest.value = next;
  newScope();
  refreshScope();
});

/** The agent started a guest: select the target it booted, so its run is the one shown. */
async function consumeReveal() {
  const request = appRevealRequest.value;
  if (!request || request.workspaceRoot !== props.root) return;
  appRevealRequest.value = null;
  const mine = scope;
  if (mode.value === "vm" && request.guestTarget !== "vm" && !(await clearAllowance())) return;
  if (scope !== mine) return;
  markChosen();
  if (request.guestTarget !== target.value) target.value = request.guestTarget;
}

/** The user picked a target (or accepted the open one): the backend's preferred default never overrides it. */
function markChosen() {
  chosen.value = true;
}
function chooseTarget(next: AppRunTarget) {
  markChosen();
  target.value = next;
}
function onPick(e: Event) {
  const value = (e.target as HTMLSelectElement).value;
  if (isGuestTarget(value)) chooseTarget(value);
}
/** Bumped by each mode switch; a switch that is overtaken by a newer one does nothing. */
let modeRound = 0;

/**
 * Switch between the private guests and the VM list. Leaving VM mode first clears the allowance (waiting for any
 * change in flight). If that cannot be confirmed, the switch does not happen.
 */
async function setMode(next: "app" | "vm") {
  if (next === mode.value) return;
  const round = ++modeRound;
  if (mode.value === "vm") {
    const cleared = await clearAllowance();
    if (!cleared || round !== modeRound) return;
  }
  if (next === "vm") {
    chooseTarget("vm");
    return;
  }
  const guest = lastGuest.value ?? preferred.value;
  if (guest) chooseTarget(guest);
  else {
    markChosen();
    target.value = null;
  }
}

/** Arrow keys move the App/VM choice like any radio group, then focus follows the choice that took effect. */
const modeGroup = ref<HTMLElement | null>(null);
async function onModeKey(e: KeyboardEvent) {
  if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(e.key)) return;
  e.preventDefault();
  await setMode(mode.value === "app" ? "vm" : "app");
  await nextTick();
  modeGroup.value?.querySelector<HTMLElement>('[aria-checked="true"]')?.focus();
}
const accessHintId = `app-access-${useId()}`;

/**
 * A machine the user picked. Changing it first revokes an allowance for the previous one. The selection moves to the
 * new machine only once that revoke is confirmed; otherwise the previous machine stays selected.
 */
async function pickVm(id: string) {
  if (vmLocked.value || vmSelected.value === id) return;
  if (!vms.value.some((machine) => machine.id === id)) return;
  const mine = scope;
  const granted = approvedVm.value;
  error.value = null;
  if (granted && granted !== id) {
    const cleared = await setGrant(null);
    if (mine !== scope) return;
    syncKey.value++;
    if (!cleared) return;
  }
  if (mine === scope) vmSelected.value = id;
}

/** The allowance checkbox: only for the machine that is selected and listed. */
async function grantVm(allow: boolean) {
  if (grantBusy.value) return;
  const id = vmSelected.value;
  if (!id || !vms.value.some((machine) => machine.id === id)) return;
  const mine = scope;
  await setGrant(allow ? id : null);
  if (mine === scope) syncKey.value++;
}

/** Save or clear the SSH host for the VM the editor shows, then re-read the list and the agent-facing state. */
async function linkSsh(host: string | null) {
  const vm = sshVm.value;
  if (!vm || sshBusy.value) return;
  const mine = scope;
  const root = props.root;
  sshBusy.value = true;
  error.value = null;
  try {
    await appRunnerApi.vmSshLink(root, vm.id, host);
  } catch (e) {
    if (mine === scope) error.value = appRunnerMessage(e);
  } finally {
    if (mine === scope) {
      await discoverVms();
      await refresh();
    }
    sshBusy.value = false;
  }
}

/** One-press SSH setup on the connected VM; the backend types the command in the guest and waits for SSH. */
async function setupSsh(user: string, openTerminal: boolean) {
  const runId = run.value?.runId;
  if (!runId || sshBusy.value) return;
  const mine = scope;
  const root = props.root;
  sshBusy.value = true;
  sshCancelled = false;
  error.value = null;
  try {
    await appRunnerApi.vmSshSetup(root, runId, user, openTerminal);
  } catch (e) {
    if (mine === scope && !sshCancelled) error.value = appRunnerMessage(e);
  } finally {
    sshCancelled = false;
    if (mine === scope) {
      await discoverVms();
      await refresh();
    }
    sshBusy.value = false;
  }
}

/** Stop waiting on the running SSH setup; the backend notices within a few seconds and the setup call returns. */
async function cancelSshSetup() {
  const runId = run.value?.runId;
  if (!runId || !sshBusy.value) return;
  sshCancelled = true;
  try {
    await appRunnerApi.vmSshSetupCancel(runId);
  } catch (e) {
    sshCancelled = false;
    error.value = appRunnerMessage(e);
  }
}
watch(appRevealRequest, consumeReveal);

// Leaving the panel lets go of anything held. It never clears the agent's one-time allowance or disconnects a VM.
watch(
  () => props.active,
  (active) => {
    if (!active) releaseAll();
  },
);

function onWindowBlur() {
  releaseAll();
}

/**
 * Boot the guest for `guest`, or connect to the VM `vmId`. Only one run per workspace; a VM never shares the
 * project snapshot.
 */
// ----- Guest screen controls: paste text, key combinations, fullscreen -----

/** Type `text` into the guest as key presses (US layout), through the same queue as the live keyboard. */
function typeIntoGuest(text: string) {
  if (!text) return;
  releaseAll();
  const { inputs, typed, skipped } = textInputs(text);
  for (const input of inputs) send(input);
  const clipped = Array.from(text).length > MAX_TYPED_TEXT;
  if (skipped || clipped) {
    error.value = `Typed ${typed} character${typed === 1 ? "" : "s"}.${skipped ? ` ${skipped} had no key on a US keyboard (emoji, accents) and were skipped.` : ""}${clipped ? ` Only the first ${MAX_TYPED_TEXT} characters are typed at once.` : ""}`;
  }
  screen.value?.focus();
}

async function pasteClipboard() {
  try {
    const text = await navigator.clipboard.readText();
    if (text) typeIntoGuest(text);
    else error.value = "The clipboard has no text. Use “Type text…” instead.";
  } catch {
    error.value = "Dial could not read the clipboard here. Use “Type text…” and paste into its box.";
  }
}

function pasteMenu(event: MouseEvent) {
  const items: MenuItem[] = [
    { label: "Paste clipboard text", icon: "copy", run: () => void pasteClipboard() },
    {
      label: "Type text…",
      icon: "keyboard",
      prompt: {
        label: "Text to type into the guest (US keyboard layout)",
        placeholder: "Text to type",
        maxLength: MAX_TYPED_TEXT,
        confirm: "Type",
        submit: (value: string) => typeIntoGuest(value),
      },
    },
  ];
  openMenu(event, items, event.currentTarget as HTMLElement);
}

function keysMenu(event: MouseEvent) {
  const items: MenuItem[] = GUEST_KEY_COMBOS.map((combo) => ({
    label: combo.label,
    icon: "keyboard",
    run: () => {
      releaseAll();
      for (const input of comboInputs(combo.codes)) send(input);
      screen.value?.focus();
    },
  }));
  openMenu(event, items, event.currentTarget as HTMLElement, "Send to the guest");
}

/** The screen fills the display (Fullscreen API) or, where that is not available, the window. */
const fullscreen = ref(false);
let nativeFullscreen = false;

async function toggleFullscreen() {
  const el = screen.value;
  if (!el) return;
  if (fullscreen.value) {
    leaveFullscreen();
    return;
  }
  try {
    if (typeof el.requestFullscreen === "function") {
      await el.requestFullscreen();
      nativeFullscreen = true;
    }
  } catch {
    nativeFullscreen = false;
  }
  fullscreen.value = true;
  el.focus();
}

function leaveFullscreen() {
  if (nativeFullscreen && document.fullscreenElement) void document.exitFullscreen().catch(() => {});
  nativeFullscreen = false;
  fullscreen.value = false;
}

function onFullscreenChange() {
  if (nativeFullscreen && !document.fullscreenElement) {
    nativeFullscreen = false;
    fullscreen.value = false;
  }
}

watch(running, (now) => {
  if (!now && fullscreen.value) leaveFullscreen();
});

async function launch(guest: AppRunTarget, vmId?: string) {
  if (starting.value || live.value || openOther.value) return;
  const mine = scope;
  const root = props.root;
  starting.value = true;
  error.value = null;
  try {
    const share = guest === "vm" ? false : shareProject.value;
    const info = await appRunnerApi.start(root, share, guest, vmId);
    if (mine !== scope) return;
    run.value = info;
    controller.value = info.controller;
    state.value = null;
    // A fast handshake can emit running and the first frame before start's reply arrives.
    if (info.status === "starting") await refresh();
  } catch (e) {
    if (mine === scope) error.value = appRunnerMessage(e);
  } finally {
    if (mine === scope) starting.value = false;
  }
}

function start() {
  const guest = target.value;
  if (!guest || guest === "vm") return;
  void launch(guest);
}

/** Start or connect to the machine the user picked, exactly. Nothing starts without this click. */
function startVm() {
  const id = vmSelected.value;
  if (!id || !canStartVm.value) return;
  void launch("vm", id);
}

async function importDisk() {
  const guest = target.value;
  if (!guest || guest === "vm" || openOther.value) return;
  const mine = scope;
  starting.value = true;
  importProgress.value = null;
  error.value = null;
  try {
    if ((await appRunnerApi.importDisk(props.root, guest)) && mine === scope) await refresh();
  } catch (e) {
    if (mine === scope) error.value = appRunnerMessage(e);
  } finally {
    importProgress.value = null;
    if (mine === scope) starting.value = false;
  }
}

/** Stop the disk import in flight; the backend removes the partial disk and the import returns as cancelled. */
async function cancelImport() {
  try {
    await appRunnerApi.cancelImport();
  } catch (e) {
    error.value = appRunnerMessage(e);
  }
}

/** Delete the selected QEMU guest's imported disk; the backend asks for confirmation and may be cancelled. */
async function removeDisk() {
  const guest = target.value;
  if (!guest || guest === "vm" || guest === "macos" || live.value || removing.value) return;
  const mine = scope;
  removing.value = true;
  error.value = null;
  try {
    if ((await appRunnerApi.removeDisk(props.root, guest)) && mine === scope) await refresh();
  } catch (e) {
    if (mine === scope) error.value = appRunnerMessage(e);
  } finally {
    removing.value = false;
  }
  if (mine === scope) void loadHost();
}

async function stop() {
  const r = run.value;
  if (!r) return;
  forgetInput();
  try {
    await appRunnerApi.stop(r.runId, r.workspaceRoot);
    if (run.value?.runId === r.runId) run.value = { ...r, status: "stopped" };
  } catch (e) {
    if (run.value?.runId === r.runId) error.value = appRunnerMessage(e);
  }
}

/** Disconnect and ask the VM's own OS to shut down (ACPI power button / soft stop), after the user confirms. */
async function shutDownVm() {
  const r = run.value;
  if (!r || !vmRun.value) return;
  const confirmed = await ask(
    `Shut down ${r.title}? Dial disconnects and asks the guest OS to shut down, as if its power button was pressed. Unsaved work inside the VM may be lost.`,
    { title: "Shut down the VM?", kind: "warning", okLabel: "Shut down", cancelLabel: "Cancel" },
  );
  if (!confirmed || run.value?.runId !== r.runId) return;
  forgetInput();
  try {
    await appRunnerApi.vmShutdown(r.runId, r.workspaceRoot);
    if (run.value?.runId === r.runId) run.value = { ...r, status: "stopped" };
  } catch (e) {
    if (run.value?.runId === r.runId) error.value = appRunnerMessage(e);
  }
}

/** The Agent access switch. Only the user changes it; typing in the guest does not. */
const accessBusy = ref(false);
async function setAgentAccess(allowed: boolean) {
  const r = run.value;
  if (!r || accessBusy.value) return;
  if (allowed) releaseAll();
  accessBusy.value = true;
  try {
    const info = await appRunnerApi.setAgentAccess(r.runId, r.workspaceRoot, allowed);
    if (run.value?.runId === r.runId) {
      run.value = info;
      controller.value = info.controller;
    }
  } catch (e) {
    if (run.value?.runId === r.runId) error.value = appRunnerMessage(e);
  } finally {
    accessBusy.value = false;
  }
}

let disposed = false;
let stopListening: (() => void) | null = null;
let stopHostListening: (() => void) | null = null;
let stopImportListening: (() => void) | null = null;
/** Each attempt to resolve the preference gets a round; only the newest attempt may apply its answer. */
let prefRound = 0;

/**
 * Ask the backend for this machine's preferred guest and apply it, unless the user or an agent reveal has
 * already chosen. An unknown answer selects nothing: the pane waits for an explicit choice or a retry.
 */
async function resolvePreference(): Promise<void> {
  const round = ++prefRound;
  preference.value = "pending";
  const answer = await fetchPreferredTarget();
  if (disposed || round !== prefRound) return;
  if (!answer.ok) {
    preference.value = "unknown";
    preferenceDetail.value = answer.detail;
    return;
  }
  preference.value = "ready";
  preferenceDetail.value = "";
  preferred.value = answer.target;
  // A chosen target is already in place and its refresh was requested when it was chosen.
  if (chosen.value) {
    refreshScope();
    return;
  }
  target.value = answer.target; // the target watch refreshes
}

function retryPreference() {
  void resolvePreference();
}

onMounted(async () => {
  window.addEventListener("blur", onWindowBlur);
  document.addEventListener("fullscreenchange", onFullscreenChange);
  consumeReveal();
  try {
    const off = await appRunnerApi.onEvent(onEvent);
    if (disposed) off();
    else stopListening = off;
    const offHost = await appHostApi.onProgress(recordHostProgress);
    if (disposed) offHost();
    else stopHostListening = offHost;
    const offImport = await appRunnerApi.onImportProgress((event) => {
      if (starting.value) importProgress.value = event;
    });
    if (disposed) offImport();
    else stopImportListening = offImport;
  } catch (e) {
    error.value = appRunnerMessage(e);
  }
  void loadHost();
  await resolvePreference();
});
onBeforeUnmount(() => {
  disposed = true;
  scope++;
  forgetInput();
  forgetPicture();
  window.removeEventListener("blur", onWindowBlur);
  document.removeEventListener("fullscreenchange", onFullscreenChange);
  if (fullscreen.value) leaveFullscreen();
  stopListening?.();
  stopHostListening?.();
  stopImportListening?.();
});
</script>

<template>
  <div class="app-pane">
    <div class="bar">
      <div
        v-if="vmPrefs.showShortcut || mode === 'vm'"
        ref="modeGroup"
        class="mode"
        role="radiogroup"
        aria-label="Run in"
        @keydown="onModeKey"
      >
        <button
          type="button"
          role="radio"
          class="seg"
          :class="{ on: mode === 'app' }"
          :aria-checked="mode === 'app'"
          :tabindex="mode === 'app' ? 0 : -1"
          title="A private, throwaway guest that Dial runs for this project"
          @click="setMode('app')"
        >App</button>
        <button
          type="button"
          role="radio"
          class="seg"
          :class="{ on: mode === 'vm' }"
          :aria-checked="mode === 'vm'"
          :tabindex="mode === 'vm' ? 0 : -1"
          title="A VirtualBox or VMware machine you already have"
          @click="setMode('vm')"
        >VM</button>
      </div>
      <select v-if="mode === 'app'" :value="target ?? ''" class="target" aria-label="System to run apps in" title="The private virtual machine Dial runs your app in" :disabled="starting || !!hostBusy" @change="onPick">
        <option v-if="!target" value="" disabled>Choose a system</option>
        <option v-for="choice in APP_GUEST_TARGETS" :key="choice.value" :value="choice.value">{{ choice.label }}{{ choice.value === preferred ? ' (recommended)' : '' }}</option>
      </select>
      <span class="status" :class="run?.status ?? 'idle'">{{ label }}</span>
      <span v-if="run?.title" class="title">{{ run.title }}</span>
      <span class="spacer" />
      <label v-if="running && controller" class="access" :title="controller === 'agent' ? 'The agent can see and use this screen. Turn off to block it.' : 'The agent cannot see or use this screen. Turn on to allow it.'">
        <input
          type="checkbox"
          role="switch"
          :checked="controller === 'agent'"
          :aria-checked="controller === 'agent'"
          :aria-describedby="accessHintId"
          :disabled="accessBusy"
          @change="setAgentAccess(($event.target as HTMLInputElement).checked)"
        />
        <span>Agent access</span>
      </label>
      <button v-if="live" type="button" class="btn btn-secondary" :title="stopTitle" @click="stop">
        <Icon name="stop" :size="12" /> {{ stopLabel }}
      </button>
      <button v-if="live && vmRun" type="button" class="btn btn-danger" title="Disconnect and ask the VM's OS to shut down" @click="shutDownVm">
        Shut down
      </button>
    </div>
    <div v-if="!target && preference === 'pending'" class="waiting" role="status">Checking which system suits this computer…</div>
    <div v-if="!target && preference === 'unknown'" class="notice" role="alert">
      <strong>Where should your app run?</strong>
      <p>Dial runs apps in a private virtual machine, away from your own files. It could not tell which system suits this computer, so nothing was started. Choose one above, or check again.</p>
      <details v-if="preferenceDetail" class="tech">
        <summary>Technical details</summary>
        <p class="hint">{{ preferenceDetail }}</p>
      </details>
      <div class="actions">
        <button type="button" class="btn btn-secondary" @click="retryPreference">Retry check</button>
      </div>
    </div>

    <div v-if="running && controller" :id="accessHintId" class="control">
      <template v-if="controller === 'user'">Agent access is off: the agent cannot see or use the {{ vmRun ? 'VM' : 'guest' }}.</template>
      <template v-else>Agent access is on: the agent can see and use the {{ vmRun ? 'VM' : 'guest' }}. You can still type and click.</template>
    </div>

    <HostSetup
      v-if="showHost"
      :setup="host"
      :loading="hostLoading"
      :error="hostError"
      :busy="hostBusy"
      :progress="hostProgress"
      :log="hostLog"
      :cancelling="hostCancelling"
      :locked="starting || !!openOther"
      @install="installStep"
      @cancel="cancelHostInstall"
      @import="importHostDisk"
      @refresh="checkHost"
    />

    <div v-if="unsupported && !showHost" class="error" role="alert">{{ state?.message ?? 'This guest is not supported in this build.' }}</div>

    <GuestMissing v-if="missing && mode === 'app' && !showHost" :need="need" :target="target" :state="state" :starting="starting" :locked="!!openOther" @import="importDisk" @refresh="refresh" />
    <div v-else-if="missing && mode !== 'app'" class="error" role="alert">{{ state?.message ?? 'The VM connector is not available in this build.' }}</div>

    <VmPicker
      v-else-if="mode === 'vm' && !live"
      :machines="vms"
      :loading="vmLoading"
      :error="vmError"
      :notices="vmNotices"
      :readiness="vmReadiness"
      :selected="vmSelected"
      :granted="approvedVm"
      :locked="vmLocked"
      :can-start="canStartVm"
      :starting="starting"
      :sync-key="syncKey"
      @pick="pickVm"
      @grant="grantVm"
      @refresh="discoverVms"
      @start="startVm"
    />
    <div v-else-if="run?.status === 'starting'" class="waiting">
      <template v-if="run.guestTarget === 'macos'">
        Waiting for the Dial Guest Companion…
        <template v-if="run.origin === 'user'">Check the Virtual Mac Startup window for boot progress or a sign-in prompt.</template>
        Stop cancels the start.
      </template>
      <template v-else>
        {{ vmRun ? 'Connecting to the VM… Disconnect releases Dial; the VM stays on.' : 'Starting the guest… Stop cancels the start.' }}
      </template>
    </div>
    <template v-else-if="running">
    <div class="screen-tools" role="toolbar" aria-label="Guest screen controls">
      <button type="button" class="btn btn-secondary" :disabled="!frame" title="Type the clipboard or some text into the guest" @click="pasteMenu">
        <Icon name="copy" :size="12" /> Paste text
      </button>
      <button type="button" class="btn btn-secondary" :disabled="!frame" title="Send a key combination the host would catch, like Ctrl+Alt+Delete" @click="keysMenu">
        <Icon name="keyboard" :size="12" /> Send keys
      </button>
      <span class="spacer" />
      <button type="button" class="btn btn-secondary" :disabled="!frame" title="Show the guest screen full screen (Esc leaves)" @click="toggleFullscreen">
        <Icon name="monitor" :size="12" /> Fullscreen
      </button>
    </div>
    <div ref="screen" class="screen" :class="{ full: fullscreen }" tabindex="0" aria-label="Guest screen"
      @pointerdown="onPointerDown" @pointermove="onPointerMove" @pointerup="onPointerUp"
      @pointercancel="onPointerUp" @wheel.prevent="onWheel" @contextmenu.prevent
      @keydown.stop="onKeyDown" @keyup.stop="onKeyUp" @blur="releaseAll">
      <canvas v-show="frame" ref="canvas" />
      <div v-if="!frame" class="waiting">{{ frameError ? 'Guest screen unavailable. Input paused.' : "Waiting for the guest's first frame…" }}</div>
      <button v-if="fullscreen" type="button" class="btn btn-secondary leave-full" title="Leave full screen (Esc)"
        @pointerdown.stop @pointerup.stop @click.stop="leaveFullscreen">Exit full screen</button>
    </div>
    </template>

    <details v-if="mode === 'vm' && sshVm" class="ssh-disclosure">
      <summary>
        SSH access for commands
        <span class="summary-state">{{ sshLinks[sshVm.id] ? `Linked: ${sshLinks[sshVm.id]?.host}` : 'Optional' }}</span>
      </summary>
      <VmSshLink
        :vm-id="sshVm.id"
        :vm-name="sshVm.name"
        :provider="sshVm.provider"
        :link="sshLinks[sshVm.id] ?? null"
        :hosts="sshHosts"
        :busy="sshBusy"
        :connected="!!(running && vmRun && run?.vmId === sshVm.id)"
        @save="linkSsh"
        @setup="setupSsh"
        @cancel="cancelSshSetup"
      />
    </details>

    <div v-if="openOther && !running" class="notice" role="status">
      <strong>A run is already open for this project: {{ runTargetLabel(openOther) }}.</strong>
      <p>Show it to see and control it, or stop it there before starting this one.</p>
      <div class="actions">
        <button type="button" class="btn btn-primary" @click="chooseTarget(openOther)">Show {{ runTargetLabel(openOther) }}</button>
      </div>
    </div>

    <GuestStart
      v-if="mode === 'app' && ((state?.status === 'idle' && !error) || run?.status === 'stopped')"
      v-model:share="shareProject"
      :starting="starting"
      :removing="removing"
      :locked="!!openOther"
      :removable="!!target && target !== 'macos' && target !== 'vm' && need !== 'image'"
      @start="start"
      @remove="removeDisk"
    />
    <div v-if="importProgress" class="waiting import" role="status">
      <span>Importing guest disk: {{ importProgressText(importProgress) }}</span>
      <button v-if="target !== 'macos'" type="button" class="btn btn-secondary" @click="cancelImport">Stop import</button>
    </div>

    <div v-if="frameError && running" class="error" role="alert">{{ frameError }}</div>
    <div v-if="error" class="error" role="alert">{{ error }}</div>
    <div v-if="(error && !running && !missing) || (frameError && running)" class="actions">
      <button type="button" class="btn btn-secondary" @click="refresh">Check again</button>
    </div>
  </div>
</template>

<style scoped src="./guestParts.css"></style>
<style scoped>
.app-pane {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  gap: var(--space-sm);
}
.bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-sm);
  row-gap: var(--space-xs-sm);
  flex: none;
}
.spacer {
  flex: 1;
}
.status {
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.status.running {
  color: var(--success);
}
.title {
  font-size: var(--text-xs);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* Agent access: a small switch drawn from a checkbox, so it stays keyboard- and screen-reader-operable. */
.access {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  height: 30px;
  font-size: var(--text-sm);
  color: var(--text);
  cursor: pointer;
  user-select: none;
}
.access input {
  appearance: none;
  position: relative;
  width: 28px;
  height: 16px;
  margin: 0;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--surface);
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease);
}
.access input::after {
  content: "";
  position: absolute;
  top: 2px;
  left: 2px;
  width: 10px;
  height: 10px;
  border-radius: 50%;
  background: var(--text-muted);
  transition: transform var(--dur-fast) var(--ease);
}
.access input:checked {
  background: var(--accent);
  border-color: var(--accent);
}
.access input:checked::after {
  background: #fff;
  transform: translateX(12px);
}
.access input:focus-visible {
  outline: 2px solid var(--focus-border);
  outline-offset: 2px;
}
.access input:disabled {
  opacity: var(--disabled);
}
/* Run in: App or VM. The first choice on the bar; everything below depends on it. */
.mode {
  flex: none;
  display: inline-flex;
  padding: var(--space-xxs);
  gap: var(--space-xxs);
  border-radius: var(--radius-sm);
  background: var(--hover);
  box-shadow: inset 0 0 0 1px var(--border);
}
.seg {
  height: 26px;
  padding: 0 var(--space-md);
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  font-size: var(--text-sm);
  font-weight: 500;
  cursor: pointer;
}
.seg.on {
  background: var(--raised);
  color: var(--text);
  box-shadow: var(--shadow-lift);
}
.seg:focus-visible {
  outline: 2px solid var(--focus-border);
  outline-offset: -2px;
}
.control {
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.error {
  overflow-wrap: anywhere;
  font-size: var(--text-sm);
  padding: var(--space-sm) var(--space-sm-md);
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  color: var(--danger);
}
.ssh-disclosure summary {
  cursor: pointer;
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.ssh-disclosure {
  flex: none;
  padding: var(--space-xs-sm) var(--space-sm-md);
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
}
.ssh-disclosure[open] summary {
  margin-bottom: var(--space-sm);
}
.summary-state {
  margin-left: var(--space-xs-sm);
  color: var(--text-faint);
}
.screen {
  flex: 0 1 auto;
  min-height: 0;
  overflow: auto;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  background: var(--surface);
  outline: none;
  touch-action: none;
}
.screen:focus-visible {
  border-color: var(--focus-border);
}
.screen canvas {
  display: block;
  width: 100%;
  height: auto;
  user-select: none;
}
.screen-tools {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  flex-wrap: wrap;
}
.screen-tools .spacer {
  flex: 1;
}
/* Full screen: the Fullscreen API's element, or the window when that API is not available. */
.screen.full,
.screen:fullscreen {
  position: fixed;
  inset: 0;
  z-index: var(--z-fullscreen);
  display: flex;
  align-items: center;
  justify-content: center;
  border: none;
  border-radius: 0;
  background: #000;
}
.screen.full canvas,
.screen:fullscreen canvas {
  width: auto;
  height: auto;
  max-width: 100%;
  max-height: 100%;
}
.leave-full {
  position: absolute;
  top: 10px;
  right: 10px;
  opacity: 0.75;
}
.leave-full:hover {
  opacity: 1;
}
.waiting.import {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  flex-wrap: wrap;
}
.waiting {
  font-size: var(--text-xs);
  color: var(--text-faint);
  padding: var(--space-md);
}
.target {
  flex: none;
  max-width: 180px;
  font-size: var(--text-sm);
}
</style>
