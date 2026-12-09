<script setup lang="ts">
// An Identity's stack and project documentation, edited full size. It has no card on the overview;
// the editor's header opens it.
import { ref, watch } from "vue";
import { showToast } from "../../bridge";
import { formatBytes, identityApi, loadIdentity, refreshIdentities, type IdentityDocFull } from "../../identities";
import { leftGroup } from "./leftGroup";
import Icon from "../Icon.vue";

const props = defineProps<{
  id: string;
  docs: IdentityDocFull[];
  /** Shown only while it is the section open full size. */
  view: "pane" | null;
}>();

const showNewDoc = ref(false);
const newDocTitle = ref("");
const newDocTopic = ref("");
const newDocContent = ref("");
const addingDoc = ref(false);
const expandedDocId = ref<string | null>(null);
const docDrafts = ref<Record<string, { title: string; topic: string; content: string }>>({});

watch(
  () => props.docs,
  (docs) => {
    const next: Record<string, { title: string; topic: string; content: string }> = {};
    for (const d of docs) next[d.id] = { title: d.title, topic: d.topic, content: d.content };
    docDrafts.value = next;
  },
  { immediate: true },
);

async function addDoc() {
  const title = newDocTitle.value.trim();
  const content = newDocContent.value;
  if (!title || !content.trim() || addingDoc.value) return;
  addingDoc.value = true;
  try {
    await identityApi.addDoc(props.id, title, content, newDocTopic.value.trim() || undefined);
    newDocTitle.value = "";
    newDocTopic.value = "";
    newDocContent.value = "";
    showNewDoc.value = false;
    await loadIdentity(props.id);
    await refreshIdentities();
    showToast("Documentation added");
  } catch (error) {
    showToast(String(error));
  } finally {
    addingDoc.value = false;
  }
}

async function importDocs() {
  try {
    const picked = await identityApi.pickDocFiles();
    if (!picked.length) return;
    let count = 0;
    for (const path of picked) {
      await identityApi.importDoc(props.id, path);
      count++;
    }
    await loadIdentity(props.id);
    await refreshIdentities();
    showToast(`Imported ${count} ${count === 1 ? "doc" : "docs"}`);
  } catch (error) {
    showToast(String(error));
  }
}

async function toggleDocEnabled(doc: IdentityDocFull) {
  try {
    await identityApi.updateDoc(props.id, doc.id, { enabled: !doc.enabled });
    await loadIdentity(props.id);
  } catch (error) {
    showToast(String(error));
  }
}

const savingDocId = ref<string | null>(null);

function docChanged(doc: IdentityDocFull): boolean {
  const draft = docDrafts.value[doc.id];
  return !!draft && (draft.title !== doc.title || draft.topic !== doc.topic || draft.content !== doc.content);
}

async function saveDoc(doc: IdentityDocFull) {
  const draft = docDrafts.value[doc.id];
  if (!draft || savingDocId.value === doc.id) return;
  savingDocId.value = doc.id;
  try {
    await identityApi.updateDoc(props.id, doc.id, {
      title: draft.title,
      topic: draft.topic,
      content: draft.content,
    });
    await loadIdentity(props.id);
    showToast("Documentation saved");
  } catch (error) {
    showToast(String(error));
  } finally {
    savingDocId.value = null;
  }
}

function saveDocOnLeave(event: FocusEvent, doc: IdentityDocFull) {
  if (leftGroup(event) && docChanged(doc)) void saveDoc(doc);
}

async function removeDoc(doc: IdentityDocFull) {
  try {
    await identityApi.removeDoc(props.id, doc.id);
    if (expandedDocId.value === doc.id) expandedDocId.value = null;
    await loadIdentity(props.id);
    await refreshIdentities();
  } catch (error) {
    showToast(String(error));
  }
}

/** A new doc with a title and text is kept when focus leaves its form. A partial one stays as a
 * draft until it has both. */
function addDocOnLeave(event: FocusEvent) {
  if (leftGroup(event) && newDocTitle.value.trim() && newDocContent.value.trim()) void addDoc();
}

watch(() => props.id, () => (expandedDocId.value = null));
</script>

