<script setup lang="ts">
import { computed } from 'vue';
import { engine } from '../bridge';
import type { VoiceView } from '../types';
import { useVoiceSignal, waitingForMic } from '../voiceSignal';
import SGroup from './settings/SGroup.vue';
import SRow from './settings/SRow.vue';

const props = defineProps<{ voice: VoiceView }>();
const { source, quiet } = useVoiceSignal(() => props.voice);
const status = computed(() => {
  const voice = props.voice;
  if (voice.listening) return quiet.value ? 'Low input' : 'Receiving audio';
  return waitingForMic(voice) ?? (voice.problem ? 'Input unavailable' : 'Not listening');
});
</script>

<template>
  <SGroup title="Live microphone in this chat">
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
        <span v-else>This meter only monitors voice mode. Opening settings never starts recording.</span>
      </div>
    </SRow>
  </SGroup>
</template>

<style scoped>
.health { display: grid; gap: var(--space-sm); justify-items: start; overflow-wrap: anywhere; width: 100%; }
meter { width: 100%; }
</style>
