<script setup lang="ts">
import { computed, nextTick, onScopeDispose, ref, watch } from 'vue';
import { displayModelName } from "../../modelName";
import type { CollabFinding, CompanionChatChange, ModelOption } from '../../types';
import Icon from "../../components/Icon.vue";
import ContextMenu from '../../components/ContextMenu.vue';
import ConfirmationDialog from '../../components/ConfirmationDialog.vue';
import CompanionChatControls from './CompanionChatControls.vue';
import ModelPicker from "../../components/ModelPicker.vue";
import CompanionResearchResults from "./CompanionResearchResults.vue";
import VoiceSetupPrompt from '../../components/VoiceSetupPrompt.vue';
import { useVoiceSetup, type VoiceTarget } from '../../voiceSetup';
import { MAX_FILE_BYTES } from "../../attachmentFormats";
import { createMarkdownStream } from "../../markdown";
import {
  asideLine,
  awaitingAnswer,
  extractLinks,
  idle,
  imageSourceLabel,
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

const { transport, prefs } = defineProps<{ transport: Transport; prefs: AppearancePrefs }>();
const view = ref<View>({ revision: -1, generation: null, reply: null, expanded: false });
const draft = ref('');
const images = ref<{ id: string; url: string; data: string; source: string }[]>([]);
const startingVoice = ref(false);
const setup = useVoiceSetup();
function checkVoice(kind: VoiceTarget, resume: () => unknown) {
  const generation = view.value.generation;
  if (generation === null || setup.busy.value) return;
  if (!view.value.expanded) void act(g => transport.expand(g, true));
  void setup.check(kind, (target, choice) => transport.voiceSetup(generation, target, choice), resume);
}
const status = ref('');
const sending = ref(false);
const stopping = ref(false);
const capturing = ref(false);
const captureMenu = ref(false);
const captureButton = ref<HTMLButtonElement>();
const captureModes: { mode: CaptureMode; label: string }[] = [
  { mode: 'region', label: 'Select region' },
  { mode: 'window', label: 'Select window' },
  { mode: 'screen', label: 'Capture main display' },
];
let activeCapture: { cancelled: boolean } | undefined;
const researchOpen = ref(false);
const researchTopic = ref('');
const researchBusy = ref(false);
const researchInput = ref<HTMLInputElement>();
const menu = ref<ModelMenu | null>(null);
const modelButton = ref<HTMLButtonElement>();
const loadingModels = ref(false);
const lightbox = ref<{ url: string; label: string; detail?: string } | null>(null);
const replyBox = ref<HTMLElement>();
const composer = ref<HTMLTextAreaElement>();
const renderMarkdown = createMarkdownStream();

const live = computed(() => view.value.live ?? idle);
const text = computed(() => shownText(view.value));
const htmlParts = computed(() => (text.value ? renderMarkdown(text.value, live.value.working) : []));
const links = computed(() => extractLinks(text.value));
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
// Folded, the status shares the header row so the widget keeps its compact height.
const foldedLine = computed(() => {
  if (view.value.expanded) return '';
  if (line.value || live.value.working) return line.value || 'Working…';
  return unread.value ? 'New reply' : aside.value;
});
const isResearching = computed(() => !!mind.value?.tasks.some((task) => task.state === 'running'));
const canCapture = computed(() => !!view.value.canCapture && !!transport.capture);
const busy = computed(() => live.value.working && !asking.value);
const voiceBlocksDraft = computed(() => !!view.value.voice && !live.value.wakeWord);
const canStop = computed(() => !asking.value && (busy.value || voiceBlocksDraft.value || !!live.value.reading));
const primaryLabel = computed(() => stopping.value ? 'Stopping…' : canStop.value ? (voiceBlocksDraft.value ? 'Stop voice' : 'Stop') : asking.value ? 'Send answer' : 'Send');
const canSend = computed(() => !sending.value && !stopping.value && (asking.value ? !!draft.value.trim() : !voiceBlocksDraft.value && !!(draft.value.trim() || images.value.length)));

const canAddFinding = computed(() => !sending.value && !live.value.question && !live.value.approval);
function addFindingToDraft(finding: CollabFinding) {
  if (!canAddFinding.value) return;
  const report = `${finding.failed ? 'Research failure' : 'Research result'}: ${finding.goal}\n${finding.result}`;
  draft.value += (draft.value ? '\n\n' : '') + report;
  composer.value?.focus();
}

function setAutonomy(enabled: boolean) {
  void act((generation) => transport.autonomy(generation, enabled));
}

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
const evidenceLabel = computed(() => imageSourceLabel(evidence.value, live.value.image));
const evidenceDetail = computed(() => evidence.value?.path || live.value.image || '');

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
void transport.subscribe((next) => {
  if (disposed || next.revision <= view.value.revision) return;
  if (next.generation !== view.value.generation) {
    draft.value = status.value = '';
    notice.value = null;
    images.value = [];
    sending.value = false;
    stopping.value = false;
    capturing.value = false;
    activeCapture = undefined;
    captureMenu.value = false;
    researchOpen.value = false;
    startingVoice.value = false;
    setup.clear();
    researchTopic.value = '';
    researchBusy.value = false;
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
  view.value = next;
}).then((unsubscribe) => {
  if (disposed) unsubscribe();
  else stop = unsubscribe;
}).catch((error) => { status.value = String(error); });

onScopeDispose(() => {
  disposed = true;
  stop?.();
});

watch([draft, () => view.value.expanded], async () => {
  await nextTick();
  const field = composer.value;
  if (!field) return;
  field.style.height = '';
  field.style.height = `${Math.min(field.scrollHeight, view.value.expanded ? 76 : 24)}px`;
});

watch(text, async () => {
  await nextTick();
  const box = replyBox.value;
  if (!box) return;
  if (live.value.working) {
    const nearBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 64;
    if (nearBottom) box.scrollTop = box.scrollHeight;
  } else {
    box.scrollTop = 0;
  }
});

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

async function changeChat(request: CompanionChatChange) {
  await act(g => transport.changeChat(g, request));
}

async function prepareChatMenu() {
  return await act(async g => {
    if (!view.value.expanded) await transport.expand(g, true);
    // On macOS the floating panel can take keys without activating Dial's main window.
    await transport.focusEditor?.(g);
    return true;
  }) === true;
}

function openExternal(url: string) {
  void act((generation) => transport.openUrl(generation, url));
}

function onReplyClick(event: MouseEvent) {
  const target = event.target as HTMLElement | null;
  const anchor = target?.closest('a[href]') as HTMLAnchorElement | null;
  if (!anchor) return;
  const href = anchor.getAttribute('href') ?? '';
  event.preventDefault();
  if (/^https?:\/\//i.test(href)) {
    openExternal(href);
  } else {
    status.value = 'Open in Dial to view local files.';
  }
}

async function send(choice?: string) {
  const { generation } = view.value;
  const original = draft.value;
  const attached = images.value;
  const question = asking.value ? live.value.question : null;
  if (sending.value || stopping.value || generation === null || canStop.value || (choice === undefined ? !canSend.value : !question)) return;
  sending.value = true;
  status.value = '';
  try {
    if (question) await transport.answer(generation, question.id, choice ?? null, choice === undefined ? original.trim() : null);
    else await transport.send(generation, original.trim(), attached.map((image) => image.data));
    if (disposed || view.value.generation !== generation || (question && live.value.question && live.value.question.id !== question.id)) return;
    if (choice === undefined && draft.value === original) draft.value = '';
    if (!question && images.value === attached) images.value = [];
    status.value = live.value.activity ? '' : question ? 'Answered.' : 'Sent…';
  } catch (error) {
    if (!disposed && view.value.generation === generation && (!question || live.value.question?.id === question.id)) status.value = String(error);
  } finally {
    if (view.value.generation === generation) sending.value = false;
  }
}

let voiceImageUpdate: Promise<unknown> = Promise.resolve();
function syncVoiceImages() {
  const { generation } = view.value;
  if (generation === null || (!view.value.voice && !startingVoice.value)) return;
  voiceImageUpdate = voiceImageUpdate.then(() => {
    if (!disposed && view.value.generation === generation) {
      return act(g => transport.voice(g, images.value.map(({ id, data }) => ({ id, data })), true));
    }
  });
}

function toggleVoice() {
  if (view.value.voice) void switchMicrophone();
  else checkVoice('microphone', switchMicrophone);
}

async function switchMicrophone() {
  const { generation, voice } = view.value;
  if (generation === null || startingVoice.value) return;
  startingVoice.value = !voice;
  const pending = voice ? undefined : images.value.map(({ id, data }) => ({ id, data }));
  voiceImageUpdate = voiceImageUpdate.then(() => {
    if (view.value.generation === generation) return act(g => transport.voice(g, pending));
  });
  await voiceImageUpdate;
  if (view.value.generation === generation) startingVoice.value = false;
}

async function stopTurn() {
  const { generation } = view.value;
  if (generation === null || stopping.value) return;
  stopping.value = true;
  status.value = '';
  try {
    await act((g) => transport.abort(g));
  } finally {
    if (view.value.generation === generation) stopping.value = false;
  }
}

function primary() {
  return canStop.value ? stopTurn() : send();
}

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
  if (event.key !== 'Escape') return;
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

function onPaste(event: ClipboardEvent) {
  const files = [...(event.clipboardData?.files ?? [])].filter((file) => file.type.startsWith('image/'));
  const { generation } = view.value;
  if (generation === null || !files.length) return;
  event.preventDefault();
  status.value = '';
  if (!view.value.expanded) void act((generation) => transport.expand(generation, true));
  for (const file of files) {
    if (images.value.length >= MAX_IMAGES) { status.value = `Attach at most ${MAX_IMAGES} images`; break; }
    if (file.size > MAX_FILE_BYTES) { status.value = 'Image is too large (64 MiB max)'; continue; }
    const reader = new FileReader();
    reader.onload = () => {
      if (disposed || generation !== view.value.generation) return;
      const url = String(reader.result);
      if (images.value.length < MAX_IMAGES) {
        images.value = [
          ...images.value,
          { id: newImageId(), url, data: url.slice(url.indexOf(',') + 1), source: file.name || 'Pasted image' },
        ];
        syncVoiceImages();
      }
    };
    reader.readAsDataURL(file);
  }
}

async function captureControl() {
  if (activeCapture) {
    if (activeCapture.cancelled || !transport.cancelCapture) return;
    activeCapture.cancelled = true;
    await act(transport.cancelCapture);
  } else {
    captureMenu.value = !captureMenu.value;
  }
}

async function captureScreen(mode: CaptureMode) {
  const capture = transport.capture;
  if (!capture || view.value.generation === null || activeCapture) return;
  captureMenu.value = false;
  captureButton.value?.focus();
  if (images.value.length >= MAX_IMAGES) {
    status.value = `Attach at most ${MAX_IMAGES} images`;
    return;
  }
  const request = { cancelled: false };
  activeCapture = request;
  capturing.value = true;
  status.value = '';
  try {
    const data = await act((generation) => capture(generation, mode));
    if (data && activeCapture === request && !request.cancelled && images.value.length < MAX_IMAGES) {
      images.value = [
        ...images.value,
        { id: newImageId(), url: `data:image/png;base64,${data}`, data, source: 'Screenshot' },
      ];
      syncVoiceImages();
      if (!view.value.expanded) void act((generation) => transport.expand(generation, true));
    }
  } finally {
    if (activeCapture === request) {
      activeCapture = undefined;
      capturing.value = false;
    }
  }
}

function newImageId() {
  return Array.from(crypto.getRandomValues(new Uint32Array(4)), n => n.toString(16).padStart(8, '0')).join('');
}

function removeImage(index: number) {
  images.value = images.value.filter((_, i) => i !== index);
  syncVoiceImages();
}

async function toggleReply() {
  // Folding from the widget's own control is remembered for the next time it opens.
  await act((generation) => transport.expand(generation, !view.value.expanded, true));
}

function toggleSpeech() {
  const next = !view.value.speakReplies;
  if (next) checkVoice('speaker', () => act(generation => transport.prefs(generation, true)));
  else void act(generation => transport.prefs(generation, false));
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

function closeModels() {
  menu.value = null;
  void nextTick(() => modelButton.value?.focus());
}

function pickModel(option: ModelOption) {
  void act((generation) => transport.chooseModel(generation, option.provider, option.modelId));
}

const chipModel = computed(() => view.value.model ? displayModelName(view.value.model) : 'Default');

function drag(event: MouseEvent) {
  const { generation } = view.value;
  if (generation === null || event.detail !== 1) return;
  void transport.drag(generation).catch((error) => {
    if (view.value.generation === generation) status.value = String(error);
  });
}

function focusEditor(event: FocusEvent | PointerEvent) {
  const target = event.target;
  if (!transport.focusEditor || !event.isTrusted) return;
  if ((target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement) && !target.readOnly && !target.disabled) {
    const focus = transport.focusEditor;
    void act(focus);
  }
}
</script>

<template>
  <main v-if="view.generation !== null" class="widget" :class="{ working: live.working, folded: !view.expanded }" aria-label="Dial Companion" @focusin="focusEditor" @pointerdown.left="focusEditor">
    <CafeArtwork v-if="view.expanded && prefs.companionCafe !== 'off'" class="widget-cafe" :animated="prefs.companionCafe === 'animated'" />
    <header class="top" @mousedown.left.self.prevent="drag">
      <div class="brand" :title="foldedLine || (view.project ? `Companion · ${view.project}` : 'Companion')">
        <span class="brand-dot" :class="{ live: live.working, unread }" aria-hidden="true" />
        <span v-if="foldedLine" class="project folded-line" role="status">{{ foldedLine }}</span>
        <span v-else class="project">{{ view.chats?.chats.find(chat => chat.id === view.chats?.selected)?.title || view.project || 'Companion' }}</span>
      </div>
      <div class="grip" title="Drag to move" @mousedown.left.prevent="drag"><span /></div>
      <div class="top-actions">
        <CompanionChatControls v-if="view.chats" :chats="view.chats" :change="changeChat" :prepare-menu="prepareChatMenu" compact />
        <button v-if="text && !live.working" type="button" class="icon-btn" title="Copy reply" aria-label="Copy reply" @click="copyReply">
          <Icon name="copy" :size="13" />
        </button>
        <button type="button" class="icon-btn" title="Open Companion chat in Dial" aria-label="Open Companion chat in Dial" @click="act((g) => transport.open(g))">
          <Icon name="external" :size="13" />
        </button>
        <button type="button" class="icon-btn" title="Close Companion" aria-label="Close Companion" @click="act((g) => transport.close(g))">
          <Icon name="cross" :size="13" />
        </button>
      </div>
    </header>

    <section v-if="view.expanded" class="card">
        <div v-if="live.transcript" class="voice-transcript">
          <div class="voice-phrase" role="log" aria-label="Voice transcript">
            <strong>You said:</strong> {{ live.transcript }}
          </div>
          <button
            v-if="!live.question && !live.approval"
            type="button"
            class="voice-edit"
            :disabled="stopping"
            title="Stop voice and add the transcript to your draft"
            @click="editTranscript"
          >Edit in composer</button>
        </div>
        <div v-if="text || live.image" ref="replyBox" class="reply" tabindex="0" @click="onReplyClick">
          <div v-if="htmlParts.length" class="prose widget-prose" aria-label="Companion reply" aria-live="polite">
            <div v-for="(html, index) in htmlParts" :key="index" class="markdown-part" v-html="html" />
          </div>

          <div v-if="links.length" class="sources" aria-label="Links in reply">
            <button
              v-for="item in links"
              :key="item.url"
              type="button"
              class="source-chip"
              :title="item.url"
              @click.stop="openExternal(item.url)"
            >
              <Icon name="link" :size="11" class="source-icon" />
              <span class="source-label">{{ item.label }}</span>
              <span v-if="item.label !== item.host" class="source-host">{{ item.host }}</span>
              <Icon name="external" :size="10" class="source-ext" />
            </button>
          </div>

          <figure v-if="evidence" class="evidence">
            <button
              type="button"
              class="evidence-frame"
              :title="evidenceDetail ? `Preview ${evidenceDetail}` : 'Preview image'"
              @click.stop="lightbox = { url: evidence.url, label: evidenceLabel, detail: evidenceDetail }"
            >
              <img
                :src="evidence.url"
                :alt="evidenceLabel"
                @error="evidenceFailed = true; evidence = null"
              />
            </button>
            <figcaption class="evidence-meta" :title="evidenceDetail || evidenceLabel">
              <Icon name="image" :size="11" class="evidence-icon" />
              <span class="evidence-name">{{ evidenceLabel }}</span>
              <span v-if="evidenceDetail && evidenceDetail !== evidenceLabel" class="evidence-path">{{ evidenceDetail }}</span>
            </figcaption>
          </figure>
          <p v-else-if="evidenceFailed" class="evidence-error">
            Could not load image ({{ evidenceLabel }}).
          </p>
        </div>

        <div v-else class="reply empty">
          {{ live.working ? '' : 'Ask anything or talk through what you’re working on.' }}
        </div>

        <CompanionResearchResults v-if="mind?.findings?.length" :key="view.generation" :findings="mind.findings" :add-to-draft="canAddFinding ? addFindingToDraft : undefined" />

        <div v-if="live.approval" class="prompt" role="alert">
          <p :title="live.approval.summary">
            <strong>Allow {{ live.approval.tool }}?</strong> {{ live.approval.summary }}
          </p>
          <div class="prompt-actions">
            <button type="button" class="btn btn-primary" @click="act((g) => transport.approve(g, live.approval!.id, 'allow'))">Allow</button>
            <button type="button" class="btn btn-secondary" @click="act((g) => transport.approve(g, live.approval!.id, 'deny'))">Deny</button>
          </div>
        </div>
        <div v-else-if="live.question" class="question-prompt">
          <p class="ask" :title="live.question.text">
            <span>{{ live.question.text }}</span>
            <button v-if="!live.question.answerable" type="button" class="inline-link" @click="act((g) => transport.open(g))">Answer in Dial</button>
          </p>
          <div v-if="asking && live.question.options.length" class="answer-options" aria-label="Suggested answers" role="group">
            <button v-for="option in live.question.options" :key="option" type="button" class="btn btn-secondary" :disabled="sending" @click="send(option)">{{ option }}</button>
          </div>
        </div>
    </section>

    <div v-if="view.expanded && (line || aside || live.working)" class="status" role="status" :title="line || aside">
      <span v-if="live.working" class="status-dot" aria-hidden="true" />
      <span class="status-line">{{ line || aside }}</span>
      <button
        v-if="hasResearch"
        type="button"
        class="inline-link"
        :title="mind!.held ? 'Resume background research' : 'Pause background research'"
        @click="setAutonomy(mind!.held)"
      >
        {{ mind!.held ? 'Resume' : 'Pause' }}
      </button>
    </div>

    <VoiceSetupPrompt v-if="view.expanded" :setup="setup" />

    <div v-if="images.length" class="attachments" aria-label="Attached images">
      <div v-for="(image, index) in images" :key="image.id" class="thumb" :title="image.source">
        <button
          type="button"
          class="thumb-preview"
          @click="lightbox = { url: image.url, label: image.source }"
        >
          <img :src="image.url" :alt="image.source" />
        </button>
        <span class="thumb-label">{{ image.source }}</span>
        <button
          type="button"
          class="thumb-remove"
          :aria-label="`Remove ${image.source}`"
          title="Remove image"
          @click="removeImage(index)"
        >
          <Icon name="cross" :size="10" />
        </button>
      </div>
    </div>

    <form v-if="researchOpen" class="research-bar" @submit.prevent="startResearch">
      <Icon name="search" :size="13" class="research-bar-icon" />
      <input
        ref="researchInput"
        v-model="researchTopic"
        type="text"
        class="research-input"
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

    <form class="composer" @submit.prevent="primary">
      <textarea
        ref="composer"
        v-model="draft"
        rows="1"
        aria-label="Message Companion"
        :placeholder="asking ? 'Type your answer…' : 'Message Companion…'"
        title="Return sends · ⇧Return new line · ⌘V pastes images"
        @keydown="onKey"
        @paste="onPaste"
      />
      <button
        type="submit"
        class="send"
        :class="{ stop: canStop && !stopping }"
        :disabled="stopping || (!canStop && !canSend)"
        :title="primaryLabel"
        :aria-label="primaryLabel"
      >
        <Icon :name="canStop || stopping ? 'stop' : 'arrowUp'" :size="14" />
      </button>
    </form>

    <footer class="controls">
      <button
        type="button"
        class="tool-btn mic"
        :aria-pressed="!!view.voice"
        :disabled="stopping || startingVoice || (!view.voice && setup.busy.value)"
        :title="view.voice ? `${view.voice} · Turn microphone off` : 'Turn microphone on'"
        aria-label="Microphone"
        @click="toggleVoice"
      >
        <Icon name="mic" :size="14" />
      </button>
      <button
        type="button"
        class="tool-btn"
        :aria-pressed="speaking"
        :disabled="!speaking && setup.busy.value"
        :title="speaking ? 'Turn spoken replies off (text only)' : 'Turn spoken replies on (microphone not required)'"
        aria-label="Spoken replies"
        @click="toggleSpeech"
      >
        <Icon :name="speaking ? 'volume' : 'volumeOff'" :size="14" />
      </button>
      <div v-if="canCapture" class="capture-control">
        <button
          ref="captureButton"
          type="button"
          class="tool-btn"
          :disabled="capturing && !transport.cancelCapture"
          :aria-expanded="capturing ? undefined : captureMenu"
          :title="capturing ? 'Cancel screenshot selection' : 'Attach a screenshot'"
          :aria-label="capturing ? 'Cancel screenshot selection' : 'Attach a screenshot'"
          @click="captureControl"
        >
          <Icon :name="capturing ? 'cross' : 'image'" :size="14" />
        </button>
        <div v-if="captureMenu" class="capture-options" role="group" aria-label="Screenshot modes">
          <button v-for="{ mode, label } in captureModes" :key="mode" type="button" class="btn btn-secondary" @click="captureScreen(mode)">{{ label }}</button>
        </div>
      </div>
      <button
        type="button"
        class="tool-btn"
        :aria-pressed="researchOpen || isResearching"
        :title="isResearching ? 'Research in progress · click to queue another topic' : 'Research a topic or review the project and memory'"
        aria-label="Research project or topic"
        @click="toggleResearchBar"
      >
        <Icon name="search" :size="14" />
      </button>
      <button
        ref="modelButton"
        type="button"
        class="model-chip"
        aria-haspopup="dialog"
        :aria-expanded="!!menu"
        :title="`Model: ${chipModel} · click to switch`"
        :disabled="loadingModels"
        @click="loadModels"
      >
        <span class="model-chip-label">{{ chipModel }}</span>
        <Icon name="chevronDown" :size="11" />
      </button>
      <button
        type="button"
        class="tool-btn fold"
        :class="{ unread }"
        :aria-expanded="view.expanded"
        :aria-label="view.expanded ? 'Collapse' : unread ? 'Expand · new reply' : 'Expand'"
        :title="view.expanded ? 'Collapse' : unread ? 'Expand to read the new reply' : 'Expand'"
        @click="toggleReply"
      >
        <Icon :name="view.expanded ? 'chevronDown' : 'chevronUp'" :size="14" />
      </button>
    </footer>

    <ModelPicker v-if="menu && view.expanded"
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
  </main>

  <main v-else-if="status" class="widget" aria-label="Dial Companion">
    <p class="error-state" role="alert">Could not connect to Companion: {{ status }}</p>
  </main>
</template>

<style scoped>
.widget {
  position: relative;
  isolation: isolate;
  box-sizing: border-box;
  height: 100vh;
  overflow: hidden;
  padding: var(--space-xs-sm) var(--space-md) var(--space-sm-md);
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
  color: var(--text);
  background: var(--bg);
  border-radius: 16px;
  border: 1px solid var(--border-strong);
  font-family: var(--font-ui);
  font-size: var(--text-base);
  -webkit-font-smoothing: antialiased;
  transition: border-color var(--dur-slow) var(--ease);
}

.widget-cafe {
  z-index: -1;
  background: var(--bg);
}
.widget-cafe::after {
  content: '';
  position: absolute;
  inset: 0;
  background: linear-gradient(var(--bg), transparent 16% 78%, var(--bg));
}
.widget:has(.widget-cafe) .reply {
  background: color-mix(in srgb, var(--surface) 60%, transparent);
}

html[data-companion-panel] .widget {
  background: color-mix(in srgb, var(--bg) 66%, transparent);
}

@media (prefers-reduced-transparency: reduce) {
  html[data-companion-panel] .widget { background: var(--bg); }
}

.widget.working {
  border-color: color-mix(in srgb, var(--accent) 55%, var(--border-strong));
}

.top {
  flex: none;
  height: 24px;
  display: grid;
  grid-template-columns: 1fr auto 1fr;
  align-items: center;
  cursor: grab;
  user-select: none;
}

.brand {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  min-width: 0;
  pointer-events: none;
}

.brand-dot {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--text-faint);
  transition: background-color var(--dur-slow) var(--ease);
}

.brand-dot.live {
  background: var(--accent);
  animation: pulse 1.2s ease-in-out infinite alternate;
}

.brand-dot.unread {
  background: var(--accent);
}

.folded-line {
  font-weight: 400;
}

.working .folded-line {
  color: var(--text);
}

@keyframes pulse {
  to { opacity: 0.35; }
}

.project {
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.grip {
  width: 56px;
  height: 18px;
  display: grid;
  place-items: center;
  cursor: grab;
}

.grip:active {
  cursor: grabbing;
}

.grip span {
  width: 28px;
  height: 3px;
  border-radius: 999px;
  background: var(--border-strong);
  pointer-events: none;
}

.top-actions {
  justify-self: end;
  display: flex;
  align-items: center;
  gap: var(--space-xxs);
}

.icon-btn {
  width: 24px;
  height: 24px;
  display: grid;
  place-items: center;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  transition: background-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}

.icon-btn:hover {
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

.reply {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: var(--space-sm-md) var(--space-md);
  border-radius: var(--radius-md);
  background: var(--surface);
  border: 1px solid var(--border);
  user-select: text;
}

.voice-transcript {
  flex: none;
  display: flex;
  align-items: start;
  gap: var(--space-sm);
  padding: 7px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
  color: var(--text);
}

.voice-phrase {
  flex: 1;
  min-width: 0;
  max-height: 66px;
  overflow-y: auto;
  overflow-wrap: anywhere;
  user-select: text;
}

.voice-phrase strong {
  color: var(--text-faint);
  font-weight: 600;
}

.voice-edit {
  flex: none;
  padding: var(--space-xxs) var(--space-xs-sm);
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--text);
  font-size: var(--text-xs);
  cursor: pointer;
}

.voice-edit:hover:not(:disabled) { background: var(--hover); }

.reply.empty {
  display: grid;
  place-items: center;
  text-align: center;
  color: var(--text-faint);
  font-size: var(--text-sm);
  padding: var(--space-lg);
}

.widget-prose {
  font-size: 13px;
  line-height: 1.52;
  color: var(--text);
  overflow-wrap: anywhere;
}

.widget-prose :deep(p) {
  margin: 0 0 var(--space-sm);
}

.widget-prose :deep(p:last-child) {
  margin-bottom: 0;
}

.widget-prose :deep(ul),
.widget-prose :deep(ol) {
  margin: var(--space-xs) 0 var(--space-sm);
  padding-left: 18px;
}

.widget-prose :deep(li) {
  margin: var(--space-xxs) 0;
}

.widget-prose :deep(a) {
  color: var(--accent);
  text-decoration: underline;
  text-decoration-color: color-mix(in srgb, var(--accent) 45%, transparent);
  text-underline-offset: 2px;
  cursor: pointer;
}

.widget-prose :deep(a:hover) {
  color: var(--accent-hover);
  text-decoration-color: currentColor;
}

.widget-prose :deep(code) {
  font-family: var(--font-mono);
  font-size: 12px;
  color: var(--code-inline);
  background: var(--bubble);
  padding: 1px 4px;
  border-radius: 4px;
}

.widget-prose :deep(pre) {
  margin: var(--space-xs-sm) 0;
  padding: var(--space-sm) var(--space-sm-md);
  border-radius: var(--radius-sm);
  background: var(--bubble);
  border: 1px solid var(--border);
  overflow-x: auto;
}

.widget-prose :deep(pre code) {
  padding: 0;
  background: none;
}

.widget-prose :deep(blockquote) {
  margin: var(--space-xs-sm) 0;
  padding-left: var(--space-sm-md);
  border-left: 2px solid var(--border-strong);
  color: var(--text-muted);
}

.sources {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
  margin-top: var(--space-sm-md);
  padding-top: var(--space-sm);
  border-top: 1px solid var(--border);
}

.source-chip {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  max-width: 100%;
  padding: 3px 8px;
  border-radius: 999px;
  border: 1px solid var(--border-strong);
  background: var(--bg);
  color: var(--text);
  font-size: var(--text-xs);
  line-height: 1.3;
  transition: background-color var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease);
}

.source-chip:hover {
  background: var(--hover);
  border-color: color-mix(in srgb, var(--accent) 55%, var(--border-strong));
}

.source-icon {
  flex: none;
  color: var(--accent);
}

.source-label {
  font-weight: 500;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 170px;
}

.source-host {
  color: var(--text-faint);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 110px;
}

.source-ext {
  flex: none;
  color: var(--text-faint);
}

.evidence {
  margin: var(--space-sm-md) 0 0;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  background: var(--bg);
  overflow: hidden;
}

.evidence-frame {
  display: block;
  width: 100%;
  padding: var(--space-xs-sm);
  cursor: zoom-in;
  background: transparent;
}

.evidence-frame img {
  display: block;
  width: 100%;
  max-height: 168px;
  object-fit: contain;
  border-radius: 5px;
}

.evidence-meta {
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 5px 8px;
  border-top: 1px solid var(--border);
  font-size: var(--text-xs);
  color: var(--text-muted);
  min-width: 0;
}

.evidence-icon {
  flex: none;
  color: var(--text-faint);
}

.evidence-name {
  flex: none;
  font-weight: 500;
  color: var(--text);
  max-width: 160px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.evidence-path {
  flex: 1;
  min-width: 0;
  color: var(--text-faint);
  font-family: var(--font-mono);
  font-size: 10.5px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.evidence-error {
  margin: var(--space-sm) 0 0;
  font-size: var(--text-xs);
  color: var(--danger);
}

.prompt {
  flex: none;
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  padding: var(--space-sm) var(--space-sm-md);
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--accent) 10%, var(--surface));
  border: 1px solid color-mix(in srgb, var(--accent) 35%, var(--border));
}

.prompt p {
  flex: 1;
  min-width: 0;
  margin: 0;
  font-size: var(--text-sm);
  line-height: 1.35;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.prompt-actions {
  flex: none;
  display: flex;
  gap: 5px;
}

.ask {
  flex: none;
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--space-sm);
  margin: 0;
  padding: var(--space-xs-sm) var(--space-sm-md);
  border-radius: var(--radius-sm);
  background: var(--surface);
  border: 1px solid var(--border);
  font-size: var(--text-sm);
  color: var(--text-muted);
}


.status {
  flex: none;
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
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

.status-line {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.inline-link {
  flex: none;
  color: var(--accent);
  font-size: var(--text-xs);
  font-weight: 500;
}

.inline-link:hover {
  text-decoration: underline;
}

.attachments {
  flex: none;
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs-sm);
}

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

.thumb-preview img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

.thumb-label {
  font-size: var(--text-xs);
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.thumb-remove {
  width: 16px;
  height: 16px;
  display: grid;
  place-items: center;
  border-radius: 4px;
  color: var(--text-faint);
  flex: none;
}

.thumb-remove:hover {
  background: var(--hover);
  color: var(--text);
}

.research-bar {
  flex: none;
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  padding: 4px 5px 4px 8px;
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--accent) 8%, var(--surface));
  border: 1px solid color-mix(in srgb, var(--accent) 35%, var(--border-strong));
}

.research-bar-icon {
  flex: none;
  color: var(--accent);
}

.research-input {
  flex: 1;
  min-width: 0;
  height: 24px;
  border: 0;
  background: transparent;
  color: var(--text);
  font-family: inherit;
  font-size: var(--text-xs);
  outline: none;
}

.research-input::placeholder {
  color: var(--text-faint);
}

.composer {
  flex: none;
  display: flex;
  align-items: flex-end;
  gap: var(--space-xs-sm);
  padding: 5px 5px 5px 10px;
  border-radius: var(--radius-md);
  background: var(--surface);
  border: 1px solid var(--border-strong);
  transition: border-color var(--dur-fast) var(--ease);
}

.composer:focus-within {
  border-color: var(--focus-border);
}

textarea {
  flex: 1;
  min-width: 0;
  height: 24px;
  max-height: 76px;
  padding: 3px 0;
  resize: none;
  border: 0;
  background: transparent;
  color: var(--text);
  font-family: inherit;
  font-size: var(--text-base);
  line-height: 1.38;
  outline: none;
}

textarea::placeholder {
  color: var(--text-faint);
}

.send {
  flex: none;
  width: 26px;
  height: 26px;
  display: grid;
  place-items: center;
  border-radius: var(--radius-sm);
  background: var(--accent);
  color: var(--on-accent);
  transition: background-color var(--dur-fast) var(--ease), opacity var(--dur-fast) var(--ease);
}

.send:hover:not(:disabled) {
  background: var(--accent-hover);
}

.send:disabled {
  background: var(--hover);
  color: var(--text-faint);
  cursor: default;
}

.send.stop {
  background: var(--danger);
  color: var(--on-accent);
}

.controls {
  flex: none;
  display: flex;
  align-items: center;
  gap: var(--space-xs);
}

.answer-options {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs);
  max-height: calc(2 * var(--control-height) + var(--space-xs));
  overflow: auto;
}
.answer-options .btn {
  max-width: 100%;
  min-height: var(--control-height);
  height: auto;
  white-space: normal;
  overflow-wrap: anywhere;
}

.question-prompt { flex: none; }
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

.tool-btn {
  width: 26px;
  height: 26px;
  display: grid;
  place-items: center;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  transition: background-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}

.tool-btn:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}

