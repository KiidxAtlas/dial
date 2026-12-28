<script setup lang="ts">
import { computed, nextTick, onScopeDispose, ref, watch } from 'vue';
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
import { createVoiceReadiness, useVoiceSetup, type VoiceTarget } from '../../voiceSetup';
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
import LivePreview from './LivePreview.vue';
import { useLiveSession, useLiveProgress } from './liveSession';
import { liveModes, progressCheck, restrictTools, type LiveMode } from './liveInstructions';
import LiveProgressOptions from './LiveProgressOptions.vue';
import { withoutLivePoint } from './livePoint';

const { transport, prefs } = defineProps<{ transport: Transport; prefs: AppearancePrefs }>();
const view = ref<View>({ revision: -1, generation: null, reply: null, expanded: false });
const draft = ref('');
const images = ref<{ id: string; url: string; data: string; source: string }[]>([]);
const startingVoice = ref(false);
const setup = useVoiceSetup();
const voiceReadiness = createVoiceReadiness();
function checkVoice(kind: VoiceTarget, resume: () => unknown) {
  const generation = view.value.generation;
  if (generation === null || setup.busy.value) return;
  if (!view.value.expanded) void act(g => transport.expand(g, true));
  void setup.check(kind, (target, choice, progress) => voiceReadiness.request(generation, target, choice,
    () => transport.voiceSetup(generation, target, choice, progress)), resume);
}
const status = ref('');
const session = useLiveSession(view, transport, newImageId, status, 'Companion');
const { remote } = session;
const { active: sharing, consent, changeHints, opening, frame, annotation, provisional, source } = session;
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
const text = computed(() => {
  const reply = shownText(view.value);
  // The preview owns this hint, including when the target is no longer current.
  return reply === annotation.value || provisional.value ? withoutLivePoint(reply) : reply;
});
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
const expandButton = ref<HTMLButtonElement>();
const isResearching = computed(() => !!mind.value?.tasks.some((task) => task.state === 'running'));
const canCapture = computed(() => !!view.value.canCapture && !!transport.capture);
const busy = computed(() => live.value.working && !asking.value);
const voiceBlocksDraft = computed(() => !!view.value.voice && !live.value.wakeWord);
const canStop = computed(() => !asking.value && (busy.value || voiceBlocksDraft.value || !!live.value.reading));
const primaryLabel = computed(() => stopping.value ? 'Stopping…' : canStop.value ? (voiceBlocksDraft.value ? 'Stop voice' : 'Stop') : asking.value ? 'Send answer' : 'Send');
// No conversation text in the compact surface. Capture controls remain accessible even
// when a question temporarily replaces Stop with Send answer in the full composer.
const liveShare = computed(() => !!remote.value || sharing.value);
/** The state names the voice island shows too; other voice labels are longer sentences. */
const voiceState = computed(() => ['Listening', 'Thinking', 'Speaking'].find(state => state === view.value.voice));
const pillLabel = computed(() => {
  if (liveShare.value) return 'Live';
  if (live.value.approval || live.value.question) return 'Review';
  if (view.value.voice) return live.value.wakeWord ? 'Wake' : voiceState.value ?? 'Voice';
  if (stopping.value) return 'Stopping';
  if (live.value.reading) return 'Reading';
  if (live.value.working) return 'Running';
  if (unread.value) return 'New reply';
  if (status.value || (view.value.notice && view.value.notice[0] !== notice.value)) return 'Update';
  if (isResearching.value) return 'Research';
  return draft.value || images.value.length ? 'Draft' : 'Dial';
});
const liveMode = ref<LiveMode>('Collaborate');
watch(consent, open => { if (open) liveMode.value = 'Collaborate'; }, { flush: 'sync' });
async function submitLive(text: string, mode: LiveMode, data: string, hint: string, current: () => boolean) {
  const generation = view.value.generation;
  if (generation === null || !current()) return false;
  await transport.send(generation, text, [data], { guide: restrictTools(mode), instruction: `${liveModes[mode]} ${hint}` });
  return true;
}
const { automatic, follow, stream, streaming, canPause, label: progressLabel, checking, canCheck, arm, pause, checkProgress, autoCheck } = useLiveProgress(
  session, view, liveMode, () => !draft.value.trim() && !images.value.length && !sending.value && !stopping.value
    && !startingVoice.value && !live.value.approval && !live.value.question,
  (data, hint, current) => submitLive(progressCheck, 'Guide', data, hint, current), status,
);
const canSend = computed(() => !opening.value && !checking.value && !sending.value && !stopping.value && (asking.value ? !!draft.value.trim() : !voiceBlocksDraft.value && !!(draft.value.trim() || images.value.length)));
const canShare = computed(() => !view.value.capturePaused && !view.value.voice && !startingVoice.value && !live.value.working && !sending.value && !stopping.value && !capturing.value && !images.value.length && !setup.busy.value);

