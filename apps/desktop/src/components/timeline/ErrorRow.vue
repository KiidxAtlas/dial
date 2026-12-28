<script setup lang="ts">
// A failed turn's error, with what can be done about it: copy it, retry the turn, and for a local
// model the fixes that match the failure.
import { computed, ref } from "vue";
import CopyButton from "../CopyButton.vue";
import { engine, showToast } from "../../bridge";
import type { TextMatch } from "../../chatFind";
import { engineCall } from "../../engineTools";
import { lastWorkingModel, retryWith } from "../../modelRetry";
import { canCompact } from "../../sessionActions";
import type { Entry, OpenSnapshot } from "../../types";
import { localFailure, localFailureAdvice } from "../../setupState";
import { ui } from "../../ui";
import FindText from "../FindText.vue";
import Icon from "../Icon.vue";

const props = defineProps<{
  snapshot: () => OpenSnapshot;
  entry: Extract<Entry, { kind: "error" }>;
  /** The find occurrence in this row, if the current one is here. */
  match?: TextMatch;
  /** The error that ended the latest turn, which can be retried. */
  last: boolean;
}>();

const localKind = computed(() => props.snapshot().model?.local ? localFailure(props.entry.message) : null);
const advice = computed(() => localKind.value && localFailureAdvice(props.entry.message));
/** A shorter prompt needs less memory, so both failures can be fixed from the context side. */
const contextHelps = computed(() => localKind.value === "context" || localKind.value === "memory");
const fallback = computed(() => props.last ? lastWorkingModel(props.snapshot()) : null);
const switching = ref(false);
async function retryWithFallback() {
  if (!fallback.value || switching.value) return;
  switching.value = true;
  try { await retryWith(props.snapshot(), fallback.value); }
  finally { switching.value = false; }
}
const restartingModel = ref(false);
async function restartLocalModel() {
  if (restartingModel.value || props.snapshot().turnRunning) return;
  restartingModel.value = true;
  try {
    await engineCall("restart_model", {}, props.snapshot().workspace.root);
    showToast("Local model unloaded. It will reload cleanly on the next turn.");
  } catch (error) {
    showToast(String(error));
  } finally {
    restartingModel.value = false;
  }
}
function openLocalContextSettings() {
  ui.settingsTab = "";
  ui.settingsOpen = true;
}
</script>

<template>
  <div class="error">
    <div class="error-body">
      <span><strong>Error:</strong> <FindText v-if="match" :text="entry.message" :match="match" /><template v-else>{{ entry.message }}</template></span>
      <p v-if="last && advice" class="error-advice">{{ advice.summary }} {{ advice.action }}</p>
      <div v-if="last && (fallback || localKind)" class="error-actions">
        <button v-if="contextHelps && canCompact(snapshot())" class="btn btn-secondary" @click="engine.compact(snapshot())">Compact</button>
        <button v-if="contextHelps" class="btn btn-secondary" @click="openLocalContextSettings">Context settings</button>
        <button v-if="localKind && localKind !== 'context' && snapshot().model?.managedLocal" class="btn btn-secondary" :disabled="restartingModel || snapshot().turnRunning" @click="restartLocalModel">{{ restartingModel ? 'Unloading…' : 'Unload / restart model' }}</button>
        <button v-if="fallback" class="btn btn-secondary" :disabled="switching || snapshot().turnRunning" title="The last model that answered. The chat switches to it and sends the prompt again." @click="retryWithFallback">Switch to {{ fallback.label }} and retry</button>
        <button class="btn btn-secondary" @click="ui.modelPickerOpen = true">Switch model</button>
      </div>
    </div>
    <CopyButton class="act copy-error" label="Copy error" :text="entry.message" />
    <button v-if="last" class="btn btn-secondary retry" @click="engine.retryTurn(snapshot())">
      <Icon name="refresh" :size="13" /> Retry
    </button>
  </div>
</template>

<style scoped src="./rowParts.css"></style>
<style scoped>
.error-advice {
  margin: 4px 0 0;
}
.error .copy-error {
  flex: none;
  width: 26px;
  height: 26px;
  color: inherit;
  opacity: 0.7;
  user-select: none;
  -webkit-user-select: none;
}
.error .copy-error:hover {
  opacity: 1;
}
.error {
  display: flex;
  align-items: flex-start;
  gap: var(--space-md);
  padding: var(--space-sm) var(--space-md);
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--danger) 9%, transparent);
  color: var(--danger);
  font-size: var(--text-ui);
  white-space: pre-wrap;
  user-select: text;
  -webkit-user-select: text;
}
.error-body {
  flex: 1;
  min-width: 0;
  display: grid;
  gap: var(--space-sm);
}
.error-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs-sm);
}
.error span {
  min-width: 0;
  overflow-wrap: anywhere;
  padding-top: var(--space-xxs);
}
.error .retry {
  flex: none;
  gap: var(--space-xs-sm);
  user-select: none;
  -webkit-user-select: none;
}
</style>