.tool-btn:disabled {
  opacity: 0.4;
  cursor: default;
}

.tool-btn[aria-pressed="true"] {
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}

.tool-btn.mic[aria-pressed="true"] {
  background: #f59a46;
  color: #251507;
}

.model-chip {
  height: 24px;
  max-width: 170px;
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

.model-chip:hover {
  color: var(--text);
  background: var(--hover);
}

.model-chip-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.fold {
  position: relative;
  margin-left: auto;
}

.fold.unread::after {
  content: "";
  position: absolute;
  top: 3px;
  right: 3px;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--accent);
  box-shadow: 0 0 0 2px var(--bg);
}

/* Folded: header, composer and controls only, within the compact window height. */
.widget.folded textarea {
  max-height: 24px;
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

.lightbox-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-sm);
}

.lightbox-title {
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.lightbox-img {
  display: block;
  width: 100%;
  max-height: 310px;
  object-fit: contain;
  border-radius: 6px;
  background: var(--surface);
}

.lightbox-path {
  font-family: var(--font-mono);
  font-size: 10.5px;
  color: var(--text-faint);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.error-state {
  margin: auto;
  padding: var(--space-md);
  font-size: var(--text-sm);
  color: var(--danger);
  text-align: center;
}

button:focus-visible,
.reply:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}

@media (prefers-reduced-motion: reduce) {
  .brand-dot.live,
  .status-dot {
    animation: none;
  }
}
</style>
