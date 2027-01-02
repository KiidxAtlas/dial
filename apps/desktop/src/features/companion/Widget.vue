<script setup lang="ts">
import { computed, nextTick, onScopeDispose, ref, shallowRef, watch } from 'vue';
import { friendlyModelName } from "../../modelName";
import type { CollabFinding, CompanionChatChange, ModelOption } from '../../types';
import Icon from "../../components/Icon.vue";
import ContextMenu from '../../components/ContextMenu.vue';
import ConfirmationDialog from '../../components/ConfirmationDialog.vue';
import { ask } from '../../confirmation';
import CompanionChatControls from './CompanionChatControls.vue';
import ModelPicker from "../../components/ModelPicker.vue";
import CompanionResearchResults from "./CompanionResearchResults.vue";
import VoiceSetupPrompt from '../../components/VoiceSetupPrompt.vue';
import { MAX_FILE_BYTES } from "../../attachmentFormats";
import {
  asideLine,
  awaitingAnswer,
  idle,
  shownText,
  statusLine,
  type CaptureMode,
  type ImageResult,
  type ModelMenu,
  type Transport,
  type View,
} from './widgetTransport';

import type { AppearancePrefs } from '../../appearancePrefs';
import CafeArtwork from './CafeArtwork.vue';
import { useLiveSession, useLiveProgress } from './liveSession';
import { liveModes, progressCheck, restrictTools, type LiveMode } from './liveInstructions';
import { withoutLivePoint } from './livePoint';
import { useWidgetVoice } from './widgetVoice';
import WidgetLivePanel from './WidgetLivePanel.vue';
import WidgetConversation from './WidgetConversation.vue';
import WidgetSignal from './WidgetSignal.vue';
import WidgetPill from './WidgetPill.vue';

const { transport, prefs } = defineProps<{ transport: Transport; prefs: AppearancePrefs }>();
const view = ref<View>({ revision: -1, generation: null, reply: null, expanded: false });
const draft = ref('');
const images = ref<{ id: string; url: string; data: string; source: string }[]>([]);
const status = ref('');
const session = useLiveSession(view, transport, newImageId, status, 'Companion');
const { remote, active: sharing, consent, opening, annotation, provisional } = session;
const sending = ref(false);
const stopping = ref(false);
const activeCapture = shallowRef<{ cancelled: boolean }>();
const captureMenu = ref(false);
const captureButton = ref<HTMLButtonElement>();
const captureModes: { mode: CaptureMode; label: string }[] = [
  { mode: 'region', label: 'Select region' },
  { mode: 'window', label: 'Select window' },
  { mode: 'screen', label: 'Capture main display' },
];
const researchOpen = ref(false);
const researchTopic = ref('');
const researchBusy = ref(false);
const researchInput = ref<HTMLInputElement>();
const menu = ref<ModelMenu | null>(null);
const modelButton = ref<HTMLButtonElement>();
const loadingModels = ref(false);
const lightbox = ref<{ url: string; label: string; detail?: string } | null>(null);
const composer = ref<HTMLTextAreaElement>();

const live = computed(() => view.value.live ?? idle);
const text = computed(() => {
  const reply = shownText(view.value);
  // The preview owns this hint, including when the target is no longer current.
  return reply === annotation.value || provisional.value ? withoutLivePoint(reply) : reply;
});
const notice = ref<number | null>(null);
// A notice stays in the view until something replaces it; once the chat moves on it is old news.
const line = computed(() => stopping.value ? 'Stopping…' : statusLine(view.value.notice?.[0] === notice.value ? { ...view.value, notice: null } : view.value, status.value));
const speaking = computed(() => !!view.value.speakReplies);
const asking = computed(() => awaitingAnswer(live.value));
const mind = computed(() => view.value.mind ?? null);
const aside = computed(() => asideLine(mind.value));
const hasResearch = computed(() => !!mind.value?.tasks.length);
// The reply the user has seen: anything newer while folded marks the fold control.
const seenReply = ref<number | null>(null);
watch(
  () => [view.value.generation, view.value.expanded, view.value.reply?.[0] ?? null] as const,
  ([generation, expanded, reply], previous) => {
    if (expanded || previous?.[0] !== generation) seenReply.value = reply;
  },
  { immediate: true },
);
const unread = computed(() => !view.value.expanded && !live.value.working
  && !!view.value.reply && view.value.reply[0] !== seenReply.value);
