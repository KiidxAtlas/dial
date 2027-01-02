<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { collabApi, desktopVoiceSetup, engine, showToast, snapshot } from "../bridge";
import VoiceSetupPrompt from './VoiceSetupPrompt.vue';
import ChatLive from '../features/companion/ChatLive.vue';
import { MAX_ATTACHMENTS } from "../attachmentFormats";
import { openMenu, ui, type MenuItem } from "../ui";
import { beginSend, draftFor } from "../drafts";
import { draftReady } from "../draftInput";
import { startupDestination } from '../startupPrompt';
import { sendInType, typeIdFor, typeSessionOnScreen, types } from "../savedTypes";
import { activeIdentityId } from "../identities";
import { canUseTaskRecipes, taskRecipes } from "../taskRecipes";
import { engineCall, engineCommands, loadEngineCommands } from "../engineTools";
import { isManualSlash, matchSlash, slashCommands, type SlashCommand } from "../slashCommands";
import { runTyped, typedAction, typedCommand } from "../commandRunner";
import CommandPanel from "./CommandPanel.vue";
import LoopStatus from "./LoopStatus.vue";
import { enqueuePrompt, queueFor, stopTurn } from "../queue";
import { awaitingTurn } from "../submissions";
import { isLegacyFunctionKey, normalizeArrowKey } from "../macKeys";
import { localFailureAdvice } from '../setupState';
import Icon from "./Icon.vue";
import { closeQuestionDraft, questionOwner } from "../questionDrafts";
import { questionKey, questionPlace } from "../questionPlace";
import QuestionCard from "./QuestionCard.vue";
import VoicePanel from "./VoicePanel.vue";
import ComposerApproval from "./ComposerApproval.vue";
import ComposerQueue from "./ComposerQueue.vue";
import ComposerAttachments from "./ComposerAttachments.vue";
import ChatSetupPrompt from './ChatSetupPrompt.vue';
import ComposerToolbar from "./ComposerToolbar.vue";
import { useComposerFiles } from "./useComposerFiles";
import { useComposerInput } from "./useComposerInput";

const props = defineProps<{ snap: OpenSnapshot }>();
// Only an authoritative empty question closes this worker's form. Switching away
// unmounts the card but leaves the previous worker's answers intact.
watch([() => questionOwner(props.snap), () => props.snap.question?.id, () => props.snap.historyLoading,
  () => props.snap.connection.state], ([owner, id, loading, state]) => {
  if (!loading && !id && (state === "live" || state === "preview")) closeQuestionDraft(owner);
}, { immediate: true });
const chatLive = ref<InstanceType<typeof ChatLive> | null>(null);
const sharing = computed(() => !!chatLive.value?.active);
const draft = computed(() => draftFor(props.snap));
const queue = computed(() => queueFor(props.snap));
const lifetime = new AbortController();
onUnmounted(() => lifetime.abort());
const toolbar = ref<InstanceType<typeof ComposerToolbar> | null>(null);
const input = ref<HTMLTextAreaElement | null>(null);
const surface = ref<HTMLElement | null>(null);
const {
  focus, trackCaret, selected, caret, matches, searching, mentionOpen, pickMention, browsable, recall,
} = useComposerInput(props, draft, input, surface);
const { dropping, pasted, chooseFiles, paste, selectPaste } = useComposerFiles(props, draft, input, focus);

/** Slash commands: the terminal's, run the desktop way (see `slashCommands.ts`), plus task recipes. */
const allCommands = computed<SlashCommand[]>(() => [
  ...slashCommands(
    { snap: props.snap, showApprovals: () => toolbar.value?.showApprovals(), showModes: () => toolbar.value?.showModes() },
    engineCommands.value,
  ),
  ...(canUseTaskRecipes(props.snap)
    ? taskRecipes().map((r) => ({ name: `/${r.id}`, detail: r.title, kind: "desktop" as const, run: () => { draft.value.text = r.prompt; } }))
    : []),
]);
watch(() => [props.snap.workspace.root, props.snap.connection.state] as const, () => void loadEngineCommands(), { immediate: true });

