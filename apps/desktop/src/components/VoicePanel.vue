<script setup lang="ts">
import { computed } from "vue";
import { engine, repairDesktopMicrophone, snapshot } from "../bridge";
import type { VoiceView } from "../types";
import { ui } from '../ui';
import { useVoiceSignal, useVoiceWaveform, waitingForMic, wakeMicrophoneOwner } from '../voiceSignal';
import Icon from "./Icon.vue";
import WakePreview from "./WakePreview.vue";

const props = defineProps<{ voice: VoiceView; turnRunning: boolean }>();
const emit = defineEmits<{ edit: [text: string] }>();
const { source, quiet } = useVoiceSignal(() => props.voice);
const levels = useVoiceWaveform(() => props.voice);
// A background Companion owns its own microphone. Never target it from this tab.
const background = computed(() => props.voice.phase === 'off');
const wake = computed(() => {
  const v = props.voice;
  if (background.value) return v.companionWake;
  return v.wakeWord && v.listening ? (v.wakeActive ? 'active' : 'standby') : null;
});
const open = computed(() => background.value ? !!wake.value : props.voice.listening);
const waiting = computed(() => waitingForMic(props.voice));
const requested = computed(() => open.value || !!waiting.value);
const canToggle = computed(() => !background.value && props.voice.phase !== 'starting' && !props.voice.pushToTalk);
const retry = computed(() => canToggle.value && !requested.value && !!props.voice.problem);
const micAction = computed(() => retry.value ? 'Retry microphone' : requested.value ? 'Mute microphone' : 'Unmute microphone');
const correcting = computed(() => props.voice.phase === 'thinking' && props.turnRunning && !!props.voice.heard && wake.value !== 'active');
const sent = computed(() => !wake.value && !background.value && !!props.voice.heard);
const preview = computed(() => {
  const v = props.voice;
  if (wake.value === 'active') return v.wakePreview;
  if (!background.value && !v.wakeWord && v.listening && v.hearingId != null) return v.speechPreview?.trim();
  return null;
});
const status = computed(() => {
  const v = props.voice;
  if (waiting.value) return waiting.value;
  if (wake.value === 'active') return 'Wake word heard · Listening for your request';
  if (wake.value === 'standby') return 'Wake word standby · Say “Hey Dial”';
  if (background.value) return 'Wake word enabled · Not listening';
  if (!open.value) return v.pushToTalk ? 'Hold the shortcut to talk' : 'Microphone off';
  if (v.hearing) return 'Hearing you…';
  if (v.hearingId != null) return 'Listening for more…';
  return quiet.value ? 'Listening · Low input' : 'Listening';
});
const hint = computed(() => {
  if (wake.value) return wake.value === 'active' ? 'Sends when you finish speaking.' : '“Hey Dial” sends to the selected chat.';
  if (background.value) return 'Check capture privacy and Settings → Voice → Wake word.';
  if (!open.value) return '';
  return props.voice.muted ? 'Speech sends automatically. Dial replies in chat.' : 'Speech sends automatically. Dial replies out loud.';
});
const queue = computed(() => props.voice.queued.map(text => `“${text}”`).join(' · '));
function editHeard() {
  const text = props.voice.heard;
  if (!text || (!correcting.value && !sent.value)) return;
  if (correcting.value) void engine.voiceCancel();
  emit('edit', text);
}
</script>

<template>
  <section class="voice" :class="{ live: open }" aria-label="Voice mode">
    <div class="line">
      <button class="capture" :class="{ open }" :disabled="!canToggle"
        :aria-label="canToggle ? micAction : status" :title="canToggle ? micAction : status"
        @click="engine.voiceTap({ microphone: !requested })">
        <Icon name="mic" :size="18" />
        <span v-if="canToggle">{{ retry ? 'Retry' : requested ? 'Mute' : 'Unmute' }}</span>
      </button>
      <div class="text">
        <div role="status" class="status">{{ status }}<span v-if="voice.phase === 'thinking'" class="thinking"> · Thinking</span><span v-else-if="voice.phase === 'speaking'" class="speaking"> · Speaking</span></div>
        <button v-if="!background && (voice.phase === 'speaking' || source || quiet || waiting || voice.problem)" class="mic-source truncate"
          :aria-label="source ? `Input: ${source}. Open voice settings` : 'Open voice settings'"
          :title="voice.phase === 'speaking' ? 'Voice settings · Speech program and speed' : source ? `Input: ${source} · Voice settings` : 'Voice settings'"
          @click="ui.settingsTab = 'voice'; ui.settingsOpen = true">
          <template v-if="source && voice.phase !== 'speaking'">Input: <bdi>{{ source }}</bdi></template><template v-else>Voice settings</template>
        </button>
      </div>
      <div v-if="levels.length" class="meter" aria-hidden="true">
        <i v-for="(level, index) in levels" :key="index" :style="{ height: `${2 + level * .26}px` }" />
      </div>
      <button v-if="!background && voice.phase === 'speaking'" class="interrupt" @click="engine.voiceTap({ stopPlayback: true })">
        <Icon name="stop" :size="18" />Stop reading aloud
      </button>
      <button v-if="!background" class="end" title="End voice mode" aria-label="End voice mode" @click="engine.voiceStop()">
        <Icon name="cross" :size="18" /><span>End</span>
      </button>
    </div>
    <div v-if="!background && voice.problem" role="alert" class="detail problem">{{ voice.problem }}</div>
    <div v-else-if="quiet" class="detail">If you’re speaking, check your input and microphone permissions.</div>
    <div v-else-if="wake" class="detail">
      <bdi class="wake-owner truncate" :title="wakeMicrophoneOwner(snapshot?.collabChats)">{{ wakeMicrophoneOwner(snapshot?.collabChats) }}</bdi>
      {{ hint }}
    </div>
    <div v-else-if="preview" class="detail">Speech sends automatically.</div>
    <div v-else-if="hint && !correcting && (background || !voice.heard)" class="detail">{{ hint }}</div>
    <div v-if="preview" class="transcript draft">
      <strong>Draft</strong><WakePreview :text="preview" :title="preview" />
      <button v-if="!wake && !voice.pushToTalk && !waiting"
        type="button" class="btn btn-primary send-now" :disabled="!voice.heldToken"
        :title="voice.heldToken ? undefined : 'This voice engine has not provided a sendable draft'"
        @click="voice.heldToken && engine.voiceTap({ heldToken: voice.heldToken })">Send Now</button>
    </div>
    <div v-if="correcting || (!preview && sent)" class="transcript">
      <strong>{{ correcting ? 'Working on' : 'Last sent' }}</strong>
      <bdi class="truncate" :title="voice.heard ?? undefined">{{ voice.heard }}</bdi>
    </div>
    <div v-if="!background && queue" class="transcript">
      <strong>Queued ({{ voice.queued.length }})</strong><bdi class="truncate" :title="queue">{{ queue }}</bdi>
    </div>
    <div v-if="!background" class="actions">
      <button v-if="voice.problem?.includes('Set up voice') && !voice.pushToTalk" class="btn btn-secondary" @click="repairDesktopMicrophone">Set up voice…</button>
      <button v-if="sent && !preview && !turnRunning && voice.phase !== 'speaking'" class="btn btn-secondary"
        title="Add the last voice message to your draft without sending" @click="editHeard">Edit in composer</button>
      <template v-if="correcting">
        <button class="btn btn-secondary" title="Stop this request" @click="engine.voiceCancel()">Stop request</button>
        <button class="btn btn-secondary" title="Stop this request and append it to your draft" @click="editHeard">Edit</button>
      </template>
    </div>
  </section>