const pill = ref<InstanceType<typeof WidgetPill>>();
const isResearching = computed(() => !!mind.value?.tasks.some((task) => task.state === 'running'));
const canCapture = computed(() => !!view.value.canCapture && !!transport.capture);
const busy = computed(() => live.value.working && !asking.value);
const voiceBlocksDraft = computed(() => !!view.value.voice && !live.value.wakeWord);
const canStop = computed(() => !asking.value && (busy.value || voiceBlocksDraft.value || !!live.value.reading));
const primaryLabel = computed(() => stopping.value ? 'Stopping…' : canStop.value ? (voiceBlocksDraft.value ? 'Stop voice' : 'Stop') : asking.value ? 'Send answer' : 'Send');
const liveShare = computed(() => !!remote.value || sharing.value);
/** The state names the voice island shows too; other voice labels are longer sentences. */
const voiceState = computed(() => ['Listening', 'Thinking', 'Speaking'].find(state => state === view.value.voice));
const liveMode = ref<LiveMode>('Collaborate');
watch(consent, open => { if (open) liveMode.value = 'Collaborate'; }, { flush: 'sync' });
async function submitLive(text: string, mode: LiveMode, data: string, hint: string, current: () => boolean) {
  const generation = view.value.generation;
  if (generation === null || !current()) return false;
  await transport.send(generation, text, [data], { guide: restrictTools(mode), instruction: `${liveModes[mode]} ${hint}` });
  return true;
}
const progress = useLiveProgress(
  session, view, liveMode, () => !draft.value.trim() && !images.value.length && !sending.value && !stopping.value
    && !startingVoice.value && !live.value.approval && !live.value.question,
  (data, hint, current) => submitLive(progressCheck, 'Guide', data, hint, current), status,
);
const { arm, pause, checking } = progress;
const { startingVoice, setup, resetVoice, pttAvailable, togglePtt, toggleVoice, switchMicrophone, syncVoiceImages, toggleSpeech } =
  useWidgetVoice(view, transport, status, act, images, session, liveMode, progress);
const canSend = computed(() => !opening.value && !checking.value && !sending.value && !stopping.value && (asking.value ? !!draft.value.trim() : !voiceBlocksDraft.value && !!(draft.value.trim() || images.value.length)));
const canShare = computed(() => !view.value.capturePaused && !view.value.voice && !startingVoice.value && !live.value.working
  && !sending.value && !stopping.value && !activeCapture.value && !images.value.length && !setup.busy.value);

function toggleLive() {
  if (remote.value) return session.stopRemote();
  if (sharing.value) { session.end(); return; }
  if (!canShare.value) return;
  consent.value = !consent.value;
  if (consent.value && !view.value.expanded) void act(g => transport.expand(g, true));
}

const canAddFinding = computed(() => !sending.value && !live.value.question && !live.value.approval);
function addFindingToDraft(finding: CollabFinding) {
  if (!canAddFinding.value) return;
  const report = `${finding.failed ? 'Research failure' : 'Research result'}: ${finding.goal}\n${finding.result}`;
  draft.value += (draft.value ? '\n\n' : '') + report;
  composer.value?.focus();
}

function setAutonomy(enabled: boolean) { void act((generation) => transport.autonomy(generation, enabled)); }

async function toggleResearchBar() {
  researchOpen.value = !researchOpen.value;
  if (researchOpen.value) {
    if (!view.value.expanded) await act((generation) => transport.expand(generation, true));
    await nextTick();
    researchInput.value?.focus();
  }
}

async function startResearch() {
  if (researchBusy.value) return;
  const topic = researchTopic.value.trim();
  researchBusy.value = true;
  status.value = '';
  try {
    const ok = await act((generation) => transport.research(generation, topic || null).then(() => true));
    if (ok) {
      researchTopic.value = '';
      researchOpen.value = false;
    }
  } finally {
    researchBusy.value = false;
  }
}

const evidence = ref<ImageResult | null>(null);
const evidenceFailed = ref(false);

watch([() => view.value.generation, () => live.value.image], async ([generation, uri], _, onCleanup) => {
  evidence.value = null;
  evidenceFailed.value = false;
  if (generation === null || !uri) return;
  let current = true;
  onCleanup(() => { current = false; });
  try {
    const image = await transport.image(generation, uri);
    if (current) evidence.value = image;
  } catch {
    if (current) evidenceFailed.value = true;
  }
});

const MAX_IMAGES = 4;

let stop: (() => void) | undefined;
let disposed = false;
let discardPrompt: AbortController | undefined;
void transport.subscribe((next) => {
  if (disposed || next.revision <= view.value.revision) return;
  if (next.generation !== view.value.generation) {
    discardPrompt?.abort();
    draft.value = status.value = '';
    notice.value = null;
    images.value = [];
    sending.value = stopping.value = false;
    activeCapture.value = undefined;
    captureMenu.value = false;
    researchOpen.value = researchBusy.value = false;
    researchTopic.value = '';
    resetVoice();
    menu.value = null;
    loadingModels.value = false;
    lightbox.value = null;
  }
  const fresh = next.reply && next.reply[0] !== view.value.reply?.[0];
  const moved = (next.live?.activity ?? null) !== (view.value.live?.activity ?? null);
  if (fresh || moved || (next.notice && next.notice[0] !== view.value.notice?.[0])) status.value = '';
  if ((fresh || moved) && next.notice && next.notice[0] === view.value.notice?.[0]) notice.value = next.notice[0];
  const accepted = next.live?.acceptedVoiceImages;
  if (accepted?.length && images.value.some(image => accepted.includes(image.id))) {
    images.value = images.value.filter(image => !accepted.includes(image.id));
  }
  const liveKey = next.toggleLive && next.globalLiveKey && next.generation !== null && next.generation === view.value.generation;
  view.value = next;
  if (liveKey) toggleLive();
}).then((unsubscribe) => {
  if (disposed) unsubscribe();
  else stop = unsubscribe;
}).catch((error) => { status.value = String(error); });

