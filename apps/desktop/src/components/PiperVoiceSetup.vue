<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { piperJob, piperSetupBusy, piperSetupProgress, piperSetupRevision, requestDesktopVoiceSetup } from "../bridge";
import type { OpenSnapshot } from "../types";
import { isPiperModelChoice, useVoiceSetup } from "../voiceSetup";
import Icon from "./Icon.vue";
import SRow from "./settings/SRow.vue";

const props = defineProps<{ snap: OpenSnapshot; disabled?: boolean }>();
const setup = useVoiceSetup();
const { prompt, busy, error } = setup;
const models = computed(() => prompt.value?.options.filter(option => isPiperModelChoice(option.id)) ?? []);
const repair = computed(() => prompt.value?.options.find(option => option.id === "piper"));
const current = computed(() => models.value.find(model => model.selected));
const job = computed(() => piperJob.value?.root === props.snap.workspace.root ? piperJob.value : undefined);
const running = computed(() => job.value && !job.value.error);
const draft = ref("");
const candidate = computed(() => {
  const choice = running.value ? job.value?.choice : draft.value || job.value?.choice;
  return models.value.find(model => model.id === choice) ?? current.value;
});
const retry = computed(() => job.value?.error && job.value.choice === candidate.value?.id);
const transfer = computed(() => job.value?.progress);
const locked = computed(() => busy.value || piperSetupBusy.value || props.disabled);
const progressText = computed(() => {
  const bytes = transfer.value;
  if (bytes) return `Downloading ${candidate.value?.label}: ${bytes.done} of ${bytes.total} MB`;
  if (candidate.value?.installed) return repair.value ? 'Installing and testing Piper…' : 'Checking voice…';
  return piperSetupProgress(prompt.value?.problem, job.value?.choice);
});

function refresh() {
  setup.clear();
  draft.value = "";
  const destination = props.snap;
  void setup.check("speaker", (kind, choice) => requestDesktopVoiceSetup(destination, kind, choice), () => {}, { offerReadyOptions: true });
}
watch([() => props.snap.workspace.root, () => props.snap.sessionId, () => props.snap.engineId, piperSetupRevision], refresh, { immediate: true });

function apply(choice?: string) {
  if (!choice || locked.value || choice === current.value?.id) return;
  void setup.apply(choice);
}
</script>

<template>
  <SRow v-if="models.length || repair || prompt?.problem || prompt?.setupBlocker || error" :label="prompt?.problem || 'Piper voice'"
    :status="current ? { text: `Selected: ${current.label}`, kind: 'ok' } : null"
    :description="current ? 'Runs offline on this device.' : 'Choose a voice for offline speech.'">
    <div v-if="models.length || repair" class="piper-controls">
      <template v-if="models.length">
        <select :value="candidate?.id ?? ''" class="s-select" aria-label="Piper voice" :disabled="locked" @change="draft = ($event.target as HTMLSelectElement).value">
          <option disabled value="">Choose a voice…</option>
          <option v-for="model in models" :key="model.id" :value="model.id">{{ model.label }}{{ model.selected ? ' · Selected' : model.installed ? ' · Installed' : '' }}</option>
        </select>
        <button v-if="!candidate?.selected" type="button" class="btn btn-primary" :disabled="locked || !candidate" @click="apply(candidate?.id)">
          <template v-if="running">{{ candidate?.installed ? 'Switching…' : 'Downloading…' }}</template>
          <template v-else-if="retry">Retry</template>
          <template v-else-if="candidate?.installed">Use voice</template>
          <template v-else><Icon name="download" :size="14" /> Download and use</template>
        </button>
      </template>
      <button v-if="repair" type="button" :class="['btn', models.length ? 'btn-secondary' : 'btn-primary']" :disabled="locked" @click="apply(repair.id)">
        <Icon name="download" :size="14" /> {{ job?.error && job.choice === repair.id ? 'Retry' : repair.label }}
      </button>
    </div>
    <button v-else-if="error" class="btn btn-secondary" type="button" :disabled="locked" @click="refresh">Retry</button>
    <template #below-text>
      <template v-if="running">
        <p role="status" class="s-desc">{{ progressText }}</p>
        <progress aria-label="Piper setup" :value="transfer?.done" :max="transfer?.total" />
      </template>
      <p v-if="prompt?.setupBlocker" class="s-desc">{{ prompt.setupBlocker }}</p>
      <p v-if="error || retry || (repair && job?.choice === repair.id && job.error)" role="alert" class="s-error">{{ error || job?.error }}</p>
    </template>
  </SRow>
</template>

<style scoped>
.piper-controls { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm); }
progress { display: block; width: 100%; max-width: 240px; margin-top: var(--space-xs); accent-color: var(--accent); }
</style>
