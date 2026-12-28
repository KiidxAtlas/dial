<script setup lang="ts">
import { computed, nextTick, ref } from "vue";
import { showToast, snapshot } from "../../bridge";
import { openMenu, ui } from "../../ui";
import {
  activeIdentityId,
  createIdentity,
  deleteIdentity,
  duplicateIdentity,
  identities,
  identitiesForProject,
  identityApi,
  openIdentityEditor,
  refreshIdentities,
  refreshIdentityPreferences,
  setAgentIdentityLock,
  setIdentityProject,
  setActiveIdentity,
  type IdentitySummary,
} from "../../identities";
import Icon from "../Icon.vue";


const activeId = computed(() => activeIdentityId());
const hasWorkspace = computed(() => !!snapshot.value?.workspace);
const projectRoot = computed(() => snapshot.value?.workspace?.root ?? null);
const listed = computed(() => identitiesForProject(projectRoot.value));

async function scopeToProject(item: IdentitySummary, root: string) {
  try {
    await setIdentityProject(item.id, root);
    showToast(root ? `${item.name} now shows only in this project` : `${item.name} now shows in all projects`);
  } catch (error) {
    showToast(String(error));
  }
}

const naming = ref<{ id: string | null; before: string } | null>(null);
const draft = ref('');
// A template ref inside v-for would be an array, even with only one editor.
const vSelectName = { mounted(input: HTMLInputElement) { input.focus(); input.select(); } };
const busy = ref(false);
const locking = ref(false);
/** Until preferences load, `agentLocked` is only the client default, so don't state it. */
const lockUnknown = computed(() => !identities.preferencesLoaded && !identities.preferencesError);
const lockLabel = computed(() => identities.preferencesError ? 'Retry lock'
  : lockUnknown.value ? 'Agent lock' : identities.agentLocked ? 'Only you can edit' : 'Dial can edit');

async function toggleAgentLock() {
  locking.value = true;
  try {
    if (identities.preferencesError) await refreshIdentityPreferences();
    else await setAgentIdentityLock(!identities.agentLocked);
  } catch (error) {
    showToast(String(error));
  } finally {
    locking.value = false;
  }
}

/** What had focus before the name field took it. */
let opener: HTMLElement | null = null;

function startNaming(id: string | null = null, before = "") {
  opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  draft.value = before;
  naming.value = { id, before };
}

async function finishNaming() {
  const target = naming.value;
  const name = draft.value.trim();
  if (!target || busy.value) return;
  if (!name || name === target.before) return cancelNaming();
  busy.value = true;
  try {
    if (target.id) {
      await identityApi.update(target.id, { name });
      await refreshIdentities();
    } else {
      await createIdentity(name, { activate: hasWorkspace.value, openEditor: true });
    }
  } catch (error) {
    showToast(String(error));
  } finally {
    busy.value = false;
    naming.value = null;
  }
}

function cancelNaming() {
  naming.value = null;
}

function onKey(event: KeyboardEvent) {
  if (event.key === "Enter" && !event.isComposing) {
    event.preventDefault();
    void finishNaming();
  } else if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    cancelNaming();
    // Esc removes the focused field; put the focus back instead of leaving it nowhere.
    const back = opener;
    void nextTick(() => {
      if (document.activeElement === document.body && back?.isConnected) back.focus();
    });
  }
}

async function chooseIdentity(id: string | null, name: string) {
  try {
    await setActiveIdentity(id);
    showToast(`Switched to ${name}`);
  } catch (error) {
    showToast(String(error));
  }
}

function toggleIdentity(item: IdentitySummary) {
  if (activeId.value === item.id) void chooseIdentity(null, "default Dial");
  else void chooseIdentity(item.id, item.name);
}

function resourceCount(item: IdentitySummary): number {
  return (item.hasAgentsMd ? 1 : 0) + item.fileCount + item.linkCount + item.docCount;
}

function resourceSummary(item: IdentitySummary): string {
  const parts: string[] = [];
  if (item.hasAgentsMd) parts.push("AGENTS.md");
  if (item.fileCount) parts.push(`${item.fileCount} ${item.fileCount === 1 ? "file" : "files"}`);
  if (item.linkCount) parts.push(`${item.linkCount} ${item.linkCount === 1 ? "link" : "links"}`);
  if (item.docCount) parts.push(`${item.docCount} ${item.docCount === 1 ? "doc" : "docs"}`);
  const detail = parts.length ? parts.join(" · ") : "No resources yet";
  const prefix = activeId.value === item.id ? "Active in this chat · click to turn off" : "Click to turn on for this chat";
  return `${item.description ? `${item.description}\n` : ""}${detail}\n${prefix}`;
}

async function remove(item: IdentitySummary) {
  try {
    await deleteIdentity(item.id, item.name);
  } catch (error) {
    showToast(String(error));
  }
}