onScopeDispose(() => { disposed = true; discardPrompt?.abort(); stop?.(); });

watch([draft, () => view.value.expanded], () => {
  const field = composer.value;
  if (!field) return;
  field.style.height = '';
  field.style.height = `${Math.min(field.scrollHeight, 76)}px`;
}, { flush: 'post' });

async function act<T>(run: (generation: number) => Promise<T>): Promise<T | undefined> {
  const { generation } = view.value;
  if (generation === null) return undefined;
  try {
    const result = await run(generation);
    return !disposed && view.value.generation === generation ? result : undefined;
  } catch (error) {
    if (!disposed && view.value.generation === generation) status.value = String(error);
    return undefined;
  }
}

const hasDraft = computed(() => !!(draft.value || images.value.length || researchTopic.value));
const hideOpenHint = ref(false);
// Automatic updates wait for an unsent draft. Each edit renews the wait.
watch([draft, images, researchTopic], () => {
  if (transport.draft) void act(generation => transport.draft!(generation, hasDraft.value));
}, { deep: true });
const openHint = computed(() => hasDraft.value
  ? 'Open this chat in Dial. Unsent drafts stay in the widget.'
  : 'Open this same Companion chat in the main Dial window.');

// A generation change clears local inputs. Never carry them into a different owner.
async function leaveWidget(run: (generation: number) => Promise<void>) {
  await act(async generation => {
    if (hasDraft.value) {
      const prompt = discardPrompt = new AbortController();
      try {
        const discard = await ask('Unsent text and attachments in this widget will be lost.', {
          title: 'Discard widget draft?', kind: 'warning', okLabel: 'Discard',
        }, prompt.signal);
        if (!discard || prompt.signal.aborted) return;
      } finally { discardPrompt = undefined; }
    }
    await run(generation);
  });
}

async function changeChat(request: CompanionChatChange) {
  const change = (g: number) => transport.changeChat(g, request);
  if (request.action === 'create' || request.action === 'select') await leaveWidget(change);
  else await act(change);
}

async function prepareChatMenu() {
  return await act(async g => {
    if (!view.value.expanded) await transport.expand(g, true);
    // On macOS the floating panel can take keys without activating Dial's main window.
    await transport.focusEditor?.(g);
    return true;
  }) === true;
}

function openExternal(url: string) { void act((generation) => transport.openUrl(generation, url)); }

async function send(choice?: string) {
  const { generation } = view.value;
  const original = draft.value;
  const message = original.trim();
  const attached = images.value;
  const question = asking.value ? live.value.question : null;
  if (sending.value || stopping.value || generation === null || canStop.value || (choice === undefined ? !canSend.value : !question)) return;
  sending.value = true;
  status.value = '';
  try {
    if (question) await transport.answer(generation, question.id, choice ?? null, choice === undefined ? message : null);
    else if (sharing.value) {
      pause();
      if (!await session.send(message, generation, (data, hint, current) => {
        arm();
        return submitLive(message, liveMode.value, data, hint, current);
      })) return pause();
    } else await transport.send(generation, message, attached.map((image) => image.data));
    if (disposed || view.value.generation !== generation || (question && live.value.question && live.value.question.id !== question.id)) return;
    if (choice === undefined && draft.value === original) draft.value = '';
    if (!question && images.value === attached) images.value = [];
    status.value = live.value.activity ? '' : question ? 'Answered.' : 'Sent…';
  } catch (error) {
    pause();
    if (!disposed && view.value.generation === generation && (!question || live.value.question?.id === question.id)) status.value = String(error);
  } finally {
    if (view.value.generation === generation) sending.value = false;
  }
}

async function stopTurn() {
  const { generation } = view.value;
  if (generation === null || stopping.value) return;
  session.clear();
  stopping.value = true;
  status.value = '';
  try {
    await act((g) => transport.abort(g));
  } finally {
    if (view.value.generation === generation) stopping.value = false;
  }
}

function primary() { return canStop.value ? stopTurn() : send(); }

async function editTranscript() {
  const { generation } = view.value;
  const { transcript, question, approval } = live.value;
  if (!transcript || question || approval || stopping.value || generation === null) return;
  const prefix = draft.value ? `${draft.value}\n\n` : '';
  draft.value = prefix + transcript;
  const halt = view.value.voice ? stopTurn() : Promise.resolve();
  await nextTick();
  if (!disposed && view.value.generation === generation) {
    composer.value?.focus();
    composer.value?.setSelectionRange(prefix.length, prefix.length + transcript.length);
  }
  await halt;
}

function onKey(event: KeyboardEvent) {
  if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
    event.preventDefault();
    if (stopping.value) return;
    if (canStop.value) status.value = voiceBlocksDraft.value ? 'Stop voice to send your draft.' : 'Wait for the reply, or press Stop.';
    else void send();
  } else if (event.key === 'Escape') {
    composer.value?.blur();
  }
}

