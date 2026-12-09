<script setup lang="ts">
// The files and PDFs attached to an Identity: their card on the editor's overview and the
// full-size pane behind it. Both take dropped files.
import { ref, watch } from "vue";
import { showToast } from "../../bridge";
import { formatBytes, identityApi, loadIdentity, refreshIdentities, type IdentityFile } from "../../identities";
import Icon from "../Icon.vue";

const props = defineProps<{
  id: string;
  files: IdentityFile[];
  /** Which of the two to show; neither while another section is open full size. */
  view: "card" | "pane" | null;
}>();
const emit = defineEmits<{ open: [] }>();

const dropping = ref(false);
const addingFiles = ref(false);
const fileNotes = ref<Record<string, string>>({});

watch(
  () => props.files,
  (files) => {
    const next: Record<string, string> = {};
    for (const f of files) next[f.id] = f.note;
    fileNotes.value = next;
  },
  { immediate: true },
);

async function pickAndAddFiles() {
  try {
    const picked = await identityApi.pickFiles();
    if (!picked.length) return;
    addingFiles.value = true;
    let added = 0;
    for (const path of picked) {
      await identityApi.addFile(props.id, path);
      added++;
    }
    await loadIdentity(props.id);
    await refreshIdentities();
    showToast(`Attached ${added} ${added === 1 ? "file" : "files"}`);
  } catch (error) {
    showToast(String(error));
  } finally {
    addingFiles.value = false;
  }
}

function readAsBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const str = String(reader.result ?? "");
      const idx = str.indexOf(",");
      resolve(idx >= 0 ? str.slice(idx + 1) : str);
    };
    reader.onerror = () => reject(reader.error ?? new Error("Could not read file"));
    reader.readAsDataURL(file);
  });
}

async function onDropFiles(event: DragEvent) {
  dropping.value = false;
  const list = Array.from(event.dataTransfer?.files ?? []);
  if (!list.length) return;
  addingFiles.value = true;
  try {
    let added = 0;
    for (const file of list) {
      const b64 = await readAsBase64(file);
      await identityApi.addFileData(props.id, file.name, b64);
      added++;
    }
    await loadIdentity(props.id);
    await refreshIdentities();
    showToast(`Attached ${added} ${added === 1 ? "file" : "files"}`);
  } catch (error) {
    showToast(String(error));
  } finally {
    addingFiles.value = false;
  }
}

async function commitFileNote(file: IdentityFile) {
  const note = (fileNotes.value[file.id] ?? "").trim();
  if (note === file.note) return;
  try {
    await identityApi.updateFile(props.id, file.id, note);
    await loadIdentity(props.id);
  } catch (error) {
    showToast(String(error));
  }
}

async function removeFile(file: IdentityFile) {
  try {
    await identityApi.removeFile(props.id, file.id);
    await loadIdentity(props.id);
    await refreshIdentities();
  } catch (error) {
    showToast(String(error));
  }
}
</script>

