<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import Icon from "../Icon.vue";
import LoadingRows from "../LoadingRows.vue";
import { onBeforeUnmount, ref, watch } from "vue";
import { showToast } from "../../bridge";
import { ask } from "../../confirmation";

const props = defineProps<{ id: string }>();
const labels = { design: "design change", items: "item change", state: "state change", restore: "restore" };
interface Version { key: string; sequence: number; before: keyof typeof labels; at: number; count: number }
interface History { revision: string; versions: Version[] }
const dialog = ref<HTMLDialogElement>();
const history = ref<History>();
const error = ref("");
const busy = ref(false);
let session: AbortController | undefined;
const date = (v: Version) => new Date(v.at * 1000).toLocaleString();

function close() {
  session?.abort();
  dialog.value?.close();
}
watch(() => props.id, close);
onBeforeUnmount(close);

async function open() {
  session?.abort();
  session = new AbortController();
  const { signal } = session;
  history.value = undefined;
  error.value = "";
  busy.value = false;
  if (!dialog.value?.open) dialog.value?.showModal();
  try {
    const result = await invoke<History>("type_history", { id: props.id });
    if (!signal.aborted) history.value = result;
  } catch (failure) {
    if (!signal.aborted) error.value = String(failure);
  }
}

async function restore(version: Version) {
  if (!history.value || !session || busy.value) return;
  const { revision } = history.value;
  const { signal } = session;
  const id = props.id;
  busy.value = true;
  try {
    const confirmed = await ask(
      `Replace the design, items and app state with version ${version.sequence} from ${date(version)}? Your current version will be saved in History. Chats won’t change.`,
      { title: "Restore this version?", okLabel: "Restore", kind: "warning" }, signal,
    );
    if (!confirmed || signal.aborted || id !== props.id) return;
    await invoke("type_restore", { id, key: version.key, revision });
    if (!signal.aborted) {
      close();
      showToast("Version restored. Undo in History.");
    }
  } catch (failure) {
    if (!signal.aborted) error.value = String(failure);
  } finally {
    if (!signal.aborted) busy.value = false;
  }
}
</script>

<template>
  <button class="btn btn-ghost" aria-haspopup="dialog" @click="open">History</button>
  <Teleport to="body">
    <dialog ref="dialog" aria-label="Version history" @keydown.stop @cancel.prevent="close">
      <header class="dialog-head">
        <h2>Version history</h2>
        <button class="icon-btn" aria-label="Close" title="Close" autofocus @click="close"><Icon name="cross" :size="14" /></button>
      </header>
      <div v-if="error" role="alert">
        <p>{{ error }}</p>
        <button class="btn btn-secondary" :disabled="busy" @click="open">Reload history</button>
      </div>
      <LoadingRows v-else-if="!history" label="Loading versions" />
      <p v-else-if="!history.versions.length">No earlier versions yet. Changes to the design, items or app state will appear here.</p>
      <ol v-else>
        <li v-for="version in history.versions" :key="version.key">
          <div>
            Before {{ labels[version.before] }} · {{ version.count }} {{ version.count === 1 ? 'item' : 'items' }}
            <small>Version {{ version.sequence }} · {{ date(version) }}</small>
          </div>
          <button class="btn btn-secondary" :disabled="busy" :aria-label="`Restore version ${version.sequence} from ${date(version)}`" @click="restore(version)">Restore…</button>
        </li>
      </ol>
    </dialog>
  </Teleport>
</template>

<style scoped>
dialog {
  margin: auto;
  width: min(460px, 92vw);
  max-height: 80vh;
  padding: var(--space-lg);
  background: var(--surface);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-pop);
}
dialog[open] { display: flex; flex-direction: column; gap: var(--space-md); }
dialog::backdrop { background: var(--scrim); }
li { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: var(--space-sm); }
p { margin: 0; line-height: 1.5; overflow-wrap: anywhere; }
ol { list-style: none; margin: 0; padding: 0; overflow: auto; }
li { border-top: 1px solid var(--border); padding: var(--space-sm) 2px; }
small { display: block; margin-top: 3px; color: var(--text-muted); }
</style>