function onWindowKey(event: KeyboardEvent) {
  if ((event.metaKey || event.ctrlKey) && event.shiftKey && !event.altKey && event.code === 'KeyL' && !event.repeat) {
    event.preventDefault();
    toggleLive();
    return;
  }
  if (event.key !== 'Escape') return;
  if (sharing.value || consent.value) { session.end(); return; }
  if (captureMenu.value) {
    captureMenu.value = false;
    captureButton.value?.focus();
    return;
  }
  if (event.target === composer.value) return;
  if (lightbox.value) lightbox.value = null;
  else if (researchOpen.value) researchOpen.value = false;
  else if (view.value.expanded) void toggleReply();
}
window.addEventListener('keydown', onWindowKey);
onScopeDispose(() => window.removeEventListener('keydown', onWindowKey));

function attachImage(url: string, data: string, source: string) {
  images.value = [...images.value, { id: newImageId(), url, data, source }];
  syncVoiceImages();
}

function onPaste(event: ClipboardEvent) {
  const files = [...(event.clipboardData?.files ?? [])].filter((file) => file.type.startsWith('image/'));
  const { generation } = view.value;
  if (generation === null || !files.length) return;
  event.preventDefault();
  if (sharing.value) { status.value = 'Stop Live to attach other images.'; return; }
  status.value = '';
  if (!view.value.expanded) void act((generation) => transport.expand(generation, true));
  for (const file of files) {
    if (images.value.length >= MAX_IMAGES) { status.value = `Attach at most ${MAX_IMAGES} images`; break; }
    if (file.size > MAX_FILE_BYTES) { status.value = 'Image is too large (64 MiB max)'; continue; }
    const reader = new FileReader();
    reader.onload = () => {
      if (disposed || generation !== view.value.generation || sharing.value) return;
      const url = String(reader.result);
      if (images.value.length < MAX_IMAGES) attachImage(url, url.slice(url.indexOf(',') + 1), file.name || 'Pasted image');
    };
    reader.readAsDataURL(file);
  }
}

async function captureControl() {
  const request = activeCapture.value;
  if (!request) captureMenu.value = !captureMenu.value;
  else if (!request.cancelled && transport.cancelCapture) {
    request.cancelled = true;
    await act(transport.cancelCapture);
  }
}

async function captureScreen(mode: CaptureMode) {
  const capture = transport.capture;
  if (!capture || view.value.generation === null || activeCapture.value) return;
  captureMenu.value = false;
  captureButton.value?.focus();
  if (images.value.length >= MAX_IMAGES) {
    status.value = `Attach at most ${MAX_IMAGES} images`;
    return;
  }
  const request = { cancelled: false };
  activeCapture.value = request;
  status.value = '';
  try {
    const data = await act((generation) => capture(generation, mode));
    if (data && activeCapture.value === request && !request.cancelled && images.value.length < MAX_IMAGES) {
      attachImage(`data:image/png;base64,${data}`, data, 'Screenshot');
      if (!view.value.expanded) void act((generation) => transport.expand(generation, true));
    }
  } finally {
    if (activeCapture.value === request) activeCapture.value = undefined;
  }
}

function newImageId() {
  return Array.from(crypto.getRandomValues(new Uint32Array(4)), n => n.toString(16).padStart(8, '0')).join('');
}

function removeImage(index: number) {
  images.value = images.value.filter((_, i) => i !== index);
  syncVoiceImages();
}

// Focus follows explicit fold controls, not an automatic expansion for approval.
let focusRequest: { generation: number; expanded: boolean } | undefined;
watch([() => view.value.generation, () => view.value.expanded], ([generation, expanded]) => {
  const request = focusRequest;
  focusRequest = undefined;
  if (!expanded) captureMenu.value = false;
  if (!document.hasFocus() || request?.generation !== generation || request.expanded !== expanded) return;
  if (expanded) composer.value?.focus({ preventScroll: true });
  else pill.value?.focus();
}, { flush: 'post' });

async function toggleReply() {
  // Folding from the widget's own control is remembered for the next time it opens.
  await act(async generation => {
    const expanded = !view.value.expanded;
    focusRequest = { generation, expanded };
    try { await transport.expand(generation, expanded, true); }
    catch (error) { focusRequest = undefined; throw error; }
  });
}

async function copyReply() {
  try {
    await navigator.clipboard.writeText(text.value);
    status.value = 'Copied.';
  } catch {
    status.value = 'Could not copy.';
  }
}

async function loadModels() {
  if (loadingModels.value) return;
  const generation = view.value.generation;
  const opening = !menu.value;
  loadingModels.value = true;
  const list = await act(async (g) => {
    if (!view.value.expanded) await transport.expand(g, true);
    if (view.value.generation === g && !disposed) return transport.models(g);
  });
  if (view.value.generation !== generation || disposed) return;
  loadingModels.value = false;
  if (list && (opening || menu.value)) menu.value = list;
}