function menu(event: MouseEvent, item: IdentitySummary) {
  const isActive = activeId.value === item.id;
  openMenu(event, [
    isActive
      ? { label: "Remove from this chat", icon: "cross", run: () => void chooseIdentity(null, "default Dial") }
      : { label: "Use in this chat", icon: "check", run: () => void chooseIdentity(item.id, item.name) },
    { label: "Edit files, AGENTS.md & links…", icon: "pencil", run: () => void openIdentityEditor(item.id) },
    { label: "Rename", icon: "pencil", run: () => void startNaming(item.id, item.name) },
    {
      label: "Duplicate",
      icon: "duplicate",
      run: () => void duplicateIdentity(item.id).then((copy) => showToast(`Created ${copy.def.name}`)).catch((e) => showToast(String(e))),
    },
    {
      label: "Export Identity…",
      icon: "download",
      run: () => void identityApi.export(item.id)
        .then((saved) => { if (saved) showToast(`Exported ${item.name}`); })
        .catch((error) => showToast(`Could not export Identity: ${error}`)),
    },
    ...(item.project
      ? [{ label: "Show in all projects", icon: "globe" as const, run: () => void scopeToProject(item, "") }]
      : projectRoot.value
        ? [{ label: "Show only in this project", icon: "folder" as const, run: () => void scopeToProject(item, projectRoot.value!) }]
        : []),
    { divider: true },
    { label: "Delete", icon: "trash", danger: true, run: () => void remove(item) },
  ], event.type === 'click' ? event.currentTarget as HTMLElement : null);
}
</script>

<template>
  <section class="identities" aria-label="Identities">
    <div class="head">
      <span class="rail-head">Identities</span>
      <button
        type="button"
        class="agent-lock"
        :aria-pressed="lockUnknown ? undefined : identities.agentLocked"
        :aria-label="lockLabel"
        :disabled="locking || lockUnknown"
        :title="identities.preferencesError || (lockUnknown ? 'The Identity lock setting has not loaded yet.'
          : identities.agentLocked ? 'Dial cannot edit or switch Identities. Click to let it ask.' : 'Dial can ask to edit or switch Identities. Click to stop that.')"
        @click="toggleAgentLock"
      >
        <Icon class="lock-icon" name="shield" :size="12" />
        <span class="lock-label">{{ lockLabel }}</span>
      </button>
      <button class="add" title="New Identity" aria-label="New Identity" @click="startNaming()">
        <Icon name="plus" :size="13" />
      </button>
    </div>
    <div class="rows">
      <button v-if="identities.listError" class="row" @click="refreshIdentities">Couldn’t load Identities · Retry</button>
      <div v-if="naming && !naming.id" class="row naming">
        <span class="glyph">✦</span>
        <input
          v-model="draft" v-select-name
          class="name-field"
          placeholder="Name it — Rust Lead, Reviewer…"
          aria-label="Identity title"
          maxlength="60"
          :disabled="busy"
          @keydown="onKey"
          @blur="finishNaming"
        />
      </div>
      <button
        v-else-if="identities.loaded && !listed.length"
        class="row hint"
        title="Create an agent Identity with AGENTS.md, PDFs, reference links, and stack docs"
        @click="startNaming()"
      >
        <span class="glyph">✦</span>
        <span class="truncate">New Identity…</span>
      </button>
      <p v-if="!naming && identities.loaded && !identities.listError && !listed.length" class="about">Give Dial a role with its own instructions and files. For example, a Reviewer that knows your style guide.</p>
      <template v-for="item in listed" :key="item.id">
        <div v-if="naming?.id === item.id" class="row naming">
          <span class="glyph" :style="{ color: item.accent || 'var(--accent)' }">{{ item.icon || "✦" }}</span>
          <input
            v-model="draft" v-select-name
            class="name-field"
            aria-label="Identity title"
            maxlength="60"
            :disabled="busy"
            @keydown="onKey"
            @blur="finishNaming"
          />
        </div>
        <div
          v-else
          class="row-wrap"
          :class="{ active: activeId === item.id, editing: ui.identityEditorId === item.id }"
          :style="{ '--id-accent': item.accent || 'var(--accent)' }"
          @contextmenu.prevent="menu($event, item)"
        >
          <button
            type="button"
            class="row"
            :title="resourceSummary(item)"
            :aria-pressed="activeId === item.id"
            @click="toggleIdentity(item)"
          >
            <span class="glyph">{{ item.icon || "✦" }}</span>
            <span class="truncate name">{{ item.name }}</span>
            <span v-if="item.changedByAgent" class="agent-badge" title="Changed by agent" aria-label="Changed by agent">Agent</span>
            <span v-if="activeId === item.id" class="active-badge" title="Active in this chat">On</span>
            <span v-else-if="resourceCount(item)" class="count">{{ resourceCount(item) }}</span>
          </button>
          <button
            class="edit-btn"
            title="Edit Identity (AGENTS.md, PDFs, links, docs)"
            aria-label="Edit Identity"
            @click.stop="openIdentityEditor(item.id)"
          >
            <Icon name="pencil" :size="12" />
          </button>
          <button class="edit-btn" :aria-label="`More actions for ${item.name}`" aria-haspopup="menu" @click="menu($event, item)">
            <Icon name="more" :size="14" />
          </button>
        </div>
      </template>
    </div>
  </section>