function warmTarget() {
  const { workspace: { root }, sessionId, model, connection, turnRunning } = props.snap;
  if (connection.state !== 'live' || turnRunning || !model?.modelId) return null;
  return { root, key: `${root}\0${sessionId ?? ''}\0${model.modelId}`, model };
}
function warmModel(root: string) {
  void engineCall('warm_local_model', {}, root).catch(() => {});
}

/** Silently pre-warm an idle Dial-managed local server as the user drafts their first prompt. */
let prewarmedKey = '';
watch(() => {
  if (draft.value.text.trim().length < 3 || props.snap.entries.length) return null;
  const target = warmTarget();
  return target?.model.managedLocal && !target.model.resident ? target : null;
}, (target, _, cleanup) => {
  if (!target || prewarmedKey === target.key) return;
  const timer = setTimeout(() => {
    prewarmedKey = target.key;
    warmModel(target.root);
  }, 600);
  cleanup(() => clearTimeout(timer));
});

/** Hosted models: reopen the connection while the user drafts, so sending does not wait for it. */
const HOSTED_WARM_MS = 20_000;
let hostedWarm: { key: string; at: number } | undefined;
watch(() => draft.value.text, text => {
  const target = warmTarget();
  if (!text.trim() || !target || target.model.managedLocal) return;
  const now = Date.now();
  if (hostedWarm?.key === target.key && now - hostedWarm.at < HOSTED_WARM_MS) return;
  hostedWarm = { key: target.key, at: now };
  warmModel(target.root);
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
const hasContent = computed(() => !!draft.value.text.trim() || draft.value.attachments.length > 0);
/** Companion's automatic updates wait for an unsent draft to it. Each edit renews the wait. */
const companionDraftRoot = computed(() => hasContent.value && props.snap.sessionId && props.snap.sessionId === props.snap.collabSessionId
  ? props.snap.workspace.root : null);
const holdUpdates = (root: string | null | undefined, drafting: boolean) => {
  if (root) void collabApi.draft(root, drafting).catch(() => {});
};
watch([companionDraftRoot, () => draft.value.text, () => draft.value.attachments.length], ([root], [before]) => {
  if (before !== root) holdUpdates(before, false);
  holdUpdates(root, true);
}, { immediate: true });
onUnmounted(() => holdUpdates(companionDraftRoot.value, false));
const ready = computed(() => draftReady(draft.value) && draft.value.attachments.length <= MAX_ATTACHMENTS);
const liveDraft = computed(() => props.snap.connection.state === 'live' && ready.value && hasContent.value);
const canQueue = computed(() => liveDraft.value && !!props.snap.sessionId && props.snap.turnRunning &&
  !queue.value.loading && !queue.value.saving && !queue.value.sending);

/** Queue and worker sends take the draft verbatim, without interpreting slash commands. */
async function sendElsewhere(destination: 'queue' | 'worker') {
  const queued = destination === 'queue';
  if (sharing.value || !liveDraft.value || (queued && !canQueue.value)) return;
  const target = draft.value;
  const text = target.text;
  const attached = [...target.attachments];
  const finish = beginSend(target);
  focus();
  let sent = false;
  try {
    sent = queued ? await enqueuePrompt(props.snap, text, attached, target)
      : await engine.sendToWorker(text, attached, { workspaceRoot: props.snap.workspace.root });
    if (sent && !queued) showToast('Sent to an independent worker');
  } finally {
    finish(sent);
  }
}
const queueDraft = () => sendElsewhere('queue');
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
  if (props.snap.approvals[0]) return 'Waiting for approval';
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
  if (lifetime.signal.aborted || suggestionKey.value !== key) return;
  const own = !!reply?.prompt && (!sessionId || reply.session_id === sessionId);
  suggestion.value = own ? { key, prompt: reply!.prompt! } : null;
}, { immediate: true });
const offered = computed(() => suggestionKey.value && suggestion.value?.key === suggestionKey.value ? suggestion.value.prompt : "");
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
  const vertical = key === 'ArrowDown' || key === 'ArrowUp';
  const plain = !event.metaKey && !event.ctrlKey && !event.altKey;
  const complete = !event.shiftKey && (key === 'Tab' || key === 'Enter');
  if (searching.value && complete) {
    event.preventDefault(); return;
  }
  const count = searching.value ? 0 : matches.value.length || slash.value.length;
  if (key === "Enter" && (event.metaKey || event.ctrlKey) && props.snap.turnRunning) {
    event.preventDefault(); queueDraft(); return;
  }
  if (count && vertical) {
    event.preventDefault(); selected.value = (selected.value + (key === "ArrowDown" ? 1 : -1) + count) % count;
    nextTick(() => input.value?.parentElement?.querySelector('.slash-row.active')?.scrollIntoView({ block: 'nearest' }));
    return;
  }
  if (matches.value.length && complete) {
    event.preventDefault(); pickMention(selected.value); return;
  }
  // Esc closes the active menu first; it does not also stop the running turn.
  if (key === 'Escape' && (mentionOpen.value || slash.value.length)) {
    event.stopPropagation();
    event.preventDefault();
    if (mentionOpen.value) caret.value = -1;
    else slashDismissed.value = true;
    return;
  }
  if (key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    if (props.snap.turnRunning && !slash.value.length && (draft.value.attachments.length || queuesFirst.value)) queueDraft();
    else send();
  } else if (key === "Tab" && !event.shiftKey && slash.value.length) {
    event.preventDefault();
    const pick = slash.value[selected.value] ?? slash.value[0];
    draft.value.text = `${pick.name}${pick.insert ? " " : ""}`;
  } else if (key === 'ArrowRight' && offered.value && !event.shiftKey && plain) {
    // → rather than Tab, which must keep moving keyboard focus out of an empty box.
    event.preventDefault();
    const text = offered.value;
    draft.value.text = text;
    nextTick(() => input.value?.setSelectionRange(text.length, text.length));
  } else if (vertical && !event.altKey && !event.metaKey && !draft.value.attachments.length && browsable()) {
    // Like a shell: ↑ in an empty box walks back through earlier prompts, ↓ forward.
    recall(key === "ArrowUp" ? 1 : -1, event);
    if (!event.defaultPrevented && !draft.value.text) event.preventDefault();
  } else if (!draft.value.text && plain && (vertical || key === 'ArrowLeft' || key === 'ArrowRight')) {
    // In an empty composer an arrow key has nowhere to move; preventing default stops macOS
    // WKWebView from advancing the caret or painting/inserting a placeholder box.
    event.preventDefault();
  } else if (isLegacyFunctionKey(event.key)) {
    event.preventDefault();
  }
}