function closeModels() { menu.value = null; void nextTick(() => modelButton.value?.focus()); }

function pickModel(option: ModelOption) {
  void act((generation) => transport.chooseModel(generation, option.provider, option.modelId));
}

const chipModel = computed(() => view.value.model ? friendlyModelName(view.value.model) : 'Default');

function drag(event: MouseEvent) { if (event.detail === 1) void act(g => transport.drag(g)); }

function focusEditor(event: FocusEvent | PointerEvent) {
  const target = event.target;
  if (!transport.focusEditor || !event.isTrusted) return;
  if ((target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement) && !target.readOnly && !target.disabled) {
    void act(transport.focusEditor);
  }
}
</script>

<template>
  <main v-if="view.generation !== null" class="widget" :class="{ working: live.working, folded: !view.expanded }" :data-voice="voiceState" aria-label="Dial Companion" @focusin="focusEditor" @pointerdown.left="focusEditor">
    <WidgetPill v-if="!view.expanded" ref="pill" :view="view" :voice-state="voiceState" :live-share="liveShare"
      :can-stop="canStop" :stopping="stopping" :starting-voice="startingVoice" :unread="unread" :is-researching="isResearching"
      :has-update="!!(status || (view.notice && view.notice[0] !== notice))" :has-draft="!!(draft || images.length)"
      @expand="toggleReply" @stop-live="toggleLive" @stop-voice="switchMicrophone" @stop="stopTurn" @drag="drag" />
    <template v-else>
    <CafeArtwork v-if="prefs.companionCafe !== 'off'" class="widget-cafe" :animated="prefs.companionCafe === 'animated'" />
    <header class="top" @mousedown.left.self.prevent="drag">
      <div class="brand" :title="view.project ? `Companion · ${view.project}` : 'Companion'">
        <WidgetSignal />
        <span class="project">{{ view.chats?.chats.find(chat => chat.id === view.chats?.selected)?.title || view.project || 'Companion' }}</span>
      </div>
      <div class="grip" title="Drag to move" @mousedown.left.prevent="drag"><span /></div>
      <div class="top-actions">
        <button v-if="remote" type="button" class="live-toggle sharing" :title="`Sharing in ${remote.surface} · Stop Live`" @click="session.stopRemote()">Stop Live · {{ remote.surface }}</button>
        <button v-else type="button" class="live-toggle" :class="{ sharing }" :disabled="!sharing && !canShare"
          :title="`${sharing ? 'Stop Dial Live' : 'Dial Live'} · Ctrl/⌘ Shift L${view.globalLiveKey ? ' · Global: Ctrl/⌘ Alt Shift L' : ' (widget only)'}`" :aria-pressed="sharing" @click="toggleLive">{{ sharing ? 'Stop Live' : 'Live' }}</button>
        <CompanionChatControls v-if="view.chats" :key="view.generation" :chats="view.chats" :change="changeChat" :prepare-menu="prepareChatMenu" :discard-draft="hasDraft" compact />
        <button v-if="text && !live.working" type="button" class="icon-btn" title="Copy reply" aria-label="Copy reply" @click="copyReply">
          <Icon name="copy" :size="13" />
        </button>
        <div class="open-chat" @mouseenter="hideOpenHint = false" @focusin="hideOpenHint = false" @keydown.esc.stop="hideOpenHint = true">
          <button type="button" class="icon-btn" aria-label="Open Companion chat in Dial" :aria-description="openHint" @click="act((g) => transport.open(g))">
            <Icon name="external" :size="13" />
          </button>
          <span v-if="!hideOpenHint" aria-hidden="true">{{ openHint }}</span>
        </div>
        <button type="button" class="icon-btn fold" aria-expanded="true" aria-label="Collapse" title="Minimize to pill" @click="toggleReply">
          <Icon name="chevronDown" :size="16" />
        </button>
        <button type="button" class="icon-btn" title="Close Companion" aria-label="Close Companion" @click="leaveWidget(g => transport.close(g))">
          <Icon name="cross" :size="13" />
        </button>
      </div>
    </header>

    <section class="card">
        <WidgetLivePanel v-model="liveMode" :view="view" :session="session" :progress="progress"
          :can-share="canShare" :can-capture="canCapture" :screen-change="!!transport.screenChange"
          :ptt-available="pttAvailable && !!transport.ptt" :voice-busy="startingVoice || setup.busy.value" @toggle-ptt="togglePtt" />
        <WidgetConversation :live="live" :text="text" :evidence="evidence" :evidence-failed="evidenceFailed"
          :sending="sending" :stopping="stopping" @edit-transcript="editTranscript" @open-external="openExternal"
          @status="status = $event" @preview="lightbox = $event" @image-error="evidenceFailed = true; evidence = null"
          @approve="(id, decision) => act(g => transport.approve(g, id, decision))" @open="act(g => transport.open(g))" @answer="send">
          <CompanionResearchResults v-if="mind?.findings?.length" :key="view.generation" :findings="mind.findings" :add-to-draft="canAddFinding ? addFindingToDraft : undefined" />
        </WidgetConversation>
    </section>

    <div v-if="line || aside || live.working" class="status" role="status" :title="line || aside">
      <span v-if="live.working" class="status-dot" aria-hidden="true" />
      <span class="status-line">{{ line || aside }}<template v-if="line === 'Listening' && voiceState === 'Listening' && !live.wakeWord && !view.pttArmed && !live.speechPreview"> · Speech sends automatically</template></span>
      <button v-if="hasResearch" type="button" class="inline-link"
        :title="mind!.held ? 'Resume background research' : 'Pause background research'"
        @click="setAutonomy(mind!.held)"
      >
        {{ mind!.held ? 'Resume' : 'Pause' }}
      </button>
    </div>

    <VoiceSetupPrompt :setup="setup" />

    <div v-if="images.length" class="attachments" aria-label="Attached images">
      <div v-for="(image, index) in images" :key="image.id" class="thumb" :title="image.source">
        <button type="button" class="thumb-preview" @click="lightbox = { url: image.url, label: image.source }">
          <img :src="image.url" :alt="image.source" />
        </button>
        <span class="thumb-label">{{ image.source }}</span>
        <button type="button" class="thumb-remove"
          :aria-label="`Remove ${image.source}`" title="Remove image" @click="removeImage(index)">
          <Icon name="cross" :size="10" />
        </button>
      </div>
    </div>

    <form v-if="researchOpen" class="research-bar" @submit.prevent="startResearch">
      <Icon name="search" :size="13" class="research-bar-icon" />
      <input ref="researchInput" v-model="researchTopic" type="text" class="research-input"
        aria-label="Research topic (optional)"
        placeholder="Topic (optional) — blank analyzes project & memory"
        @keydown.esc.stop.prevent="researchOpen = false"
      />
      <button type="submit" class="pill primary" :disabled="researchBusy">
        {{ hasResearch ? 'Queue' : 'Go' }}
      </button>
      <button type="button" class="icon-btn" aria-label="Cancel research" title="Cancel" @click="researchOpen = false">
        <Icon name="cross" :size="12" />
      </button>
    </form>

    <div class="message-dock">
    <form class="composer" @submit.prevent="primary">
      <textarea ref="composer" v-model="draft" rows="1" aria-label="Message Companion"
        :placeholder="asking ? 'Type your answer…' : 'Message Companion…'"
        title="Return sends · ⇧Return new line · ⌘V pastes images"
        @keydown="onKey"
        @paste="onPaste"
      />
      <button type="submit" class="send"
        :class="{ stop: canStop && !stopping }" :disabled="stopping || (!canStop && !canSend)"
        :title="primaryLabel" :aria-label="primaryLabel">
        <Icon :name="canStop || stopping ? 'stop' : 'arrowUp'" :size="14" />
      </button>
    </form>

    <footer class="controls">
      <button type="button" class="tool-btn mic" :aria-pressed="!!view.voice"
        :disabled="view.pttArmed || opening || checking || stopping || startingVoice || (!view.voice && (setup.busy.value || (sharing && liveMode !== 'Collaborate')))"
        :title="view.voice ? `${view.voice} · Turn microphone off` : 'Turn microphone on · Speech sends automatically'"
        aria-label="Microphone" :aria-description="!view.voice ? 'Speech sends automatically.' : undefined"
        @click="toggleVoice"
      >
        <Icon name="mic" :size="14" />
      </button>
      <button type="button" class="tool-btn" :aria-pressed="speaking"
        :disabled="!speaking && setup.busy.value"
        :title="speaking ? 'Turn spoken replies off (text only)' : 'Turn spoken replies on (microphone not required)'"
        aria-label="Spoken replies"
        @click="toggleSpeech"
      >
        <Icon :name="speaking ? 'volume' : 'volumeOff'" :size="14" />
      </button>
      <div v-if="canCapture && !sharing" class="capture-control">
        <button ref="captureButton" type="button" class="tool-btn"
          :disabled="!!activeCapture && !transport.cancelCapture"
          :aria-expanded="activeCapture ? undefined : captureMenu"
          :title="activeCapture ? 'Cancel screenshot selection' : 'Attach a screenshot'"
          :aria-label="activeCapture ? 'Cancel screenshot selection' : 'Attach a screenshot'"
          @click="captureControl"
        >
          <Icon :name="activeCapture ? 'cross' : 'image'" :size="14" />
        </button>
        <div v-if="captureMenu" class="capture-options" role="group" aria-label="Screenshot modes">
          <button v-for="{ mode, label } in captureModes" :key="mode" type="button" class="btn btn-secondary" @click="captureScreen(mode)">{{ label }}</button>
        </div>
      </div>
      <button type="button" class="tool-btn" :aria-pressed="researchOpen || isResearching"
        :title="isResearching ? 'Research in progress · click to queue another topic' : 'Research a topic or review the project and memory'"
        aria-label="Research project or topic"
        @click="toggleResearchBar"
      >
        <Icon name="search" :size="14" />
      </button>
      <button ref="modelButton" type="button" class="model-chip" aria-haspopup="dialog" :aria-expanded="!!menu"
        :title="`Model: ${chipModel} · click to switch`"
        :disabled="loadingModels"
        @click="loadModels"
      >
        <span class="model-chip-label">{{ chipModel }}</span>
        <Icon name="chevronDown" :size="11" />
      </button>
    </footer>
    </div>

    <ModelPicker v-if="menu"
      :widget="{ options: menu.choices, current: menu.current, loading: loadingModels, working: busy, choose: pickModel }"
      @close="closeModels" @refresh="loadModels" />

    <div v-if="lightbox" class="lightbox" role="dialog" aria-modal="true" aria-label="Image preview" @click.self="lightbox = null">
      <div class="lightbox-card">
        <div class="lightbox-head">
          <span class="lightbox-title" :title="lightbox.detail || lightbox.label">{{ lightbox.label }}</span>
          <button type="button" class="icon-btn" aria-label="Close preview" @click="lightbox = null">
            <Icon name="cross" :size="13" />
          </button>
        </div>
        <img :src="lightbox.url" :alt="lightbox.label" class="lightbox-img" />
        <div v-if="lightbox.detail && lightbox.detail !== lightbox.label" class="lightbox-path" :title="lightbox.detail">
          {{ lightbox.detail }}
        </div>
      </div>
    </div>
    <ContextMenu />
    <ConfirmationDialog />
    </template>
  </main>

  <main v-else-if="status" class="widget" aria-label="Dial Companion">
    <p class="error-state" role="alert">Could not connect to Companion: {{ status }}</p>
  </main>
