<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { engine } from '../bridge';
import { engineCall, engineTooOld, readable } from '../engineTools';
import type { VoiceView } from '../types';
import { useVoiceSignal, waitingForMic } from '../voiceSignal';
import SGroup from './settings/SGroup.vue';
import SRow from './settings/SRow.vue';

const props = defineProps<{ voice: VoiceView }>();
const { source, quiet } = useVoiceSignal(() => props.voice);
const status = computed(() => {
  const voice = props.voice;
  if (voice.listening) return quiet.value ? 'Low input' : 'Receiving audio';
  if (testing.value) return 'Testing microphone';
  return waitingForMic(voice) ?? (voice.problem ? 'Input unavailable' : 'Not listening');
});

/** The engine's microphone test: levels only, nothing recorded or sent. */
interface MicTest {
  listening: boolean;
  source: string | null;
  level: number | null;
  threshold: number | null;
  speech: boolean;
  problem: string | null;
}
const test = ref<MicTest | null>(null);
const testing = ref(false);
const testProblem = ref('');
// Replies to an earlier test must not revive the meter.
let run = 0;
let timer: ReturnType<typeof setTimeout> | undefined;

async function poll(action: 'start' | 'read', current: number) {
  try {
    const status = await engineCall<MicTest>('mic_test', { action });
    if (current !== run) return;
    test.value = status;
    if (status.listening) {
      // The engine closes the microphone by itself when these reads stop.
      timer = setTimeout(() => void poll('read', current), 100);
      return;
    }
    testProblem.value = status.problem ?? '';
  } catch (error) {
    if (current !== run) return;
    testProblem.value = engineTooOld(error) ? 'Update Dial to test the microphone here.' : readable(error);
  }
  testing.value = false;
}
function startTest() {
  testing.value = true;
  testProblem.value = '';
  test.value = null;
  void poll('start', ++run);
}
function stopTest() {
  if (!testing.value) return;
  run++;
  clearTimeout(timer);
  testing.value = false;
  void engineCall('mic_test', { action: 'stop' }).catch(() => {});
}
// Voice mode takes the microphone over in the engine.
watch(() => props.voice.phase, (phase) => { if (phase !== 'off') stopTest(); });
onBeforeUnmount(stopTest);

const SAMPLE = 'Hi, this is Dial. If you can hear me, spoken replies are working.';

/** Speech levels span decades, so the meter shows decibels: -60 dB is empty, -10 dB is full. */
const percent = (level: number | null | undefined) =>
  level ? Math.max(0, Math.min(100, (20 * Math.log10(level) + 60) * 2)) : 0;
</script>

<template>
  <SGroup title="Voice check">
    <SRow :label="status" stacked>
      <div class="health">
        <template v-if="voice.listening">
          <bdi v-if="source">{{ source }}</bdi>
          <meter min="0" max="100" :value="voice.level" aria-label="Microphone input level" />
          <span v-if="quiet">Check your input and microphone permissions if you’re speaking.</span>
          <span>Voice mode is on. Speech can be sent to this chat.</span>
        </template>
        <span v-if="voice.problem" role="alert">{{ voice.problem }}</span>
        <button v-if="voice.phase !== 'off'" class="btn btn-secondary" @click="engine.voiceStop()">End voice mode</button>
        <template v-else>
          <template v-if="testing">
            <bdi v-if="test?.source">{{ test.source }}</bdi>
            <div class="test-meter">
              <meter min="0" max="100" :value="percent(test?.level)" aria-label="Microphone test level" />
              <i v-if="test?.threshold" class="threshold" :style="{ left: `${percent(test.threshold)}%` }" aria-hidden="true" />
            </div>
            <span role="status">{{ !test?.source ? 'Opening the microphone…' : test.speech ? 'Speech detected' : 'No speech detected' }}</span>
            <span>Speak normally: the level should pass the line, and background sound should stay below it. Changes to the settings above apply as you test.</span>
          </template>
          <span v-if="testProblem" role="alert">{{ testProblem }}</span>
          <button class="btn btn-secondary" @click="testing ? stopTest() : startTest()">{{ testing ? 'Stop test' : 'Test microphone' }}</button>
          <span>The test shows levels only. Nothing is recorded or sent, and opening settings never starts it.</span>
        </template>
      </div>
    </SRow>
    <SRow label="Speaker" description="Hear a short sentence in the voice Dial replies with.">
      <button type="button" class="btn btn-secondary" @click="engine.readAloud(voice.reading ? null : SAMPLE)">{{ voice.reading ? 'Stop' : 'Play sample' }}</button>
    </SRow>
  </SGroup>
</template>

<style scoped>
.health { display: grid; gap: var(--space-sm); justify-items: start; overflow-wrap: anywhere; width: 100%; }
meter { width: 100%; }
.test-meter { position: relative; width: 100%; }
.threshold { position: absolute; top: 0; bottom: 0; width: 2px; background: currentColor; pointer-events: none; }
</style>