<template>
  <section v-if="view === 'pane'" class="pane">
    <div class="pane-head">
      <div class="pane-copy">
        <strong>Stack & project documentation</strong>
        <span>Add framework notes, architecture overviews, API docs, or conventions so this Identity is well-versed on your stack.</span>
      </div>
      <div class="pane-actions">
        <button type="button" class="btn btn-secondary" @click="importDocs">
          <Icon name="file" :size="13" /> Import .md…
        </button>
        <button type="button" class="btn btn-primary" @mousedown.prevent @click="showNewDoc = !showNewDoc">
          <Icon name="plus" :size="13" /> {{ showNewDoc ? "Cancel" : "Add doc" }}
        </button>
      </div>
    </div>

    <form v-if="showNewDoc" class="add-card" @submit.prevent="addDoc" @focusout="addDocOnLeave">
      <div class="form-row">
        <input v-model="newDocTitle" class="field-input flex-2" placeholder="Doc title (e.g. State Management Patterns)" maxlength="120" />
        <input v-model="newDocTopic" class="field-input flex-1" placeholder="Stack / Topic (e.g. Vue 3, Rust, Postgres)" maxlength="80" />
      </div>
      <textarea
        v-model="newDocContent"
        class="mini-area"
        rows="6"
        placeholder="Paste or write markdown documentation for this part of the stack or project…"
      />
      <div class="expand-actions">
        <button type="submit" class="btn btn-primary btn-xs" :disabled="addingDoc || !newDocTitle.trim() || !newDocContent.trim()">
          {{ addingDoc ? "Saving…" : "Save documentation" }}
        </button>
      </div>
    </form>

    <div v-if="!docs.length && !showNewDoc" class="empty-box muted">
      <Icon name="book" :size="22" />
      <strong>No stack documentation yet</strong>
      <span>Click “Add doc” or “Import .md…” to add stack guides, architecture notes, or API references.</span>
    </div>

    <div v-else class="card-list">
      <div v-for="doc in docs" :key="doc.id" class="item-card" :class="{ disabled: !doc.enabled }">
        <div class="item-top">
          <input
            type="checkbox"
            :checked="doc.enabled"
            title="Include this doc when this Identity is active"
            @change="toggleDocEnabled(doc)"
          />
          <span class="item-title truncate">{{ doc.title }}</span>
          <span v-if="doc.topic" class="topic-pill">{{ doc.topic }}</span>
          <span class="item-meta mono">{{ formatBytes(doc.contentBytes) }}</span>
          <button
            type="button"
            class="btn btn-secondary btn-xs"
            @click="expandedDocId = expandedDocId === doc.id ? null : doc.id"
          >
            {{ expandedDocId === doc.id ? "Hide" : "Edit" }}
          </button>
          <button type="button" class="icon-btn danger" title="Remove doc" aria-label="Remove doc" @click="removeDoc(doc)">
            <Icon name="trash" :size="14" />
          </button>
        </div>
        <div v-if="expandedDocId === doc.id && docDrafts[doc.id]" class="expand-box" @focusout="saveDocOnLeave($event, doc)">
          <div class="form-row">
            <input v-model="docDrafts[doc.id].title" class="field-input flex-2" placeholder="Doc title" />
            <input v-model="docDrafts[doc.id].topic" class="field-input flex-1" placeholder="Stack / Topic" />
          </div>
          <textarea v-model="docDrafts[doc.id].content" class="mini-area" rows="8" />
          <div class="expand-actions">
            <button type="button" class="btn btn-primary btn-xs" :disabled="!docChanged(doc) || savingDocId === doc.id" @click="saveDoc(doc)">{{ savingDocId === doc.id ? "Saving…" : docChanged(doc) ? "Save doc" : "Saved" }}</button>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped src="./editorParts.css"></style>
<style scoped>
.item-card.disabled { opacity: 0.62; }
.topic-pill {
  flex: none;
  font: 11px / 1.3 var(--font-label);
  padding: 1px 8px;
  border-radius: 999px;
  color: var(--text);
  box-shadow: inset 0 0 0 1.5px var(--ink);
}
</style>