</template>

<style scoped>
.live-toggle { padding: 3px 7px; border-radius: 12px; background: var(--hover); color: var(--text); font-size: var(--text-xs); white-space: nowrap; }
.live-toggle.sharing { background: var(--danger); color: var(--bg); }
.widget {
  position: relative;
  isolation: isolate;
  box-sizing: border-box;
  height: 100vh;
  overflow: hidden;
  padding: 9px 10px 10px;
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
  color: var(--text);
  background: radial-gradient(ellipse at top left, color-mix(in srgb, var(--accent) 8%, transparent), transparent 65%), var(--bg);
  border-radius: 16px;
  border: 1px solid var(--border-strong);
  font-family: var(--font-ui);
  font-size: var(--text-base);
  -webkit-font-smoothing: antialiased;
  transition: border-color var(--dur-slow) var(--ease);
}

.widget-cafe { z-index: -1; background: var(--bg); }
.widget-cafe::after {
  content: '';
  position: absolute;
  inset: 0;
  background: linear-gradient(var(--bg), transparent 16% 78%, var(--bg));
}

html[data-companion-panel] .widget:not(.folded) {
  background-color: color-mix(in srgb, var(--bg) 80%, transparent);
}

@media (prefers-reduced-transparency: reduce) {
  html[data-companion-panel] .widget:not(.folded) { background: var(--bg); }
}

