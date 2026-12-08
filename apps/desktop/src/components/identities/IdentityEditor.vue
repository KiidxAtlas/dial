<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { openUrl } from "@tauri-apps/plugin-opener";
import { confirmation } from "../../confirmation";
import { identityActionTarget, runIdentityAction } from "../../identityActions";
import { showToast, snapshot } from "../../bridge";
import { ui } from "../../ui";
import {
  IDENTITY_ACCENTS,
  IDENTITY_ICONS,
  activeIdentityId,
  closeIdentityEditor,
  deleteIdentity,
  duplicateIdentity,
  formatBytes,
  identities,
  identityApi,
  loadIdentity,
  openIdentityEditor,
  refreshIdentities,
  setActiveIdentity,
  type IdentityAction,
  type IdentityActionDraft,
  type IdentityDocFull,
  type IdentityFile,
  type IdentityLinkFull,
} from "../../identities";
import Icon from "../Icon.vue";

type Section = "agents" | "files" | "links" | "docs";

const props = defineProps<{ id: string }>();

/** The section opened from its overview card for full editing; null shows the four cards. */
const focus = ref<Section | null>(null);
const linkField = ref<HTMLInputElement | null>(null);

function openSection(section: Section, item?: string) {
  focus.value = section;
  if (section === "links" && item) expandedLinkId.value = item;
  if (section === "docs" && item) expandedDocId.value = item;
}

type Schedule = "none" | "once" | "repeat";
const actionDialog = ref<HTMLDialogElement | null>(null);
const actionDraft = ref<{
  id: string | null;
  name: string;
  instruction: string;
  trigger: "manual" | "automatic";
  onLoad: boolean;
  schedule: Schedule;
  date: string;
  everyMinutes: number | null;
} | null>(null);
const actionBusy = ref(false);
const actionError = ref("");
const draggedActionId = ref<string | null>(null);
const actionGroups = computed(() => {
  const actions = full.value?.def.actions ?? [];
  const scheduled = (a: IdentityAction) => a.onLoad || a.everyMinutes != null || a.scheduledAt != null;
  return [
    { name: "Manual actions", scheduled: false, actions: actions.filter(a => !scheduled(a)) },
    { name: "Scheduled actions", scheduled: true, actions: actions.filter(scheduled) },
  ];
});
const canRunAction = computed(() => !!identityActionTarget(props.id));
const actionFields = computed((): IdentityActionDraft | null => {
  const draft = actionDraft.value;
  if (!draft?.name.trim() || !draft.instruction.trim()) return null;
  const automatic = draft.trigger === "automatic";
  const onLoad = automatic && draft.onLoad;
  const everyMinutes = automatic && draft.schedule === "repeat" ? draft.everyMinutes : null;
  const scheduledAt = automatic && draft.schedule === "once" ? new Date(draft.date).getTime() : null;
  if (automatic && !onLoad && draft.schedule === "none") return null;
  if (automatic && draft.schedule === "repeat" && (everyMinutes == null || !Number.isInteger(everyMinutes) || everyMinutes < 1 || everyMinutes > 10080)) return null;
  if (scheduledAt != null && !Number.isFinite(scheduledAt)) return null;
  return { name: draft.name, prompt: draft.instruction, onLoad, everyMinutes, scheduledAt };
});

