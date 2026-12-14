<script setup lang="ts">
import { onMounted, ref } from "vue";
import { collabApi } from "../../bridge";
import SGroup from "./SGroup.vue";
import SRow from "./SRow.vue";
import SSwitch from "./SSwitch.vue";

const enabled = ref<boolean | null>(null);
const saving = ref(false);
const problem = ref("");
onMounted(() => {
  void collabApi.wakeWord().then(
    value => { enabled.value = value; },
    () => { problem.value = "Could not load the wake word setting."; },
  );
});

async function save(next: boolean) {
  saving.value = true;
  problem.value = "";
  try {
    enabled.value = await collabApi.setWakeWord(next);
  } catch (error) {
    problem.value = String(error);
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <SGroup title="Wake word">
    <SRow label="Wake word" description="Say “Hey Dial” for the selected chat, or “Hey” plus an Identity’s name to use it for one reply there. “Hey Companion” or “Hey” plus a Companion chat’s name goes to Companion. The microphone glows while listening on-device. Requires local Dictation in Settings → Voice.">
      <SSwitch label="Wake word" :model-value="enabled ?? false" :disabled="enabled === null || saving" @update:model-value="save" />
    </SRow>
    <template #after>
      <p v-if="problem" class="s-note" role="alert">{{ problem }}</p>
    </template>
  </SGroup>
</template>