.widget.working { border-color: color-mix(in srgb, var(--accent) 55%, var(--border-strong)); }

.top {
  flex: none;
  height: 32px;
  display: grid;
  grid-template-columns: minmax(0, 1fr) 32px auto;
  align-items: center;
  cursor: grab;
  user-select: none;
}

.brand, .status, .research-bar { display: flex; align-items: center; gap: var(--space-xs-sm); }

.brand { min-width: 0; pointer-events: none; }

@media (prefers-reduced-motion: no-preference) {
  .widget:not(.folded) .card { animation: reveal var(--dur-base) var(--ease); }
}
@keyframes reveal { from { opacity: .45; transform: translateY(4px); } }

@keyframes pulse {
  to { opacity: 0.35; }
}

.project, .status-line, .thumb-label, .model-chip-label, .lightbox-title, .lightbox-path {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.project { font-size: var(--text-base); font-weight: 600; color: var(--text); }

.grip {
  width: 32px;
  height: 18px;
  display: grid;
  place-items: center;
  cursor: grab;
}

.grip:active { cursor: grabbing; }

.grip span {
  width: 20px;
  height: 3px;
  border-radius: 999px;
  background: var(--border-strong);
  pointer-events: none;
}

.top-actions { justify-self: end; display: flex; align-items: center; gap: var(--space-xxs); }

.open-chat span {
  display: none;
  position: absolute;
  z-index: 2;
  right: 12px;
  max-width: min(26ch, 85%);
  padding: var(--space-sm);
  color: var(--text);
  background: var(--surface);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  cursor: default;
}
.open-chat:hover span, .open-chat:has(:focus-visible) span { display: block; }

.icon-btn { width: 26px; height: 28px; }
.tool-btn, .send { width: 30px; height: 30px; }
.icon-btn, .tool-btn, .send, .thumb-remove { display: grid; place-items: center; }
.icon-btn, .tool-btn {
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  transition: background-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}

.icon-btn:hover, .tool-btn:hover:not(:disabled), .thumb-remove:hover, .model-chip:hover {
  background: var(--hover);
  color: var(--text);
}

.card {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
}

.status {
  flex: none;
  min-height: 16px;
  padding: 0 var(--space-xxs);
  font-size: var(--text-xs);
  color: var(--text-muted);
}

.status-dot {
  flex: none;
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: var(--accent);
  animation: pulse 1s ease-in-out infinite alternate;
}

.status-line { flex: 1; min-width: 0; }

.attachments { flex: none; display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); }