function localDateTime(timestamp: number) {
  const date = new Date(timestamp);
  return new Date(timestamp - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}

function editAction(action?: IdentityAction, scheduled = false, opener?: EventTarget | null) {
  if (actionBusy.value || actionDraft.value) return;
  // Safari doesn't focus buttons on click. Give the dialog a focus target to restore.
  if (opener instanceof HTMLElement) opener.focus();
  actionError.value = "";
  actionDraft.value = {
    id: action?.id ?? null,
    name: action?.name ?? "",
    instruction: action?.prompt ?? "",
    trigger: scheduled ? "automatic" : "manual",
    onLoad: action?.onLoad ?? false,
    schedule: action?.scheduledAt != null ? "once" : action?.everyMinutes != null ? "repeat" : "none",
    date: action?.scheduledAt != null ? localDateTime(action.scheduledAt) : "",
    everyMinutes: action?.everyMinutes ?? null,
  };
}

watch(actionDraft, (draft) => {
  if (draft) actionDialog.value?.showModal();
  else actionDialog.value?.close();
}, { flush: "post" });

function cancelAction() {
  if (!actionBusy.value) actionDraft.value = null;
}

function dragAction(event: DragEvent, action: IdentityAction) {
  if (actionBusy.value || !event.dataTransfer) { event.preventDefault(); return; }
  event.dataTransfer.setData("application/x-dial-identity-action", action.id);
  event.dataTransfer.effectAllowed = "move";
  draggedActionId.value = action.id;
}

function allowActionDrop(event: DragEvent, scheduled: boolean) {
  if (!scheduled || !draggedActionId.value || !event.dataTransfer) return;
  event.preventDefault();
  event.dataTransfer.dropEffect = "move";
}

function dropAction(event: DragEvent, scheduled: boolean) {
  if (!scheduled || !draggedActionId.value) return;
  event.preventDefault();
  const actionId = event.dataTransfer?.getData("application/x-dial-identity-action");
  const action = actionGroups.value[0].actions.find(action => action.id === actionId && action.id === draggedActionId.value);
  draggedActionId.value = null;
  if (action) editAction(action, true);
}

async function saveAction() {
  const draft = actionDraft.value;
  const fields = actionFields.value;
  if (!draft || !fields || actionBusy.value) return;
  if (fields.scheduledAt != null && fields.scheduledAt <= Date.now()) {
    actionError.value = "Choose a date and time in the future.";
    return;
  }
  const id = props.id;
  actionBusy.value = true;
  actionError.value = "";
  try {
    await identityApi.saveAction(id, draft.id, fields);
    await loadIdentity(id);
    if (actionDraft.value === draft) actionDraft.value = null;
  } catch (error) {
    actionError.value = String(error);
  } finally { actionBusy.value = false; }
}

async function removeAction(actionId: string) {
  if (actionBusy.value) return;
  const id = props.id;
  actionBusy.value = true;
  actionError.value = "";
  try {
    await identityApi.removeAction(id, actionId);
    await loadIdentity(id);
    if (actionDraft.value?.id === actionId) actionDraft.value = null;
  } catch (error) {
    actionError.value = String(error);
  } finally { actionBusy.value = false; }
}

async function runAction(action: IdentityAction) {
  actionBusy.value = true;
  try { await runIdentityAction(props.id, action); }
  finally { actionBusy.value = false; }
}

function actionTriggers(action: IdentityAction) {
  return [
    action.onLoad && "On start",
    action.everyMinutes && `Every ${action.everyMinutes} min`,
    action.scheduledAt != null && `Once · ${new Date(action.scheduledAt).toLocaleString([], { dateStyle: "medium", timeStyle: "short" })}`,
  ].filter(Boolean).join(" · ") || "Manual";
}

/** The links card's "Add & internalize": submit a pasted URL, or put the cursor where one goes. */
function addLinkFromCard() {
  if (newLinkUrl.value.trim()) void addLink();
  else linkField.value?.focus();
}

/** AGENTS.md typed into its card is kept when the field loses focus, as the site sketch shows. */
function saveAgentsOnBlur() {
  if (agentsDirty.value) void saveAgentsMd();
}

/** True when focus leaves a group of fields, not when it moves between fields inside it. WebKit
 * gives no related target for clicks on buttons, which counts as leaving. */
function leftGroup(event: FocusEvent): boolean {
  const next = event.relatedTarget as Node | null;
  return !(next && (event.currentTarget as HTMLElement).contains(next));
}

/** Typing a URL and clicking away adds it, as pressing Return does. */
function addLinkOnLeave(event: FocusEvent) {
  if (leftGroup(event) && newLinkUrl.value.trim()) void addLink();
}

/** A new doc with a title and text is kept when focus leaves its form. A partial one stays as a
 * draft until it has both. */
function addDocOnLeave(event: FocusEvent) {
  if (leftGroup(event) && newDocTitle.value.trim() && newDocContent.value.trim()) void addDoc();
}

const styleOpen = ref(false);
const savingMeta = ref(false);
const savingAgents = ref(false);
const dropping = ref(false);

const full = computed(() => (identities.current?.def.id === props.id ? identities.current : null));
const isActive = computed(() => activeIdentityId() === props.id);
const hasWorkspace = computed(() => !!snapshot.value?.workspace);

// Editable copies for metadata & AGENTS.md
const nameDraft = ref("");
const descDraft = ref("");
const agentsDraft = ref("");
const agentsDirty = computed(() => full.value !== null && agentsDraft.value !== full.value.agentsMd);
const agentsBytes = computed(() => new TextEncoder().encode(agentsDraft.value).length);

watch(
  full,
  (val, prev) => {
    if (!val) return;
    const switched = prev?.def.id !== val.def.id;
    if (switched || nameDraft.value === prev?.def.name) nameDraft.value = val.def.name;
    if (switched || descDraft.value === prev?.def.description) descDraft.value = val.def.description;
    if (switched || agentsDraft.value === prev?.agentsMd) agentsDraft.value = val.agentsMd;
  },
  { immediate: true },
);


async function saveMeta(patch: { name?: string; description?: string; icon?: string; accent?: string }) {
  if (!full.value) return;
  savingMeta.value = true;
  const id = props.id;
  try {
    const updated = await identityApi.update(id, patch);
    if (ui.identityEditorId === id) identities.current = updated;
    await refreshIdentities();
  } catch (error) {
    showToast(String(error));
  } finally {
    savingMeta.value = false;
  }
}

function commitName() {
  if (!full.value) return;
  const trimmed = nameDraft.value.trim();
  if (!trimmed) {
    nameDraft.value = full.value.def.name;
    return;
  }
  if (trimmed !== full.value.def.name) void saveMeta({ name: trimmed });
}

function commitDescription() {
  if (!full.value) return;
  const trimmed = descDraft.value.trim();
  if (trimmed !== full.value.def.description) void saveMeta({ description: trimmed });
}

async function saveAgentsMd() {
  if (!full.value || savingAgents.value) return;
  savingAgents.value = true;
  const id = props.id;
  try {
    const updated = await identityApi.update(id, { agentsMd: agentsDraft.value });
    // The editor may have closed while saving; keep it closed.
    if (ui.identityEditorId === id) identities.current = updated;
    await refreshIdentities();
    showToast("Saved AGENTS.md");
  } catch (error) {
    showToast(String(error));
  } finally {
    savingAgents.value = false;
  }
}

async function importAgentsMd() {
  try {
    const picked = await identityApi.pickAgentsMd();
    if (!picked) return;
    identities.current = await identityApi.importAgentsMd(props.id, picked);
    agentsDraft.value = identities.current.agentsMd;
    await refreshIdentities();
    showToast("Imported AGENTS.md");
  } catch (error) {
    showToast(String(error));
  }
}

async function toggleActive() {
  const identity = full.value;
  if (!identity) return;
  const clear = isActive.value;
  try {
    await setActiveIdentity(clear ? null : identity.def.id);
    showToast(clear ? "Switched to default Dial" : `Switched this session to ${identity.def.name}`);
  } catch (error) {
    showToast(String(error));
  }
}

async function doDuplicate() {
  try {
    const copy = await duplicateIdentity(props.id);
    await openIdentityEditor(copy.def.id);
    showToast(`Created ${copy.def.name}`);
  } catch (error) {
    showToast(String(error));
  }
}

async function doDelete() {
  if (!full.value) return;
  try {
    if (await deleteIdentity(props.id, full.value.def.name)) showToast("Identity deleted");
  } catch (error) {
    showToast(String(error));
  }
}

// --- Files & PDFs ---
const addingFiles = ref(false);
const fileNotes = ref<Record<string, string>>({});

watch(
  () => full.value?.def.files,
  (files) => {
    if (!files) return;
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

// --- Site Links ---
const newLinkUrl = ref("");
const newLinkTitle = ref("");
const newLinkUsage = ref("");
const addingLink = ref(false);
const fetchingLinkId = ref<string | null>(null);
const expandedLinkId = ref<string | null>(null);
const linkDrafts = ref<Record<string, { title: string; usage: string; content: string }>>({});
const linkSent = ref<Record<string, { text: string; bytes: number }>>({});

watch(
  () => full.value?.links,
  (links) => {
    if (!links) return;
    const next: Record<string, { title: string; usage: string; content: string }> = {};
    for (const l of links) next[l.id] = { title: l.title, usage: l.usage, content: l.content };
    linkDrafts.value = next;
    // What the model receives can differ from the saved snapshot: page chrome and repeats are
    // removed and long links share the excerpt budget. Show the exact sent text.
    const id = props.id;
    identityApi
      .linkExcerpts(id)
      .then((sent) => {
        if (id !== props.id) return;
        linkSent.value = Object.fromEntries(sent.map(({ id, text }) => [id, { text, bytes: new TextEncoder().encode(text).length }]));
      })
      .catch(() => {
        if (id === props.id) linkSent.value = {};
      });
  },
  { immediate: true },
);

async function addLink() {
  const url = newLinkUrl.value.trim();
  if (!url || addingLink.value) return;
  addingLink.value = true;
  try {
    const added = await identityApi.addLink(props.id, url, {
      title: newLinkTitle.value.trim() || undefined,
      usage: newLinkUsage.value.trim() || undefined,
      fetchNow: true,
    });
    newLinkUrl.value = "";
    newLinkTitle.value = "";
    newLinkUsage.value = "";
    await loadIdentity(props.id);
    await refreshIdentities();
    if (added.fetchError) {
      showToast(`Link saved, but fetch failed: ${added.fetchError}`);
    } else {
      showToast(`Internalized ${added.title || added.url}`);
    }
  } catch (error) {
    showToast(String(error));
  } finally {
    addingLink.value = false;
  }
}

async function refetchLink(link: IdentityLinkFull) {
  if (fetchingLinkId.value) return;
  fetchingLinkId.value = link.id;
  try {
    const updated = await identityApi.fetchLink(props.id, link.id);
    await loadIdentity(props.id);
    if (updated.fetchError) showToast(`Fetch failed: ${updated.fetchError}`);
    else showToast("Link content updated");
  } catch (error) {
    showToast(String(error));
  } finally {
    fetchingLinkId.value = null;
  }
}

const savingLinkId = ref<string | null>(null);

function linkChanged(link: IdentityLinkFull): boolean {
  const draft = linkDrafts.value[link.id];
  return !!draft && (draft.title !== link.title || draft.usage !== link.usage || draft.content !== link.content);
}

async function saveLink(link: IdentityLinkFull) {
  const draft = linkDrafts.value[link.id];
  if (!draft || savingLinkId.value === link.id) return;
  savingLinkId.value = link.id;
  try {
    await identityApi.updateLink(props.id, link.id, {
      title: draft.title,
      usage: draft.usage,
      content: draft.content,
    });
    await loadIdentity(props.id);
    showToast("Link saved");
  } catch (error) {
    showToast(String(error));
  } finally {
    savingLinkId.value = null;
  }
}

function saveLinkOnLeave(event: FocusEvent, link: IdentityLinkFull) {
  if (leftGroup(event) && linkChanged(link)) void saveLink(link);
}

async function removeLink(link: IdentityLinkFull) {
  try {
    await identityApi.removeLink(props.id, link.id);
    if (expandedLinkId.value === link.id) expandedLinkId.value = null;
    await loadIdentity(props.id);
    await refreshIdentities();
  } catch (error) {
    showToast(String(error));
  }
}

// --- Stack & Project Docs ---
const showNewDoc = ref(false);
const newDocTitle = ref("");
const newDocTopic = ref("");
const newDocContent = ref("");
const addingDoc = ref(false);
const expandedDocId = ref<string | null>(null);
const docDrafts = ref<Record<string, { title: string; topic: string; content: string }>>({});

watch(
  () => full.value?.docs,
  (docs) => {
    if (!docs) return;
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
watch(
  () => props.id,
  (id) => {
    focus.value = null;
    styleOpen.value = false;
    expandedLinkId.value = null;
    expandedDocId.value = null;
    actionDraft.value = null;
    draggedActionId.value = null;
    void loadIdentity(id);
  },
  { immediate: true },
);

function onKeydown(event: KeyboardEvent) {
  if (confirmation.value) return; // Let the confirmation dialog handle Escape before the editor.
  if (actionDialog.value?.open) return; // The modal handles Escape and stops other shortcuts.
  if (event.key === "Escape" && !event.isComposing) {
    if (styleOpen.value) {
      event.preventDefault();
      event.stopPropagation();
      styleOpen.value = false;
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    // Leaving with Esc keeps what the focused field holds, as clicking away does.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    if (focus.value) focus.value = null;
    else closeIdentityEditor();
  } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s" && (focus.value === "agents" || focus.value === null) && agentsDirty.value) {
    event.preventDefault();
    void saveAgentsMd();
  }
}

onMounted(() => window.addEventListener("keydown", onKeydown, true));
onBeforeUnmount(() => window.removeEventListener("keydown", onKeydown, true));
</script>

<template>
  <div class="editor" :style="{ '--id-accent': full?.def.accent || 'var(--accent)' }">
    <div v-if="identities.loadError" class="state">
      <p>{{ identities.loadError }}</p>
      <div class="state-actions">
        <button class="btn btn-secondary" @click="loadIdentity(props.id)">Retry</button>
        <button class="btn btn-secondary" @click="closeIdentityEditor()">Close</button>
      </div>
    </div>

    <div v-else-if="!full" class="state">Loading Identity…</div>

    <template v-else>
      <header class="head">
        <div class="id-badge-wrap">
          <button
            type="button"
            class="id-badge"
            title="Change icon & color"
            aria-label="Change icon and color"
            @click="styleOpen = !styleOpen"
          >
            {{ full.def.icon || "✦" }}
          </button>
          <div v-if="styleOpen" class="style-pop">
            <div class="style-label">Icon</div>
            <div class="swatches icons">
              <button
                v-for="ic in IDENTITY_ICONS"
                :key="ic"
                type="button"
                class="swatch"
                :class="{ on: full.def.icon === ic }"
                @click="saveMeta({ icon: ic }); styleOpen = false"
              >{{ ic }}</button>
            </div>
            <div class="style-label">Accent</div>
            <div class="swatches colors">
              <button
                v-for="color in IDENTITY_ACCENTS"
                :key="color"
                type="button"
                class="color-dot"
                :class="{ on: full.def.accent === color }"
                :style="{ background: color }"
                @click="saveMeta({ accent: color }); styleOpen = false"
              />
            </div>
          </div>
        </div>

        <div class="title-col">
          <input
            v-model="nameDraft"
            class="name-input"
            maxlength="60"
            placeholder="Identity name"
            aria-label="Identity name"
            @blur="commitName"
            @keydown.enter.prevent="($event.target as HTMLInputElement).blur()"
          />
          <input
            v-model="descDraft"
            class="desc-input"
            maxlength="280"
            placeholder="Short role or focus (e.g. Rust systems engineer, design reviewer…)"
            aria-label="Identity description"
            @blur="commitDescription"
            @keydown.enter.prevent="($event.target as HTMLInputElement).blur()"
          />
          <small v-if="full.def.changedByAgent">Changed by agent</small>
        </div>

        <div class="head-actions">
          <button
            v-if="hasWorkspace"
            type="button"
            class="btn"
            :class="isActive ? 'btn-active-id' : 'btn-primary'"
            :title="isActive ? 'Active in this session — click to switch back to default Dial' : 'Activate this Identity in the current session'"
            @click="toggleActive"
          >
            <Icon :name="isActive ? 'check' : 'identity'" :size="13" />
            {{ isActive ? "Active in session" : "Use in session" }}
          </button>
          <button type="button" class="icon-btn" title="Stack docs" aria-label="Stack docs" @click="openSection('docs')">
            <Icon name="book" :size="15" />
          </button>
          <button type="button" class="icon-btn" title="Duplicate Identity" aria-label="Duplicate Identity" @click="doDuplicate">
            <Icon name="duplicate" :size="15" />
          </button>
          <button type="button" class="icon-btn danger" title="Delete Identity" aria-label="Delete Identity" @click="doDelete">
            <Icon name="trash" :size="15" />
          </button>
          <button type="button" class="icon-btn" title="Close (Esc)" aria-label="Close Identity editor" @click="closeIdentityEditor()">
            <Icon name="cross" :size="16" />
          </button>
        </div>
      </header>

      <!-- Overview: the four things an Identity knows, side by side, each editable in place. -->
      <div v-if="!focus" class="cards">
        <!-- AGENTS.md -->
        <section class="card" :class="{ live: agentsDirty || savingAgents }" aria-label="AGENTS.md">
          <header class="card-head">
            <Icon name="sparkle" :size="13" />
            <span class="card-title">AGENTS.md</span>
            <span class="card-hint">how it works</span>
            <button type="button" class="card-open" title="Open AGENTS.md full size" aria-label="Open AGENTS.md full size" @click="openSection('agents')">
              <Icon name="expand" :size="12" />
            </button>
          </header>
          <textarea
            v-model="agentsDraft"
            class="agents-inline"
            spellcheck="true"
            placeholder="Role, principles, standards…"
            aria-label="AGENTS.md"
            @blur="saveAgentsOnBlur"
          />
          <footer class="card-foot">
            <span class="mono">{{ formatBytes(agentsBytes) }} / 64 KB<template v-if="savingAgents"> · saving…</template><template v-else-if="agentsDirty"> · unsaved</template></span>
            <button type="button" class="card-add" @click="importAgentsMd">
              <Icon name="download" :size="11" /> Import AGENTS.md
            </button>
          </footer>
        </section>

        <!-- Files & PDFs -->
        <section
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
            <button type="button" class="card-open" title="Open files full size" aria-label="Open files full size" @click="openSection('files')">
              <Icon name="expand" :size="12" />
            </button>
          </header>
          <button v-if="!full.def.files.length" type="button" class="card-drop" @click="pickAndAddFiles">
            {{ addingFiles ? "Attaching…" : dropping ? "Drop to attach" : "Drop PDFs, specs, guides" }}
          </button>
          <div v-else class="card-items">
            <div v-for="file in full.def.files" :key="file.id" class="card-item">
              <div class="card-item-top">
                <span class="kind-badge" :class="file.kind">{{ file.kind.toUpperCase() }}</span>
                <button type="button" class="card-item-name truncate" :title="`Open ${file.name}`" @click="identityApi.openFile(props.id, file.id)">{{ file.name }}</button>
                <span class="item-meta mono">{{ formatBytes(file.size) }}</span>
                <button type="button" class="card-x" title="Remove file" aria-label="Remove file" @click="removeFile(file)">
                  <Icon name="cross" :size="11" />
                </button>
              </div>
              <button v-if="file.note" type="button" class="card-item-sub truncate" title="Edit note" @click="openSection('files')">{{ file.note }}</button>
            </div>
          </div>
          <footer class="card-foot">
            <span>{{ full.def.files.length ? `${full.def.files.length} ${full.def.files.length === 1 ? "file" : "files"} · read-only` : "none yet" }}</span>
            <button type="button" class="card-add" :disabled="addingFiles" @click="pickAndAddFiles">
              <Icon name="plus" :size="11" /> Attach files
            </button>
          </footer>
        </section>

        <!-- Site links -->
        <section class="card" :class="{ live: addingLink }" aria-label="Site links">
          <header class="card-head">
            <Icon name="globe" :size="13" />
            <span class="card-title">Site links</span>
            <span class="card-hint">fetched &amp; kept</span>
            <button type="button" class="card-open" title="Open links full size" aria-label="Open links full size" @click="openSection('links')">
              <Icon name="expand" :size="12" />
            </button>
          </header>
          <div class="card-items">
            <div v-for="link in full.links" :key="link.id" class="card-item">
              <div class="card-item-top">
                <Icon name="link" :size="12" class="item-icon" />
                <button type="button" class="card-item-col" title="Edit title, usage and content" @click="openSection('links', link.id)">
                  <strong class="truncate">{{ link.title || link.url }}</strong>
                  <span class="mono truncate">{{ link.url.replace(/^https?:\/\//, "") }}</span>
                </button>
                <button type="button" class="card-x" title="Remove link" aria-label="Remove link" @click="removeLink(link)">
                  <Icon name="cross" :size="11" />
                </button>
              </div>
              <span v-if="fetchingLinkId === link.id" class="status-badge"><span class="spin" /> Fetching…</span>
              <button v-else-if="link.fetchError" type="button" class="status-badge err" :title="`${link.fetchError} · click to retry`" @click="refetchLink(link)">Fetch failed · Retry</button>
              <span v-else-if="link.contentBytes > 0" class="status-badge ok"><Icon name="check" :size="10" /> Internalized · {{ formatBytes(link.contentBytes) }}</span>
              <button v-else type="button" class="status-badge" @click="refetchLink(link)">Not fetched · Fetch</button>
            </div>
            <div v-if="addingLink" class="card-item">
              <div class="card-item-top">
                <Icon name="link" :size="12" class="item-icon" />
                <span class="card-item-col"><span class="mono truncate">{{ newLinkUrl.replace(/^https?:\/\//, "") }}</span></span>
              </div>
              <span class="status-badge"><span class="spin" /> Fetching…</span>
            </div>
            <form class="card-url" @submit.prevent="addLink" @focusout="addLinkOnLeave">
              <input
                ref="linkField"
                v-model="newLinkUrl"
                class="card-url-input"
                placeholder="Paste a docs URL…"
                aria-label="Site URL to internalize"
                :disabled="addingLink"
              />
            </form>
          </div>
          <footer class="card-foot">
            <span>{{ full.links.some((l) => l.contentBytes > 0) ? "text kept on disk" : full.links.length ? `${full.links.length} ${full.links.length === 1 ? "link" : "links"}` : "none yet" }}</span>
            <button type="button" class="card-add" :disabled="addingLink" @click="addLinkFromCard">
              <Icon name="plus" :size="11" /> Add &amp; internalize
            </button>
          </footer>
        </section>

        <section class="card" aria-label="Actions">
          <header class="card-head">
            <Icon name="sparkle" :size="13" />
            <span class="card-title">Actions</span>
          </header>
          <div class="action-groups">
            <section
              v-for="group in actionGroups" :key="group.name" class="action-group" :aria-label="group.name"
              :class="{ 'action-drop-ready': group.scheduled && draggedActionId }"
              @dragover="allowActionDrop($event, group.scheduled)" @drop="dropAction($event, group.scheduled)"
            >
              <header class="action-group-head">
                <strong>{{ group.name }}</strong>
                <button type="button" class="card-open" :aria-label="group.scheduled ? 'Add scheduled action' : 'Add action'"
                  :title="group.scheduled ? 'Add scheduled action' : 'Add action'" :disabled="actionBusy" @click="editAction(undefined, group.scheduled, $event.currentTarget)">
                  <Icon name="plus" :size="14" />
                </button>
              </header>
              <p v-if="!group.actions.length" class="action-empty">
                {{ group.scheduled ? "Drag a manual action here or add a scheduled action." : "No manual actions yet." }}
              </p>
              <ul v-else class="action-list">
                <li v-for="action in group.actions" :key="action.id" class="card-item">
                  <div class="card-item-top">
                    <button type="button" class="card-item-col" :disabled="actionBusy" :draggable="!group.scheduled && !actionBusy"
                      @dragstart="!group.scheduled && dragAction($event, action)" @dragend="draggedActionId = null"
                      @click="editAction(action, group.scheduled, $event.currentTarget)">
                      <strong class="truncate">{{ action.name }}</strong>
                      <span v-if="group.scheduled" class="mono">{{ actionTriggers(action) }}</span>
                    </button>
                    <button v-if="!group.scheduled" type="button" class="btn btn-secondary btn-xs" :disabled="actionBusy"
                      @click="editAction(action, true, $event.currentTarget)">Schedule</button>
                    <button type="button" class="btn btn-secondary btn-xs" :disabled="!canRunAction || actionBusy"
                      :title="canRunAction ? 'Run this action' : 'Activate this Identity in a ready chat to run it'" @click="runAction(action)">Run now</button>
                  </div>
                </li>
              </ul>
            </section>
          </div>
        </section>
      </div>

      <div v-else class="focus-bar">
        <button type="button" class="back" title="Back to all resources (Esc)" @click="focus = null">
          <Icon name="arrowLeft" :size="13" /> All resources
        </button>
      </div>

      <!-- TAB 1: AGENTS.md -->
      <section v-if="focus === 'agents'" class="pane agents-pane">
        <div class="pane-head">
          <div class="pane-copy">
            <strong>Alignment & instructions (AGENTS.md)</strong>
            <span>Defines how this agent thinks, aligns, communicates, and uses its tools whenever this Identity is active.</span>
          </div>
          <div class="pane-actions">
            <button type="button" class="btn btn-secondary" @click="importAgentsMd">
              <Icon name="file" :size="13" /> Import AGENTS.md…
            </button>
            <button type="button" class="btn btn-primary" :disabled="!agentsDirty || savingAgents" @click="saveAgentsMd">
              {{ savingAgents ? "Saving…" : agentsDirty ? "Save changes" : "Saved" }}
            </button>
          </div>
        </div>
        <textarea
          v-model="agentsDraft"
          class="code-area"
          spellcheck="true"
          placeholder="# Role & Alignment&#10;Write instructions, principles, coding standards, tone, and how this Identity should approach tasks…"
          @blur="saveAgentsOnBlur"
        />
        <div class="pane-foot">
          <span class="mono">{{ formatBytes(agentsBytes) }} / 64 KB</span>
          <span v-if="savingAgents" class="dirty-note">Saving…</span>
          <span v-else-if="agentsDirty" class="dirty-note">Unsaved · saves when you click away, or press ⌘S</span>
        </div>
      </section>

      <!-- TAB 2: FILES & PDFs -->
      <section
        v-else-if="focus === 'files'"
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

        <div v-if="!full.def.files.length" class="empty-box" @click="pickAndAddFiles">
          <Icon name="file" :size="24" />
          <strong>Drop PDFs, specs, guides, or files here</strong>
          <span>Or click to choose files from disk. The agent can read attached PDFs and reference files on demand.</span>
        </div>

        <div v-else class="card-list">
          <div v-for="file in full.def.files" :key="file.id" class="item-card">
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

      <!-- TAB 3: SITE LINKS -->
      <section v-else-if="focus === 'links'" class="pane">
        <div class="pane-head">
          <div class="pane-copy">
            <strong>Internalized site links</strong>
            <span>Add documentation or reference URLs. Dial fetches and stores the page text so the agent internalizes it along with your usage guidance.</span>
          </div>
        </div>

        <form class="add-card" @submit.prevent="addLink" @focusout="addLinkOnLeave">
          <div class="form-row">
            <input
              v-model="newLinkUrl"
              class="field-input flex-2"
              placeholder="https://docs.example.com/guide"
              aria-label="Site URL"
              :disabled="addingLink"
            />
            <input
              v-model="newLinkTitle"
              class="field-input flex-1"
              placeholder="Title (optional)"
              aria-label="Link title"
              :disabled="addingLink"
            />
          </div>
          <div class="form-row">
            <input
              v-model="newLinkUsage"
              class="field-input flex-2"
              placeholder="How should the agent utilize this site? (e.g. Follow these component APIs & design tokens)"
              aria-label="How to utilize this site"
              :disabled="addingLink"
            />
            <button type="submit" class="btn btn-primary" :disabled="addingLink || !newLinkUrl.trim()">
              <Icon name="globe" :size="13" /> {{ addingLink ? "Fetching…" : "Add & internalize" }}
            </button>
          </div>
        </form>

        <div v-if="!full.links.length" class="empty-box muted">
          <Icon name="globe" :size="22" />
          <strong>No site links yet</strong>
          <span>Paste a URL above to fetch and internalize its content for this Identity.</span>
        </div>

        <div v-else class="card-list">
          <div v-for="link in full.links" :key="link.id" class="item-card">
            <div class="item-top">
              <Icon name="link" :size="14" class="item-icon" />
              <div class="item-title-col">
                <strong class="truncate">{{ link.title || link.url }}</strong>
                <button type="button" class="url-link truncate" @click="openUrl(link.url).catch(() => {})">
                  {{ link.url }}
                </button>
              </div>
              <span v-if="link.fetchError" class="status-badge err" :title="link.fetchError">Fetch failed</span>
              <span v-else-if="link.contentBytes > 0" class="status-badge ok" title="Saved snapshot · text sent to the model each turn">Internalized · {{ formatBytes(link.contentBytes) }}<template v-if="linkSent[link.id]"> · sends {{ formatBytes(linkSent[link.id].bytes) }}</template></span>
              <span v-else class="status-badge">Not fetched</span>
              <button
                type="button"
                class="btn btn-secondary btn-xs"
                :disabled="fetchingLinkId === link.id"
                @click="refetchLink(link)"
              >
                <Icon name="refresh" :size="11" /> {{ fetchingLinkId === link.id ? "Fetching…" : "Re-fetch" }}
              </button>
              <button
                type="button"
                class="btn btn-secondary btn-xs"
                @click="expandedLinkId = expandedLinkId === link.id ? null : link.id"
              >
                {{ expandedLinkId === link.id ? "Hide" : "Edit" }}
              </button>
              <button type="button" class="icon-btn danger" title="Remove link" aria-label="Remove link" @click="removeLink(link)">
                <Icon name="trash" :size="14" />
              </button>
            </div>
            <p v-if="link.usage && expandedLinkId !== link.id" class="usage-line">{{ link.usage }}</p>
            <div v-if="expandedLinkId === link.id && linkDrafts[link.id]" class="expand-box" @focusout="saveLinkOnLeave($event, link)">
              <div class="form-row">
                <input v-model="linkDrafts[link.id].title" class="field-input flex-1" placeholder="Title" />
                <input v-model="linkDrafts[link.id].usage" class="field-input flex-2" placeholder="How should the agent utilize this site?" />
              </div>
              <label class="sent-label" :for="`link-content-${link.id}`">Saved snapshot · edit to change what is sent</label>
              <textarea
                :id="`link-content-${link.id}`"
                v-model="linkDrafts[link.id].content"
                class="mini-area"
                rows="7"
                placeholder="Internalized page content (fetched automatically, or paste/edit directly)…"
              />
              <details v-if="linkSent[link.id]" class="sent-preview">
                <summary>Sent to the model each turn · {{ formatBytes(linkSent[link.id].bytes) }}</summary>
                <pre class="mini-area sent-text">{{ linkSent[link.id].text || "Nothing: the snapshot is empty after cleanup." }}</pre>
              </details>
              <div class="expand-actions">
                <button type="button" class="btn btn-primary btn-xs" :disabled="!linkChanged(link) || savingLinkId === link.id" @click="saveLink(link)">{{ savingLinkId === link.id ? "Saving…" : linkChanged(link) ? "Save link" : "Saved" }}</button>
              </div>
            </div>
          </div>
        </div>
      </section>

      <!-- TAB 4: STACK & PROJECT DOCS -->
      <section v-else-if="focus === 'docs'" class="pane">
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

        <div v-if="!full.docs.length && !showNewDoc" class="empty-box muted">
          <Icon name="book" :size="22" />
          <strong>No stack documentation yet</strong>
          <span>Click “Add doc” or “Import .md…” to add stack guides, architecture notes, or API references.</span>
        </div>

        <div v-else class="card-list">
          <div v-for="doc in full.docs" :key="doc.id" class="item-card" :class="{ disabled: !doc.enabled }">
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
    <dialog ref="actionDialog" class="action-dialog" aria-label="Action editor" aria-describedby="identity-action-help"
      @cancel.prevent="cancelAction" @keydown.stop>
      <form v-if="actionDraft" class="action-form" @submit.prevent="saveAction">
        <header>
          <h2>{{ actionDraft.id ? "Edit action" : "Add action" }}</h2>
          <p id="identity-action-help">Automatic actions run in the active Desktop chat with its normal tool approvals.</p>
        </header>
        <label class="action-label">Name
          <input v-model="actionDraft.name" class="field-input" maxlength="80" required autofocus />
        </label>
        <fieldset class="action-trigger">
          <legend>Trigger</legend>
          <select v-model="actionDraft.trigger" aria-label="Trigger type" class="field-input">
            <option value="manual">Manual</option>
            <option value="automatic">Automatic</option>
          </select>
          <template v-if="actionDraft.trigger === 'automatic'">
            <label class="action-check">
              <input v-model="actionDraft.onLoad" type="checkbox" /> Run on start
            </label>
            <p class="action-hint">Runs when this Identity becomes active in a chat.</p>
            <div class="action-label">
              <label for="identity-action-schedule">Schedule</label>
              <select id="identity-action-schedule" v-model="actionDraft.schedule" class="field-input">
                <option value="none">No schedule</option>
                <option value="once">Once at a date and time</option>
                <option value="repeat">Repeat at an interval</option>
              </select>
            </div>
            <label v-if="actionDraft.schedule === 'once'" class="action-label">Run once at
              <input v-model="actionDraft.date" type="datetime-local" class="field-input" required />
            </label>
            <label v-else-if="actionDraft.schedule === 'repeat'" class="action-label">Repeat every (minutes)
              <input v-model.number="actionDraft.everyMinutes" class="field-input" type="number" min="1" max="10080" required />
            </label>
            <p v-if="!actionDraft.onLoad && actionDraft.schedule === 'none'" class="action-hint">Choose at least one automatic trigger.</p>
          </template>
        </fieldset>
        <label class="action-label">Instruction
          <textarea v-model="actionDraft.instruction" class="mini-area" rows="4" placeholder="What should the agent do?" required />
        </label>
        <p v-if="actionError" class="action-error" role="alert">{{ actionError }}</p>
        <footer class="expand-actions">
          <button v-if="actionDraft.id" type="button" class="btn btn-secondary action-remove" :disabled="actionBusy" @click="removeAction(actionDraft.id)">Remove action</button>
          <button type="button" class="btn btn-secondary" :disabled="actionBusy" @click="cancelAction">Cancel</button>
          <button type="submit" class="btn btn-primary" :disabled="actionBusy || !actionFields">{{ actionBusy ? "Saving…" : "Save action" }}</button>
        </footer>
      </form>
    </dialog>
  </div>
</template>

<style scoped>
.editor {
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  background: var(--bg);
  color: var(--text);
  overflow: hidden;
}
.state {
  margin: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
  color: var(--text-muted);
  font-size: 13px;
}
.state-actions { display: flex; gap: 8px; }

.head {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 18px 22px 16px;
  border-bottom: var(--edge) solid var(--border);
  flex: none;
}
.id-badge-wrap { position: relative; flex: none; }
.id-badge {
  width: 48px;
  height: 48px;
  display: grid;
  place-items: center;
  border-radius: var(--radius-sm);
  font-size: 22px;
  color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade));
  background: color-mix(in srgb, var(--id-accent) 18%, var(--raised));
  box-shadow: inset 0 0 0 var(--edge) var(--ink);
  transition: transform 120ms var(--ease);
}
.id-badge:hover { transform: scale(1.04); }

.style-pop {
  position: absolute;
  top: calc(100% + 8px);
  left: 0;
  z-index: 30;
  width: 224px;
  padding: 10px;
  border-radius: var(--radius-md);
  background: var(--surface, var(--bg));
  box-shadow: var(--shadow-pop), 0 0 0 1px var(--border-strong);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.style-label {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-faint);
}
.swatches {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
}
.swatch {
  width: 28px;
  height: 28px;
  display: grid;
  place-items: center;
  border-radius: 7px;
  font-size: 14px;
  color: var(--text);
  background: var(--hover);
}
.swatch.on {
  color: var(--id-accent);
  box-shadow: inset 0 0 0 1.5px var(--id-accent);
}
.color-dot {
  width: 22px;
  height: 22px;
  border-radius: 999px;
}
.color-dot.on {
  box-shadow: 0 0 0 2px var(--bg), 0 0 0 4px var(--text);
}

.title-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.name-input {
  width: 100%;
  border: 0;
  outline: 0;
  background: transparent;
  color: var(--text);
  font-size: 22px;
  font-weight: 600;
  letter-spacing: -0.01em;
  padding: 2px 4px;
  border-radius: 6px;
}
.name-input:focus { background: var(--hover); }
.desc-input {
  width: 100%;
  border: 0;
  outline: 0;
  background: transparent;
  color: var(--text-muted);
  font-size: var(--text-md);
  padding: 2px 4px;
  border-radius: 6px;
}
.desc-input:focus { background: var(--hover); color: var(--text); }

.head-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: none;
}
/* Header actions read like stamped labels: wide mono on an ink outline. */
.head-actions .btn {
  font-family: var(--font-label);
  font-weight: 700;
  border-radius: var(--radius-sm);
}
.head-actions .btn-primary {
  background: transparent;
  color: var(--text);
  box-shadow: inset 0 0 0 var(--edge) var(--ink);
}
.head-actions .btn-primary:hover:not(:disabled) {
  background: var(--hover);
}
.btn-active-id {
  background: color-mix(in srgb, var(--id-accent) 22%, transparent);
  color: var(--text);
  box-shadow: inset 0 0 0 var(--edge) var(--id-accent);
}
.btn-active-id:hover {
  background: color-mix(in srgb, var(--id-accent) 30%, transparent);
}

/* Overview: four cards in a 2×2 grid, as on the site. A card takes the accent outline while it
   is being filled (typing, attaching, fetching). */
.cards {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  grid-template-rows: repeat(2, minmax(220px, 1fr));
  gap: 18px;
  padding: 22px 24px 24px;
  overflow-y: auto;
}
@media (max-width: 720px) {
  .cards { grid-template-columns: minmax(0, 1fr); grid-template-rows: none; grid-auto-rows: minmax(200px, auto); }
}
.card {
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 14px 15px;
  border-radius: 3px;
  border: var(--edge) solid var(--ink);
  background: var(--surface);
  overflow: hidden;
  transition: border-color 220ms var(--ease);
}
/* The card being filled takes the Identity's colour. No shadow or lift. */
.card:focus-within,
.card.live {
  border-color: var(--id-accent);
}
@media (prefers-reduced-motion: reduce) {
  .card { transition: none; }
  .card:focus-within, .card.live { border-color: var(--id-accent); }
}
.card-head {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: none;
  color: var(--text);
}
.card-head > svg { color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade)); }
.card-title {
  font-family: var(--font-label);
  font-size: 12px;
  font-weight: 700;
  letter-spacing: 0.1em;
  text-transform: uppercase;
}
.card-hint {
  margin-left: auto;
  font: var(--text-xs) / 1 var(--font-label);
  color: var(--text-muted);
}
.card-open {
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border-radius: 6px;
  color: var(--text-faint);
}
.card-open:hover { background: var(--hover); color: var(--text); }

.agents-inline {
  flex: 1;
  min-height: 0;
  width: 100%;
  resize: none;
  padding: 10px 12px;
  border: 1px solid transparent;
  border-radius: 4px;
  /* Ink-dark in both themes, like code. */
  background: #121a16;
  color: #f0e9d8;
  font-family: var(--font-mono);
  font-size: 12.5px;
  line-height: 1.6;
  outline: none;
}
.agents-inline::placeholder { color: #8f978f; font-style: italic; }
.agents-inline:focus { border-color: var(--id-accent); }

.card-drop,
.card-empty {
  flex: 1;
  display: grid;
  place-items: center;
  padding: 12px;
  border-radius: 4px;
  font-size: var(--text-sm);
  font-style: italic;
  color: var(--text-faint);
  text-align: center;
  transition: background 120ms var(--ease), border-color 120ms var(--ease), color 120ms var(--ease);
}
.card-drop { border: var(--edge) dashed color-mix(in srgb, var(--ink) 35%, transparent); }
.card-empty { place-items: start; text-align: left; padding: 2px 0; }
.card-drop:hover,
.card.live .card-drop {
  border-color: var(--id-accent);
  color: var(--text-muted);
  background: color-mix(in srgb, var(--id-accent) 6%, transparent);
}
.card-empty:hover { color: var(--text-muted); }

.card-items {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  overflow-y: auto;
}
.action-groups { min-height: 0; flex: 1; overflow: auto; display: flex; flex-direction: column; gap: 8px; }
.action-group { flex: none; padding: 5px 6px; border: 1px solid var(--border); border-radius: 5px; }
.action-group.action-drop-ready { border-color: var(--id-accent); background: color-mix(in srgb, var(--id-accent) 8%, var(--surface)); }
.action-group-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 12px; }
.action-empty { margin: 3px 0; color: var(--text-muted); font-size: 11.5px; }
.action-list { display: grid; gap: 5px; list-style: none; margin: 3px 0 0; padding: 0; }
.action-list .card-item { padding: 4px 6px; }
.action-list [draggable="true"] { cursor: grab; }
.action-list [draggable="true"]:active { cursor: grabbing; }
.action-dialog {
  margin: auto;
  width: min(500px, calc(100vw - 32px));
  max-height: calc(100dvh - 32px);
  padding: 20px;
  background: var(--surface);
  color: var(--text);
  border: 1px solid var(--border-strong);
  border-radius: 12px;
  box-shadow: 0 12px 48px #0004;
}
.action-dialog::backdrop { background: #0006; }
.action-form { display: grid; gap: 14px; font-size: 13px; }
.action-form h2 { margin: 0; font-size: 17px; }
.action-form header p { margin: 4px 0 0; color: var(--text-muted); }
.action-label { display: grid; gap: 5px; }
.action-trigger { min-width: 0; margin: 0; padding: 8px 10px 10px; border: 1px solid var(--border); border-radius: 6px; display: grid; gap: 8px; }
.action-trigger legend { padding: 0 4px; }
.action-check { display: flex; align-items: center; gap: 6px; }
.action-hint, .action-error { margin: 0; font-size: 12px; }
.action-hint { color: var(--text-muted); }
.action-error { color: var(--danger, #c93636); }
.action-remove { margin-right: auto; }
.card-item {
  flex: none;
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 5px;
  padding: 9px 11px;
  border-radius: 2px;
  border: var(--edge) solid var(--ink);
  background: var(--bg);
  animation: rise 260ms var(--ease) both;
}
.card-item.off { opacity: 0.6; }
.card-item-top {
  align-self: stretch;
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}
.card-item-name {
  flex: 1;
  min-width: 0;
  text-align: left;
  font-size: var(--text-sm);
  font-size: var(--text-md);
  font-weight: 600;
  color: var(--text);
}
.card-item-name:hover { text-decoration: underline; }
.card-item-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
  text-align: left;
}
.card-item-col strong { font-size: var(--text-md); font-weight: 600; color: var(--text); }
.card-item-col .mono { font-size: 11px; color: var(--text-faint); }
.card-item-col:hover strong { text-decoration: underline; }
.card-item-sub {
  max-width: 100%;
  text-align: left;
  font-size: 12px;
  font-style: italic;
  color: var(--text-faint);
}
.card-x {
  flex: none;
  display: grid;
  place-items: center;
  width: 20px;
  height: 20px;
  border-radius: 5px;
  color: var(--text-faint);
  opacity: 0;
  transition: opacity 120ms var(--ease);
}
.card-item:hover .card-x,
.card-x:focus-visible { opacity: 1; }
.card-x:hover { background: var(--hover); color: var(--danger); }
.status-badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.spin {
  width: 9px;
  height: 9px;
  border-radius: 50%;
  border: 1.5px solid currentColor;
  border-right-color: transparent;
  animation: spin 0.8s linear infinite;
}
.card-url { flex: none; }
.card-url-input {
  width: 100%;
  height: 30px;
  padding: 0 9px;
  border-radius: 3px;
  border: 1.5px dashed color-mix(in srgb, var(--ink) 35%, transparent);
  background: transparent;
  color: var(--text);
  font-size: var(--text-sm);
  outline: none;
}
.card-url-input::placeholder { font-style: italic; color: var(--text-faint); }
.card-url-input:focus { border-style: solid; border-color: var(--id-accent); background: var(--bg); }

.card-foot {
  flex: none;
  display: flex;
  align-items: center;
  gap: 8px;
  font-family: var(--font-label);
  font-size: 11px;
  color: var(--text-muted);
}
.card-foot > span:first-child { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.card-add-pair { margin-left: auto; display: flex; gap: 6px; }
.card-add {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 26px;
  padding: 0 9px;
  border-radius: 2px;
  border: 1.5px dashed var(--ink);
  color: var(--text);
  font-family: var(--font-label);
  font-size: 11.5px;
  transition: background 120ms var(--ease), border-color 120ms var(--ease);
}
.card-foot > .card-add { margin-left: auto; }
.card-add:hover:not(:disabled) { border-color: var(--id-accent); background: color-mix(in srgb, var(--id-accent) 8%, transparent); }
.card-add:disabled { opacity: 0.5; }

.focus-bar {
  flex: none;
  display: flex;
  align-items: center;
  padding: 8px 14px 0;
}
.back {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 8px;
  border-radius: 7px;
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.back:hover { background: var(--hover); color: var(--text); }

.pane {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 16px 20px 18px;
  overflow-y: auto;
}
.pane.dropping {
  outline: 2px dashed var(--id-accent);
  outline-offset: -8px;
  background: color-mix(in srgb, var(--id-accent) 6%, transparent);
}
.pane-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
  flex: none;
}
.pane-copy {
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.pane-copy strong { font-size: 13.5px; font-weight: 600; }
.pane-copy span { font-size: 12px; color: var(--text-faint); }
.pane-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex: none;
}

.code-area {
  flex: 1;
  min-height: 260px;
  width: 100%;
  resize: none;
  padding: 12px 14px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-strong);
  background: var(--surface, var(--bg-2));
  color: var(--text);
  font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
  font-size: 12.5px;
  line-height: 1.55;
  outline: none;
}
.code-area:focus { border-color: var(--id-accent); }

.pane-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 11.5px;
  color: var(--text-faint);
}
.dirty-note { color: var(--id-accent); font-weight: 500; }

.empty-box {
  flex: 1;
  min-height: 180px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 24px;
  border-radius: var(--radius-md);
  border: 1.5px dashed var(--border-strong);
  color: var(--text-muted);
  text-align: center;
  cursor: pointer;
  transition: border-color 120ms var(--ease), background 120ms var(--ease);
}
.empty-box:hover {
  border-color: var(--id-accent);
  background: color-mix(in srgb, var(--id-accent) 5%, transparent);
}
.empty-box.muted { cursor: default; }
.empty-box.muted:hover { border-color: var(--border-strong); background: transparent; }
.empty-box strong { font-size: 13.5px; color: var(--text); }
.empty-box span { font-size: 12px; color: var(--text-faint); max-width: 440px; }

.add-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 12px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--surface, var(--bg-2));
  flex: none;
}
.form-row {
  display: flex;
  gap: 8px;
  align-items: center;
}
.flex-1 { flex: 1; min-width: 0; }
.flex-2 { flex: 2; min-width: 0; }
.field-input {
  height: 32px;
  padding: 0 10px;
  border-radius: 7px;
  border: 1px solid var(--border-strong);
  background: var(--bg);
  color: var(--text);
  font-size: 12.5px;
  outline: none;
}
.field-input:focus { border-color: var(--id-accent); }

.card-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.item-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--surface, var(--bg-2));
}
.item-card.disabled { opacity: 0.62; }
.item-top {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.item-icon { flex: none; color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade)); }
.item-title {
  flex: 1;
  min-width: 0;
  font-size: 13px;
  font-weight: 500;
}
.item-title-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.item-title-col strong { font-size: 13px; font-weight: 500; }
.url-link {
  text-align: left;
  font-size: 11.5px;
  color: var(--text-faint);
}
.url-link:hover { color: var(--accent); text-decoration: underline; }
.item-meta {
  flex: none;
  font-size: 11.5px;
  color: var(--text-faint);
}
.kind-badge {
  flex: none;
  font: 700 10px / 1 var(--font-label);
  padding: 4px 6px;
  border-radius: 2px;
  background: var(--hover);
  color: var(--text-muted);
}
.kind-badge.pdf {
  background: #d23b30;
  color: #fff;
}
.topic-pill {
  flex: none;
  font: 11px / 1.3 var(--font-label);
  padding: 1px 8px;
  border-radius: 999px;
  color: var(--text);
  box-shadow: inset 0 0 0 1.5px var(--ink);
}
.status-badge {
  flex: none;
  font: 700 11px / 1.3 var(--font-label);
  padding: 3px 9px;
  border-radius: 999px;
  background: var(--hover);
  color: var(--text-faint);
}
.status-badge.ok {
  background: color-mix(in srgb, var(--success) 22%, transparent);
  color: var(--text);
}
.status-badge.err {
  background: color-mix(in srgb, #ef4444 15%, transparent);
  color: #ef4444;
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
.usage-line {
  margin: 0;
  font-size: 12px;
  color: var(--text-muted);
  padding-left: 22px;
}

.expand-box {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding-top: 6px;
  border-top: 1px solid var(--border);
}
.mini-area {
  width: 100%;
  resize: vertical;
  padding: 8px 10px;
  border-radius: 7px;
  border: 1px solid var(--border-strong);
  background: var(--bg);
  color: var(--text);
  font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
  font-size: 12px;
  line-height: 1.5;
  outline: none;
}
.mini-area:focus { border-color: var(--id-accent); }
.expand-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.sent-label { font-size: 11px; color: var(--text-muted); }
.sent-preview > summary { cursor: pointer; font-size: 11px; color: var(--text-muted); }
.sent-text { max-height: 240px; margin: 6px 0 0; overflow: auto; white-space: pre-wrap; }
.btn-xs {
  height: 26px;
  padding: 0 9px;
  font-size: 11.5px;
}
.icon-btn.danger:hover {
  color: #ef4444;
}
</style>
