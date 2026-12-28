<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, useId, watch } from "vue";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { Approval, Decision, OpenSnapshot } from "../types";
import { desktopVoiceSetup, engine, files, showToast, snapshot, workspaceFiles } from "../bridge";
import VoiceSetupPrompt from './VoiceSetupPrompt.vue';
import ChatLive from '../features/companion/ChatLive.vue';
import * as attachments from "../attachments";
import { clipboardAction, MAX_ATTACHMENTS, MAX_FILE_BYTES } from '../attachmentFormats';
import { installMediaTools, loadMediaTools, mediaKind, mediaTools, missingMediaTools, reviewingMedia } from "../mediaTools";
import { sendsNatively } from "../attachmentFormats";
import { openMenu, ui, type MenuItem } from "../ui";
import { beginSend, draftFor } from "../drafts";
import { draftReady, readingFiles, readyForFollowUp, sameSessionWorker } from '../draftInput';
import { startupDestination } from '../startupPrompt';
import { canCompact, otherChatPrompts, promptHistory } from "../sessionActions";
import { sendInType, typeIdFor, typeSessionOnScreen, types } from "../savedTypes";
import { activeIdentityId } from "../identities";
import { canUseTaskRecipes, RECORDING_INVESTIGATION, taskRecipes } from "../taskRecipes";
import { engineCall, engineCommands, loadEngineCommands } from "../engineTools";
import { connectorBlock, connectorPrompt, mentionable, reviewConnectors, type ConnectorRow } from "../connectors";
import { hearingExamples } from "../hearing";
import { lookBack, refreshReplay, replayStatus } from "../replay";
import { isManualSlash, matchSlash, slashCommands, type SlashCommand } from "../slashCommands";
import { runTyped, typedAction, typedCommand } from "../commandRunner";
import CommandPanel from "./CommandPanel.vue";
import LoopStatus from "./LoopStatus.vue";
import { editQueued, enqueuePrompt, moveQueued, queueFor, removeQueued, resumeQueue, sendQueuedNext, steerQueued, stopTurn } from "../queue";
import { awaitingTurn } from "../submissions";
import { addToPrompt, mention } from "../workspace";
import { isLegacyFunctionKey, normalizeArrowKey, sanitizeEditable } from "../macKeys";
import { denyKeyLabel, isDenyKey } from "../approvalKeys";
import { approvalActionFor, needsPlace, summaryLine } from '../approvalText';
import { decisionOwnsKeys } from '../decisionKeys';
import { localFailureAdvice } from '../setupState';
import { workspaceGitApi } from '../workspaceGitApi';
import AttachmentChip from './AttachmentChip.vue';
import Icon from "./Icon.vue";
import ModelPicker from "./ModelPicker.vue";
import ApprovalMenu from "./ApprovalMenu.vue";
import IdentityPicker from "./identities/IdentityPicker.vue";
import { closeQuestionDraft, questionOwner } from "../questionDrafts";
import QuestionCard from "./QuestionCard.vue";
import ContextMeter from "./ContextMeter.vue";
import VoicePanel from "./VoicePanel.vue";
import PrivacyIndicator from "./PrivacyIndicator.vue";

