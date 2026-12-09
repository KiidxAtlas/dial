<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { piperSetupBusy, piperSetupProgress, piperSetupRevision, requestDesktopVoiceSetup } from "../bridge";
import type { OpenSnapshot } from "../types";
import { isPiperModelChoice, useVoiceSetup } from "../voiceSetup";
import Icon from "./Icon.vue";
import SRow from "./settings/SRow.vue";

const props = defineProps<{ snap: OpenSnapshot; disabled?: boolean }>();
const setup = useVoiceSetup();
const { prompt, busy, error } = setup;
const models = computed(() => prompt.value?.options.filter(option => isPiperModelChoice(option.id)) ?? []);
const repair = computed(() => prompt.value?.options.find(option => option.id === "piper"));
const selected = ref("");
const activeChoice = ref("");
const locked = computed(() => busy.value || piperSetupBusy.value || props.disabled);
watch([() => props.snap.workspace.root, () => props.snap.sessionId, () => props.snap.engineId, piperSetupRevision], () => {
  setup.clear();
  selected.value = "";
  activeChoice.value = "";
  const destination = props.snap;
  void setup.check("speaker", (kind, choice) => requestDesktopVoiceSetup(destination, kind, choice), () => {}, { offerReadyOptions: true });
}, { immediate: true });

function download(choice: string) {
  if (!choice || locked.value) return;
  activeChoice.value = choice;
  void setup.apply(choice);
}
</script>

<template>
  <SRow v-if="models.length || repair || prompt?.problem || error" :label="prompt?.problem || 'Piper voice'" :description="models.length ? 'Choose a Piper voice to download and use offline.' : 'Piper runs offline after setup.'">
    <div v-if="models.length || repair" class="piper-controls">
      <template v-if="models.length">
        <select v-model="selected" class="s-select" aria-label="Piper voice" :disabled="locked">
          <option disabled value="">Choose a voice…</option>
          <option v-for="model in models" :key="model.id" :value="model.id">{{ model.label }}</option>
        </select>
        <button type="button" class="btn btn-primary" :disabled="locked || !selected" @click="download(selected)">
          <Icon name="download" :size="14" /> Download and use
        </button>
      </template>
      <button v-if="repair" type="button" :class="['btn', models.length ? 'btn-secondary' : 'btn-primary']" :disabled="locked" @click="download(repair.id)">
        <Icon name="download" :size="14" /> {{ repair.label }}
      </button>
    </div>
    <template #below-text>
      <p v-if="piperSetupBusy && (models.length || repair)" role="status" class="s-desc">{{ piperSetupProgress(prompt?.problem, activeChoice) }}</p>
      <p v-if="prompt?.setupBlocker" class="s-desc">{{ prompt.setupBlocker }}</p>
      <p v-if="error" role="alert" class="s-error">{{ error }}</p>
    </template>
  </SRow>
</template>

<style scoped>
.piper-controls { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm); }
</style>