/** Only offer destinations other than the primary send button. Files can't go in a note. */
const sendAlternatives = computed(() => {
  const items: MenuItem[] = [];
  if (steering.value && canQueue.value) items.push({ label: "Queue for next turn", hint: queueKey.value, run: () => void queueDraft() });
  if (!steering.value && ready.value && canNote.value) items.push({ label: "Send note now", run: () => void send(true) });
  if (liveDraft.value) items.push({ label: 'Send to independent worker', run: () => void sendElsewhere('worker') });
  return items;
});
function noteMenu(event: MouseEvent) {
  openMenu(event, sendAlternatives.value, event.currentTarget as HTMLElement);
}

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
/** Where the conversation shows this question; without one it sits above the message box. */
const askPlace = computed(() => questionPlace.value?.key === questionKey(props.snap) ? questionPlace.value?.el : undefined);
</script>

<template>
  <footer class="dock">
    <div class="column">
      <ComposerApproval :snap="snap" :offline="offline" :has-content="hasContent" @focus-prompt="input?.focus({ preventScroll: true })" />

      <!-- A leaving question must not push Stop offscreen when another decision arrives. -->
      <Teleport :to="askPlace" :disabled="!askPlace">
        <QuestionCard v-if="snap.question" :key="`${questionOwner(snap)}:${snap.question.id}`" :snap="snap" :question="snap.question" :inline="!!askPlace" />
      </Teleport>
      <ComposerQueue :snap="snap" :ready="ready" />
      <Transition name="pop">
        <VoicePanel v-if="voiceActive || snap.voice.companionWake || snap.voice.wakeEnabled"
          :key="JSON.stringify([snap.workspace.root, snap.engineId, snap.sessionId])"
          :voice="snap.voice" :turn-running="snap.turnRunning" @edit="editHeard" />
      </Transition>
      <VoiceSetupPrompt :setup="desktopVoiceSetup" />
      <ChatSetupPrompt :snap="snap" :draft="draft" :key="JSON.stringify([snap.workspace.root, snap.engineId, snap.sessionId])" />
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
        <ComposerAttachments :snap="snap" :draft="draft" :input="input" :pasted="pasted?.text" @select-paste="selectPaste" />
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
        <ComposerToolbar ref="toolbar" :snap="snap" :draft="draft" :voice-blocked="voiceBlocked"
          :can-share="!!chatLive?.canStart && !chatLive.open" @share="chatLive?.toggle()"
          @choose-files="chooseFiles" @paste-files="paste({ kind: 'nativeFiles' })" @focus-prompt="focus">
          <template #hint>
            <!-- One short hint in leftover room (the rest is in its tooltip and the ⌘/ sheet); when it doesn't fit it wraps out of sight instead of pushing the send button onto its own row. -->
            <span class="hint-slot" v-if="!typedHint">
              <span v-if="offered" class="keyhint" title="Press → to put this suggestion in the box; it is not sent"><kbd>→</kbd> use suggestion</span>
              <span v-else-if="showQueueShortcut" class="keyhint always" title="Enter sends a note that Dial reads at its next step in this turn"><kbd>{{ queueKey }}</kbd> queue</span>
              <span v-else-if="!draft.sending && !snap.turnRunning && hasContent && !slash.length && !mentionOpen" class="keyhint" title="Enter sends; Shift+Enter starts a new line"><kbd>⇧ Enter</kbd> new line</span>
            </span>
          </template>
          <div class="send-group">
            <span v-if="snap.turnRunning || awaitingTurn(snap)" class="turn-state">
              <span role="status">{{ turnStatus }}</span>
              <button class="stop" :title="`${turnStatus} · Stop the running turn (Esc)`" aria-label="Stop the running turn" aria-keyshortcuts="Escape" :disabled="!!queue.stopping" @click="stopTurn(snap)">
                <Icon name="stop" :size="12" /> {{ queue.stopping ? 'Stopping…' : 'Stop' }}
              </button>
            </span>
            <span v-if="steering || (!sharing && hasContent && snap.turnRunning && snap.sessionId && snap.connection.state === 'live')" class="split">
              <button v-if="steering" class="send labeled" :disabled="!canSend" :title="showQueueShortcut ? `Send note now (Enter) · Queue for next turn (${queueKey})` : 'Send note now (Enter)'" @click.stop="send()">Send note</button>
              <button v-else class="send labeled" aria-label="Queue for next turn" :disabled="!canQueue"
                :title="queuesFirst ? 'Queue for when Dial finishes (Enter)' : 'Queue for the next turn (Enter): files can\'t go in a note'"
                @click.stop="queueDraft">
                Queue<span> for next turn</span>
              </button>
              <button v-if="sendAlternatives.length" class="send caret" aria-label="More ways to send"
                :title="steering && canQueue ? `More ways to send (queue: ${queueKey})` : 'More ways to send'"
                aria-haspopup="menu" @click.stop="noteMenu">
                <Icon name="chevronDown" :size="12" />
              </button>
            </span>
            <button v-else-if="!snap.turnRunning" class="send" :disabled="!canSend"
              title="Send (Enter)" aria-label="Send" @click.stop="send()">
              <Icon name="arrowUp" :size="16" />
            </button>
          </div>
        </ComposerToolbar>
      </div>
      <div v-if="caption" class="caption" :class="{ connecting: snap.historyLoading }" role="status">
        <span class="truncate">{{ caption }}</span>
      </div>
    </div>
    <CommandPanel />
  </footer>
