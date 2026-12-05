<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { showToast, snapshot } from "../../bridge";
import { openMenu, ui } from "../../ui";
import {
  activeIdentityId,
  createIdentity,
  deleteIdentity,
  duplicateIdentity,
  identities,
  identityApi,
  openIdentityEditor,
  refreshIdentities,
  refreshIdentityPreferences,
  setAgentIdentityLock,
  setActiveIdentity,
  type IdentitySummary,
} from "../../identities";
import Icon from "../Icon.vue";

// Folded or open survives restarts, however it changed (the heading, or + opening it).
const open = ref(localStorage.getItem("dial.sidebar-identities") !== "closed");
watch(open, (value) => localStorage.setItem("dial.sidebar-identities", value ? "open" : "closed"));
function toggle() {
  open.value = !open.value;
}

const activeId = computed(() => activeIdentityId());
const hasWorkspace = computed(() => !!snapshot.value?.workspace);

const naming = ref<{ id: string | null; before: string } | null>(null);
const field = ref<HTMLInputElement | null>(null);
const busy = ref(false);
const locking = ref(false);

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

async function startNaming(id: string | null = null, before = "") {
  open.value = true;
  naming.value = { id, before };
  await nextTick();
  field.value?.focus();
  field.value?.select();
}

async function finishNaming() {
  const target = naming.value;
  const name = field.value?.value.trim() ?? "";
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

function selectOrEdit(item: IdentitySummary) {
  if (activeId.value === item.id) void openIdentityEditor(item.id);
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
  const prefix = activeId.value === item.id ? "Active in this session · click to edit" : "Click to switch this session to this Identity";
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
      ? { label: "Clear from this session", icon: "cross", run: () => void chooseIdentity(null, "default Dial") }
      : { label: "Use in this session", icon: "check", run: () => void chooseIdentity(item.id, item.name) },
    { label: "Edit files, AGENTS.md & links…", icon: "pencil", run: () => void openIdentityEditor(item.id) },
    { label: "Rename", icon: "pencil", run: () => void startNaming(item.id, item.name) },
    {
      label: "Duplicate",
      icon: "duplicate",
      run: () => void duplicateIdentity(item.id).then((copy) => showToast(`Created ${copy.def.name}`)).catch((e) => showToast(String(e))),
    },
    { divider: true },
    { label: "Delete", icon: "trash", danger: true, run: () => void remove(item) },
  ]);
}
</script>

<template>
  <section class="identities" aria-label="Identities">
    <div class="head">
      <button class="fold rail-head" :aria-expanded="open" @click="toggle">
        Identities
        <Icon :name="open ? 'chevronDown' : 'chevronRight'" :size="11" />
      </button>
      <button
        type="button"
        class="agent-lock"
        :aria-pressed="identities.agentLocked"
        :disabled="locking || (!identities.preferencesLoaded && !identities.preferencesError)"
        :title="identities.preferencesError || (identities.agentLocked ? 'Agents cannot edit or switch Identities. Click to unlock.' : 'Agents can request Identity changes. Click to lock.')"
        @click="toggleAgentLock"
      >{{ identities.preferencesError ? 'Retry lock' : identities.agentLocked ? 'Agents locked' : 'Agents unlocked' }}</button>
      <button class="add" title="New Identity" aria-label="New Identity" @click="startNaming()">
        <Icon name="plus" :size="13" />
      </button>
    </div>
    <div v-if="open" class="rows">
      <button v-if="identities.listError" class="row" @click="refreshIdentities">Couldn’t load Identities · Retry</button>
      <div v-if="naming && !naming.id" class="row naming">
        <span class="glyph">✦</span>
        <input
          ref="field"
          class="name-field"
          placeholder="Name it — Rust Lead, Reviewer…"
          aria-label="Identity name"
          maxlength="60"
          :disabled="busy"
          @keydown="onKey"
          @blur="finishNaming"
        />
      </div>
      <button
        v-else-if="identities.loaded && !identities.list.length"
        class="row hint"
        title="Create an agent Identity with AGENTS.md, PDFs, reference links, and stack docs"
        @click="startNaming()"
      >
        <span class="glyph">✦</span>
        <span class="truncate">New Identity…</span>
      </button>
      <template v-for="item in identities.list" :key="item.id">
        <div v-if="naming?.id === item.id" class="row naming">
          <span class="glyph" :style="{ color: item.accent || 'var(--accent)' }">{{ item.icon || "✦" }}</span>
          <input
            ref="field"
            class="name-field"
            :value="item.name"
            aria-label="Identity name"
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
            class="row"
            :title="resourceSummary(item)"
            @click="selectOrEdit(item)"
          >
            <span class="glyph">{{ item.icon || "✦" }}</span>
            <span class="truncate name">{{ item.name }}</span>
            <span v-if="item.changedByAgent" class="agent-badge" title="Changed by agent" aria-label="Changed by agent">Agent</span>
            <span v-if="activeId === item.id" class="active-badge" title="Active in this session">On</span>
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
        </div>
      </template>
    </div>
  </section>
