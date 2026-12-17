<script setup lang="ts">
import { computed } from "vue";
import { engine, repairDesktopMicrophone } from "../bridge";
import type { VoiceView } from "../types";
import Icon from "./Icon.vue";
import WakePreview from "./WakePreview.vue";

const props = defineProps<{ voice: VoiceView; turnRunning: boolean }>();
const emit = defineEmits<{ edit: [text: string] }>();
// A background Companion owns its own microphone. Never target it from this tab.
const background = computed(() => props.voice.phase === 'off');
const wake = computed(() => {
  const v = props.voice;
  if (background.value) return v.companionWake;
  return v.wakeWord && v.listening ? (v.wakeActive ? 'active' : 'standby') : null;
});
const open = computed(() => background.value ? !!wake.value : props.voice.listening);
const canToggle = computed(() => !background.value && props.voice.phase !== 'starting' && !props.voice.pushToTalk);
const micAction = computed(() => open.value ? 'Turn the microphone off' : 'Turn the microphone on');
const correcting = computed(() => props.voice.phase === 'thinking' && props.turnRunning && !!props.voice.heard && wake.value !== 'active');
const preview = computed(() => {
  const v = props.voice;
  if (wake.value === 'active') return v.wakePreview;
  if (!background.value && !v.wakeWord && v.listening && v.hearingId != null) return v.speechPreview;
  return null;
});
const status = computed(() => {
  const v = props.voice;
  if (v.phase === 'starting') return 'Starting voice…';
  if (wake.value === 'active') return 'Wake word heard · Listening for your request';
  if (wake.value === 'standby') return 'Wake word standby · Say “Hey Dial”';
  if (background.value) return 'Wake word enabled · Not listening';
  if (!open.value) return v.pushToTalk ? 'Hold the shortcut to talk' : 'Microphone off';
  if (v.hearing) return 'Hearing you…';
  return v.hearingId != null ? 'Listening for more…' : 'Listening';
});
const hint = computed(() => {
  if (wake.value === 'active') return 'Dial sends your request when you finish speaking.';
  if (wake.value === 'standby') return 'Wake word uses your local speech recognizer.';
  if (background.value) return 'Check capture privacy and Settings → Companion → Wake word.';
  if (!open.value) return '';
  return props.voice.muted ? 'Dial replies in chat.' : 'Speak naturally. Dial replies out loud.';
});
const queue = computed(() => props.voice.queued.map(text => `“${text}”`).join(' · '));
function editHeard() {
  const text = props.voice.heard;
  if (!text) return;
  void engine.voiceCancel();
  emit('edit', text);
}
</script>

<template>
  <section class="voice" aria-label="Voice mode">
    <div class="line">
      <button class="capture" :class="{ open }" :disabled="!canToggle"
        :aria-label="canToggle ? micAction : status" :title="canToggle ? micAction : status"
        @click="engine.voiceTap({ microphone: !open })">
        <Icon name="mic" :size="18" />
        <span v-if="open && !background" class="meter" aria-hidden="true">
          <i v-for="peak in [10, 18, 24, 15, 9]" :key="peak" :style="{ height: `${3 + peak * voice.level / 100}px` }" />
        </span>
      </button>
      <div class="text">
        <div role="status" class="status">{{ status }}<span v-if="voice.phase === 'thinking'"> · Working</span><span v-else-if="voice.phase === 'speaking'"> · Speaking</span></div>
        <div v-if="preview" class="draft"><strong>Draft</strong><WakePreview :text="preview" :title="preview" /></div>
        <div v-else-if="!background && voice.problem" role="alert" class="detail">{{ voice.problem }}</div>
        <div v-else-if="!wake && !background && voice.heard && !correcting" class="detail truncate" :title="voice.heard">Last sent: “{{ voice.heard }}”</div>
        <div v-else-if="hint && !correcting" class="detail">{{ hint }}</div>
        <div v-if="correcting" class="detail truncate" :title="voice.heard ?? undefined">Working on: “{{ voice.heard }}”</div>
        <div v-if="!background && queue" class="truncate" :title="queue">Queued ({{ voice.queued.length }}): {{ queue }}</div>
      </div>
      <button v-if="!background" class="end" title="End voice mode" aria-label="End voice mode" @click="engine.voiceStop()"><Icon name="cross" :size="15" /></button>
    </div>
    <div v-if="!background" class="actions">
      <button v-if="voice.phase === 'speaking'" class="btn btn-secondary" @click="engine.voiceTap({ stopPlayback: true })">Stop reading aloud</button>
      <button v-if="voice.problem?.includes('Set up voice') && !voice.pushToTalk" class="btn btn-secondary" @click="repairDesktopMicrophone">Set up voice…</button>
      <template v-if="correcting">
        <button class="btn btn-secondary" title="Stop this request" @click="engine.voiceCancel()">Cancel request</button>
        <button class="btn btn-secondary" title="Stop this request and append it to your draft" @click="editHeard">Edit</button>
      </template>
    </div>
  </section>
</template>

<style scoped>
.voice {
  padding: var(--space-md);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-xl);
  background: var(--glass);
  backdrop-filter: var(--glass-blur);
  color: var(--text);
  font-size: var(--text-sm);
}
.line, .capture, .meter, .draft, .actions { display: flex; align-items: center; gap: var(--space-sm); }
.capture, .end { flex: none; display: flex; align-items: center; justify-content: center; border-radius: 999px; }
.capture { height: 40px; padding: 0 12px; background: var(--raised); border: 1px solid var(--border-strong); color: var(--text); }
.capture.open { background: var(--accent); color: var(--on-accent); border-color: transparent; }
.capture:disabled { cursor: default; }
.meter { gap: 2px; }
.meter i { width: 2px; background: currentColor; border-radius: 2px; transition: height 80ms linear; }
.text { min-width: 0; flex: 1; overflow-wrap: anywhere; }
.status { font-weight: 600; font-size: var(--text-base); }
.detail, .status span, .draft strong { color: var(--text-muted); }
.draft strong { flex: none; font-size: .9em; }
.draft .preview { min-width: 0; mask-image: linear-gradient(to right, transparent, black 6px); padding-left: 6px; }
.actions { flex-wrap: wrap; justify-content: flex-end; }
.actions:not(:empty) { margin-top: var(--space-sm); }
.actions .btn { font-size: inherit; padding: var(--space-xs) var(--space-sm-md); }
.end { width: 32px; height: 32px; background: var(--danger); color: var(--on-accent); }
button:enabled:hover { filter: brightness(1.12); }
button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
@media (prefers-reduced-motion: reduce) { .meter i { transition: none; } }
</style>