const pttAvailable = computed(() => sharing.value && !opening.value && liveMode.value === 'Collaborate' && view.value.expanded && !view.value.capturePaused);
let pttRevision = 0;
let pttOwner: number | undefined;
function disarm() {
  ++pttRevision;
  const generation = pttOwner ?? (view.value.pttArmed ? view.value.generation : null);
  pttOwner = undefined;
  if (generation !== null) void transport.ptt?.(generation, false).catch(error => {
    status.value = `Could not disable hold to talk: ${error}`;
  });
}
watch(pttAvailable, available => { if (!available) disarm(); }, { flush: 'sync' });
onScopeDispose(disarm);
function togglePtt() {
  if (view.value.pttArmed) return disarm();
  const token = ++pttRevision;
  checkVoice('microphone', async () => {
    const { generation, voice } = view.value;
    if (token !== pttRevision || !pttAvailable.value || generation === null || voice || !transport.ptt) return;
    pause();
    pttOwner = generation;
    try { await transport.ptt(generation, true); }
    catch (error) {
      voiceReadiness.invalidate();
      if (token === pttRevision) { disarm(); status.value = String(error); }
    }
  });
}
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
let discardPrompt: AbortController | undefined;
void transport.subscribe((next) => {
  if (disposed || next.revision <= view.value.revision) return;
  if (next.generation !== view.value.generation) {
    discardPrompt?.abort();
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
  const liveKey = next.toggleLive && next.globalLiveKey && next.generation !== null && next.generation === view.value.generation;
  view.value = next;
  if (liveKey) toggleLive();
}).then((unsubscribe) => {
  if (disposed) unsubscribe();
  else stop = unsubscribe;
}).catch((error) => { status.value = String(error); });

onScopeDispose(() => {
  disposed = true;
  discardPrompt?.abort();
  setup.clear();
  voiceReadiness.close();
  stop?.();
});

watch([draft, () => view.value.expanded], async () => {
  await nextTick();
  const field = composer.value;
  if (!field) return;
  field.style.height = '';
  field.style.height = `${Math.min(field.scrollHeight, 76)}px`;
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

const hasDraft = computed(() => !!(draft.value || images.value.length || researchTopic.value));
const hideOpenHint = ref(false);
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
    else if (sharing.value) {
      pause();
      if (!await session.send(original.trim(), generation, (data, hint, current) => {
        arm();
        return submitLive(original.trim(), liveMode.value, data, hint, current);
      })) return pause();
    } else await transport.send(generation, original.trim(), attached.map((image) => image.data));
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
  if (sharing.value && !view.value.voice) {
    if (liveMode.value !== 'Collaborate' || checking.value) return;
    checkVoice('microphone', startLiveVoice);
    return;
  }
  if (view.value.voice) void switchMicrophone();
  else checkVoice('microphone', switchMicrophone);
}

async function startLiveVoice() {
  const { generation } = view.value;
  if (!sharing.value || liveMode.value !== 'Collaborate' || checking.value || generation === null || startingVoice.value || view.value.voice) return;
  startingVoice.value = true;
  try {
    await session.startVoice(generation);
  } catch (error) {
    voiceReadiness.invalidate();
    if (view.value.generation === generation) status.value = String(error);
  } finally {
    if (view.value.generation === generation) startingVoice.value = false;
  }
}

async function switchMicrophone() {
  const { generation, voice } = view.value;
  if (generation === null || startingVoice.value) return;
  if (voice && sharing.value) session.stopVoiceCapture();
  startingVoice.value = true;
  const pending = voice ? undefined : images.value.map(({ id, data }) => ({ id, data }));
  voiceImageUpdate = voiceImageUpdate.then(() => {
    if (view.value.generation === generation && !!view.value.voice === !!voice) return voiceAction(g => transport.voice(g, pending));
  });
  await voiceImageUpdate;
  if (view.value.generation === generation) startingVoice.value = false;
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

// Focus follows explicit fold controls, not an automatic expansion for approval.
let focusRequest: { generation: number; expanded: boolean } | undefined;
watch([() => view.value.generation, () => view.value.expanded], ([generation, expanded]) => {
  const request = focusRequest;
  focusRequest = undefined;
  if (!expanded) captureMenu.value = false;
  if (!document.hasFocus() || request?.generation !== generation || request.expanded !== expanded) return;
  if (expanded) composer.value?.focus({ preventScroll: true });
  else expandButton.value?.focus({ preventScroll: true });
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

async function voiceAction(run: (generation: number) => Promise<unknown>) {
  const ok = await act(g => run(g).then(() => true));
  if (!ok) voiceReadiness.invalidate();
}

function toggleSpeech() {
  const next = !view.value.speakReplies;
  if (next) checkVoice('speaker', () => voiceAction(generation => transport.prefs(generation, true)));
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

const chipModel = computed(() => view.value.model ? friendlyModelName(view.value.model) : 'Default');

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
  <main v-if="view.generation !== null" class="widget" :class="{ working: live.working, folded: !view.expanded }" :data-voice="voiceState" aria-label="Dial Companion" @focusin="focusEditor" @pointerdown.left="focusEditor">
    <template v-if="!view.expanded">
      <button ref="expandButton" class="pill-open" type="button" aria-expanded="false"
        :aria-label="unread ? 'Expand · new reply' : 'Expand'" aria-describedby="pill-state"
        :title="`Open Companion · ${pillLabel}`" @click="toggleReply">
        <span class="signal" :class="{ unread, attention: live.approval || live.question }" aria-hidden="true"><i /><i /><i /><i /><i /></span>
        <span id="pill-state" role="status">{{ pillLabel }}</span>
        <Icon v-if="!liveShare && !view.voice && !canStop && pillLabel.length <= 5" name="chevronUp" :size="13" />
      </button>
      <button v-if="liveShare" type="button" class="quick-stop screen" aria-label="Stop Live" title="Stop Live" @click="toggleLive"><Icon name="stop" :size="14" /></button>
      <button v-if="view.voice" type="button" class="quick-stop voice" aria-label="Turn microphone off" :title="`${view.voice} · Turn microphone off`"
        :disabled="stopping || startingVoice || view.pttArmed" @click="view.voice && switchMicrophone()"><Icon name="mic" :size="15" /></button>
      <button v-else-if="canStop && !liveShare" type="button" class="quick-stop" aria-label="Stop" title="Stop" :disabled="stopping" @click="stopTurn"><Icon name="stop" :size="14" /></button>
      <div class="pill-grip" title="Drag to move" @mousedown.left.prevent="drag"><span /></div>
    </template>
    <template v-else>
    <CafeArtwork v-if="prefs.companionCafe !== 'off'" class="widget-cafe" :animated="prefs.companionCafe === 'animated'" />
    <header class="top" @mousedown.left.self.prevent="drag">
      <div class="brand" :title="view.project ? `Companion · ${view.project}` : 'Companion'">
        <span class="signal" aria-hidden="true"><i /><i /><i /><i /><i /></span>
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
        <div v-if="consent && !remote" class="live-consent" role="group" aria-label="Dial Live">
          <strong>Share with {{ view.model || 'your Companion model' }}</strong>
          <div class="live-modes"><button v-for="(_, name) in liveModes" :key="name" type="button" class="btn btn-secondary" :aria-pressed="liveMode === name" @click="liveMode = name">{{ name }}</button></div>
          <p>{{ liveModes[liveMode] }} {{ liveMode === 'Collaborate' ? 'Mic: ordinary permissions, snapshots on speech where supported.' : 'Mic off.' }}</p>
          <p>Sent screenshots are saved and may go to a remote model. Stop Live or Esc ends sharing.</p>
          <LiveProgressOptions v-model:automatic="automatic" v-model:follow="follow" v-model:stream="stream" :mode="liveMode" :picker="session.available" />
          <label v-if="session.available && transport.screenChange" class="change-hints">
            <input v-model="changeHints" type="checkbox" />
            <span>Use local Omni for this share. Compare before/after previews locally when a picker target changes.</span>
          </label>
          <div class="live-sources">
            <button v-if="session.available" class="btn btn-secondary" :disabled="!canShare" @click="session.start('picker')">Choose source</button>
            <button v-if="canCapture" class="btn btn-secondary" :disabled="!canShare" @click="session.start('display')">Share main display</button>
            <span v-if="!session.available && !canCapture">Screen sharing unavailable in this webview.</span>
            <button class="btn btn-secondary" @click="consent = false">Cancel</button>
          </div>
        </div>
        <div v-if="sharing" class="live-strip">
          <span role="status">{{ liveMode }} · {{ opening ? 'Connecting…' : source === 'display' ? 'Main display' : 'Selected source' }} · {{ progressLabel || (!view.voice ? 'Snapshot on send' : live.utteranceImages ? 'Snapshot on speech' : 'Voice without screen') }}</span>
          <div v-if="pttAvailable && transport.ptt">
            <button class="btn btn-secondary" type="button" :aria-pressed="!!view.pttArmed"
              :disabled="!view.pttArmed && (!!view.voice || startingVoice || setup.busy.value || checking)" @click="togglePtt">
              {{ view.pttArmed ? 'Disable' : 'Enable' }} global hold to talk · Ctrl/⌘ Alt Shift V
            </button>
            <span v-if="view.pttHeld" role="status">Release to finish speaking</span>
          </div>
          <LivePreview :frame="frame" :reply="annotation" :provisional="provisional" :preview="session.preview.value" :observe-changes="streaming"
            :classify="changeHints ? session.classifyChange : undefined" @changed="autoCheck" />
          <button v-if="canPause" type="button" class="btn btn-secondary" @click="pause">Pause checks</button>
          <button v-if="canCheck" type="button" class="btn btn-secondary" title="Send a fresh screenshot for guidance without tools" @click="checkProgress()">Check progress</button>
        </div>
        <div v-if="live.speechPreview && live.hearingId != null && !live.wakeWord" class="voice-transcript">
          <div class="voice-phrase" role="status"><strong>Draft · sends automatically:</strong> {{ live.speechPreview }}</div>
        </div>
        <div v-else-if="live.transcript" class="voice-transcript">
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
          <span v-if="!live.working">Ask anything or talk through what you’re working on.</span>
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

    <div v-if="line || aside || live.working" class="status" role="status" :title="line || aside">
      <span v-if="live.working" class="status-dot" aria-hidden="true" />
      <span class="status-line">{{ line || aside }}<template v-if="line === 'Listening' && voiceState === 'Listening' && !live.wakeWord && !view.pttArmed && !live.speechPreview"> · Speech sends automatically</template></span>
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

    <VoiceSetupPrompt :setup="setup" />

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

    <div class="message-dock">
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
        :disabled="view.pttArmed || opening || checking || stopping || startingVoice || (!view.voice && (setup.busy.value || (sharing && liveMode !== 'Collaborate')))"
        :title="view.voice ? `${view.voice} · Turn microphone off` : 'Turn microphone on · Speech sends automatically'"
        aria-label="Microphone" :aria-description="!view.voice ? 'Speech sends automatically.' : undefined"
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
      <div v-if="canCapture && !sharing" class="capture-control">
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
.live-strip, .live-consent { max-height: 42vh; overflow: auto; flex: none; background: var(--surface); border-radius: var(--radius-md); padding: 8px; font-size: var(--text-sm); }
.live-strip { max-height: 50vh; text-align: center; color: var(--text-muted); }
.live-consent { max-height: 65vh; padding-bottom: 0; }
.live-sources { position: sticky; bottom: 0; padding: 4px 0; background: var(--surface); }
.live-sources button.btn { padding: 4px 6px; font-size: var(--text-xs); }
.live-consent .live-modes button { padding: 4px 7px; font-size: var(--text-xs); }
.live-consent p { margin: 6px 0; line-height: 1.4; }
.live-consent button { margin: 2px; }
.live-modes { display: flex; flex-wrap: wrap; margin-top: 4px; }
.live-modes button[aria-pressed='true'] { background: var(--text); color: var(--surface); }
.live-strip .btn { margin: 2px; }
.change-hints { display: flex; align-items: start; gap: 6px; margin-bottom: 6px; line-height: 1.4; }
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
  background: color-mix(in srgb, var(--surface) 84%, transparent);
}

html[data-companion-panel] .widget:not(.folded) {
  background-color: color-mix(in srgb, var(--bg) 80%, transparent);
}

@media (prefers-reduced-transparency: reduce) {
  html[data-companion-panel] .widget:not(.folded) { background: var(--bg); }
}

.widget.working {
  border-color: color-mix(in srgb, var(--accent) 55%, var(--border-strong));
}

.top {
  flex: none;
  height: 32px;
  display: grid;
  grid-template-columns: minmax(0, 1fr) 32px auto;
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

.signal {
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 2px;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  color: var(--accent);
  position: relative;
}
.signal i { width: 2.5px; height: 5px; border-radius: 4px; background: currentColor; }
.signal i:nth-child(2) { height: 12px; animation-delay: -0.35s; }
.signal i:nth-child(3) { height: 18px; animation-delay: -0.2s; }
.signal i:nth-child(4) { height: 10px; animation-delay: -0.05s; }
.signal.unread::after, .signal.attention::after {
  content: ''; position: absolute; top: 0; right: -2px; width: 6px; height: 6px;
  border-radius: 50%; background: var(--success); box-shadow: 0 0 0 2px var(--surface);
}
.signal.attention::after { background: var(--danger); }
@media (prefers-reduced-motion: no-preference) {
  .working .signal:not(.attention) i { animation-name: breathe; animation-duration: .7s; animation-iteration-count: infinite; animation-direction: alternate; }
  .widget:not(.folded) .card { animation: reveal .18s var(--ease); }
}
@keyframes breathe { to { transform: scaleY(.52); } }
@keyframes reveal { from { opacity: .45; transform: translateY(4px); } }

@keyframes pulse {
  to { opacity: 0.35; }
}

.project {
  font-size: var(--text-base);
  font-weight: 600;
  color: var(--text);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.grip {
  width: 32px;
  height: 18px;
  display: grid;
  place-items: center;
  cursor: grab;
}

.grip:active {
  cursor: grabbing;
}

.grip span {
  width: 20px;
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

.icon-btn {
  width: 26px;
  height: 28px;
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
  padding: 14px 12px;
  border-radius: 14px;
  background: color-mix(in srgb, var(--surface) 52%, transparent);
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
  font-size: var(--text-md);
  line-height: 1.58;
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
  font-size: var(--text-xs);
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
  font-size: var(--text-xs);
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
  width: 30px;
  height: 30px;
  display: grid;
  place-items: center;
  border-radius: 50%;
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
  width: 30px;
  height: 30px;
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
  background: var(--accent);
  color: var(--on-accent);
}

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

.model-chip:hover {
  color: var(--text);
  background: var(--hover);
}

.model-chip-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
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
.pill-open {
  flex: 1; min-width: 0; height: 100%; display: flex; gap: 5px; align-items: center;
  padding: 0 0 0 4px; border-radius: 20px; font: 600 12px/1 var(--font-ui); color: inherit;
}
.pill-open:hover, .pill-grip:hover { background: var(--hover); }
.pill-open .signal { color: var(--accent); }
[data-voice="Listening"] .pill-open .signal { color: var(--voice-listening); }
[data-voice="Thinking"] .pill-open .signal { color: var(--voice-thinking); }
[data-voice="Speaking"] .pill-open .signal { color: var(--voice-speaking); }
.pill-open :deep(svg) { margin-left: auto; color: var(--text-muted); flex: none; }
.pill-open [role=status] { line-height: 1.4; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.pill-grip { display: grid; place-items: center; width: 23px; height: 100%; cursor: grab; border-radius: 0 20px 20px 0; }
.pill-grip:active { cursor: grabbing; }
.pill-grip span { width: 10px; height: 15px; background: radial-gradient(circle, var(--text-faint) 1px, transparent 1.4px) 0 0/5px 5px; }
.quick-stop { flex: none; display: grid; place-items: center; width: 26px; height: 26px; border-radius: 50%; color: var(--text); background: var(--active); }
.quick-stop.screen { color: var(--bg); background: var(--danger); }
.quick-stop.voice { color: var(--on-accent); background: var(--accent); }
.quick-stop:hover { filter: brightness(1.18); }
.folded .pill-open:not(:has(svg)) .signal { width: 16px; gap: 1px; }
.folded .pill-open:not(:has(svg)) { font-size: 11px; gap: 4px; padding-left: 2px; }
/* The pill is a fixed 124px: the longest state name needs the room of two bars and half the grip. */
.folded[data-voice] .pill-open .signal { width: 10px; }
.folded[data-voice] .pill-open .signal i:nth-child(n+4) { display: none; }
.folded[data-voice] .pill-open { gap: 3px; }
.folded[data-voice] .pill-grip { width: 14px; }
.folded:has(.quick-stop:not(.voice)) .signal { display: none; }
.folded:has(.quick-stop:not(.voice)) .pill-open { justify-content: center; }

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
  font-size: var(--text-xs);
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
  .widget,
  .status-dot {
    animation: none;
  }
}
</style>