</template>

<style scoped>
/* The rule ends the session list: these headings look like its date groups otherwise. */
.identities {
  flex: none;
}
.head {
  display: flex;
  align-items: center;
  height: 24px;
  /* Same inset as the Types heading below, so the two + buttons share a column. */
  padding: 0 4px 0 10px;
}
.fold {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 24px;
  padding: 0 4px 0 0;
  border-radius: 6px;
  transition: color 120ms var(--ease);
}
.fold:hover { color: var(--text-muted); }
.agent-lock {
  margin-left: auto;
  padding: 4px 6px;
  border-radius: 6px;
  color: var(--text-muted);
  font: var(--text-xs) / 1 var(--font-label);
  white-space: nowrap;
}
.agent-lock[aria-pressed="false"] { color: var(--text); background: var(--hover); }
.agent-lock:hover { background: var(--hover); color: var(--text); }
.agent-lock:disabled { opacity: 0.65; }
.agent-badge { flex: none; color: var(--text-muted); font-size: var(--text-xs); }
.add {
  flex: none;
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 6px;
  color: var(--text-faint);
  transition: background 120ms var(--ease), color 120ms var(--ease);
}
.add:hover { background: var(--hover); color: var(--text); }

.rows {
  display: flex;
  flex-direction: column;
  gap: 1px;
  max-height: 180px;
  overflow-y: auto;
  padding: 2px 0;
}
.row-wrap {
  position: relative;
  display: flex;
  align-items: center;
  margin: 2px 0;
  border-radius: var(--radius-md);
  /* Each Identity reads as a card, as in the editor; on and editing deepen it. */
  background: var(--hover);
  transition: background 120ms var(--ease);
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
  gap: 8px;
  height: 42px;
  min-height: 24px;
  padding: 0 8px 0 12px;
  border-radius: var(--radius-md);
  font-size: calc(var(--text-ui) + 2px);
  font-weight: 500;
  color: var(--text-muted);
  text-align: left;
  transition: color 120ms var(--ease), background 120ms var(--ease);
}
.row:hover { color: var(--text); }
.row-wrap.active .row { color: var(--text); font-weight: 500; }
.row.hint { color: var(--text-faint); }
.row.hint:hover { background: var(--hover); color: var(--text-muted); }
.row.naming { padding: 0 8px 0 10px; background: var(--hover); }

.glyph {
  flex: none;
  width: 16px;
  text-align: center;
  font-size: 17px;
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
  font: 700 10px / 1 var(--font-label);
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
  margin-right: 4px;
  border-radius: 6px;
  color: var(--text-faint);
  opacity: 0;
  transition: opacity 120ms var(--ease), background 120ms var(--ease), color 120ms var(--ease);
}
.row-wrap:hover .edit-btn,
.row-wrap.active .edit-btn,
.edit-btn:focus-visible {
  opacity: 1;
}
.edit-btn:hover {
  background: var(--hover);
  color: var(--text);
}
.name-field {
  flex: 1;
  min-width: 0;
  height: 24px;
  padding: 0 4px;
  border: 0;
  outline: 0;
  background: transparent;
  color: var(--text);
  font: inherit;
  font-size: 13px;
}
</style>
