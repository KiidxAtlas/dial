<script setup lang="ts">
import { computed } from 'vue';
import { isPiperModelChoice, type useVoiceSetup } from '../voiceSetup';
const { setup } = defineProps<{ setup: ReturnType<typeof useVoiceSetup> }>();
const { prompt, busy, progress, error } = setup;
const piperModels = computed(() => prompt.value?.options.filter(option => isPiperModelChoice(option.id)) ?? []);
const otherOptions = computed(() => prompt.value?.options.filter(option => !isPiperModelChoice(option.id)) ?? []);
</script>

<template>
  <section v-if="prompt || busy" class="voice-setup" aria-label="Voice setup">
    <template v-if="busy">
      <p role="status">{{ progress ? `Downloading voice: ${progress.done} of ${progress.total} MB` : prompt ? 'Setting up voice…' : 'Checking voice…' }}</p>
      <progress v-if="progress && progress.total > 0" aria-label="Voice download" :value="progress.done" :max="progress.total" />
      <progress v-else aria-label="Voice setup in progress" />
      <button type="button" class="btn btn-secondary" @click="setup.clear()">Dismiss</button>
      <small v-if="prompt">Setup will continue in the background without starting voice.</small>
    </template>
    <template v-else-if="prompt">
      <p v-if="prompt.problem">{{ prompt.problem }}</p>
      <p v-if="error" role="alert">{{ error }}</p>
      <p v-else-if="prompt.setupBlocker">{{ prompt.setupBlocker }}</p>
      <p v-else-if="!prompt.options.length && !prompt.problem">No automatic voice setup is available on this system.</p>
      <p v-else-if="!prompt.problem">{{ prompt.kind === 'microphone'
        ? 'Set up local dictation to use your microphone. Spoken replies are optional.'
        : 'Choose a local voice for spoken replies. This does not turn on your microphone.' }}</p>
      <div v-if="piperModels.length" role="group" aria-label="Piper voices" class="voice-setup-models">
        <p>Piper voices</p>
        <div class="voice-setup-actions">
          <button v-for="option in piperModels" :key="option.id" type="button" class="btn btn-primary" @click="setup.apply(option.id)">{{ option.label }}</button>
        </div>
      </div>
      <div class="voice-setup-actions">
        <button v-for="option in otherOptions" :key="option.id" type="button" class="btn btn-primary" @click="setup.apply(option.id)">{{ option.label }}</button>
        <button type="button" class="btn btn-secondary" @click="setup.clear()">{{ prompt.options.length ? 'Not now' : 'Dismiss' }}</button>
      </div>
      <small v-if="prompt.options.some(option => option.id !== 'enable')">Dial may download a runtime and model. The voice runs locally after setup.</small>
    </template>
  </section>
</template>

<style scoped>
.voice-setup { flex: none; max-height: 150px; overflow: auto; padding: var(--space-sm) var(--space-sm-md); border: 1px solid var(--border-strong); border-radius: var(--radius-md); background: var(--raised); font-size: var(--text-xs); }
p { margin: 0 0 var(--space-xs); overflow-wrap: anywhere; }
progress { margin-right: var(--space-sm); vertical-align: middle; accent-color: var(--accent); }
.voice-setup-actions { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); }
.voice-setup-models { margin-bottom: var(--space-xs-sm); }
small { display: block; margin-top: var(--space-xs); }
</style>
