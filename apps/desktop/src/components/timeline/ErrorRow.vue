<script setup lang="ts">
// A failed turn's error, with what can be done about it: copy it, retry the turn, and for a local
// model the fixes that match the failure.
import { computed, ref } from "vue";
import { engine, showToast } from "../../bridge";
import type { TextMatch } from "../../chatFind";
import { engineCall } from "../../engineTools";
import { lastWorkingModel, retryWith } from "../../modelRetry";
import { canCompact, copyText } from "../../sessionActions";
import type { Entry, OpenSnapshot } from "../../types";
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

/** Classify local-model error text so error cards offer concrete next steps. */
function localErrorKind(message: string): "context" | "server" | null {
  if (!props.snapshot().model?.local) return null;
  const lower = message.toLowerCase();
  if (/context|too large|token limit|n_ctx|exceed/.test(lower)) return "context";
  if (/out of memory|oom|exited|refused|could not start|not running|broken pipe|connection reset|model server/.test(lower)) return "server";
  return null;
}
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
      <div v-if="last && (fallback || localErrorKind(entry.message))" class="error-actions">
        <button v-if="localErrorKind(entry.message) === 'context' && canCompact(snapshot())" class="btn btn-secondary" @click="engine.compact(snapshot())">Compact</button>
        <button v-if="localErrorKind(entry.message) === 'context'" class="btn btn-secondary" @click="openLocalContextSettings">Context settings</button>
        <button v-if="localErrorKind(entry.message) === 'server' && snapshot().model?.managedLocal" class="btn btn-secondary" :disabled="restartingModel || snapshot().turnRunning" @click="restartLocalModel">{{ restartingModel ? 'Unloading…' : 'Unload / restart model' }}</button>
        <button v-if="fallback" class="btn btn-secondary" :disabled="switching || snapshot().turnRunning" title="The last model that answered. The chat switches to it and sends the prompt again." @click="retryWithFallback">Switch to {{ fallback.label }} and retry</button>
        <button class="btn btn-secondary" @click="ui.modelPickerOpen = true">Switch model</button>
      </div>
    </div>
    <button class="act copy-error" title="Copy error" aria-label="Copy error" @click="copyText(entry.message, 'Error copied')">
      <Icon name="copy" :size="14" />
    </button>
    <button v-if="last" class="btn btn-secondary retry" @click="engine.retryTurn(snapshot())">
      <Icon name="refresh" :size="13" /> Retry
    </button>
  </div>
</template>

<style scoped src="./rowParts.css"></style>
<style scoped>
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
