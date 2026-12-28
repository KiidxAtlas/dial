<script setup lang="ts">
// The keyboard shortcuts sheet (⌘/).
import { computed, ref, watch } from "vue";
import { ui } from "../ui";
import { SHORTCUTS } from "../commands";
import { shortcutLabel } from "../keysGuard";
import Icon from "./Icon.vue";
import Overlay from "./Overlay.vue";

const mac = navigator.platform.toLowerCase().includes("mac");

/** Typing filters the list by what a shortcut does, its fine print or its keys. */
const query = ref("");
watch(() => ui.shortcutsOpen, () => (query.value = ""));
const groups = computed(() => {
  const words = query.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  return SHORTCUTS.map((g) => ({
    group: g.group,
    keys: g.keys.filter(([keys, what, detail]) => {
      const text = `${what} ${detail ?? ""} ${keys} ${shortcutLabel(keys, mac)}`.toLowerCase();
      return words.every((w) => text.includes(w));
    }),
  })).filter((g) => g.keys.length);
});

/** The first Esc clears a filter; the next is left to the overlay, which closes the sheet. */
function onKey(event: KeyboardEvent) {
  if (event.isComposing || event.key !== "Escape" || !query.value) return;
  event.preventDefault();
  event.stopPropagation();
  query.value = "";
}

/** Focus the filter when the sheet opens, so typing filters at once. */
const vFocus = { mounted: (el: HTMLElement) => el.focus() };
</script>

<template>
  <Overlay :open="ui.shortcutsOpen" label="Keyboard shortcuts" width="720px" top @close="ui.shortcutsOpen = false" @keydown="onKey">
    <div class="sheet">
      <header>
        <h2>Keyboard shortcuts</h2>
        <input
          v-model="query"
          v-focus
          class="filter"
          type="search"
          placeholder="Filter"
          aria-label="Filter shortcuts"
          spellcheck="false"
        />
        <button class="close" title="Close (Esc)" aria-label="Close" @click="ui.shortcutsOpen = false">
          <Icon name="cross" :size="13" />
        </button>
      </header>
      <div class="columns">
        <section v-for="group in groups" :key="group.group">
          <h3>{{ group.group }}</h3>
          <div v-for="[keys, what, detail] in group.keys" :key="what" class="row" :title="detail">
            <span>{{ what }}<span v-if="detail" class="more" aria-hidden="true"> ⓘ</span><span v-if="detail" class="sr">. {{ detail }}</span></span>
            <kbd>{{ shortcutLabel(keys, mac) }}</kbd>
          </div>
        </section>
      </div>
      <p v-if="!groups.length" class="none">No shortcut matches “{{ query.trim() }}”.</p>
    </div>
  </Overlay>
</template>

<style scoped>
/* The overlay pins the sheet near the top, so filtering shrinks it without moving it. */
.sheet {
  min-height: 0;
  overflow-y: auto;
  padding: 18px 22px 22px;
}
header {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  margin-bottom: var(--space-sm);
}
h2 {
  flex: 1;
  margin: 0;
  font-size: var(--text-input);
  font-weight: 600;
}
.filter {
  width: 180px;
  height: 28px;
  padding: 0 var(--space-sm-md);
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  outline: none;
  background: var(--bg);
  color: var(--text);
  font: inherit;
  font-size: var(--text-base);
}
.filter:focus { border-color: var(--border-strong); }
.more { color: var(--text-faint); font-size: var(--text-xs); }
.sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
.none { margin: 18px 0 4px; color: var(--text-faint); font-size: var(--text-base); }
.close {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
}
.close:hover {
  background: var(--hover);
  color: var(--text);
}
.columns {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(230px, 1fr));
  gap: 8px 28px;
}
h3 {
  margin: var(--space-md-lg) 0 var(--space-xs-sm);
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--text-faint);
}
.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-md);
  min-height: 30px;
  padding: 5px 0;
  line-height: 1.5;
  font-size: var(--text-base);
  color: var(--text-muted);
}
kbd {
  flex: none;
  color: var(--text);
  white-space: pre;
}
</style>