const props = defineProps<{ snap: OpenSnapshot }>();
// Only an authoritative empty question closes this worker's form. Switching away
// unmounts the card but leaves the previous worker's answers intact.
watch([() => questionOwner(props.snap), () => props.snap.question?.id, () => props.snap.historyLoading,
  () => props.snap.connection.state], ([owner, id, loading, state]) => {
  if (!loading && !id && (state === "live" || state === "preview")) closeQuestionDraft(owner);
}, { immediate: true });
const chatLive = ref<InstanceType<typeof ChatLive> | null>(null);
const sharing = computed(() => !!chatLive.value?.active);
const input = ref<HTMLTextAreaElement | null>(null);
const addButton = ref<HTMLButtonElement | null>(null);
const identityPicker = ref<InstanceType<typeof IdentityPicker> | null>(null);
const contextMeter = ref<InstanceType<typeof ContextMeter> | null>(null);
const privacy = ref<InstanceType<typeof PrivacyIndicator> | null>(null);
const draft = computed(() => draftFor(props.snap));
/** Tools the attached video or audio needs that aren't installed. */
const mediaMissing = computed(() => missingMediaTools(draft.value.attachments.map((a) => a.name), mediaTools.report));
/** Attached video and audio, prepared on send unless the user turns it off (the one approval). */
const mediaAttached = computed(() => draft.value.attachments.filter((a) => !a.url && mediaKind(a.name)));
const canInvestigateRecording = computed(() =>
  draftReady(draft.value) && mediaAttached.value.some((a) => mediaKind(a.name) === "video"),
);
/** Attached media the active model takes as the file itself, so nothing needs preparing. */
const mediaNative = computed(() => mediaAttached.value.length > 0 && mediaAttached.value.every((a) => sendsNatively(a.name, props.snap.model)));
const mediaLabel = computed(() => {
  if (mediaNative.value) return "Send the file to the model";
  const frames = props.snap.model?.acceptsImages !== false && mediaAttached.value.some((a) => mediaKind(a.name) === "video");
  const speech = !mediaMissing.value.some((t) => t.id === "whisper-cpp");
  return frames && speech ? "Send frames and a transcript" : frames ? "Send frames" : speech ? "Send a transcript" : "Prepare video and audio on send";
});
function setMediaPrepare(on: boolean) {
  draft.value.attachments = draft.value.attachments.map((a) => (mediaKind(a.name) && !a.url ? { ...a, skipMedia: !on } : a));
}
watch(() => draft.value.attachments.some((a) => mediaKind(a.name)), (media) => { if (media) void loadMediaTools(); }, { immediate: true });
const approvalMenu = ref<InstanceType<typeof ApprovalMenu> | null>(null);
const queue = computed(() => queueFor(props.snap));
const queueBusy = computed(() => queue.value.loading || queue.value.saving || queue.value.sending || !!queue.value.stopping);
const queueReady = computed(() => !queueBusy.value && readyForFollowUp(snapshot.value, props.snap));
const selected = ref(0);
const caret = ref(-1);
const paths = ref<string[]>([]);
const searching = ref(false);
const connectors = ref<string[]>([]);
const matches = computed(() => {
  const query = token.value?.toLowerCase() ?? "";
  return [
    ...paths.value.map(name => ({ name, connector: false })),
    ...connectors.value.filter(id => id.toLowerCase().includes(query)).slice(0, 5).map(name => ({ name, connector: true })),
  ];
});
const mentionOpen = computed(() => searching.value || !!matches.value.length);
function trackCaret() {
  const el = input.value;
  if (el && sanitizeEditable(el)) draft.value.text = el.value;
  caret.value = el && el.selectionStart === el.selectionEnd ? el.selectionStart : -1;
}
const token = computed(() => {
  const text = draft.value.text;
  if (caret.value < 0 || (text[caret.value] && !/\s/.test(text[caret.value]))) return null;
  return /(?:^|\s)@([^\s@`]*)$/.exec(text.slice(0, caret.value))?.[1] ?? null;
});
// Fetch once per mention, independently of file search. Append results so a late
// reply cannot change the keyboard selection of a file.
watch([() => token.value !== null, draft, () => props.snap.workspace.root, () => props.snap.sessionId,
  () => props.snap.engineId, () => props.snap.connection.state, () => ui.settingsOpen],
  ([active, , root, sessionId, engineId, state, settings], _, cleanup) => {
    connectors.value = [];
    if (!active || settings || state !== "live") return;
    let current = true;
    cleanup(() => { current = false; });
    const scope = { sessionId, engineId };
    void engineCall<{ mcp?: ConnectorRow[] }>("list_extensions", {}, root, scope).then(async result => {
      if (!current) return;
      const rows = (result.mcp ?? []).filter(mentionable);
      const review = rows.some(row => row.deny_selector) ? await reviewConnectors(root, scope) : null;
      if (current) connectors.value = rows.filter(row => !connectorBlock(row, review)).map(row => row.id);
    }).catch(() => { /* File mentions still work when extensions are unavailable. */ });
  });
// Batch the text and caret changes from a single keystroke. While refining a
// query keep the old menu in place, but never let it complete the new token.
watch([token, draft, () => props.snap.workspace.root], ([query, target, root], [, oldTarget, oldRoot], cleanup) => {
  if (query === null || target !== oldTarget || root !== oldRoot) paths.value = [];
  selected.value = 0;
  searching.value = query !== null;
  if (query === null) return;
  let current = true;
  const timer = setTimeout(async () => {
    try {
      const found = await workspaceFiles.search(query, 8);
      if (current) paths.value = found;
    } catch (e) {
      if (current) {
        paths.value = [];
        showToast(`File search failed: ${e}`);
      }
    } finally {
      if (current) searching.value = false;
    }
  }, 150);
  cleanup(() => { current = false; clearTimeout(timer); });
});
function pickMention(index: number) {
  const match = matches.value[index];
  if (searching.value || token.value === null || !match) return;
  const start = caret.value - token.value.length - 1;
  const insert = match.connector ? connectorPrompt(match.name, start > 0) : mention(match.name) + " ";
  draft.value.text = draft.value.text.slice(0, start) + insert + draft.value.text.slice(caret.value);
  caret.value = -1;
  nextTick(() => { input.value?.focus(); input.value?.setSelectionRange(start + insert.length, start + insert.length); });
}

/** Slash commands: the terminal's, run the desktop way (see `slashCommands.ts`), plus task recipes. */
const modelPicker = ref<InstanceType<typeof ModelPicker> | null>(null);
const allCommands = computed<SlashCommand[]>(() => [
  ...slashCommands(
    { snap: props.snap, showApprovals: () => approvalMenu.value?.show(), showModes: () => modelPicker.value?.showModes() },
    engineCommands.value,
  ),
  ...(canUseTaskRecipes(props.snap)
    ? taskRecipes().map((r) => ({ name: `/${r.id}`, detail: r.title, kind: "desktop" as const, run: () => { draft.value.text = r.prompt; } }))
    : []),
]);
watch(() => [props.snap.workspace.root, props.snap.connection.state] as const, () => void loadEngineCommands(), { immediate: true });

/** Silently pre-warm an idle Dial-managed local server as the user drafts their first prompt. */
const prewarmedKey = ref("");
watch(
  () => [
    draft.value.text.trim().length >= 3,
    props.snap.workspace.root,
    props.snap.sessionId,
    props.snap.connection.state,
    props.snap.turnRunning,
    props.snap.entries.length,
    props.snap.model?.managedLocal,
    props.snap.model?.resident,
    props.snap.model?.modelId,
  ] as const,
  ([typing, root, sessionId, conn, running, entries, managedLocal, resident, modelId], _, cleanup) => {
    if (!typing || conn !== "live" || running || entries > 0 || !managedLocal || resident || !modelId) return;
    const key = `${root}\0${sessionId ?? ""}\0${modelId}`;
    if (prewarmedKey.value === key) return;
    const timer = setTimeout(() => {
      prewarmedKey.value = key;
      void engineCall("warm_local_model", {}, root).catch(() => {});
    }, 600);
    cleanup(() => clearTimeout(timer));
  },
);

/** Hosted models: reopen the connection while the user drafts, so sending does not wait for it. */
const HOSTED_WARM_MS = 20_000;
let hostedWarmedAt = 0;
let hostedWarmedKey = "";
watch(
  () => draft.value.text,
  (text) => {
    const { snap } = props;
    if (!text.trim() || snap.connection.state !== "live" || snap.turnRunning || !snap.model?.modelId || snap.model.managedLocal) return;
    const root = snap.workspace.root;
    const key = `${root}\0${snap.sessionId ?? ""}\0${snap.model.modelId}`;
    if (hostedWarmedKey === key && Date.now() - hostedWarmedAt < HOSTED_WARM_MS) return;
    hostedWarmedKey = key;
    hostedWarmedAt = Date.now();
    void engineCall("warm_local_model", {}, root).catch(() => {});
  },
);
const approval = computed(() => props.snap.approvals[0] ?? null);
// Respect engine-emitted available_actions when present; fall back on legacy snapshots lacking `operation`.
const canApproveOnce = computed(() => {
  const actions = approval.value?.operation?.available_actions;
  return !actions || actions.includes("approve_once");
});
const canDeny = computed(() => {
  const actions = approval.value?.operation?.available_actions;
  return !actions || actions.includes("deny");
});
/** A local menu action can be the fallback for a bare command, never for its arguments. */
const bareAction = (name: string) => allCommands.value.find(c => c.name === `/${name}`)?.run;
const typedHint = computed(() => {
  const text = draft.value.text;
  if (draft.value.attachments.length || !text.startsWith("/") || /^\/\S*$/.test(text)) return null;
  const typed = typedCommand(text, engineCommands.value);
  if (!typed) return null;
  const action = typedAction(props.snap, typed.name, typed.rest, engineCommands.value, bareAction(typed.name));
  const timing = props.snap.turnRunning || action.terminal ? action.timing : "Run";
  return action.reason || `Enter · ${timing} /${typed.name}`;
});
/** Esc closed the menu for this text; typing again opens it. */
const slashDismissed = ref(false);
// A lone `/word` or a partial hub action (`/review f`) opens suggestions. After a trailing
// space, the user is filling in arguments; custom commands and skills still go to the engine.
const slash = computed(() => {
  if (sharing.value) return [];
  const text = draft.value.text;
  if (slashDismissed.value || !draftReady(draft.value) || draft.value.attachments.length || !/^\/\S*(?: [\w-]+)?$/.test(text) || isManualSlash(text, engineCommands.value)) return [];
  return matchSlash(allCommands.value, text).slice(0, 60);
});
/** Voice misheard: the request was stopped, so put what was heard in the box to fix and send. */
function editHeard(text: string) {
  draft.value.text = draft.value.text ? `${draft.value.text}\n${text}` : text;
  focus();
}
const attachmentHelp = `Choose, paste or drop up to ${MAX_ATTACHMENTS} files (${MAX_FILE_BYTES / (1024 * 1024)} MiB each). Copies may be saved in this project when you send.`;
function removeAttachment(key: string) {
  const target = draft.value;
  const index = target.attachments.findIndex(file => file.key === key);
  if (index < 0) return;
  target.attachments.splice(index, 1);
  nextTick(() => {
    if (target !== draft.value) return;
    // TransitionGroup keeps departing chips in the DOM until the animation ends.
    const buttons = input.value?.parentElement?.querySelectorAll<HTMLButtonElement>('.thumb:not([inert]) .remove');
    (buttons?.[index] ?? buttons?.[index - 1] ?? input.value)?.focus();
  });
}
const hasContent = computed(() => !!draft.value.text.trim() || draft.value.attachments.length > 0);
const ready = computed(() => draftReady(draft.value) && draft.value.attachments.length <= MAX_ATTACHMENTS);
const canQueue = computed(() => props.snap.connection.state === "live" && !!props.snap.sessionId && props.snap.turnRunning && ready.value && !queue.value.loading && !queue.value.saving && !queue.value.sending && hasContent.value);
async function queueDraft() {
  if (sharing.value || !canQueue.value) return;
  const target = draft.value;
  const text = target.text;
  const attached = [...target.attachments];
  const finish = beginSend(target);
  focus();
  let queued = false;
  try {
    queued = await enqueuePrompt(props.snap, text, attached, target);
  } finally {
    finish(queued);
  }
}
const canSendToWorker = computed(() => props.snap.connection.state === "live" && ready.value && hasContent.value);
async function sendToWorker() {
  if (sharing.value) return;
  if (!canSendToWorker.value) return;
  const target = draft.value;
  const text = target.text;
  const attached = [...target.attachments];
  const finish = beginSend(target);
  focus();
  let sent = false;
  try {
    sent = await engine.sendToWorker(text, attached, { workspaceRoot: props.snap.workspace.root });
    if (sent) showToast("Sent to an independent worker");
  } finally {
    finish(sent);
  }
}
/** In a type's own conversation, what is typed while Dial works waits for the next turn by default:
 *  it is usually another thing to add, which a note would fold into the current one. */
const queuesFirst = computed(() => props.snap.turnRunning && typeSessionOnScreen());
/** While a turn runs, typed text can go to it as guidance (files cannot). */
const canNote = computed(
  () => !sharing.value && props.snap.turnRunning && props.snap.connection.state === "live" && !!draft.value.text.trim() && !draft.value.attachments.length,
);
/** Enter sends typed text to the running turn as a note. */
const steering = computed(() => canNote.value && !queuesFirst.value);
const voiceActive = computed(() => props.snap.voice.phase !== "off");
const voiceBlocked = computed(() => sharing.value && !chatLive.value?.speech && !voiceActive.value);
function toggleVoice() {
  if (voiceActive.value) engine.voiceStop();
  else engine.voiceStart();
}
const wakeStatus = computed(() => {
  const voice = props.snap.voice;
  const state = voice.wakeWord && voice.listening ? (voice.wakeActive ? 'active' : 'standby') : voice.companionWake;
  if (state === 'active') return 'Listening for your request…';
  return state === 'standby' ? 'Wake word standby · say “Hey Dial” for this chat' : '';
});
const replay = computed(() => props.snap.connection.state === "live"
  ? replayStatus.value[props.snap.workspace.root] : undefined);
const replayExample = computed(() => hearingExamples(replay.value)[0]);
const replayHintId = useId();
const coversId = useId();
const replayHintDismissed = ref(false);
function revealReplayHint() {
  replayHintDismissed.value = false;
  void refreshReplay(props.snap.workspace.root);
}
function replayAudioStatus(enabled?: boolean, error?: string | null, seconds?: number) {
  if (!enabled) return "Off";
  if (error) return "Unavailable";
  return seconds ? "Available" : "Waiting for audio";
}
watch(() => [props.snap.connection.state, props.snap.workspace.root, props.snap.turnRunning] as const, ([state, root]) => {
  if (state === "live" && root) void refreshReplay(root);
}, { immediate: true });
const savingReplay = ref(false);
async function saveReplay() {
  if (!replay.value?.recording || savingReplay.value) return;
  savingReplay.value = true;
  try {
    await lookBack(draft.value, props.snap.workspace.root);
  } finally {
    savingReplay.value = false;
  }
  focus();
}
const voiceImageKeys = () => draft.value.attachments.filter(a => a.url).map(a => a.key);
watch(() => props.snap.voice.acceptedImages, (ids) => {
  if (ids?.length && draft.value.attachments.some(a => ids.includes(a.key))) {
    draft.value.attachments = draft.value.attachments.filter(a => !ids.includes(a.key));
  }
}, { immediate: true });
watch(() => voiceImageKeys().join(','), (next, previous) => {
  // The engine already removed acknowledged images. Only send a user's edits back.
  const accepted = props.snap.voice.acceptedImages ?? [];
  if (voiceActive.value && previous.split(',').filter(id => !accepted.includes(id)).join(',') !== next) {
    void engine.voiceImages(props.snap);
  }
});
const queueKey = computed(() => (props.snap.platform === "macos" ? "⌘ Enter" : "Ctrl+Enter"));
// The primary button names Enter's action. Teach only the alternate shortcut.
const showQueueShortcut = computed(() => steering.value && canQueue.value && !queue.value.stopping && !slash.value.length && !mentionOpen.value);
const turnStatus = computed(() => {
  if (queue.value.stopping) return 'Stopping…';
  if (!props.snap.turnRunning) return 'Starting…';
  if (approval.value) return 'Waiting for approval';
  if (props.snap.question) return 'Waiting for your answer';
  if (props.snap.waitingForBackground) return 'Waiting for background work';
  return 'Running';
});
// Fast acknowledgements should not flash a separate status row. Switching
// drafts or finishing the send cancels the old payload's timer.
const showSending = ref(false);
watch(() => draft.value.pending, (pending, _, cleanup) => {
  showSending.value = false;
  if (!pending) return;
  const timer = setTimeout(() => { showSending.value = true; }, 350);
  cleanup(() => clearTimeout(timer));
}, { immediate: true });
const draftStatus = computed(() => {
  if (draft.value.loading) return 'Restoring draft…';
  if (draft.value.reading) return 'Preparing attachments…';
  if (draft.value.attachments.length > MAX_ATTACHMENTS) return `Remove files to send ${MAX_ATTACHMENTS} or fewer.`;
  if (showSending.value && props.snap.connection.state !== 'starting') return queue.value.saving ? 'Queuing…' : 'Sending…';
  return '';
});
const starting = computed(() => props.snap.connection.state === 'starting' && !!props.snap.startupDraftKey && !ui.typeOpen);
const canSend = computed(() => ready.value && !props.snap.historyLoading && (sharing.value
  ? !chatLive.value?.opening && props.snap.canSend && !props.snap.turnRunning && hasContent.value && !draft.value.text.trimStart().startsWith('/')
  : slash.value.length > 0 || steering.value || (
  (props.snap.canSend || starting.value) && hasContent.value
)));
/** The next prompt the engine offers for this chat. Only an offer: → fills the box, nothing is sent. */
const suggestion = shallowRef<{ key: string; prompt: string } | null>(null);
/** What the offer was worked out for; null while the box is in use or the chat cannot take one. */
const suggestionKey = computed(() => {
  const { snap } = props;
  if (hasContent.value || snap.connection.state !== "live" || snap.turnRunning || snap.historyLoading || !snap.canSend) return null;
  if (draft.value.pending || draft.value.sending || draft.value.loading || queue.value.items.length || snap.question || snap.approvals.length) return null;
  if (sharing.value || ui.typeOpen || typeIdFor(snap.sessionId) || (snap.sessionId && snap.sessionId === snap.collabSessionId)) return null;
  return JSON.stringify([snap.workspace.root, snap.sessionId, snap.entries.length]);
});
watch(suggestionKey, async (key) => {
  if (!key) return;
  const { workspace, sessionId } = props.snap;
  // An older engine or a failed read simply offers nothing.
  const reply = await engineCall<{ session_id?: string | null; prompt?: string | null }>("suggest_prompt", {}, workspace.root).catch(() => null);
  if (unmounted || suggestionKey.value !== key) return;
  const own = !!reply?.prompt && (!sessionId || reply.session_id === sessionId);
  suggestion.value = own ? { key, prompt: reply!.prompt! } : null;
}, { immediate: true });
const offered = computed(() => suggestionKey.value && suggestion.value?.key === suggestionKey.value ? suggestion.value.prompt : "");
/** Files are being dragged over the window. */
const dropping = ref(false);
/** A note under the composer while the engine starts or in the design preview. When the engine is
 *  down, the banner above the conversation says so once, with Reconnect; this stays quiet. */
const caption = computed(() => {
  const c = props.snap.connection;
  if (props.snap.historyLoading) return 'Connecting to chat…';
  if (c.state === 'starting') return draft.value.pending ? 'Queued · sends when Dial is ready' : `Starting Dial in ${props.snap.workspace.display}…`;
  if (c.state === "preview") return "Design preview · prompts are not sent";
  return "";
});
/** The engine is down: the composer looks unavailable. */
const offline = computed(() => props.snap.connection.state === "failed" || props.snap.connection.state === "ended");

// Native field sizing follows wraps (including pane resizes) without a synchronous
// layout on every keystroke. Older webviews still need a measured height.
if (!globalThis.CSS?.supports?.('field-sizing', 'content')) {
  function resize() {
    const el = input.value;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${el.scrollHeight}px`; // The CSS max-height caps this even as the window resizes.
  }
  watch(() => draft.value.text, resize, { flush: 'post' });
  let observer: ResizeObserver | undefined;
  onMounted(() => {
    resize();
    if (!input.value || typeof ResizeObserver === 'undefined') return;
    let width: number | undefined;
    observer = new ResizeObserver(([entry]) => {
      if (!entry || entry.contentRect.width === width) return;
      width = entry.contentRect.width;
      resize();
    });
    observer.observe(input.value);
  });
  onUnmounted(() => observer?.disconnect());
}

// Ease only the painted edge. Animating layout would resize the transcript on
// every frame; scaling the editor itself would also move the caret and Stop.
const surface = ref<HTMLElement | null>(null);
let surfaceObserver: ResizeObserver | undefined;
onMounted(() => {
  const el = surface.value;
  if (!el || typeof ResizeObserver === 'undefined' || !el.animate) return;
  const motion = globalThis.matchMedia?.('(prefers-reduced-motion: no-preference)');
  let previous: DOMRectReadOnly | undefined;
  surfaceObserver = new ResizeObserver(([entry]) => {
    if (!entry) return;
    const before = previous;
    previous = entry.contentRect;
    const { width, height } = previous;
    if (!motion?.matches || !before || before.width !== width || !height || before.height === height) return;
    // Bound travel to the prompt's padding, even for a multi-page paste.
    const offset = Math.max(-10, Math.min(10, before.height - height));
    el.animate([{ transform: `scaleY(${1 + offset / height})` }, { transform: 'none' }], {
      duration: 140, easing: 'cubic-bezier(.2,.8,.2,1)',
    });
  });
  surfaceObserver.observe(el);
});
onUnmounted(() => surfaceObserver?.disconnect());

function focus() {
  nextTick(() => input.value?.focus());
}

function runCommand(command: SlashCommand) {
  if (sharing.value) return;
  if (command.insert) {
    draft.value.text = `${command.name} `;
    focus();
    return;
  }
  if (!command.run) {
    showToast(`${command.name}: ${command.reason ?? "not available right now"}`);
    return;
  }
  draft.value.text = "";
  command.run();
  if (!["/model", "/think", "/mode", "/approval", "/switch", "/effort"].includes(command.name)) focus();
}

async function send(asNote = false) {
  const target = draft.value;
  if (asNote ? !(ready.value && canNote.value) : !canSend.value) return;
  const original = target.text;
  const text = original.trim();
  if (slash.value.length) return runCommand(slash.value[selected.value] ?? slash.value[0]);
  // `/goal set …`, `/effort high`, `/doctor`: the desktop runs built-in commands itself, as the
  // terminal does; custom commands and skills still go to the engine, which expands them.
  const typed = !target.attachments.length && typedCommand(text, engineCommands.value);
  if (typed) {
    const accepted = runTyped(props.snap, typed.name, typed.rest, engineCommands.value, bareAction(typed.name));
    if (accepted && target.text === original) target.text = "";
    return;
  }
  const attached = [...target.attachments];
  const steer = asNote || steering.value;
  const finish = beginSend(target);
  focus();
  let accepted = false;
  try {
    const snap = props.snap;
    const scope = { workspaceRoot: snap.workspace.root, sessionId: snap.sessionId, engineId: snap.engineId, typeId: typeIdFor(snap.sessionId), identityId: activeIdentityId(snap.workspace.root, snap.sessionId) };
    if (sharing.value && chatLive.value) {
      accepted = await chatLive.value.send(text, attached, scope);
      return;
    }
    if (starting.value) {
      const destination = await startupDestination(snap, () => ui.typeOpen ? null : snapshot.value, lifetime.signal);
      if (!destination) { showToast('Startup prompt was not sent. It is still in its draft.'); return; }
      const { sessionId, engineId } = destination;
      accepted = await engine.send(text, attached, { ...scope, sessionId, engineId, typeId: typeIdFor(sessionId), identityId: activeIdentityId(scope.workspaceRoot, sessionId) ?? scope.identityId });
      return;
    }
    // In an open type, a prompt or steer goes to the type's own conversation.
    accepted = steer
      ? await engine.steer(text, scope)
      : ui.typeOpen && !typeSessionOnScreen()
        ? await sendInType(ui.typeOpen, text, attached)
        : await engine.send(text, attached, scope);
  } finally {
    finish(accepted);
  }
}

async function chooseFiles() {
  const target = draft.value;
  try {
    await readingFiles(target, async () => attachments.addPaths(target, await files.chooseFiles()));
  } catch (error) {
    showToast(`Could not open the file picker: ${error}`);
  }
  if (target === draft.value) focus();
}

async function paste(action: ReturnType<typeof clipboardAction>) {
  const target = draft.value;
  const before = target.attachments.length;
  const platform = props.snap.platform;
  await readingFiles(target, async () => {
    if (action.kind === 'files') {
      if (action.hasDirectory) showToast('Folders cannot be attached. Choose the files inside instead.');
      await attachments.addBlobs(target, action.files);
    } else if (action.kind === 'macImage') await attachments.addNativeClipboardImage(target);
    else if (action.kind === 'nativeFiles') await attachments.addNativeClipboardFiles(target, platform);
  });
  if (!unmounted && target === draft.value && target.attachments.length > before) focus();
}

/** Everything beyond the prompt, model, approval mode and Send. Controls in use also show in the bar. */
function addMenu(event: MouseEvent) {
  const live = props.snap.connection.state === 'live';
  const spoken = !!props.snap.voice.spokenReplies;
  const items: MenuItem[] = [{ label: 'Attach files…', icon: 'file', run: chooseFiles }];
  if (mac.value) items.push({ label: 'Paste files or image', icon: 'copy', run: () => paste({ kind: 'nativeFiles' }) });
  if (chatLive.value?.canStart && !chatLive.value.open) {
    items.push({ label: 'Share a screen…', icon: 'monitor', run: () => chatLive.value?.toggle() });
  }
  if (live || voiceActive.value) {
    items.push({ divider: true }, {
      label: voiceActive.value ? 'End voice mode' : 'Talk to Dial', icon: 'mic', disabled: voiceBlocked.value, run: toggleVoice,
    }, {
      label: spoken ? 'Stop reading replies aloud' : 'Read replies aloud', icon: spoken ? 'volumeOff' : 'volume',
      run: () => engine.voiceMute(props.snap, spoken),
    });
  }
  items.push({ divider: true }, { label: 'Identity…', icon: 'identity', run: () => identityPicker.value?.show() });
  if (live) items.push({ label: 'Context window…', icon: 'list', run: () => contextMeter.value?.show() });
  items.push({ label: 'Capture privacy…', icon: 'privacy', run: () => privacy.value?.show() });
  openMenu(event, items, addButton.value);
}

// Keep the textarea as the only source of prompt text, including for undo and send.
const pasted = shallowRef<{ start: number; text: string }>();
watch(draft, () => { pasted.value = undefined; }, { flush: 'sync' });
watch(() => draft.value.text, text => {
  const block = pasted.value;
  if (block && !text.startsWith(block.text, block.start)) pasted.value = undefined;
});
function selectPaste() {
  const block = pasted.value;
  if (!block || !input.value?.value.startsWith(block.text, block.start)) return;
  input.value.focus();
  input.value.setSelectionRange(block.start, block.start + block.text.length);
}

/** Only intercept file pastes in the composer or transcript. Text keeps its normal behavior. */
function onPaste(event: ClipboardEvent) {
  const el = event.target;
  const inTranscript = el instanceof HTMLElement && !!el.closest('.main .scroller') && !el.closest('input, textarea, [contenteditable=true]');
  if (el !== input.value && !inTranscript || ui.settingsOpen || ui.paletteOpen || ui.shortcutsOpen || draft.value.sending) return;
  const action = clipboardAction(event, props.snap.platform);
  if (action.kind === 'text') {
    const field = input.value;
    if (!field || el !== field) return;
    const start = field.selectionStart;
    const owner = draft.value;
    // Observe the native insertion, not clipboard contents that may never be inserted.
    setTimeout(() => {
      if (owner !== draft.value || field !== input.value || event.defaultPrevented) return;
      const text = field.value.slice(start, field.selectionEnd);
      if (text.length >= 200 || text.includes('\n')) pasted.value = { start, text };
    }, 0);
    return;
  }
  event.preventDefault();
  void paste(action);
}

// Files dropped anywhere on the window attach to the draft.
let unlistenDrop: (() => void) | null = null;
const lifetime = new AbortController();
let unmounted = false;
onMounted(async () => {
  document.addEventListener('paste', onPaste);
  const unlisten = await getCurrentWebview()
    .onDragDropEvent(({ payload }) => {
      dropping.value = !ui.settingsOpen && (payload.type === "enter" || payload.type === "over");
      if (payload.type === "drop" && payload.paths.length && !ui.settingsOpen) {
        const target = draft.value;
        const paths = payload.paths;
        void readingFiles(target, () => attachments.addPaths(target, paths)).then(() => {
          if (target === draft.value) focus();
        });
      }
    })
    .catch(() => null);
  if (unmounted) unlisten?.();
  else unlistenDrop = unlisten;
});
onUnmounted(() => {
  document.removeEventListener('paste', onPaste);
  unmounted = true;
  lifetime.abort();
  unlistenDrop?.();
});

function onKey(event: KeyboardEvent) {
  // WebKit can end composition before delivering its confirming Enter (IME key code 229).
  if (event.isComposing || event.keyCode === 229) {
    event.stopPropagation();
    return;
  }
  const key = normalizeArrowKey(event.key);
  // A held Enter can follow focus back from an answered permission request.
  if (event.repeat && key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    return;
  }
  const legacy = isLegacyFunctionKey(event.key);
  if (searching.value && !event.shiftKey && (key === "Tab" || key === "Enter")) {
    event.preventDefault(); return;
  }
  const count = searching.value ? 0 : matches.value.length || slash.value.length;
  if (key === "Enter" && (event.metaKey || event.ctrlKey) && props.snap.turnRunning) {
    event.preventDefault(); queueDraft(); return;
  }
  if (count && (key === "ArrowDown" || key === "ArrowUp")) {
    event.preventDefault(); selected.value = (selected.value + (key === "ArrowDown" ? 1 : -1) + count) % count;
    nextTick(() => input.value?.parentElement?.querySelector('.slash-row.active')?.scrollIntoView({ block: 'nearest' }));
    return;
  }
  if (matches.value.length && !event.shiftKey && (key === "Tab" || key === "Enter")) {
    event.preventDefault(); pickMention(selected.value); return;
  }
  if (mentionOpen.value && key === "Escape") {
    event.stopPropagation(); event.preventDefault(); caret.value = -1; return;
  }
  // Esc closes the command menu first; it does not also stop the running turn.
  if (slash.value.length && key === "Escape") {
    event.stopPropagation(); event.preventDefault(); slashDismissed.value = true; return;
  }
  if (key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    if (props.snap.turnRunning && !slash.value.length && (draft.value.attachments.length || queuesFirst.value)) queueDraft();
    else send();
  } else if (key === "Tab" && !event.shiftKey && slash.value.length) {
    event.preventDefault();
    const pick = slash.value[selected.value] ?? slash.value[0];
    draft.value.text = `${pick.name}${pick.insert ? " " : ""}`;
  } else if (key === "ArrowRight" && offered.value && !event.shiftKey && !event.metaKey && !event.ctrlKey && !event.altKey) {
    // → rather than Tab, which must keep moving keyboard focus out of an empty box.
    event.preventDefault();
    const text = offered.value;
    draft.value.text = text;
    nextTick(() => input.value?.setSelectionRange(text.length, text.length));
  } else if ((key === "ArrowUp" || key === "ArrowDown") && !event.altKey && !event.metaKey && !draft.value.attachments.length && browsable()) {
    // Like a shell: ↑ in an empty box walks back through earlier prompts, ↓ forward.
    recall(key === "ArrowUp" ? 1 : -1, event);
    if (!event.defaultPrevented && !draft.value.text) event.preventDefault();
  } else if (
    !draft.value.text &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    (key === "ArrowLeft" || key === "ArrowRight" || key === "ArrowUp" || key === "ArrowDown")
  ) {
    // In an empty composer an arrow key has nowhere to move; preventing default stops macOS
    // WKWebView from advancing the caret or painting/inserting a placeholder box.
    event.preventDefault();
  } else if (legacy) {
    event.preventDefault();
  }
}

/** Position in the earlier prompts (0 = newest) while ↑/↓ browses them, else -1. */
const historyAt = ref(-1);
/** A new chat has no prompts of its own, so ↑ recalls the project's other chats, read on first use. */
const borrowed = shallowRef<{ key: string; prompts: string[] | null } | null>(null);
const borrowKey = computed(() => {
  const { snap } = props;
  const own = snap.historyLoading || promptHistory(snap).length > 0;
  if (own || typeIdFor(snap.sessionId) || (snap.sessionId && snap.sessionId === snap.collabSessionId)) return null;
  return JSON.stringify([snap.workspace.root, snap.sessionId, snap.engineId]);
});
const history = computed(() => {
  if (!borrowKey.value) return promptHistory(props.snap);
  return borrowed.value?.key === borrowKey.value ? borrowed.value.prompts ?? [] : [];
});
/** Read the other chats' prompts once per new chat, then show the newest if the box is still empty. */
async function borrowPrompts(key: string) {
  const target = draft.value;
  const request = { key, prompts: null };
  borrowed.value = request;
  const prompts = await otherChatPrompts(props.snap);
  if (borrowed.value !== request) return;
  // Nothing to recall yet: a later ↑ may ask again.
  borrowed.value = prompts.length ? { key, prompts } : null;
  if (borrowKey.value === key && draft.value === target && !target.text && !target.attachments.length && historyAt.value < 0) showRecalled(0);
}
/** Browsing starts from an empty box and continues while the recalled text is untouched. */
function browsable() {
  const text = draft.value.text;
  return historyAt.value < 0 ? !text : text === history.value[historyAt.value];
}
function recall(step: 1 | -1, event: KeyboardEvent) {
  const key = borrowKey.value;
  if (step > 0 && key && borrowed.value?.key !== key) return void borrowPrompts(key);
  const next = historyAt.value + step;
  if (next < -1 || next >= history.value.length || (step < 0 && historyAt.value < 0)) return;
  event.preventDefault();
  showRecalled(next);
}
function showRecalled(at: number) {
  if (at >= history.value.length) return;
  historyAt.value = at;
  const text = at < 0 ? "" : history.value[at];
  draft.value.text = text;
  nextTick(() => input.value?.setSelectionRange(text.length, text.length));
}
watch(() => draft.value.text, (text) => {
  if (historyAt.value >= 0 && text !== history.value[historyAt.value]) historyAt.value = -1;
});
watch(draft, () => (historyAt.value = -1));

/** Use structured scopes first. Older engines append the same details as text. */
const scopes = computed(() => {
  const request = approval.value;
  if (!request) return null;
  if (request.preview) return request.preview;
  const tail = request.summary.trimEnd().split("\n");
  const take = (prefix: string) => tail.at(-1)?.startsWith(prefix) ? tail.pop()!.slice(prefix.length) : null;
  const unavailableReason = take("Reusable approval unavailable: ");
  const project = take("Project: ");
  const session = take("Session: ");
  return { project, session, unavailableReason };
});
const ONE_TIME_TOOLS = new Set(["request_directory", "request_sensitive_directory", "batch"]);
const oneTime = computed(() => {
  const request = approval.value;
  const scope = scopes.value;
  return !request || !scope || ONE_TIME_TOOLS.has(request.tool) || (!scope.session && !scope.project);
});
// The engine appends lifetime copy to each matcher. Never describe one grant with the other’s matcher.
const sessionMatch = computed(() => scopes.value?.session?.split(" Lifetime:")[0]);
const projectMatch = computed(() => scopes.value?.project?.split(" Lifetime:")[0]);
const sharedMatch = computed(() => sessionMatch.value === projectMatch.value ? sessionMatch.value : null);
const scopeToggle = ref<HTMLButtonElement | null>(null);
const scopeOptions = ref<HTMLElement | null>(null);
function closeScope(event: KeyboardEvent) {
  if (!scopeOpen.value || event.isComposing) return;
  event.stopPropagation();
  scopeTarget.value = null;
  scopeToggle.value?.focus();
}
function requestSummary(request: Approval | null) {
  if (!request?.preview) return request?.summary;
  const { session, project, unavailableReason, undo } = request.preview;
  const suffix = [undo && `Undo: ${undo}`, session && `Session: ${session}`, project && `Project: ${project}`,
    unavailableReason && `Reusable approval unavailable: ${unavailableReason}`].filter(Boolean).join("\n");
  return suffix && request.summary.endsWith(`\n${suffix}`) ? request.summary.slice(0, -suffix.length - 1) : request.summary;
}
const approvalSummary = computed(() => requestSummary(approval.value));
/** The folder a directory request names, from its "Canonical directory:" line. */
const requestedFolder = computed(() => {
  if (!approval.value?.tool.includes("directory")) return null;
  return /^Canonical directory: (.+)$/m.exec(approval.value.summary)?.[1]?.trim() ?? null;
});
// Request ids are local to a worker. Keep successful answers locked until the engine
// removes them, even if another member of an Allow all batch disappears first.
function requestKey(request: Approval) {
  return JSON.stringify([props.snap.workspace.root, props.snap.sessionId, props.snap.engineId, request.approvalId]);
}
const approvalKey = computed(() => approval.value && requestKey(approval.value));
const batchKey = computed(() => JSON.stringify(props.snap.approvals.map(requestKey)));
const answering = ref(new Map<string, symbol>());
const pendingAnswer = computed(() => !!approvalKey.value && answering.value.has(approvalKey.value));
const batchPending = computed(() => props.snap.approvals.some(request => answering.value.has(requestKey(request))));
watch(batchKey, () => {
  const visible = new Set(props.snap.approvals.map(requestKey));
  for (const key of answering.value.keys()) if (!visible.has(key)) answering.value.delete(key);
});
const card = ref<HTMLElement | null>(null);
function answer(event: Event, decision: Decision, all = false) {
  const snap = props.snap;
  const current = snapshot.value;
  // A decision cannot reach an engine that has ended or failed; the card stays visible so the
  // request is not lost, but nothing is sent until Dial reconnects.
  if (offline.value || !approval.value || !sameSessionWorker(current, snap) || (all ? batchPending.value : pendingAnswer.value)) return;
  // A detached control must never answer its replacement.
  if (event.currentTarget instanceof Element && !card.value?.contains(event.currentTarget)) return;
  if (current.approvals[0]?.approvalId !== approval.value.approvalId || (all &&
    JSON.stringify(current.approvals.map(requestKey)) !== batchKey.value)) return;
  const restoreFocus = card.value?.contains(document.activeElement) && (all || snap.approvals.length === 1);
  scopeTarget.value = null;
  const token = Symbol();
  for (const request of all ? [...snap.approvals] : [approval.value]) {
    const key = requestKey(request);
    if (answering.value.has(key)) continue;
    answering.value.set(key, token);
    void engine.approve(snap, request.approvalId, decision).then(ok => {
      if (!ok && answering.value.get(key) === token) answering.value.delete(key);
    });
  }
  if (restoreFocus) input.value?.focus({ preventScroll: true });
}
const approvalAction = computed(() => approval.value && approvalActionFor(approval.value.tool));
/** Where a push, publish or deletion would land. The command may still name another place itself. */
const place = ref<{ key: string; branch: string | null } | null>(null);
watch(approvalKey, async key => {
  place.value = null;
  const request = approval.value;
  if (!key || !request || !needsPlace(request.tool, request.summary)) return;
  place.value = { key, branch: null };
  const branch = await workspaceGitApi.branches(props.snap.workspace.root).then(info => info?.current ?? null, () => null);
  if (place.value?.key === key) place.value = { key, branch };
}, { immediate: true });
const scopeTarget = ref<string | null>(null);
const scopeOpen = computed(() => !!scopeTarget.value && scopeTarget.value === approvalKey.value && !oneTime.value);
watch([approvalKey, oneTime], () => { scopeTarget.value = null; });
function toggleScope(event: Event) {
  if (offline.value || pendingAnswer.value || oneTime.value || !card.value?.contains(event.currentTarget as Node)) return;
  scopeTarget.value = scopeOpen.value ? null : approvalKey.value;
  // Expand above the trigger so a second click cannot grant a persistent permission.
  if (scopeOpen.value) void nextTick(() => scopeOptions.value?.focus());
}
function remember(event: Event, decision: "project" | "always") {
  if (!scopeOpen.value || !(decision === "project" ? scopes.value?.project : scopes.value?.session)) return;
  answer(event, decision);
}
/** Only offer destinations other than the primary send button. Files can't go in a note. */
const sendAlternatives = computed(() => {
  const items: MenuItem[] = [];
  if (steering.value && canQueue.value) items.push({ label: "Queue for next turn", hint: queueKey.value, run: () => void queueDraft() });
  if (!steering.value && ready.value && canNote.value) items.push({ label: "Send note now", run: () => void send(true) });
  if (canSendToWorker.value) items.push({ label: "Send to independent worker", run: () => void sendToWorker() });
  return items;
});
function noteMenu(event: MouseEvent) {
  openMenu(event, sendAlternatives.value, event.currentTarget as HTMLElement);
}
const mac = computed(() => props.snap.platform === "macos");
const denyKey = computed(() => denyKeyLabel(mac.value));
function onApprovalKey(event: KeyboardEvent) {
  if (!approval.value || event.defaultPrevented) return;
  // Consume native button activation on held or composing keys.
  if ((event.repeat || event.isComposing) && (event.key === "Enter" || event.key === " ") &&
    event.target instanceof Node && card.value?.contains(event.target)) {
    event.preventDefault();
    event.stopPropagation();
    return;
  }
  if (!isDenyKey(event, mac.value) || !decisionOwnsKeys(card.value, !hasContent.value)) return;
  event.preventDefault();
  event.stopPropagation();
  if (!event.repeat) answer(event, "deny");
}
// Capture, so the sidebar's ⌫ (delete the picked sessions) never sees it.
onMounted(() => window.addEventListener("keydown", onApprovalKey, true));
onUnmounted(() => window.removeEventListener("keydown", onApprovalKey, true));

/** With a type open whose own conversation is not the one on screen, where a prompt goes. */
const sendingTo = computed(() => {
  if (!ui.typeOpen) return null;
  const open = types.list.find((t) => t.id === ui.typeOpen);
  if (!open || (ui.typeMode === "chat" && typeSessionOnScreen())) return null;
  return `${open.icon ?? ""} ${open.name}`.trim();
});
watch(() => draft.value.text, () => { selected.value = 0; slashDismissed.value = false; });
watch(() => ui.focusComposer, focus);
onMounted(focus);
</script>

<template>
  <footer class="dock">
    <div class="column">
      <!-- Replace permission controls immediately: leaving cards must never answer a new request. -->
      <section v-if="approval" :key="approvalKey" ref="card" class="card approval" @keydown.esc="closeScope" aria-label="Permission request" :aria-busy="pendingAnswer">
        <div class="request-details">
          <div class="card-head" role="alert" aria-live="assertive">
            <span class="card-icon"><Icon name="shield" :size="14" /></span>
            <span v-if="requestedFolder">{{ approval.tool === 'request_sensitive_directory' ? 'Allow protected-file access in' : 'Give Dial access to' }} <strong class="mono">{{ requestedFolder }}</strong>?</span>
            <span v-else-if="approvalAction">Allow Dial to <strong>{{ approvalAction }}</strong>? <span class="tool-id mono">{{ approval.tool }}</span></span>
            <span v-else>Allow <strong>{{ approval.tool }}</strong>?</span>
          </div>
          <p v-if="place" class="place"><Icon name="folder" :size="13" /> In <strong>{{ snap.workspace.name }}</strong><template v-if="place.branch"> on branch <strong class="mono">{{ place.branch }}</strong></template></p>
          <pre v-if="approvalSummary" class="summary">{{ approvalSummary }}</pre>
          <p v-if="approval.preview?.undo" class="once-note undo-note">{{ approval.preview.undo }}</p>
          <p v-if="approval.preview?.unavailableReason" class="once-note">{{ approval.preview.unavailableReason }}</p>
          <p v-if="offline" class="once-note" role="status">Dial is not connected, so this request can’t be answered.</p>
          <!-- Only offer batch approval alongside the queue it applies to. -->
          <div v-if="!scopeOpen && snap.approvals.length > 1" class="waiting">
            <p :id="coversId" class="waiting-head">{{ snap.approvals.length - 1 }} more waiting<span class="covers"> · “Allow all” covers the request above and {{ snap.approvals.length === 2 ? 'this one' : 'these' }}</span></p>
            <ol :aria-label="`${snap.approvals.length - 1} more waiting`">
              <li v-for="other in snap.approvals.slice(1)" :key="requestKey(other)">
                <details>
                  <summary><strong>{{ approvalActionFor(other.tool) ?? other.tool }}</strong> <span>{{ summaryLine(other.summary) }}</span></summary>
                  <pre v-if="other.summary.includes('\n')" class="summary">{{ requestSummary(other) }}</pre>
                  <p v-if="other.preview?.undo" class="once-note undo-note">{{ other.preview.undo }}</p>
                </details>
              </li>
            </ol>
          </div>
        </div>
        <div v-if="scopeOpen" ref="scopeOptions" tabindex="-1" class="actions scope-options" role="group" aria-label="Always allow">
          <p v-if="sharedMatch" class="once-note">Allow without asking: {{ sharedMatch }}</p>
          <button v-if="scopes?.session" class="btn btn-secondary" :disabled="offline" @click="remember($event, 'always')">
            For this chat <small>Not saved</small>
            <span v-if="!sharedMatch">{{ sessionMatch }}</span>
          </button>
          <button v-if="scopes?.project" class="btn btn-secondary" :disabled="offline" @click="remember($event, 'project')">
            For this project <small>Saved until revoked</small>
            <span v-if="!sharedMatch">{{ projectMatch }}</span>
          </button>
        </div>
        <div class="actions">
          <button v-if="canApproveOnce" :disabled="pendingAnswer || offline" class="btn btn-primary" title="Allow this request (Enter while the button has focus)" @click="answer($event, 'allow')">Allow once<kbd class="key" aria-hidden="true">↩</kbd></button>
          <button v-if="canDeny" class="btn btn-danger deny" :title="`Deny this request (${denyKey})`" :aria-keyshortcuts="mac ? 'Meta+Backspace' : 'Control+Backspace'" :disabled="pendingAnswer || offline" @click="answer($event, 'deny')">Deny<kbd class="key" aria-hidden="true">{{ denyKey }}</kbd></button>
          <div class="alternatives">
            <button v-if="!scopeOpen && snap.approvals.length > 1" class="btn btn-secondary" :title="`Allow each of the ${snap.approvals.length} waiting requests once`" :aria-describedby="coversId" :key="batchKey" :disabled="batchPending || offline" @click="answer($event, 'allow', true)">
              Allow all {{ snap.approvals.length }} once
            </button>
            <button
              v-if="!oneTime" ref="scopeToggle"
              class="btn btn-secondary"
              title="Choose how long to remember permission for matching requests"
              :aria-expanded="scopeOpen" :disabled="pendingAnswer || offline"
              @click="toggleScope"
            >
              {{ scopeOpen ? "Fewer options" : "Always allow…" }}
            </button>
            <span v-else-if="!approval.preview?.unavailableReason" class="once-note">Applies to this request only</span>
          </div>
        </div>
      </section>

      <!-- A leaving question must not push Stop offscreen when another decision arrives. -->
      <QuestionCard v-if="snap.question" :key="`${questionOwner(snap)}:${snap.question.id}`" :snap="snap" :question="snap.question" />
      <section v-if="queue.items.length" class="queue card" aria-label="Follow-up queue">
        <strong>{{ queue.paused ? 'Queue paused' : 'Queued follow-ups' }}</strong>
        <p v-if="queue.recovered" class="faint queue-recovery">Restored after restart. Check the transcript before sending a follow-up that may already have been sent.</p>
        <p v-else class="faint queue-recovery">{{ queue.paused ? 'Check the chat before continuing this queue.' : 'Follow-ups send after this turn while this chat is open. Switching chats pauses the queue.' }}</p>
        <div v-for="(item, i) in queue.items" :key="item.id" class="queue-row">
          <span class="order" aria-hidden="true">{{ i + 1 }}</span>
          <span class="truncate" :title="item.text">{{ item.text || 'File prompt' }}{{ item.attachments.length ? ` · ${item.attachments.length} file${item.attachments.length === 1 ? '' : 's'}` : '' }}</span>
          <template v-if="queue.items.length > 1">
            <button class="icon-btn" title="Send earlier" aria-label="Move queued prompt earlier" :disabled="i === 0 || queueBusy" @click="moveQueued(snap, item.id, -1)"><Icon name="chevronUp" :size="14" /></button>
            <button class="icon-btn" title="Send later" aria-label="Move queued prompt later" :disabled="i === queue.items.length - 1 || queueBusy" @click="moveQueued(snap, item.id, 1)"><Icon name="chevronDown" :size="14" /></button>
          </template>
          <button v-if="snap.turnRunning && item.text && !item.attachments.length" class="icon-btn" title="Send now to the running turn" aria-label="Send queued prompt now" :disabled="queueBusy || snap.connection.state !== 'live'" @click="steerQueued(snap, item.id)"><Icon name="send" :size="14" /></button>
          <button class="icon-btn" title="Edit queued prompt" aria-label="Edit queued prompt" :disabled="queue.saving || queue.sending || !ready" @click="editQueued(snap, item.id)"><Icon name="pencil" :size="14" /></button>
          <button class="icon-btn" title="Remove queued prompt" aria-label="Remove queued prompt" :disabled="queue.saving || queue.sending" @click="removeQueued(snap, item.id)"><Icon name="cross" :size="14" /></button>
        </div>
        <div class="actions" v-if="!snap.turnRunning || queue.paused">
          <button v-if="!snap.turnRunning" class="btn btn-secondary" :disabled="!queueReady" @click="sendQueuedNext(snap)">Send next</button>
          <button v-if="queue.paused && (snap.turnRunning || queue.items.length > 1)" class="btn btn-secondary"
            :disabled="snap.turnRunning ? queueBusy || snap.connection.state !== 'live' : !queueReady"
            @click="resumeQueue(snap)">{{ snap.turnRunning ? 'Resume after this turn' : 'Resume queue' }}</button>
        </div>
      </section>
      <Transition name="pop">
        <VoicePanel v-if="voiceActive || snap.voice.companionWake || snap.voice.wakeEnabled"
          :key="JSON.stringify([snap.workspace.root, snap.engineId, snap.sessionId])"
          :voice="snap.voice" :turn-running="snap.turnRunning" @edit="editHeard" />
      </Transition>
      <VoiceSetupPrompt :setup="desktopVoiceSetup" />
      <section v-if="snap.localLoadFailure && snap.connection.state === 'live'" class="card" aria-label="Model load failed">
        <div class="card-head" role="alert"><Icon name="chip" :size="16" /><strong class="truncate" :title="snap.localLoadFailure.modelId">Couldn’t load {{ snap.localLoadFailure.modelId.split(/[\\/]/).pop() }}</strong></div>
        <p v-if="localFailureAdvice(snap.localLoadFailure.error)">{{ localFailureAdvice(snap.localLoadFailure.error)?.summary }} {{ localFailureAdvice(snap.localLoadFailure.error)?.action }}</p>
        <pre class="summary">{{ snap.localLoadFailure.error }}</pre>
        <div class="actions">
          <button class="btn btn-secondary" :disabled="!snap.canSend || snap.turnRunning" @click="engine.setModel(snap, snap.localLoadFailure.provider, snap.localLoadFailure.modelId)">Retry load</button>
          <button class="btn btn-secondary" @click="ui.modelPickerOpen = true">Choose another model</button>
        </div>
      </section>
      <LoopStatus />
      <div class="composer" :class="{ dropping, offline }" @click="input?.focus()">
        <div ref="surface" class="composer-surface" aria-hidden="true"></div>
        <div v-if="dropping" class="drop-hint"><Icon name="file" :size="16" /> Drop files to attach</div>
        <ChatLive ref="chatLive" :snap="snap" :draft-busy="hasContent || !ready" :blocked="!!ui.typeOpen || !!typeIdFor(snap.sessionId) || snap.sessionId === snap.collabSessionId || !!queue.items.length || queue.sending" />
        <div v-if="sharing && draft.text.trimStart().startsWith('/')" class="caption">Stop Live to use slash commands.</div>
        <Transition name="pop">
          <div v-if="slash.length" class="slash" @click.stop>
            <div class="slash-head">Commands</div>
            <button v-for="(c, i) in slash" :key="c.name" class="slash-row" :class="{ active: i === selected, off: !c.run && !c.insert }" :aria-disabled="!c.run && !c.insert" :title="c.reason ?? (c.usage ? `${c.name} ${c.usage}` : '')" @click="runCommand(c)" @mouseenter="selected = i">
              <span class="mono">{{ c.name }}<span v-if="c.usage" class="usage">{{ ` ${c.usage}` }}</span></span>
              <span class="slash-detail truncate">{{ c.detail }}</span>
              <span v-if="c.kind !== 'desktop'" class="kind" :class="c.kind">{{ c.kind === 'terminal' ? 'Terminal' : c.kind === 'skill' ? 'Skill' : 'Custom' }}</span>
            </button>
            <div class="slash-foot"><kbd>↑</kbd><kbd>↓</kbd> choose <kbd>Tab</kbd> complete <kbd>Enter</kbd> run</div>
          </div>
        </Transition>
        <div v-if="mentionOpen" class="slash" :aria-busy="searching" aria-label="Matching files and connectors" @mousedown.prevent @click.stop>
          <div class="slash-head">{{ searching ? 'Searching files…' : 'Files and connectors' }}</div>
          <button v-for="(match, i) in matches" :key="`${match.connector}:${match.name}`" class="slash-row file-row" :disabled="searching" :class="{active: !searching && i === selected}" @click="pickMention(i)" @mouseenter="selected = i">
            <Icon :name="match.connector ? 'chip' : 'file'" :size="13" />
            <span class="mono truncate">{{ match.name }}</span><span v-if="match.connector">Connector</span>
          </button>
          <div class="slash-foot"><template v-if="!searching"><kbd>↑</kbd><kbd>↓</kbd> choose <kbd>Tab</kbd> insert </template> <kbd>Esc</kbd> dismiss</div>
        </div>
        <TransitionGroup tag="div" name="attachment" class="thumbs" :key="JSON.stringify([snap.workspace.root, snap.sessionId])"
          role="group" aria-label="Attachments" @click.stop @before-leave="(el: Element) => el.setAttribute('inert', '')">
          <AttachmentChip v-for="a in draft.attachments" :key="a.key" :name="a.name" :url="a.url" :path="a.path" @remove="removeAttachment(a.key)" />
          <button v-if="pasted" key="paste" type="button" class="file-chip paste-chip" title="Select pasted text in the prompt" @click="selectPaste">
            <Icon name="copy" :size="14" /> Pasted text · {{ pasted.text.split('\n').length }} {{ pasted.text.includes('\n') ? 'lines' : 'line' }}
          </button>
        </TransitionGroup>
        <div v-if="mediaAttached.length" class="media-missing" :role="mediaMissing.length ? 'status' : undefined" @click.stop>
          <template v-if="!mediaNative && mediaMissing.some((t) => t.id === 'ffmpeg')">
            <Icon name="help" :size="13" />
            <span>Dial can't look inside video or audio until FFmpeg is installed.</span>
          </template>
          <label v-else class="media-toggle" :title="mediaNative ? 'This model takes the audio or video itself; files over 14 MiB are re-encoded smaller with FFmpeg, and only recordings too long for that get frames and a transcript instead' : snap.model?.acceptsImages === false ? 'This model cannot view images, so only speech is transcribed' : 'Frames go to the model as images; the transcript is saved next to the file'">
            <input type="checkbox" :checked="mediaAttached.some((a) => !a.skipMedia)" @change="setMediaPrepare(($event.target as HTMLInputElement).checked)" />
            {{ mediaLabel }}
          </label>
          <button v-if="!mediaNative && mediaMissing.length" :disabled="reviewingMedia || !!mediaTools.installing" @click="installMediaTools(mediaMissing)">
            {{ mediaTools.progress || (reviewingMedia ? 'Reviewing setup…' : 'Set up recording support…') }}
          </button>
          <button v-if="canInvestigateRecording" type="button" title="Draft an investigation prompt using this recording and any supporting files"
            :disabled="draft.text.includes(RECORDING_INVESTIGATION)" @click="addToPrompt(RECORDING_INVESTIGATION)">
            Investigate this recording
          </button>
        </div>
        <textarea
          ref="input"
          v-model="draft.text"
          aria-label="Prompt"
          data-prompt
          rows="1"
          spellcheck="true"
          autocorrect="off"
          autocapitalize="off"
          :placeholder="draft.pending ? 'Write your next message…' : snap.turnRunning ? queuesFirst || draft.attachments.length ? 'Queue a follow-up…' : 'Add a note; Dial reads it at its next step…' : ui.typeOpen ? `Ask Dial to change ${types.list.find((t) => t.id === ui.typeOpen)?.name ?? 'this type'}…` : offered ? offered : snap.entries.length ? 'Message Dial…' : 'What would you like to do?'"
          :readonly="draft.sending && !draft.pending"
          @keydown="onKey"
          @input="trackCaret" @click="trackCaret" @select="trackCaret" @keyup.left="trackCaret" @keyup.right="trackCaret"
        />
        <div v-if="typedHint && !slash.length && !mentionOpen" class="submitting typed-hint" role="status">{{ typedHint }}</div>
        <div v-if="draftStatus" class="submitting" role="status">{{ draftStatus }}</div>
        <div v-if="sendingTo" class="sending-to" :title="`Prompts go to ${sendingTo}'s own chat, not the chat that was on screen`">
          Sending to <strong class="truncate">{{ sendingTo }}</strong>
        </div>
        <div class="bar" @click.stop>
          <div class="setup-group" role="group" aria-label="Attachments and chat settings">
            <button
              ref="addButton"
              type="button"
              class="attach"
              aria-label="Add files and more"
              aria-haspopup="menu"
              :aria-expanded="!!ui.menu && ui.menu.anchor === addButton"
              :title="`Add files, voice, screen sharing and more. ${attachmentHelp}`"
              @click="addMenu"
              @contextmenu="addMenu"
            >
              <Icon name="plus" :size="17" />
            </button>
            <ModelPicker ref="modelPicker" :snap="snap" />
            <ApprovalMenu ref="approvalMenu" :snap="snap" @modes="modelPicker?.showModes()" />
            <IdentityPicker ref="identityPicker" :snap="snap" />
          </div>
          <!-- One short hint in leftover room (the rest is in its tooltip and the ⌘/ sheet); when it doesn't fit it wraps out of sight instead of pushing the send button onto its own row. -->
          <span class="hint-slot" v-if="!typedHint">
            <span v-if="offered" class="keyhint" title="Press → to put this suggestion in the box; it is not sent"><kbd>→</kbd> use suggestion</span>
            <span v-else-if="showQueueShortcut" class="keyhint always" title="Enter sends a note that Dial reads at its next step in this turn"><kbd>{{ queueKey }}</kbd> queue</span>
            <span v-else-if="!draft.sending && !snap.turnRunning && hasContent && !slash.length && !mentionOpen" class="keyhint" title="Enter sends; Shift+Enter starts a new line"><kbd>⇧ Enter</kbd> new line</span>
          </span>
          <div class="action-group" role="group" aria-label="Context, capture and sending">
            <ContextMeter
              ref="contextMeter"
              v-if="snap.context || snap.connection.state === 'live'"
              :key="JSON.stringify([snap.workspace.root, snap.sessionId, snap.model?.modelId, snap.model?.provider])"
              :context="snap.context"
              :live="snap.connection.state === 'live'"
              :snap="snap"
              :can-compact="canCompact(snap)"
              :local="snap.model?.local ?? false"
              @compact="engine.compact(snap)"
            />
            <PrivacyIndicator ref="privacy" :snap="snap" />
            <div v-if="replay?.enabled && !replay.capture_paused" class="replay-control" :class="{ dismissed: replayHintDismissed }"
              @mouseenter="revealReplayHint" @focusin="revealReplayHint">
              <button type="button" class="attach action-label replay" aria-label="Attach screen replay"
                :aria-describedby="replayHintId" :aria-disabled="!replay.recording || savingReplay"
                @click="saveReplay" @keydown.esc.stop="replayHintDismissed = true">
                <Icon name="replay" :size="15" /><span>Replay</span>
              </button>
              <div :id="replayHintId" class="replay-hint" role="tooltip">
                <strong>Screen replay is on</strong>
                <ul>
                  <li>Screen history: {{ replay.error ? 'Unavailable' : replay.frames ? 'Available' : 'Waiting for frames' }}</li>
                  <li>System audio: {{ replayAudioStatus(replay.audio, replay.audio_error, replay.audio_secs) }}</li>
                  <li>Microphone: {{ replayAudioStatus(replay.microphone, replay.microphone_error, replay.microphone_secs) }}</li>
                </ul>
                <span v-if="replayExample">Try asking “{{ replayExample }}”</span>
                <span v-if="replay.recording">Click to attach the replay.</span>
              </div>
            </div>
            <button
              v-if="snap.connection.state === 'live' || voiceActive || wakeStatus"
              :disabled="voiceBlocked"
              type="button"
              class="attach action-label mic"
              :class="{ 'wake-listening': wakeStatus }"
              :aria-description="wakeStatus || undefined"
              aria-label="Voice mode"
              :aria-pressed="voiceActive"
              :title="[wakeStatus, voiceActive ? 'End voice mode' : 'Talk to Dial using the microphone'].filter(Boolean).join(' — ')"
              @click="toggleVoice"
            >
              <Icon name="mic" :size="16" /><span aria-hidden="true">{{ voiceActive ? 'End' : 'Talk' }}</span>
            </button>
            <button
              v-if="snap.connection.state === 'live' || snap.voice.spokenReplies"
              type="button"
              class="attach action-label speech-toggle"
              aria-label="Read replies aloud in this chat"
              :aria-pressed="!!snap.voice.spokenReplies"
              :title="snap.voice.spokenReplies ? 'Dial reads replies aloud in this chat. Click to stop.' : 'Read replies aloud in this chat'"
              @click="engine.voiceMute(snap, !!snap.voice.spokenReplies)"
            >
              <Icon :name="snap.voice.spokenReplies ? 'volume' : 'volumeOff'" :size="16" /><span aria-hidden="true">Read aloud</span>
            </button>
            <div class="send-group">
              <span v-if="snap.turnRunning || awaitingTurn(snap)" class="turn-state">
                <span role="status">{{ turnStatus }}</span>
                <button class="stop" :title="`${turnStatus} · Stop the running turn (Esc)`" aria-label="Stop the running turn" aria-keyshortcuts="Escape" :disabled="!!queue.stopping" @click="stopTurn(snap)">
                  <Icon name="stop" :size="12" /> {{ queue.stopping ? 'Stopping…' : 'Stop' }}
                </button>
              </span>
              <span v-if="steering || (!sharing && hasContent && snap.turnRunning && snap.sessionId && snap.connection.state === 'live')" class="split">
                <button v-if="steering" class="send labeled" :disabled="!canSend" :title="showQueueShortcut ? `Send note now (Enter) · Queue for next turn (${queueKey})` : 'Send note now (Enter)'" @click.stop="send()">Send note</button>
                <button v-else
                  class="send labeled"
                  aria-label="Queue for next turn" :disabled="!canQueue"
                  :title="queuesFirst ? 'Queue for when Dial finishes (Enter)' : 'Queue for the next turn (Enter): files can\'t go in a note'"
                  @click.stop="queueDraft"
                >
                  Queue<span> for next turn</span>
                </button>
                <button
                  class="send caret"
                  v-if="sendAlternatives.length"
                  :title="steering && canQueue ? `More ways to send (queue: ${queueKey})` : 'More ways to send'"
                  aria-label="More ways to send"
                  aria-haspopup="menu"
                  @click.stop="noteMenu"
                >
                  <Icon name="chevronDown" :size="12" />
                </button>
              </span>
              <button
                v-else-if="!snap.turnRunning"
                class="send"
                :disabled="!canSend"
                title="Send (Enter)"
                aria-label="Send"
                @click.stop="send()"
              >
                <Icon name="arrowUp" :size="16" />
              </button>
            </div>
          </div>
        </div>
      </div>
      <div v-if="caption" class="caption" :class="{ connecting: snap.historyLoading }" role="status">
        <span class="truncate">{{ caption }}</span>
      </div>
    </div>
    <CommandPanel />
  </footer>
</template>

<style scoped src="./fileChip.css"></style>
<style scoped>
.dock {
  position: relative;
  flex: none;
  padding: 0 var(--space-xl) var(--space-lg);
  scrollbar-gutter: stable both-edges;
}
.column {
  max-width: var(--content);
  margin: 0 auto;
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
}
/* Simultaneous decisions share the remaining height. Shrink their scrollable
   contents, never the prompt or the Stop button below them. */
.column:has(> .card.question) {
  max-height: calc(100dvh - var(--topbar) - var(--space-lg));
}
.column > .card.question { min-height: 0; }
.column:has(> .card.question) > .approval { min-height: 140px; overflow: auto; }
/* Reserve the first queued summary or scope preview above the decision buttons. */
.column:has(> .card.question) > .approval:has(.waiting) { min-height: 196px; }
.column:has(> .card.question) > .approval:has(.scope-options) { min-height: 216px; }
.column:has(> .card.question) > .approval .summary {
  margin-top: var(--space-xs);
  padding-block: var(--space-xs);
}
.column:has(> .card.question) > .approval .waiting {
  display: flex;
  gap: var(--space-sm);
  margin-top: var(--space-xs);
}
.column:has(> .card.question) > .approval .waiting-head { flex: none; line-height: inherit; }
.column:has(> .card.question) > .approval .waiting ol { min-width: 0; }
.column:has(> .card.question) > .approval .covers { display: none; }
.column:has(> .card.question) > .composer { flex: none; }
.card {
  padding: var(--space-md) var(--space-md-lg);
  border-radius: var(--radius-md);
  background: var(--glass);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  border: var(--edge) solid var(--ink);
}
.card.approval {
  container: approval / inline-size;
  display: flex;
  flex-direction: column;
  /* At least 160px, so the decision stays readable; below about 520px of window height (200% zoom
     of a laptop window) a 250px floor left the conversation a sliver too short to scroll to. */
  max-height: min(56vh, max(160px, 100vh - 270px));
  overflow-wrap: anywhere;
  border-color: color-mix(in srgb, var(--warning) 45%, var(--border-strong));
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--warning) 10%, transparent), 0 8px 28px rgb(0 0 0 / 22%);
}
/* A request right above the prompt box joins it as one panel: no gap, one shared edge, so the
   two read as "answer this, or type instead" and take less height than two floating cards.
   A question joins it the same way, in its own neutral edge. */