</template>

<style scoped>
.voice {
  container-type: inline-size;
  padding: var(--space-md);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-xl);
  background: var(--glass);
  backdrop-filter: var(--glass-blur);
  color: var(--text);
  font-size: var(--text-sm);
}
.voice.live { border-color: color-mix(in srgb, var(--accent) 44%, var(--border)); }
.line, .line > button, .meter, .transcript, .actions { display: flex; align-items: center; gap: var(--space-sm); }
.line > button {
  flex: none; justify-content: center; min-height: 36px; padding: 0 12px;
  border-radius: 999px; gap: 4px; font-weight: 600; border: 1px solid var(--border-strong);
}
.line .capture { height: 42px; background: var(--raised); color: var(--text); }
.line .capture.open, .line .interrupt { background: var(--accent); color: var(--on-accent); }
.capture:disabled { cursor: default; }
.mic-source { display: block; max-width: 100%; color: var(--text-muted); text-decoration: underline; text-underline-offset: 2px; }
.mic-source:focus-visible { outline-offset: -2px; }
.meter { flex: none; width: 94px; overflow: hidden; justify-content: flex-end; gap: 2px; color: var(--accent); }
.meter i { flex: 0 0 2px; background: currentColor; border-radius: 2px; transition: height 80ms linear; }
.text { min-width: 0; flex: 1; overflow-wrap: anywhere; }
.status { font-weight: 600; font-size: var(--text-base); }
.detail, .status span, .transcript strong { color: var(--text-muted); }
.status .thinking { color: var(--voice-thinking); }
.status .speaking { color: var(--voice-speaking); }
.detail, .transcript { margin-top: var(--space-sm); overflow-wrap: anywhere; }
.problem { color: var(--danger); max-height: 5lh; overflow-y: auto; }
.transcript { border-top: 1px solid var(--border); padding-top: var(--space-sm); font-size: var(--text-base); }
.transcript strong { flex: none; font-size: var(--text-sm); }
.wake-owner { display: block; }
.draft strong { color: var(--accent); }
.draft .preview { min-width: 0; mask-image: linear-gradient(to right, transparent, black 6px); padding-left: 6px; }
.send-now { flex: none; margin-left: auto; font-size: var(--text-sm); }
.actions { flex-wrap: wrap; justify-content: flex-end; }
.actions:not(:empty) { margin-top: var(--space-sm); }
.actions .btn { font-size: inherit; padding: var(--space-xs) var(--space-sm-md); }
.line .end { color: var(--danger); background: color-mix(in srgb, var(--danger) 9%, transparent); }
.line .end:hover { background: color-mix(in srgb, var(--danger) 16%, transparent); }
@container (max-width: 520px) {
  .line { flex-wrap: wrap; }
  .interrupt { order: 2; width: 100%; }
  .meter { width: 58px; }
}
@container (max-width: 240px) {
  .line .end span { display: none; }
  .line .end { padding: 0; width: 36px; }
}
@container (max-width: 300px) {
  .draft { flex-wrap: wrap; }
  .draft .preview { order: 1; flex-basis: 100%; }
  .line { justify-content: space-between; }
  .text { flex-basis: 100%; order: 1; }
}
button:enabled:hover { filter: brightness(1.12); }
button:focus-visible { outline: 2px solid var(--focus-border); outline-offset: 2px; }
@media (prefers-reduced-motion: reduce) { .meter i { transition: none; } }
</style>