.thumb {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  padding: 3px 6px 3px 3px;
  border-radius: var(--radius-sm);
  background: var(--surface);
  border: 1px solid var(--border);
  max-width: 170px;
}

.thumb-preview {
  width: 24px;
  height: 24px;
  border-radius: 4px;
  overflow: hidden;
  flex: none;
}

.thumb-preview img { width: 100%; height: 100%; object-fit: cover; display: block; }

.thumb-label { font-size: var(--text-xs); color: var(--text-muted); }

.thumb-remove {
  width: 16px;
  height: 16px;
  border-radius: 4px;
  color: var(--text-faint);
  flex: none;
}

.research-bar {
  flex: none;
  padding: 4px 5px 4px 8px;
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--accent) 8%, var(--surface));
  border: 1px solid color-mix(in srgb, var(--accent) 35%, var(--border-strong));
}

.research-bar-icon { flex: none; color: var(--accent); }

.research-input, textarea {
  flex: 1;
  min-width: 0;
  height: 24px;
  border: 0;
  background: transparent;
  color: var(--text);
  font-family: inherit;
  outline: none;
}

.research-input { font-size: var(--text-xs); }
.research-input::placeholder, textarea::placeholder { color: var(--text-faint); }

.message-dock {
  flex: none;
  background: var(--surface);
  border: 1px solid var(--border-strong);
  border-radius: 16px;
  padding: 7px;
  transition: border-color var(--dur-fast) var(--ease);
}
.message-dock:focus-within { border-color: var(--focus-border); }
.composer {
  flex: none;
  display: flex;
  align-items: flex-end;
  gap: var(--space-xs-sm);
  padding: 0 0 6px 6px;
}

textarea {
  max-height: 76px;
  padding: 3px 0;
  resize: none;
  font-size: var(--text-base);
  line-height: 1.38;
}

.send {
  flex: none;
  border-radius: 50%;
  background: var(--accent);
  color: var(--on-accent);
  transition: background-color var(--dur-fast) var(--ease), opacity var(--dur-fast) var(--ease);
}

.send:hover:not(:disabled) { background: var(--accent-hover); }

.send:disabled { background: var(--hover); color: var(--text-faint); cursor: default; }

.send.stop { background: var(--danger); color: var(--on-accent); }

.controls { flex: none; display: flex; align-items: center; gap: var(--space-xs); }

.capture-control { position: relative; }
.capture-options {
  position: absolute;
  z-index: 1;
  bottom: 100%;
  left: 0;
  display: grid;
  gap: var(--space-xs);
  padding: var(--space-xs);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-sm);
  background: var(--surface);
  box-shadow: var(--shadow-pop);
}

.tool-btn:disabled { opacity: 0.4; cursor: default; }

.tool-btn[aria-pressed="true"] {
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}

.tool-btn.mic[aria-pressed="true"] { background: var(--accent); color: var(--on-accent); }

.model-chip {
  margin-left: auto;
  min-width: 0;
  height: 28px;
  max-width: 48%;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-muted);
  border: 1px solid var(--border);
  background: var(--surface);
}

.widget.folded {
  width: min(124px, 100vw);
  height: min(40px, 100vh);
  padding: 3px 2px 3px 4px;
  flex-direction: row;
  align-items: center;
  gap: 2px;
  border-radius: 999px;
  border: 1px solid var(--border-strong);
  background: var(--surface);
  color: var(--text);
}

.lightbox {
  position: absolute;
  inset: 0;
  z-index: 20;
  display: grid;
  place-items: center;
  padding: var(--space-md);
  background: rgb(0 0 0 / 62%);
  backdrop-filter: blur(4px);
}

.lightbox-card {
  width: 100%;
  max-height: 100%;
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
  padding: var(--space-sm);
  border-radius: var(--radius-md);
  background: var(--bg);
  border: 1px solid var(--border-strong);
  box-shadow: var(--shadow-pop);
}

.lightbox-head { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); }

.lightbox-title { font-size: var(--text-xs); font-weight: 500; color: var(--text); }

.lightbox-img {
  display: block;
  width: 100%;
  max-height: 310px;
  object-fit: contain;
  border-radius: 6px;
  background: var(--surface);
}

.lightbox-path { font-family: var(--font-mono); font-size: var(--text-xs); color: var(--text-faint); }

.error-state {
  margin: auto;
  padding: var(--space-md);
  font-size: var(--text-sm);
  color: var(--danger);
  text-align: center;
}

@media (prefers-reduced-motion: reduce) {
  .widget, .status-dot { animation: none; }
}
</style>
<style scoped src="./widgetControls.css"></style>