<template>
  <section
    v-if="view === 'card'"
    class="card"
    :class="{ live: dropping || addingFiles }"
    aria-label="Files and PDFs"
    @dragover.prevent="dropping = true"
    @dragleave.self="dropping = false"
    @drop.prevent="onDropFiles"
  >
    <header class="card-head">
      <Icon name="file" :size="13" />
      <span class="card-title">Files &amp; PDFs</span>
      <span class="card-hint">read on demand</span>
      <button type="button" class="card-open" title="Open files full size" aria-label="Open files full size" @click="emit('open')">
        <Icon name="expand" :size="12" />
      </button>
    </header>
    <button v-if="!files.length" type="button" class="card-drop" @click="pickAndAddFiles">
      {{ addingFiles ? "Attaching…" : dropping ? "Drop to attach" : "Drop PDFs, specs, guides" }}
    </button>
    <div v-else class="card-items">
      <div v-for="file in files" :key="file.id" class="card-item">
        <div class="card-item-top">
          <span class="kind-badge" :class="file.kind">{{ file.kind.toUpperCase() }}</span>
          <button type="button" class="card-item-name truncate" :title="`Open ${file.name}`" @click="identityApi.openFile(props.id, file.id)">{{ file.name }}</button>
          <span class="item-meta mono">{{ formatBytes(file.size) }}</span>
          <button type="button" class="card-x" title="Remove file" aria-label="Remove file" @click="removeFile(file)">
            <Icon name="cross" :size="11" />
          </button>
        </div>
        <button v-if="file.note" type="button" class="card-item-sub truncate" title="Edit note" @click="emit('open')">{{ file.note }}</button>
      </div>
    </div>
    <footer class="card-foot">
      <span>{{ files.length ? `${files.length} ${files.length === 1 ? "file" : "files"} · read-only` : "none yet" }}</span>
      <button type="button" class="card-add" :disabled="addingFiles" @click="pickAndAddFiles">
        <Icon name="plus" :size="11" /> Attach files
      </button>
    </footer>
  </section>

  <section
    v-else-if="view === 'pane'"
    class="pane"
    :class="{ dropping }"
    @dragover.prevent="dropping = true"
    @dragleave.self="dropping = false"
    @drop.prevent="onDropFiles"
  >
    <div class="pane-head">
      <div class="pane-copy">
        <strong>Reference files & PDFs</strong>
        <span>Copied into this Identity and mounted read-only for the agent across every session and project.</span>
      </div>
      <div class="pane-actions">
        <button type="button" class="btn btn-primary" :disabled="addingFiles" @click="pickAndAddFiles">
          <Icon name="plus" :size="13" /> {{ addingFiles ? "Attaching…" : "Attach files / PDFs…" }}
        </button>
      </div>
    </div>

    <div
      v-if="!files.length"
      class="empty-box"
      role="button"
      tabindex="0"
      @click="pickAndAddFiles"
      @keydown.enter.prevent="pickAndAddFiles"
      @keydown.space.prevent="pickAndAddFiles"
    >
      <Icon name="file" :size="24" />
      <strong>Drop PDFs, specs, guides, or files here</strong>
      <span>Or click to choose files from disk. The agent can read attached PDFs and reference files on demand.</span>
    </div>

    <div v-else class="card-list">
      <div v-for="file in files" :key="file.id" class="item-card">
        <div class="item-top">
          <span class="kind-badge" :class="file.kind">{{ file.kind.toUpperCase() }}</span>
          <span class="item-title truncate" :title="file.name">{{ file.name }}</span>
          <span class="item-meta mono">{{ formatBytes(file.size) }}</span>
          <button type="button" class="btn btn-secondary btn-xs" @click="identityApi.openFile(props.id, file.id)">
            Open
          </button>
          <button type="button" class="icon-btn danger" title="Remove file" aria-label="Remove file" @click="removeFile(file)">
            <Icon name="trash" :size="14" />
          </button>
        </div>
        <input
          v-model="fileNotes[file.id]"
          class="note-input"
          placeholder="Optional note: how should the agent use this file? (e.g. API spec, brand guidelines, contract terms…)"
          maxlength="400"
          @blur="commitFileNote(file)"
          @keydown.enter.prevent="($event.target as HTMLInputElement).blur()"
        />
      </div>
    </div>
  </section>
</template>

<style scoped src="./editorParts.css"></style>
<style scoped>
.card-drop {
  flex: 1;
  display: grid;
  place-items: center;
  padding: var(--space-md);
  border: var(--edge) dashed color-mix(in srgb, var(--ink) 35%, transparent);
  border-radius: 4px;
  font-size: var(--text-sm);
  font-style: italic;
  color: var(--text-faint);
  text-align: center;
  transition: background var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.card-drop:hover,
.card.live .card-drop {
  border-color: var(--id-accent);
  color: var(--text-muted);
  background: color-mix(in srgb, var(--id-accent) 6%, transparent);
}
.card-item-name {
  flex: 1;
  min-width: 0;
  text-align: left;
  font-size: var(--text-md);
  font-weight: 600;
  color: var(--text);
}
.card-item-name:hover { text-decoration: underline; }
.card-item-sub {
  max-width: 100%;
  text-align: left;
  font-size: 12px;
  font-style: italic;
  color: var(--text-faint);
}
.pane.dropping {
  outline: 2px dashed var(--id-accent);
  outline-offset: -8px;
  background: color-mix(in srgb, var(--id-accent) 6%, transparent);
}
.kind-badge {
  flex: none;
  font: 700 10px / 1 var(--font-label);
  padding: var(--space-xs) var(--space-xs-sm);
  border-radius: 2px;
  background: var(--hover);
  color: var(--text-muted);
}
.kind-badge.pdf {
  background: #d23b30;
  color: #fff;
}
.note-input {
  width: 100%;
  height: 28px;
  padding: 0 9px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg);
  color: var(--text);
  font-size: 12px;
  outline: none;
}
.note-input:focus { border-color: var(--id-accent); }
</style>
