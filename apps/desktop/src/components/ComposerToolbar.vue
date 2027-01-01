<script setup lang="ts">
import { computed, ref, useId, watch } from "vue";
import type { OpenSnapshot } from "../types";
import type { Draft } from "../draftInput";
import { engine } from "../bridge";
import { canCompact } from "../sessionActions";
import { MAX_ATTACHMENTS, MAX_FILE_BYTES } from "../attachmentFormats";
import { openMenu, ui, type MenuItem } from "../ui";
import { hearingExamples } from "../hearing";
import { lookBack, refreshReplay, replayStatus } from "../replay";
import Icon from "./Icon.vue";
import ModelPicker from "./ModelPicker.vue";
import ApprovalMenu from "./ApprovalMenu.vue";
import IdentityPicker from "./identities/IdentityPicker.vue";
import ContextMeter from "./ContextMeter.vue";
import PrivacyIndicator from "./PrivacyIndicator.vue";
import ComposerResearch from './ComposerResearch.vue';

const props = defineProps<{
  snap: OpenSnapshot;
  draft: Draft;
  canShare: boolean;
  voiceBlocked: boolean;
}>();
const emit = defineEmits<{ chooseFiles: []; pasteFiles: []; share: []; focusPrompt: [] }>();
const addButton = ref<HTMLButtonElement | null>(null);
const identityPicker = ref<InstanceType<typeof IdentityPicker> | null>(null);
const contextMeter = ref<InstanceType<typeof ContextMeter> | null>(null);
const privacy = ref<InstanceType<typeof PrivacyIndicator> | null>(null);
const approvalMenu = ref<InstanceType<typeof ApprovalMenu> | null>(null);
const modelPicker = ref<InstanceType<typeof ModelPicker> | null>(null);
defineExpose({
  showApprovals: () => approvalMenu.value?.show(),
  showModes: () => modelPicker.value?.showModes(),
});

const voiceActive = computed(() => props.snap.voice.phase !== "off");
const toggleVoice = () => voiceActive.value ? engine.voiceStop() : engine.voiceStart();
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
    await lookBack(props.draft, props.snap.workspace.root);
  } finally {
    savingReplay.value = false;
  }
  emit("focusPrompt");
}

