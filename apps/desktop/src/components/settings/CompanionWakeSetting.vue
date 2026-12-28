<script setup lang="ts">
import { localComparison } from "./rowComparison";
import { onMounted, onUnmounted, ref, watch } from "vue";
import { capturePaused, collabApi, requestDesktopVoiceSetup, snapshot } from "../../bridge";
import { sameSessionWorker } from "../../draftInput";
import { useVoiceSetup } from "../../voiceSetup";
import { wakeMicrophoneOwner } from "../../voiceSignal";
import VoiceSetupPrompt from "../VoiceSetupPrompt.vue";
import SGroup from "./SGroup.vue";
import SRow from "./SRow.vue";
import SSwitch from "./SSwitch.vue";

const enabled = ref<boolean | null>(null);
const saving = ref(false);
const problem = ref("");
const setup = useVoiceSetup();
watch(() => snapshot.value?.workspace?.root, setup.clear);
onUnmounted(setup.clear);
onMounted(() => {
  void collabApi.wakeWord().then(
    value => { enabled.value = value; },
    () => { problem.value = "Could not load the wake word setting."; },
  );
});

async function save(next: boolean) {
  problem.value = "";
  if (!next) return persist(false);
  const snap = snapshot.value;
  if (!snap?.workspace) {
    problem.value = "Open a project to start listening.";
    return;
  }
  if (capturePaused.value) {
    problem.value = "Resume capture in the composer’s privacy menu first.";
    return;
  }
  const open = { ...snap, workspace: snap.workspace };
  await setup.check('microphone', async (_, choice) => {
    const report = await requestDesktopVoiceSetup(open, 'wake', choice);
    if (!choice && !report.ready && report.options.some(option => option.id === 'enable') && sameSessionWorker(snapshot.value, open)) {
      return requestDesktopVoiceSetup(open, 'wake', 'enable');
    }
    return report;
  }, () => {
    if (!sameSessionWorker(snapshot.value, open)) throw new Error('The chat changed. Try again.');
    return persist(true);
  });
}

async function persist(next: boolean) {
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
    <SRow label="Wake word"
      v-bind="saving || setup.busy.value ? {} : localComparison(enabled === true, false, save)"
      description="Enables local dictation, opens the microphone and downloads the fast detector (40–47 MB). Say “Hey Dial” to send a request to the selected chat.">
      <SSwitch label="Wake word" :model-value="enabled ?? false" :disabled="enabled === null || saving || setup.busy.value" @update:model-value="save" />
    </SRow>
    <template #after>
      <p v-if="problem" class="s-note" role="alert">{{ problem }}</p>
      <VoiceSetupPrompt :setup="setup" />
      <p v-if="enabled" class="s-note" role="status">
        <template v-if="capturePaused">Capture paused. Resume capture in the composer’s privacy menu.</template>
        <template v-else-if="snapshot?.voice.companionWake === 'active'">Microphone on · Listening for your request</template>
        <template v-else-if="snapshot?.voice.companionWake === 'standby'">Microphone on · Listening for “Hey Dial”</template>
        <template v-else>Microphone not listening yet. If it stays off, allow microphone access in system settings and toggle Wake word off and on.</template>
        <template v-if="!capturePaused && snapshot?.voice.companionWake"> · <bdi>{{ wakeMicrophoneOwner(snapshot.collabChats) }}</bdi></template>
      </p>
    </template>
  </SGroup>
</template>
