<script setup lang="ts">
// A slim line under the top bar while a newer app or engine release exists.
import { computed } from "vue";
import { bannerKey, engineUpdateAvailable, updateAvailable, updates } from "../updates";
import { ui } from "../ui";
import Icon from "./Icon.vue";
import WhatsNew from "./WhatsNew.vue";
import { snapshot } from "../bridge";
import { installPercent } from "../modelDownloadProgress";

const engineLatest = computed(() =>
  updates.engine?.state === "checked" && engineUpdateAvailable() ? updates.engine.status : null,
);
const text = computed(() => {
  const parts = [];
  if (updates.app && !updates.appInstalled) parts.push(`Dial Desktop ${updates.app.version}`);
  if (updates.appInstalled) return "Dial Desktop installed. Restart to finish.";
  if (engineLatest.value) parts.push(`Dial engine ${engineLatest.value.latest}`);
  return parts.length ? `${parts.join(" and ")} ${parts.length > 1 ? "are" : "is"} available` : "";
});
const shown = computed(() => !!text.value && updates.dismissed !== bannerKey());
const busy = computed(() => updates.appPhase !== "idle" || updates.appChecking || !!updates.engineBusy);

const status = computed(() => updates.engineProgress || updates.appStatus ||
  (updates.appChecking ? "Checking for updates…" : updates.engineError ? "Engine update failed. See Details." : text.value));

async function update() {
  if (!updates.app && !engineLatest.value?.can_update) openUpdates();
  else await updateAvailable();
}

function openUpdates() {
  ui.settingsTab = "updates";
  ui.settingsOpen = true;
}
</script>

<template>
  <div v-if="shown" class="banner" role="status">
    <Icon name="download" :size="14" />
    <span class="truncate" :title="status">{{ status }}</span>
    <progress v-if="busy" aria-label="Update progress" :value="updates.engineBusy ? installPercent(updates.engineProgress) : updates.appProgress" :max="updates.engineBusy ? 100 : 1" />
    <button class="link" :disabled="busy" @click="update">{{ updates.app ? updates.appAction : "Update" }}</button>
    <button class="link muted" @click="openUpdates">Details</button>
    <button class="close" title="Hide until the next release" aria-label="Hide until the next release" @click="updates.dismissed = bannerKey()">
      <Icon name="cross" :size="12" />
    </button>
  </div>
  <WhatsNew v-else-if="snapshot && !snapshot.turnRunning && !snapshot.approvals.length && !snapshot.question" />
</template>

<style scoped>
.banner {
  flex: none;
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  padding: var(--space-xs-sm) var(--space-lg);
  border-bottom: 1px solid var(--border);
  background: color-mix(in srgb, var(--accent) 8%, var(--bg));
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.banner > :first-child {
  color: var(--accent);
  flex: none;
}
.banner progress { width: min(12vw, 96px); accent-color: var(--accent); }
.link {
  flex: none;
  color: var(--text);
  font-weight: 500;
}
.link:hover:not(:disabled) {
  text-decoration: underline;
}
.link:disabled {
  opacity: var(--disabled);
}
.muted {
  color: var(--text-muted);
  font-weight: 400;
}
.close {
  margin-left: auto;
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
}
.close:hover {
  background: var(--hover);
  color: var(--text);
}
</style>
