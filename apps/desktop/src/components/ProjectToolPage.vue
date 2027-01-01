<script setup lang="ts">
import { computed } from "vue";
import LoadingRows from "./LoadingRows.vue";
import ErrorNotice from "./ErrorNotice.vue";
import Icon from "./Icon.vue";
import { installPercent } from "../modelDownloadProgress";
import SPage from "./settings/SPage.vue";
import SGroup from "./settings/SGroup.vue";
import { TITLES, pageLive, type ProjectTab, type SetupPageProps } from "./projectPage";

const props = defineProps<SetupPageProps & {
  which: ProjectTab;
  loading: boolean;
  error?: string;
  ready?: boolean;
  settled?: boolean;
  busy?: string;
  phase?: string;
  hideRefresh?: boolean;
}>();
const emit = defineEmits<{ refresh: [] }>();
const live = computed(() => pageLive(props.snap));
const percent = computed(() => installPercent(props.phase ?? ""));
</script>

<template>
  <SPage :title="embedded ? '' : TITLES[which][0]" :description="embedded ? undefined : TITLES[which][1]">
    <template v-if="live && !embedded && !hideRefresh" #actions>
      <button class="btn btn-secondary" :disabled="loading || !!busy" @click="emit('refresh')"><Icon name="refresh" :size="14" /> Refresh</button>
    </template>

    <div v-if="phase" class="install-status s-card s-row" role="status">
      <progress v-if="percent != null" :value="percent" max="100" aria-label="Runtime download" />
      <span v-else class="spinner" aria-hidden="true" />
      {{ phase }}
    </div>
    <SGroup v-if="!live"><div class="s-empty">{{ snap.connection.state === "preview" ? "The design preview has no engine." : !snap.workspace ? "Install or choose a working Dial engine in Settings → Updates first." : "This page loads once the Dial engine is connected." }}</div></SGroup>
    <slot v-else-if="which === 'memory'" />
    <!-- Embedded under another page, the status card names what it is waiting for. -->
    <SGroup v-else-if="error || !ready" :title="embedded ? TITLES[which][0] : undefined">
      <ErrorNotice v-if="error" :title="`Could not load ${TITLES[which][0].toLowerCase()}`" :error="error" :busy="loading" @retry="emit('refresh')" />
      <LoadingRows v-else-if="loading" :label="`Loading ${TITLES[which][0].toLowerCase()}`" />
      <div v-else class="s-empty" role="status">
        {{ settled ? "Dial’s engine returned nothing for this page." : "Loading…" }}
        <button v-if="settled" type="button" class="s-link" @click="emit('refresh')">Try again</button>
      </div>
    </SGroup>
    <slot v-else />
  </SPage>
</template>

<style scoped>
.install-status { position: sticky; top: 0; z-index: 1; overflow-wrap: anywhere; margin-bottom: var(--space-md); }
.install-status progress { width: 6em; accent-color: var(--accent); }
</style>