</template>

<style scoped src="./composerCard.css"></style>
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
.column:has(> .card.question) { max-height: calc(100dvh - var(--topbar) - var(--space-lg)); }
.column > .card.question { min-height: 0; }
.column:has(> .card.question) > .approval { min-height: 140px; overflow: auto; }
/* Reserve the first queued summary or scope preview above the decision buttons. */
.column:has(> .card.question) > .approval:has(.waiting) { min-height: 196px; }
.column:has(> .card.question) > .approval:has(.scope-options) { min-height: 216px; }
.column:has(> .card.question) > .composer { flex: none; }
.card {
  padding: var(--space-md) var(--space-md-lg);
  border-radius: var(--radius-md);
  background: var(--glass);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  border: var(--edge) solid var(--ink);
}
/* A request right above the prompt box joins it as one panel: no gap, one shared edge, so the
   two read as "answer this, or type instead" and take less height than two floating cards.
   A question joins it the same way. */
.card:is(.approval, .question):has(+ .composer) {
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
.card:is(.approval, .question) + .composer .composer-surface {
  border-color: color-mix(in srgb, var(--warning) 45%, var(--border-strong));
  border-top-color: var(--border);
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
.submitting { color: var(--text-muted); font-size: var(--text-sm); }
.slash {
  position: absolute;
  left: 4px;
  right: 4px;
  bottom: calc(100% + var(--pop-gap));
  z-index: 20;
  max-height: min(352px, 44vh);
  overflow-y: auto;
  -webkit-mask-image: linear-gradient(to bottom, #000 calc(100% - 16px), transparent 100%);
  mask-image: linear-gradient(to bottom, #000 calc(100% - 16px), transparent 100%);
  padding: var(--space-xs-sm) var(--space-xs-sm) 14px;
  border-radius: var(--radius-lg);
  border: 1px solid var(--border-strong);
  background: color-mix(in srgb, var(--raised) 92%, transparent);
  -webkit-backdrop-filter: blur(20px);
  backdrop-filter: blur(20px);
  box-shadow: var(--shadow-pop);
}
.slash-head, .slash-foot, .keyhint { font-size: var(--text-xs); color: var(--text-faint); }
.slash-head { padding: var(--space-xs) var(--space-sm-md) var(--space-xs-sm); font-weight: 500; }
.slash-foot {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  margin-top: var(--space-xs);
  padding: var(--space-xs-sm) var(--space-sm-md) var(--space-xxs);
  border-top: 1px solid var(--border);
}
.slash-foot kbd { margin-left: var(--space-xs); }
.slash-foot kbd:first-child { margin-left: 0; }
.file-row { color: var(--text-muted); }
.file-row .mono { font-size: var(--text-mono); }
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
.hint-slot::before { content: ''; flex: 1 0 0; height: 32px; }
.keyhint {
  display: none;
  align-items: center;
  gap: var(--space-xs);
  height: 32px;
  margin-right: var(--space-sm);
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
.slash-row.active, .slash-row:hover { background: var(--active); }
.slash-row .mono { flex: none; color: var(--text-strong); font-weight: 500; }
.slash-detail { flex: 1; min-width: 0; font-size: var(--text-sm); }
.slash-detail, .slash-row .usage { color: var(--text-faint); }
.slash-row.off :is(.mono, .slash-detail) { opacity: 0.55; }
.slash-row .kind {
  flex: none;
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
.composer:where(:has(textarea:focus)) .composer-surface { box-shadow: 0 4px 16px rgb(0 0 0 / 8%); }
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
textarea::placeholder { color: var(--text-faint); }
.send-group {
  display: flex;
  align-items: center;
  max-width: 100%;
}
.send-group { flex-wrap: wrap; justify-content: flex-end; margin-left: auto; padding-inline-start: var(--space-xs); gap: var(--space-xs-sm); }
@container composer-bar (max-width: 640px) {
  .hint-slot { display: none; }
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
.send:active:not(:disabled) { transform: scale(0.92); }
.send:hover:not(:disabled) { background: var(--accent-hover); }
/* Nothing to send: a quiet neutral, not a washed-out accent. */
.send:disabled { background: var(--active); color: var(--text-faint); }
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

.pop-enter-active, .pop-leave-active {
  transition:
    opacity var(--dur-base) var(--ease),
    transform var(--dur-base) var(--ease);
}
.pop-leave-active { pointer-events: none; transition-duration: var(--dur-fast); }
.pop-enter-from, .pop-leave-to { opacity: 0; transform: translateY(6px) scale(0.985); }
</style>