const mac = computed(() => props.snap.platform === "macos");
const attachmentHelp = `Choose, paste or drop up to ${MAX_ATTACHMENTS} files (${MAX_FILE_BYTES / (1024 * 1024)} MiB each). Copies may be saved in this project when you send.`;
/** Everything beyond the prompt, model, approval mode and Send. Controls in use also show in the bar. */
function addMenu(event: MouseEvent) {
  const live = props.snap.connection.state === 'live';
  const spoken = !!props.snap.voice.spokenReplies;
  const items: MenuItem[] = [{ label: 'Attach files…', icon: 'file', run: () => emit("chooseFiles") }];
  if (mac.value) items.push({ label: 'Paste files or image', icon: 'copy', run: () => emit("pasteFiles") });
  if (props.canShare) items.push({ label: 'Share a screen…', icon: 'monitor', run: () => emit('share') });
  if (live || voiceActive.value) {
    items.push({ divider: true }, {
      label: voiceActive.value ? 'End voice mode' : 'Talk to Dial', icon: 'mic', disabled: props.voiceBlocked, run: toggleVoice,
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
</script>

<template>
  <div class="bar" @click.stop>
    <div class="setup-group" role="group" aria-label="Attachments and chat settings">
      <button ref="addButton" type="button" class="attach" aria-label="Add files and more"
        aria-haspopup="menu" :aria-expanded="!!ui.menu && ui.menu.anchor === addButton"
        :title="`Add files, voice, screen sharing and more. ${attachmentHelp}`"
        @click="addMenu" @contextmenu="addMenu">
        <Icon name="plus" :size="17" />
      </button>
      <ModelPicker ref="modelPicker" :snap="snap" />
      <ApprovalMenu ref="approvalMenu" :snap="snap" @modes="modelPicker?.showModes()" />
      <ComposerResearch :snap="snap" :draft="draft" @focus-prompt="emit('focusPrompt')" />
      <IdentityPicker ref="identityPicker" :snap="snap" />
    </div>
    <slot name="hint" />
    <div class="action-group" role="group" aria-label="Context, capture and sending">
      <ContextMeter v-if="snap.context || snap.connection.state === 'live'" ref="contextMeter"
        :key="JSON.stringify([snap.workspace.root, snap.sessionId, snap.model?.modelId, snap.model?.provider])"
        :snap="snap" :context="snap.context" :live="snap.connection.state === 'live'"
        :local="snap.model?.local ?? false" :can-compact="canCompact(snap)" @compact="engine.compact(snap)" />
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
      <button v-if="snap.connection.state === 'live' || voiceActive || wakeStatus"
        type="button" class="attach action-label mic" :class="{ 'wake-listening': wakeStatus }"
        aria-label="Voice mode" :aria-pressed="voiceActive" :aria-description="wakeStatus || undefined"
        :title="[wakeStatus, voiceActive ? 'End voice mode' : 'Talk to Dial using the microphone'].filter(Boolean).join(' — ')"
        :disabled="voiceBlocked" @click="toggleVoice">
        <Icon name="mic" :size="16" /><span aria-hidden="true">{{ voiceActive ? 'End' : 'Talk' }}</span>
      </button>
      <button v-if="snap.connection.state === 'live' || snap.voice.spokenReplies"
        type="button" class="attach action-label speech-toggle"
        aria-label="Read replies aloud in this chat" :aria-pressed="!!snap.voice.spokenReplies"
        :title="snap.voice.spokenReplies ? 'Dial reads replies aloud in this chat. Click to stop.' : 'Read replies aloud in this chat'"
        @click="engine.voiceMute(snap, !!snap.voice.spokenReplies)">
        <Icon :name="snap.voice.spokenReplies ? 'volume' : 'volumeOff'" :size="16" /><span aria-hidden="true">Read aloud</span>
      </button>
      <slot />
    </div>
  </div>
</template>

<style scoped>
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
.attach:hover:not(:disabled) { background: var(--hover); color: var(--text); }
.attach:disabled { opacity: var(--disabled); }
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
@container composer-bar (max-width: 680px) {
  :is(.mic, .speech-toggle) span { display: none; }
  :is(.mic, .speech-toggle) { width: 28px; padding: 0; }
}
/* A note typed while Dial works adds Send note beside Stop, which needs the words' room. */
@container composer-bar (max-width: 820px) {
  .bar:has(.split) :is(.mic, .speech-toggle) span { display: none; }
  .bar:has(.split) :is(.mic, .speech-toggle) { width: 28px; padding: 0; }
}
@container composer-bar (max-width: 900px) {
  .replay span { display: none; }
  .replay { width: 28px; padding: 0; }
}
.attach[aria-pressed="true"] { color: var(--accent); background: var(--active); }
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
.setup-group, .action-group { display: flex; align-items: center; gap: var(--space-xxs); }
.action-group { flex-wrap: wrap; max-width: 100%; margin-left: auto; justify-content: flex-end; }
.setup-group { flex: 0 1 auto; min-width: 0; max-width: min(100%, 530px); }
/* The box keeps its height when a draft adds Send note during a turn, so the chat above holds still:
   wide boxes shorten the model name to stay on one row, narrow ones use two rows throughout. */
@container composer-bar (min-width: 600.01px) {
  .bar:has(.turn-state) .setup-group { flex: 1000 1 0; min-width: 230px; max-width: max-content; }
}
@container composer-bar (max-width: 600px) {
  .bar:has(.turn-state) .setup-group { flex: 1 0 100%; max-width: 100%; }
}
/* Pickers keep their natural width so the mode sits beside the model, not mid-bar. */
.setup-group > .picker { flex: 0 1 auto; min-width: 0; }
@container composer-bar (max-width: 280px) {
  .setup-group, .setup-group > .picker { flex-wrap: wrap; }
}
@container composer-bar (max-width: 640px) {
  .action-group { flex: 1 1 auto; justify-content: flex-start; }
  .action-group > .privacy, .setup-group > .id-picker { position: static; }
  .action-group :deep(.privacy-panel) { left: 0; right: auto; max-width: 100%; }
  .setup-group :deep(.id-picker .popover) { right: 0; left: auto; max-width: 100%; }
}
</style>
