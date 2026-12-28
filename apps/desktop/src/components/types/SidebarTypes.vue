<script setup lang="ts">
import { useSidebarNaming, vSelectName } from "../useSidebarNaming";
import { ask } from "../../confirmation";
import { showToast } from "../../bridge";
import { openMenu, ui } from "../../ui";
import { createType, deleteType, openType, refreshTypes, typeApi, types, type Summary } from "../../savedTypes";
import Icon from "../Icon.vue";

/** The sidebar's Types: each one opens as its own small app in place of the transcript. */

const { naming, draft, busy, startNaming, finishNaming, onKey } = useSidebarNaming(async (id, name) => {
  if (id) {
    await typeApi.update(id, { name });
    await refreshTypes();
  } else {
    await createType(name);
  }
});

async function remove(t: Summary) {
  const sure = await ask(`“${t.name}” and everything saved in it will be deleted. This cannot be undone.`, {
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
      <span class="rail-head">Types</span>
      <button class="add" title="New type" aria-label="New type" @click="startNaming()">
        <Icon name="plus" :size="13" />
      </button>
    </div>
    <div class="rows">
      <button v-if="types.listError" class="row" @click="refreshTypes">Couldn’t load Types · Retry</button>
      <div v-if="naming && !naming.id" class="row naming">
        <span class="glyph">✦</span>
        <input v-model="draft" v-select-name class="name-field" placeholder="Name it — Cookbook, Routine…" aria-label="Type name" maxlength="60" :disabled="busy" @keydown="onKey" @blur="finishNaming" />
      </div>
      <button v-else-if="types.loaded && !types.list.length" class="row hint" title="Keep things in a place of their own: a cookbook, a routine, a reading list…" @click="startNaming()">
        <span class="glyph">✦</span>
        <span class="truncate">New type…</span>
      </button>
      <p v-if="!naming && types.loaded && !types.listError && !types.list.length" class="about">Small apps for things you keep. For example, a Cookbook that saves recipes from your chats.</p>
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

<style scoped src="../sidebarTray.css"></style>
<style scoped>
.types {
  flex: none;
}
.head .add { margin-left: auto; }
.rows { max-height: 30vh; }
.row {
  gap: 9px;
  height: 30px;
  flex: none;
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
}
.row-wrap .row { flex: 1; min-width: 0; }
.row:hover { background: var(--hover); }
.row.on {
  background: color-mix(in srgb, var(--type-accent) 16%, var(--active));
  color: var(--text);
}
.glyph { color: var(--type-accent, var(--accent)); }
.count { font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
.hint { font-size: var(--text-sm); }
.name-field { padding: 0; font-size: var(--text-sm); }
</style>
