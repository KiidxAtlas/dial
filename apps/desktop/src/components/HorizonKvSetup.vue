<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { showToast } from "../bridge";
import { capabilitySetup, checkCapabilities, installCapabilities } from "../capabilitySetup";
import { installPercent } from "../modelDownloadProgress";
import type { OpenSnapshot } from "../types";
import Icon from "./Icon.vue";
import SRow from "./settings/SRow.vue";

const props = defineProps<{ snap: OpenSnapshot }>();

const capability = computed(
  () => capabilitySetup.report?.capabilities.find((c) => c.id === "horizon-kv") ?? null,
);
const installing = computed(() => capabilitySetup.installing === "horizon-kv");
const locked = computed(() => !!capabilitySetup.installing);
const error = ref("");
const notice = ref("");

watch(
  [() => props.snap.workspace.root, () => props.snap.engineId],
  () => {
    void checkCapabilities();
  },
  { immediate: true },
);

const status = computed(() => {
  if (installing.value) return { text: "Installing…", kind: undefined } as const;
  if (capability.value?.installed) return { text: "Installed", kind: "ok" } as const;
  if (capability.value?.supported === false) return { text: "Unavailable", kind: "warn" } as const;
  if (capability.value) return { text: "Not installed", kind: "warn" } as const;
  return null;
});

const description = computed(() => {
  if (capability.value?.installed) {
    return "Ready in Dial’s local MLX Python runtime. Local MLX-LM models attach HorizonKV automatically.";
  }
  if (capability.value?.supported === false) {
    return "HorizonKV requires a Mac with Apple Silicon.";
  }
  if (capability.value?.setupBlocker) {
    return capability.value.setupBlocker;
  }
  if (capabilitySetup.loading && !capability.value) {
    return "Checking Dial’s local MLX Python runtime…";
  }
  return "Installs HorizonKV (ashhart/HKV) into Dial’s private MLX Python runtime, setting up the MLX runtime first if needed.";
});

const canInstall = computed(
  () =>
    !!capability.value &&
    !capability.value.installed &&
    capability.value.supported !== false &&
    !capability.value.setupBlocker,
);

async function install() {
  if (locked.value || !capability.value) return;
  error.value = "";
  notice.value = "";
  try {
    const result = await installCapabilities([capability.value]);
    error.value = result.error;
    notice.value = result.notice;
    if (!result.error) showToast("HorizonKV installed and ready");
  } catch (cause) {
    error.value = String(cause);
  }
}
</script>

<template>
  <SRow label="HorizonKV runtime package" :status="status" :description="description">
    <button
      v-if="canInstall"
      type="button"
      class="btn btn-primary"
      :disabled="locked"
      @click="install"
    >
      <template v-if="installing">Installing…</template>
      <template v-else-if="error"><Icon name="download" :size="14" /> Retry install</template>
      <template v-else><Icon name="download" :size="14" /> Install HorizonKV</template>
    </button>
    <button
      v-else-if="!capability && capabilitySetup.error"
      type="button"
      class="btn btn-secondary"
      :disabled="capabilitySetup.loading"
      @click="checkCapabilities(true)"
    >
      Retry check
    </button>
    <template #below-text>
      <template v-if="installing">
        <p role="status" class="s-desc">{{ capabilitySetup.progress || "Installing HorizonKV…" }}</p>
        <progress
          aria-label="HorizonKV installation"
          :value="installPercent(capabilitySetup.progress)"
          max="100"
        />
      </template>
      <p v-if="notice" role="status" class="s-desc">{{ notice }}</p>
      <p v-if="error || (!capability && capabilitySetup.error)" role="alert" class="s-error">
        {{ error || capabilitySetup.error }}
      </p>
    </template>
  </SRow>
</template>

<style scoped>
progress {
  display: block;
  width: 100%;
  max-width: 240px;
  margin-top: var(--space-xs);
  accent-color: var(--accent);
}
</style>
