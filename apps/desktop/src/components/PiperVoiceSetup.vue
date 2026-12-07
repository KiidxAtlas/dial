<script setup lang="ts">
import { computed, watch } from "vue";
import { piperSetupBusy, piperSetupProgress, piperSetupRevision, requestDesktopVoiceSetup } from "../bridge";
import type { OpenSnapshot } from "../types";
import { useVoiceSetup } from "../voiceSetup";
import Icon from "./Icon.vue";
import SRow from "./settings/SRow.vue";

const props = defineProps<{ snap: OpenSnapshot; disabled?: boolean }>();
const setup = useVoiceSetup();
const { prompt, busy, error } = setup;
const choice = computed(() => prompt.value?.options.find(option => option.id === "piper"));
watch([() => props.snap.workspace.root, () => props.snap.sessionId, () => props.snap.engineId, piperSetupRevision], () => {
  setup.clear();
  const destination = props.snap;
  void setup.check("speaker", (kind, choice) => requestDesktopVoiceSetup(destination, kind, choice), () => {});
}, { immediate: true });

function download() {
  if (choice.value && !props.disabled && !piperSetupBusy.value) void setup.apply(choice.value.id);
}
</script>

<template>
  <SRow v-if="prompt?.problem || error" :label="prompt?.problem || 'Piper setup'" description="Piper runs offline after setup. The default voice is Lessac Medium (US English).">
    <button v-if="choice" class="btn btn-primary" :disabled="busy || piperSetupBusy || disabled" @click="download">
      <Icon name="download" :size="14" /> {{ piperSetupBusy ? 'Setting up…' : choice.label }}
    </button>
    <template #below-text>
      <p v-if="piperSetupBusy && choice" role="status" class="s-desc">{{ piperSetupProgress(prompt?.problem) }}</p>
      <p v-if="prompt?.setupBlocker" class="s-desc">{{ prompt.setupBlocker }}</p>
      <p v-if="error" role="alert" class="s-error">{{ error }}</p>
    </template>
  </SRow>
</template>