</template>

<style scoped>
/* The rule ends the session list: these headings look like its date groups otherwise. */
.identities {
  flex: none;
  /* The heading adapts to the sidebar's width rather than spilling past it. */
  container-type: inline-size;
}
.head {
  display: flex;
  align-items: center;
  height: 24px;
  /* Same inset as the Types heading below, so the two + buttons share a column. */
  padding: 0 var(--space-xs) 0 var(--space-sm-md);
}
.fold {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 24px;
  padding: 0 var(--space-xs) 0 0;
  border-radius: var(--radius-sm);
  transition: color var(--dur-fast) var(--ease);
}
.fold:hover { color: var(--text-muted); }
.agent-lock {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  min-width: 0;
  margin-left: auto;
  padding: var(--space-xs) var(--space-xs-sm);
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  /* The UI face, not the mono label face: "Only you can edit" has to fit beside the heading. */
  font: var(--text-xs) / 1.4 var(--font-ui);
  white-space: nowrap;
}
.lock-icon { display: none; flex: none; }
.lock-label { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
/* A narrow sidebar has no room for the words; the shield keeps the control and its state. */
@container (max-width: 230px) {
  .lock-icon { display: block; }
  .lock-label { display: none; }
}
.agent-lock[aria-pressed="false"] { color: var(--text); background: var(--hover); }
.agent-lock:hover { background: var(--hover); color: var(--text); }
.agent-lock:disabled { opacity: var(--disabled); }
.agent-badge { flex: none; color: var(--text-muted); font-size: var(--text-xs); }
.add {
  flex: none;
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.add:hover { background: var(--hover); color: var(--text); }

.rows {
  display: flex;
  flex-direction: column;
  gap: 1px;
  max-height: 180px;
  overflow-y: auto;
  padding: var(--space-xxs) 0;
}
.row-wrap {
  position: relative;
  display: flex;
  align-items: center;
  margin: var(--space-xxs) 0;
  border-radius: var(--radius-md);
  /* Each Identity reads as a card, as in the editor; on and editing deepen it. */
  background: var(--hover);
  transition: background var(--dur-fast) var(--ease);
}
.row-wrap:hover {
  background: var(--active);
}
.row-wrap.active {
  background: color-mix(in srgb, var(--id-accent) 14%, var(--active));
}
/* The Identity open in the editor wears its accent as an outline, tying the row to the sheet. */
.row-wrap.editing {
  box-shadow: inset 0 0 0 var(--edge) var(--id-accent);
}

.row {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  height: 42px;
  min-height: 24px;
  padding: 0 var(--space-sm) 0 var(--space-md);
  border-radius: var(--radius-md);
  font-size: var(--text-ui);
  font-weight: 500;
  color: var(--text-muted);
  text-align: left;
  transition: color var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease);
}
.row:hover { color: var(--text); }
.row-wrap.active .row { color: var(--text); font-weight: 500; }
.about { margin: 0; padding: var(--space-xs) var(--space-sm-md) var(--space-sm); color: var(--text-faint); font-size: var(--text-sm); line-height: 1.4; }
.row.hint { color: var(--text-faint); }
.row.hint:hover { background: var(--hover); color: var(--text-muted); }
.row.naming { padding: 0 var(--space-sm) 0 var(--space-sm-md); background: var(--hover); }
.row.naming:focus-within { box-shadow: inset 0 0 0 1px var(--focus-border); }

.glyph {
  flex: none;
  width: 16px;
  text-align: center;
  font-size: var(--text-lg);
  line-height: 1;
  color: var(--id-accent, var(--accent));
}
.name { flex: 1; min-width: 0; }
.count {
  flex: none;
  font: var(--text-xs) / 1 var(--font-label);
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
}
.active-badge {
  flex: none;
  font: 700 var(--text-xs) / 1 var(--font-label);
  padding: 3px 7px;
  border-radius: 999px;
  color: var(--on-accent);
  background: var(--id-accent, var(--accent));
}
.edit-btn {
  flex: none;
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  margin-right: var(--space-xs);
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.edit-btn:hover {
  background: var(--hover);
  color: var(--text);
}
.name-field {
  flex: 1;
  min-width: 0;
  height: 24px;
  padding: 0 var(--space-xs);
  border: 0;
  outline: 0;
  background: transparent;
  color: var(--text);
  font: inherit;
  font-size: var(--text-base);
}
</style>
