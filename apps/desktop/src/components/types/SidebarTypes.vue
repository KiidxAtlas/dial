<script setup lang="ts">
import { nextTick, ref, watch } from "vue";
import { ask } from "../../confirmation";
import { showToast } from "../../bridge";
import { openMenu, ui } from "../../ui";
import { createType, deleteType, openType, refreshTypes, typeApi, types, type Summary } from "../../savedTypes";
import Icon from "../Icon.vue";

/** The sidebar's Types: each one opens as its own small app in place of the transcript. */
// Start collapsed unless the user has opened Types before and left it open.
const open = ref(localStorage.getItem("dial.sidebar-types") === "open");
watch(open, (value) => localStorage.setItem("dial.sidebar-types", value ? "open" : "closed"));
function toggle() {
  open.value = !open.value;
}

/** The name field: a new type (`null` id) or a rename. */
const naming = ref<{ id: string | null; before: string } | null>(null);
const draft = ref('');
// A template ref inside v-for would be an array, even with only one editor.
const vSelectName = { mounted(input: HTMLInputElement) { input.focus(); input.select(); } };
const busy = ref(false);

/** What had focus before the name field took it. */
let opener: HTMLElement | null = null;

function startNaming(id: string | null = null, before = "") {
  open.value = true;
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
      await typeApi.update(target.id, { name });
      await refreshTypes();
    } else {
      await createType(name);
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

async function remove(t: Summary) {
  const sure = await ask(`“${t.name}” and everything saved in it will be removed. This cannot be undone.`, {
    title: "Delete type?", kind: "warning", okLabel: "Delete", cancelLabel: "Cancel",
  }).catch(() => false);
  if (!sure) return;
  try {
    await deleteType(t.id);
  } catch (error) {
    showToast(String(error));
  }
}

function menu(event: MouseEvent, t: Summary) {
  openMenu(event, [
    { label: "Open", icon: "book", run: () => void openType(t.id) },
    { label: "Rename", icon: "pencil", run: () => void startNaming(t.id, t.name) },
    { divider: true },
    { label: "Delete", icon: "trash", danger: true, run: () => void remove(t) },
  ], event.type === 'click' ? event.currentTarget as HTMLElement : null);
}
</script>

<template>
  <section class="types" aria-label="Types">
    <div class="head">
      <button class="fold rail-head" :aria-expanded="open" @click="toggle">
        Types
        <Icon :name="open ? 'chevronDown' : 'chevronRight'" :size="11" />
      </button>
      <button class="add" title="New type" aria-label="New type" @click="startNaming()">
        <Icon name="plus" :size="13" />
      </button>
    </div>
    <div v-if="open" class="rows">
      <button v-if="types.listError" class="row" @click="refreshTypes">Couldn’t load Types · Retry</button>
      <div v-if="naming && !naming.id" class="row naming">
        <span class="glyph">✦</span>
        <input v-model="draft" v-select-name class="name-field" placeholder="Name it — Cookbook, Routine…" aria-label="Type name" maxlength="60" :disabled="busy" @keydown="onKey" @blur="finishNaming" />
      </div>
      <button v-else-if="types.loaded && !types.list.length" class="row hint" title="Keep things in a place of their own: a cookbook, a routine, a reading list…" @click="startNaming()">
        <span class="glyph">✦</span>
        <span class="truncate">New type…</span>
      </button>
      <template v-for="t in types.list" :key="t.id">
        <div v-if="naming?.id === t.id" class="row naming">
          <span class="glyph">{{ t.icon }}</span>
          <input v-model="draft" v-select-name class="name-field" aria-label="Type name" maxlength="60" :disabled="busy" @keydown="onKey" @blur="finishNaming" />
        </div>
        <div v-else class="row-wrap">
          <button
            class="row"
            :class="{ on: ui.typeOpen === t.id && !ui.settingsOpen }"
            :title="t.description || t.name"
            :style="{ '--type-accent': t.accent || 'var(--accent)' }"
            @click="openType(t.id)"
            @contextmenu.prevent="menu($event, t)"
          >
            <span class="glyph">{{ t.icon }}</span>
            <span class="truncate name">{{ t.name }}</span>
            <span class="count">{{ t.count }}</span>
          </button>
          <button class="add" :aria-label="`More actions for ${t.name}`" aria-haspopup="menu" @click="menu($event, t)">
            <Icon name="more" :size="14" />
          </button>
        </div>
      </template>
    </div>
  </section>
</template>

<style scoped>
.types {
  flex: none;
}
.head {
  display: flex;
  align-items: center;
  height: 24px;
  /* The heading text lines up with the Pinned and Recents labels (10px in); the fold chevron
     follows the word instead of pushing it right. */
  padding: 0 var(--space-xs) 0 var(--space-sm-md);
}
.fold {
  flex: 1;
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  height: 24px;
  text-align: left;
}
.fold:hover,
.add:hover {
  color: var(--text);
}
.add {
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 6px;
  color: var(--text-faint);
}
.add:hover {
  background: var(--hover);
}
.rows {
  display: flex;
  flex-direction: column;
  gap: 1px;
  max-height: 30vh;
  overflow-y: auto;
}
.row {
  display: flex;
  align-items: center;
  gap: 9px;
  height: 30px;
  flex: none;
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  text-align: left;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.row-wrap { display: flex; align-items: center; }
.row-wrap .row { flex: 1; min-width: 0; }
.row:hover {
  background: var(--hover);
  color: var(--text);
}
.row.on {
  background: color-mix(in srgb, var(--type-accent) 16%, var(--active));
  color: var(--text);
}
.glyph {
  width: 18px;
  flex: none;
  font-size: var(--text-md);
  text-align: center;
}
.name {
  flex: 1;
}
.count {
  color: var(--text-faint);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
}
.hint {
  color: var(--text-faint);
  font-size: var(--text-sm);
}
.naming {
  background: var(--hover);
}
.naming:focus-within {
  box-shadow: inset 0 0 0 1px var(--focus-border);
}
.name-field {
  flex: 1;
  min-width: 0;
  height: 24px;
  padding: 0;
  border: 0;
  outline: none;
  background: transparent;
  color: var(--text);
  font: inherit;
  font-size: var(--text-sm);
}
</style>
