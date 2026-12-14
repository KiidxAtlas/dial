<script setup lang="ts">
import { computed } from "vue";
import { engine, repairDesktopMicrophone } from "../bridge";
import type { VoiceView } from "../types";
import Icon from "./Icon.vue";
import WakePreview from "./WakePreview.vue";

const props = defineProps<{ voice: VoiceView; turnRunning: boolean }>();
const emit = defineEmits<{ edit: [text: string] }>();
// Display the shared listener without taking control of its microphone session.
const background = computed(() => props.voice.phase === "off");
const followingUp = computed(() => background.value ? props.voice.companionWake === "active" : props.voice.wakeActive);

/** Dial is working on what it heard, so a misheard request can still be stopped. */
const misheardChance = computed(() => !followingUp.value && props.voice.phase === "thinking" && props.turnRunning && !!props.voice.heard);

function editHeard() {
  const text = props.voice.heard;
  if (!text) return;
  void engine.voiceCancel();
  emit("edit", text);
}

const wakeStandby = computed(() => background.value
  ? props.voice.companionWake === "standby"
  : !!props.voice.wakeWord && props.voice.listening && !props.voice.wakeActive);
const panelPhase = computed(() => {
  if (followingUp.value) return "listening";
  if (!background.value) return props.voice.phase;
  return wakeStandby.value ? "listening" : "paused";
});
const wakeStatus = computed(() => wakeStandby.value ? "Wake word standby · say “Hey Dial”" : "Wake word heard · Listening for your request…");

const status = computed(() => {
  if (followingUp.value) return wakeStatus.value;
  if (background.value) return wakeStandby.value ? wakeStatus.value : "Wake word enabled · Not listening";
  switch (props.voice.phase) {
    case "starting": return "Starting voice…";
    case "listening": return props.voice.wakeWord ? wakeStatus.value : props.voice.hearing ? "Hearing you…" : "Listening…";
    case "thinking": return props.voice.wakeWord ? "Dial is working…" : props.voice.hearing ? "Hearing you… Dial keeps working" : props.voice.listening ? "Dial is working… talk anytime" : "Dial is working…";
    case "speaking": return props.voice.hearing ? "Hearing you…" : props.voice.muted ? "Replies muted" : "Speaking";
    case "paused": return props.voice.problem ?? "Microphone off · tap to listen";
  }
  return "";
});

/** Heard speech waiting for Dial, oldest first. */
const queuedText = computed(() => props.voice.queued.map((text) => `“${text}”`).join(" · "));

/** What tapping the orb does right now, for its label; `null` when it does nothing. */
const action = computed(() => {
  switch (props.voice.phase) {
    case "listening": return "Turn the microphone off";
    case "speaking": return "Stop reading aloud";
    case "paused": return "Turn the microphone on";
  }
  return null;
});
const needsSetup = computed(() => props.voice.phase === "paused" && !!props.voice.problem?.includes("Set up voice"));
</script>

<template>
  <section class="voice" :class="[panelPhase, { 'wake-standby': wakeStandby }]" :style="{ '--level': voice.level / 100 }" aria-label="Voice mode" aria-live="polite">
    <button
      class="orb"
      :disabled="!action"
      :aria-label="action ?? status"
      :title="action ?? status"
      @click="engine.voiceTap()"
    >
      <span class="halo" aria-hidden="true" />
      <span class="ring" />
      <span class="bars" aria-hidden="true"><i /><i /><i /><i /></span>
      <Icon v-if="background || followingUp || voice.phase === 'listening' || voice.phase === 'paused' || voice.phase === 'starting'" name="mic" :size="20" />
    </button>
    <div class="text">
      <div class="status" :class="{ problem: voice.phase === 'paused' && voice.problem }">{{ status }}</div>
      <WakePreview v-if="followingUp && voice.wakePreview" class="heard" :text="voice.wakePreview" />
      <div v-else-if="followingUp" class="heard hint">Dial sends your request when you finish speaking.</div>
      <div v-else-if="background && !wakeStandby" class="heard hint">Check capture privacy and Settings → Companion → Wake word.</div>
      <div v-else-if="voice.queued.length" class="heard queued truncate" :title="queuedText">
        Queued{{ voice.queued.length > 1 ? ` (${voice.queued.length})` : "" }}: {{ queuedText }} · sent in order when Dial is free
      </div>
      <div v-else-if="voice.heard" class="heard truncate" :title="voice.heard">“{{ voice.heard }}”</div>
      <div v-else-if="wakeStandby || voice.wakeWord" class="heard hint">Wake word uses your local speech recognizer.</div>
      <div v-else class="heard hint">{{ voice.muted ? 'Just talk; Dial replies in the chat.' : 'Just talk; Dial answers out loud. Talk over a reply to stop it.' }}</div>
    </div>
    <button v-if="needsSetup" class="btn btn-secondary" @click="repairDesktopMicrophone">Set up voice…</button>
    <div v-if="misheardChance" class="misheard">
      <button class="btn btn-secondary" title="Stop this request; tap the orb to talk again" @click="engine.voiceCancel()">Cancel</button>
      <button class="btn btn-secondary" title="Stop this request and fix the text in the message box" @click="editHeard">Edit</button>
    </div>
    <button v-if="!background" class="end" title="End voice mode" aria-label="End voice mode" @click="engine.voiceStop()">
      <Icon name="cross" :size="15" />
    </button>
  </section>
