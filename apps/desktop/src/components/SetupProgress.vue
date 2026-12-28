<script setup lang="ts">
// Progress of one running setup, with Stop. The setup's own call reports how it ended.
import { ref, watch } from "vue";
import { setupApi, showToast } from "../bridge";
import { installPercent } from "../modelDownloadProgress";

const props = defineProps<{ id: string; name: string; line: string; label: string }>();
const cancelling = ref(false);
watch(() => props.id, () => { cancelling.value = false; });

async function cancel() {
  const id = props.id;
  if (cancelling.value) return;
  cancelling.value = true;
  try {
    // Nothing to stop while a plan is being reviewed or once the work is done.
    if (!await setupApi.cancel(id) && props.id === id) {
      cancelling.value = false;
      showToast("This step can't be stopped right now.");
    }
  } catch (error) {
    if (props.id === id) cancelling.value = false;
    showToast(String(error));
  }
}
</script>

<template>
  <div class="setup-progress">
    <p role="status">{{ cancelling ? `Stopping ${name}…` : line || `Setting up ${name}…` }}</p>
    <progress :aria-label="label" :value="cancelling ? undefined : installPercent(line)" max="100" />
    <button type="button" class="btn btn-secondary" :aria-label="`Stop ${name} setup`" :disabled="cancelling" @click="cancel">Stop</button>
  </div>
</template>

<style scoped>
.setup-progress { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.setup-progress p { margin: 0; flex: 1 1 100%; overflow-wrap: anywhere; }
.setup-progress progress { flex: 1; min-width: 120px; }
</style>