.card.approval:has(+ .composer),
.card.question:has(+ .composer) {
  margin-bottom: calc(-1 * var(--space-sm));
  border-bottom: none;
  border-bottom-left-radius: 0;
  border-bottom-right-radius: 0;
  box-shadow: none;
}
.card:is(.approval, .question) + .composer { padding-top: var(--space-sm-md); }
/* Keep the joined edge neutral when focus moves between the card and prompt. */
.card:is(.approval, .question) + .composer .composer-surface {
  border-color: var(--border-strong);
  border-top-color: var(--border);
  border-top-left-radius: 0;
  border-top-right-radius: 0;
  box-shadow: var(--shadow-soft);
}
.card.approval + .composer .composer-surface {
  border-color: color-mix(in srgb, var(--warning) 45%, var(--border-strong));
  border-top-color: var(--border);
}
.request-details { overflow: auto; min-height: 64px; }
.card-icon {
  flex: none;
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: color-mix(in srgb, var(--warning) 16%, transparent);
  color: var(--warning);
}
.card-head {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  font-size: var(--text-md);
  color: var(--text-muted);
}
.card-head strong {
  font-weight: 600;
  color: var(--text);
}
.once-note { margin: var(--space-xs) 0 0; align-self: center; font-size: var(--text-sm); color: var(--text-muted); }
.actions .key {
  margin-left: var(--space-xs-sm);
  padding: 0 var(--space-xs);
  border: 0;
  background: color-mix(in srgb, currentColor 14%, transparent);
  color: inherit;
  font-size: var(--text-xs);
  opacity: 0.7;
}
.sending-to {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  max-width: 220px;
  margin-left: var(--space-xs);
  padding: var(--space-xxs) var(--space-sm);
  border-radius: 999px;
  border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
  color: var(--text-muted);
  font-size: var(--text-xs);
  white-space: nowrap;
}
.sending-to strong { min-width: 0; color: var(--accent); font-weight: 600; }
.waiting { margin-top: var(--space-sm); font-size: var(--text-sm); color: var(--text-muted); }
.place { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-xs); margin: var(--space-xs) 0 0; font-size: var(--text-sm); color: var(--text-muted); }
.place strong { color: var(--text); font-weight: 600; }
.waiting-head { margin: 0; color: var(--text-faint); line-height: 24px; }
.waiting ol { margin: 0; padding: 0; list-style: none; max-height: 120px; overflow-y: auto; }
.waiting summary { cursor: pointer; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.waiting details[open] summary { white-space: normal; overflow-wrap: anywhere; }
.waiting summary:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
.waiting summary::first-letter { text-transform: uppercase; }
.waiting strong { font-weight: 600; color: var(--text); }
.waiting .summary { max-height: none; }
.card-head .mono { font-family: var(--font-mono); font-weight: 500; overflow-wrap: anywhere; }
.card-head .tool-id { margin-left: var(--space-xs); font-size: var(--text-xs); color: var(--text-faint); }
.summary {
  margin: var(--space-sm) 0 0;
  padding: var(--space-sm) var(--space-md);
  border-radius: var(--radius-sm);
  background: var(--bubble);
  font: var(--text-mono) / 1.55 var(--font-mono);
  color: var(--text-muted);
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 160px;
  overflow: auto;
  user-select: text;
  -webkit-user-select: text;
}
.actions {
  display: flex;
  gap: var(--space-xs-sm);
  margin-top: var(--space-sm-md);
  flex-wrap: wrap;
}
.alternatives { display: flex; flex-wrap: wrap; justify-content: flex-end; margin-left: auto; gap: var(--space-xs-sm); }
.scope-options {
  border-top: 1px solid var(--border);
  padding-top: var(--space-xs-sm);
  overflow: auto;
  min-height: 70px;
  max-height: max(100px, 23vh);
}
.scope-options .btn {
  flex-wrap: wrap;
  justify-content: flex-start;
  white-space: normal;
  text-align: left;
  height: auto;
  min-height: var(--control-height);
  padding-block: var(--space-xs);
  max-width: 100%;
}
.scope-options .once-note, .scope-options .btn span { flex-basis: 100%; margin: 0; }
.scope-options small, .scope-options .btn span { color: var(--text-muted); font-size: var(--text-sm); }
@container approval (max-width: 500px) {
  .actions .key { display: none; }
  .actions .btn { padding-inline: var(--space-sm); }
  .actions { margin-top: var(--space-xs-sm); }
}
.composer {
  position: relative;
  isolation: isolate;
  padding: var(--space-md) var(--space-sm-md) var(--space-sm) var(--space-md-lg);
  border-radius: var(--radius-lg);
  cursor: text;
  transition: opacity var(--dur-base) var(--ease);
}
.composer-surface {
  position: absolute;
  inset: 0;
  z-index: -1;
  pointer-events: none;
  transform-origin: center bottom;
  border-radius: inherit;
  background: var(--glass);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  border: 1px solid var(--border-strong);
  box-shadow: 0 2px 8px rgb(0 0 0 / 6%);
  transition:
    border-color var(--dur-base) var(--ease),
    box-shadow var(--dur-base) var(--ease);
}
@media (prefers-contrast: more) {
  .composer-surface { background: var(--bg); }
}
.composer.offline { opacity: 0.6; }
.composer.offline .composer-surface { border-style: dashed; }
.drop-hint {
  position: absolute;
  inset: 0;
  z-index: 10;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: var(--space-sm);
  border-radius: inherit;
  background: color-mix(in srgb, var(--surface) 88%, transparent);
  color: var(--accent);
  font-weight: 500;
  pointer-events: none;
}
.thumbs {
  display: flex;
  flex-wrap: wrap;
  max-height: clamp(56px, 16vh, 132px);
  overflow-y: auto;
  padding: var(--space-xxs);
  gap: var(--space-xs-sm);
  margin-bottom: var(--space-sm-md);
  cursor: default;
}
.thumbs:empty { display: none; }
.paste-chip { display: inline-flex; align-items: center; gap: var(--space-xs-sm); padding: var(--space-xs) var(--space-sm); color: var(--text-muted); }
.paste-chip:is(:hover, :focus-visible) { color: var(--accent); }
.attachment-enter-active,
.attachment-leave-active {
  transition: transform var(--dur-base) var(--ease), opacity var(--dur-base) var(--ease);
}
.attachment-leave-active { transition-duration: var(--dur-fast); }
.attachment-enter-from,
.attachment-leave-to { opacity: 0; transform: translateY(4px) scale(.95); }
.media-missing {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-xs-sm) var(--space-sm-md);
  padding: 0 var(--space-xxs) var(--space-xs-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.media-missing svg { flex: none; color: var(--warning); }
.media-missing button {
  padding: 3px 9px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  color: var(--text);
  font-size: var(--text-sm);
}
.media-missing button:hover:not(:disabled) { background: var(--hover); }
.media-missing button:disabled { opacity: var(--disabled); }
.media-toggle { display: inline-flex; align-items: center; gap: var(--space-xs-sm); cursor: pointer; color: var(--text); }
.media-toggle input { margin: 0; accent-color: var(--accent); }
.attach {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  transition:
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease);
}
.attach:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}
.attach:disabled {
  opacity: var(--disabled);
}
.replay-control { display: flex; }
/* Recording states read from the icon and a small live dot, not a glowing slab. */
.replay-control .replay, .composer .mic.wake-listening {
  position: relative;
  color: var(--warning);
}
.replay-control .replay::after, .composer .mic.wake-listening::after {
  content: "";
  position: absolute;
  top: 5px;
  right: 5px;
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: var(--warning);
  box-shadow: 0 0 0 2px var(--glass, var(--surface));
}
.replay-control .replay:hover { background: color-mix(in srgb, var(--warning) 12%, transparent); }
.replay[aria-disabled="true"] { cursor: default; }
.replay-hint {
  visibility: hidden;
  position: absolute;
  right: 0;
  bottom: 100%;
  z-index: 15;
  width: max-content;
  max-width: 100%;
  overflow-wrap: anywhere;
  padding: var(--space-sm) var(--space-md);
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  color: var(--text);
  font-size: var(--text-sm);
}
.replay-control:not(.dismissed):is(:hover, :focus-within) .replay-hint { visibility: visible; }
.replay-hint ul { margin: var(--space-xs) 0; padding-inline-start: 1.25em; list-style: disc; }
.replay-hint span { display: block; color: var(--text-muted); }
.action-label { display: flex; justify-content: center; gap: 4px; padding: 0 7px; width: auto; font-size: var(--text-sm); }
@container composer-bar (max-width: 720px) {
  :is(.mic, .speech-toggle) span { display: none; }
  :is(.mic, .speech-toggle) { width: 28px; padding: 0; }
}
@container composer-bar (max-width: 900px) {
  .replay span { display: none; }
  .replay { width: 28px; padding: 0; }
}
.submitting { color: var(--text-muted); font-size: var(--text-sm); }
.mic[aria-pressed="true"], .speech-toggle[aria-pressed="true"] {
  color: var(--accent);
  background: var(--active);
}
.slash {
  position: absolute;
  left: 4px;
  right: 4px;
  bottom: calc(100% + var(--pop-gap));
  z-index: 20;
  padding: var(--space-xs-sm);
  border-radius: var(--radius-lg);
  border: 1px solid var(--border-strong);
  background: color-mix(in srgb, var(--raised) 92%, transparent);
  -webkit-backdrop-filter: blur(20px);
  backdrop-filter: blur(20px);
  box-shadow: var(--shadow-pop);
}
.slash-head {
  padding: var(--space-xs) var(--space-sm-md) var(--space-xs-sm);
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--text-faint);
}
.slash-foot {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  margin-top: var(--space-xs);
  padding: var(--space-xs-sm) var(--space-sm-md) var(--space-xxs);
  border-top: 1px solid var(--border);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.slash-foot kbd { margin-left: var(--space-xs); }
.slash-foot kbd:first-child { margin-left: 0; }
.file-row {
  align-items: center;
  gap: var(--space-sm);
  color: var(--text-muted);
}
.file-row .mono { color: var(--text); font-size: var(--text-mono); }
.hint-slot {
  flex: 1 1 0;
  min-width: 0;
  height: 32px;
  display: flex;
  flex-wrap: wrap;
  align-content: flex-start;
  overflow: hidden;
}
/* Shares the first line with the hint; a hint wider than what's left wraps to the clipped second line. */
.hint-slot::before {
  content: "";
  flex: 1 0 0;
  height: 32px;
}
.keyhint {
  display: none;
  align-items: center;
  gap: var(--space-xs);
  height: 32px;
  margin-right: var(--space-sm);
  font-size: var(--text-xs);
  color: var(--text-faint);
  white-space: nowrap;
}
.turn-state { display: flex; margin-left: auto; font-size: var(--text-sm); }
.turn-state [role="status"] {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
.composer:has(textarea:focus) .keyhint, .keyhint.always { display: inline-flex; }
.slash {
  max-height: min(352px, 44vh);
  overflow-y: auto;
  -webkit-mask-image: linear-gradient(to bottom, #000 calc(100% - 16px), transparent 100%);
  mask-image: linear-gradient(to bottom, #000 calc(100% - 16px), transparent 100%);
  padding-bottom: 14px;
}
.queue { max-height: 30vh; overflow-y: auto; }
.queue-recovery { margin: 3px 0 6px; }
.queue-row { display: flex; align-items: center; gap: var(--space-xs-sm); }
.queue-row span { flex: 1; }
.queue-row .order { flex: none; min-width: 2ch; color: var(--text-faint); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
.slash-row {
  display: flex;
  align-items: center;
  gap: var(--space-md);
  width: 100%;
  padding: 8px 12px;
  border-radius: var(--radius-md);
  text-align: left;
  transition: background var(--dur-fast) var(--ease);
}
.slash-row.active,
.slash-row:hover {
  background: var(--active);
}
.slash-row .mono {
  color: var(--text-strong);
  font-weight: 500;
}
.slash-detail {
  flex: 1;
  min-width: 0;
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.slash-row .mono {
  flex: none;
}
.slash-row .usage {
  color: var(--text-faint);
}
.slash-row.off .mono,
.slash-row.off .slash-detail {
  opacity: 0.55;
}
.slash-row .kind {
  flex: none;
  align-self: center;
  padding: 0 var(--space-xs-sm);
  border-radius: 999px;
  font-size: var(--text-xs);
  line-height: 17px;
  color: var(--text-faint);
  border: 1px solid var(--border);
}
.slash-row .kind.skill {
  color: var(--accent);
  border-color: color-mix(in srgb, var(--accent) 40%, transparent);
}
.composer:where(:focus-within) .composer-surface { border-color: var(--composer-focus); }
.composer:where(:has(textarea:focus)) .composer-surface {
  box-shadow: 0 4px 16px rgb(0 0 0 / 8%);
}
.composer.dropping .composer-surface {
  border-color: var(--accent);
  border-style: dashed;
  box-shadow: 0 0 0 4px color-mix(in srgb, var(--accent) 16%, transparent);
}
@supports (field-sizing: content) {
  textarea { field-sizing: content; min-height: 1lh; }
}
textarea {
  display: block;
  width: 100%;
  max-height: clamp(3lh, 30vh, 320px);
  padding: 0 var(--space-xs-sm) 0 0;
  border: none;
  outline: none;
  resize: none;
  background: none;
  color: var(--text);
  caret-color: var(--accent);
  font: 15px/1.5 var(--font-ui);
}
@media (forced-colors: active) {
  textarea:focus-visible { outline: 2px solid Highlight; outline-offset: 2px; }
}
/* While a decision is open, even a long note must leave room for the conversation and Stop. */
.card:is(.question, .approval) ~ .composer textarea[data-prompt] { max-height: 3lh; }
.card:is(.question, .approval) ~ .queue { max-height: max(80px, 14vh); }
textarea::placeholder {
  color: var(--text-faint);
}
.bar {
  position: relative;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-xxs);
  /* Pulls the first 28px button out so its icon, not its hover box, lines up with the text. */
  margin: var(--space-sm) 0 0 -6px;
  cursor: default;
  /* ModelPicker drops its effort label when this gets narrow. */
  container: composer-bar / inline-size;
}
/* Wrap by purpose, not individual buttons. Popovers anchor to the whole bar. */
.setup-group, .action-group, .send-group {
  display: flex;
  align-items: center;
  gap: var(--space-xxs);
  max-width: 100%;
}
.action-group { flex-wrap: wrap; }
.setup-group { flex: 0 1 auto; min-width: 0; max-width: min(100%, 530px); }
/* Pickers keep their natural width so the mode sits beside the model, not mid-bar. */
.setup-group > .picker { flex: 0 1 auto; min-width: 0; }
@container composer-bar (max-width: 280px) {
  .setup-group { flex-wrap: wrap; }
  .setup-group > .picker { flex-wrap: wrap; }
}
.action-group { margin-left: auto; justify-content: flex-end; }
.send-group { flex-wrap: wrap; justify-content: flex-end; margin-left: auto; padding-inline-start: var(--space-xs); gap: var(--space-xs-sm); }
@container composer-bar (max-width: 640px) {
  .hint-slot { display: none; }
  .action-group { flex: 1 1 auto; justify-content: flex-start; }
  .action-group > .privacy, .setup-group > .id-picker { position: static; }
  .action-group :deep(.privacy-panel) { left: 0; right: auto; max-width: 100%; }
  .setup-group :deep(.id-picker .popover) { right: 0; left: auto; max-width: 100%; }
}
.send {
  display: grid;
  place-items: center;
  width: 32px;
  height: 32px;
  border-radius: 50%;
  border: 1px solid transparent;
  background: var(--accent);
  color: var(--on-accent);
  transition:
    background var(--dur-fast) var(--ease),
    color var(--dur-fast) var(--ease),
    transform var(--dur-fast) var(--ease);
}
.send.labeled { display: inline-block; white-space: nowrap; width: auto; padding: 0 var(--space-sm-md); font-size: var(--text-sm); border-radius: var(--radius-md); }
.split { display: inline-flex; gap: 1px; }
@container composer-bar (max-width: 820px) {
  .send.labeled span { display: none; }
}
@media (prefers-reduced-motion: no-preference) {
  .split, .keyhint, .drop-hint, .queue, .slash[aria-label] { animation: reveal var(--dur-base) var(--ease); }
  .split { transform-origin: right center; }
  .send:not(.labeled, .caret) > svg { animation: action-in var(--dur-base) var(--ease); }
}
@keyframes reveal {
  from { opacity: 0; transform: translateY(3px) scale(.99); }
}
@keyframes action-in {
  from { opacity: .25; transform: scale(.65); }
}
.split .send.labeled:not(:only-child) { border-radius: var(--radius-md) 0 0 var(--radius-md); }
.split .send.caret { width: 26px; border-radius: 0 var(--radius-md) var(--radius-md) 0; }
.send:active:not(:disabled) {
  transform: scale(0.92);
}
.send:hover:not(:disabled) {
  background: var(--accent-hover);
}
/* Nothing to send: a quiet neutral, not a washed-out accent. */
.send:disabled {
  background: var(--active);
  color: var(--text-faint);
}
.stop {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  padding: 0 var(--space-sm);
  height: 32px;
  border-radius: 999px;
  white-space: nowrap;
  background: var(--active);
  color: var(--text);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.stop:is(:hover, :focus-visible):not(:disabled) {
  color: var(--danger);
  background: color-mix(in srgb, var(--danger) 12%, transparent);
}
/* Status under the composer. Over a background it sits on a soft glass pill so it stays legible
 * on a busy picture; on a plain window the pill is invisible. */
.caption {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: var(--space-sm-md);
  min-width: 0;
  max-width: 100%;
  width: fit-content;
  margin-inline: auto;
  padding: var(--space-xxs) var(--space-sm-md);
  border-radius: 999px;
  background: var(--glass-soft);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.caption.connecting {
  position: absolute;
  inset: auto 0 0;
  max-width: calc(100% - 2 * var(--space-xl));
  padding-block: 0;
  line-height: 16px;
}

.pop-enter-active,
.pop-leave-active {
  transition:
    opacity var(--dur-base) var(--ease),
    transform var(--dur-base) var(--ease);
}
.pop-leave-active { pointer-events: none; transition-duration: var(--dur-fast); }
.pop-enter-from,
.pop-leave-to {
  opacity: 0;
  transform: translateY(6px) scale(0.985);
}
</style>
