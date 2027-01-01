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
import { localFailure, turnFailure } from "../../setupState";
import { ui } from "../../ui";
import FindText from "../FindText.vue";

const props = defineProps<{
  snapshot: () => OpenSnapshot;
  entry: Extract<Entry, { kind: "error" }>;
  /** The find occurrence in this row, if the current one is here. */
  match?: TextMatch;
  /** The error that ended the latest turn, which can be retried. */
  last: boolean;
}>();

const localKind = computed(() => props.snapshot().model?.local ? localFailure(props.entry.message) : null);
const failure = computed(() => turnFailure(props.entry.message, !!props.snapshot().model?.local));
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
    <div class="error-head">
      <strong>{{ failure.title }}</strong>
      <CopyButton class="act copy-error" label="Copy error" :text="entry.message" />
    </div>
    <p class="error-message"><FindText v-if="match" :text="entry.message" :match="match" /><template v-else>{{ entry.message }}</template></p>
    <p v-if="last && failure.action">{{ failure.action }}</p>
    <div v-if="last" class="error-actions">
      <button class="btn btn-primary" @click="engine.retryTurn(snapshot())">Try again</button>
      <button v-if="fallback" class="btn btn-secondary" :disabled="switching || snapshot().turnRunning" title="The last model that answered. The chat switches to it and sends the prompt again." @click="retryWithFallback">Switch to {{ fallback.label }} and retry</button>
      <button class="btn btn-secondary" @click="ui.modelPickerOpen = true">Use another model</button>
      <button v-if="contextHelps && canCompact(snapshot())" class="btn btn-secondary" @click="engine.compact(snapshot())">Compact</button>
      <button v-if="contextHelps" class="btn btn-secondary" @click="openLocalContextSettings">Context settings</button>
      <button v-if="localKind && localKind !== 'context' && snapshot().model?.managedLocal" class="btn btn-secondary" :disabled="restartingModel || snapshot().turnRunning" @click="restartLocalModel">{{ restartingModel ? 'Unloading…' : 'Unload / restart model' }}</button>
    </div>
  </div>
</template>

<style scoped src="./rowParts.css"></style>
<style scoped>
.error {
  padding: 16px;
  border-radius: var(--radius-lg);
  background: var(--surface);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--danger) 45%, transparent);
  color: var(--text-muted);
  font-size: var(--text-md);
  line-height: 1.5;
  overflow-wrap: anywhere;
  user-select: text;
  -webkit-user-select: text;
}
.error-head { display: flex; align-items: flex-start; gap: var(--space-sm); }
.error-head strong { flex: 1; min-width: 0; font-size: var(--text-input); font-weight: 550; color: var(--text-strong); }
.error p { margin: 4px 0 0; }
.error-message { white-space: pre-wrap; }
.copy-error { flex: none; margin: -2px -4px 0 0; user-select: none; -webkit-user-select: none; }
.error-actions { display: flex; flex-wrap: wrap; gap: var(--space-sm); margin-top: 14px; user-select: none; -webkit-user-select: none; }
</style>