</template>

<style scoped>
.voice {
  display: flex;
  align-items: center;
  gap: var(--space-md-lg);
  padding: var(--space-md) var(--space-md-lg) var(--space-md) var(--space-md);
  border-radius: var(--radius-xl);
  background: var(--glass);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  border: 1px solid var(--border-strong);
}
.orb {
  position: relative;
  flex: none;
  display: grid;
  place-items: center;
  width: 48px;
  height: 48px;
  border-radius: 50%;
  background: var(--accent);
  color: var(--on-accent);
  transition: transform var(--dur-base) var(--ease), background var(--dur-base) var(--ease);
}
.orb:not(:disabled):hover { transform: scale(1.05); }
.orb:disabled { cursor: default; }
.paused .orb, .starting .orb { background: var(--raised); color: var(--text); border: 1px solid var(--border-strong); }
.wake-standby.listening .orb { background: var(--raised); color: var(--text); border: 1px solid var(--accent); }
.wake-standby.listening :is(.ring, .halo) { display: none; }
.ring {
  position: absolute;
  inset: -4px;
  border-radius: 50%;
  border: 2px solid var(--accent);
  opacity: 0;
  pointer-events: none;
}
.listening .ring { animation: pulse 1.4s var(--ease) infinite; }
/* The microphone level: a halo that grows with how loud the room is. */
.halo {
  position: absolute;
  inset: 0;
  border-radius: 50%;
  background: var(--accent);
  opacity: 0;
  pointer-events: none;
  z-index: -1;
  transition: transform 90ms linear, opacity 90ms linear;
}
.listening .halo {
  opacity: calc(0.15 + var(--level, 0) * 0.35);
  transform: scale(calc(1 + var(--level, 0) * 0.55));
}
.misheard { display: flex; gap: var(--space-xs-sm); flex: none; }
.misheard .btn { padding: var(--space-xs) var(--space-sm-md); font-size: var(--text-sm); }
.thinking .ring {
  opacity: 1;
  border-color: var(--accent) transparent transparent transparent;
  animation: spin 0.9s linear infinite;
}
.bars { display: none; gap: 3px; align-items: center; height: 18px; }
.speaking .bars, .thinking .bars { display: flex; }
.bars i {
  display: block;
  width: 3px;
  height: 6px;
  border-radius: 2px;
  background: currentColor;
}
.speaking .bars i { animation: wave 0.9s ease-in-out infinite; }
.speaking .bars i:nth-child(2) { animation-delay: -0.6s; }
.speaking .bars i:nth-child(3) { animation-delay: -0.3s; }
.speaking .bars i:nth-child(4) { animation-delay: -0.45s; }
.text { flex: 1; min-width: 0; }
.status { font-weight: 600; color: var(--text); }
.status.problem { font-weight: 500; color: var(--text-muted); }
.heard { margin-top: var(--space-xxs); font-size: var(--text-sm); color: var(--text-muted); }
.heard.hint { color: var(--text-faint); }
.heard.queued { color: var(--text); font-style: italic; }
.end {
  display: grid;
  place-items: center;
  width: 32px;
  height: 32px;
  border-radius: 50%;
  background: var(--danger, #d9534f);
  color: var(--on-accent);
  transition: filter var(--dur-fast) var(--ease);
}
.end:hover { filter: brightness(1.1); }
@keyframes pulse {
  0% { opacity: 0.7; transform: scale(0.95); }
  100% { opacity: 0; transform: scale(1.35); }
}
@keyframes spin { to { transform: rotate(360deg); } }
@keyframes wave {
  0%, 100% { height: 5px; }
  50% { height: 18px; }
}
@media (prefers-reduced-motion: reduce) {
  .ring, .bars i { animation: none !important; }
  .listening .ring { opacity: 0.6; }
}
</style>
