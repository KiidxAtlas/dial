<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { activityFilter, historyFilter, type visibleHistory } from "../sessionActions";
import { ui } from "../ui";
import Icon from "./Icon.vue";

defineProps<{
  mod: string;
  live: boolean;
  query: string;
  page: Pick<ReturnType<typeof visibleHistory>, "active" | "waiting">;
  activityHelps: boolean;
  unfile: 'available' | 'over' | null;
}>();
const emit = defineEmits<{ findMessages: []; newChatFolder: [event: MouseEvent]; newChat: [] }>();

// ⇧⌘F focuses search. Esc clears the query, then leaves.
const searchInput = ref<HTMLInputElement | null>(null);
// The search field folds into the Chats heading until it is wanted, or still holds a query.
const searchOpen = ref(false);
const viewingActivity = computed(() => activityFilter(historyFilter.value));
const showSearch = computed(() => searchOpen.value || !!ui.sessionFilter || (!!historyFilter.value && !viewingActivity.value));
function toggleActivity(filter: 'Active' | 'Needs you') {
  historyFilter.value = historyFilter.value === filter ? '' : filter;
}
function toggleSearch() {
  if (showSearch.value && !ui.sessionFilter) { searchOpen.value = false; historyFilter.value = ''; }
  else { searchOpen.value = true; void nextTick(() => searchInput.value?.focus()); }
}
function closeIdleSearch(event: FocusEvent) {
  if (event.relatedTarget instanceof Element && event.relatedTarget.closest('.history-tools, .item.search')) return;
  if (!ui.sessionFilter) searchIdle.value = true; // Left with text in it, the field stays.
}
/** Folding the search field moves the list, so it waits until a press has been delivered to what it
 * landed on, and until a menu that press opened has closed. */
const searchIdle = ref(false);
const pressing = ref(false);
watch(() => searchIdle.value && !pressing.value && !ui.menu, fold => {
  if (!fold) return;
  searchIdle.value = false;
  if (!ui.sessionFilter) searchOpen.value = false;
});
watch(pressing, (down, _, cleanup) => {
  if (!down) return;
  // The click follows the release within the same task.
  const release = () => setTimeout(() => { pressing.value = false; });
  const controller = new AbortController();
  const options = { capture: true, signal: controller.signal };
  window.addEventListener('pointerup', release, options);
  window.addEventListener('pointercancel', release, options);
  cleanup(() => controller.abort());
}, { flush: 'sync' });
defineExpose({ startPress: () => { pressing.value = true; } });

watch(() => ui.focusSearch, async request => {
  if (!request) return;
  searchOpen.value = true;
  await nextTick();
  if (!searchInput.value || ui.focusSearch !== request) return;
  ui.focusSearch = 0;
  searchInput.value.focus();
  searchInput.value.select();
}, { immediate: true });
function onSearchKey(event: KeyboardEvent) {
  if (event.key !== "Escape" || event.isComposing) return;
  event.preventDefault();
  event.stopPropagation();
  if (ui.sessionFilter) ui.sessionFilter = '';
  else if (historyFilter.value) historyFilter.value = '';
  else (event.target as HTMLInputElement).blur();
}
</script>

<template>
  <!-- Chats heads its list like Identities and Types: its actions sit on the heading. -->
  <div class="chats-head" data-unfile-drop>
    <span class="rail-head">Chats</span>
    <div class="chats-head-actions">
      <button class="head-act" :class="{ on: showSearch }" :title="`Search chats (⇧${mod}F)`" aria-label="Search chats" :aria-expanded="showSearch"
        @mousedown.prevent @click="toggleSearch">
        <Icon name="search" :size="14" />
      </button>
      <button class="head-act" title="New chat folder" aria-label="New chat folder" @click="emit('newChatFolder', $event)">
        <Icon name="folder" :size="14" />
      </button>
      <button type="button" class="head-act" :disabled="!live" :title="`New chat (${mod}N)`" aria-label="New chat" @click="emit('newChat')">
        <Icon name="plus" :size="16" />
      </button>
    </div>
    <span v-if="unfile" class="unfile-drop"
      :class="{ 'over': unfile === 'over' }">Drop to remove from folder</span>
  </div>
  <div v-if="!showSearch && (viewingActivity || activityHelps)" class="chat-activity" role="group" aria-label="Chat activity">
    <button class="head-act" :aria-pressed="historyFilter === 'Active'" :title="historyFilter === 'Active' ? 'Show all chats' : 'Show only active chats'" @click="toggleActivity('Active')">
      Active · {{ page.active }}<Icon v-if="historyFilter === 'Active'" name="cross" :size="11" />
    </button>
    <button v-if="page.waiting || historyFilter === 'Needs you'" class="head-act" :aria-pressed="historyFilter === 'Needs you'" :title="historyFilter === 'Needs you' ? 'Show all chats' : 'Show only chats that need you'" @click="toggleActivity('Needs you')">
      <i class="activity waiting" aria-hidden="true" />Needs you · {{ page.waiting }}<Icon v-if="historyFilter === 'Needs you'" name="cross" :size="11" />
    </button>
  </div>
  <form v-if="showSearch" class="item search" @submit.prevent="emit('findMessages')">
    <Icon name="search" :size="16" />
    <input ref="searchInput" v-model="ui.sessionFilter" placeholder="Search chats and messages" aria-label="Search chats" spellcheck="false" @keydown="onSearchKey" @focus="searchIdle = false" @blur="closeIdleSearch" />
    <button v-if="ui.sessionFilter" type="button" class="icon-btn" aria-label="Clear search"
      @click="ui.sessionFilter = ''; searchInput?.focus()"><Icon name="cross" :size="12" /></button>
  </form>
  <div v-if="showSearch" class="history-tools" @focusin="searchIdle = false" @focusout="closeIdleSearch">
    <select v-model="historyFilter" aria-label="Filter chat titles">
      <option value="">{{ query ? 'All titles' : 'All chats' }}</option>
      <option v-for="name in ['Pinned', 'Inbox', 'Active', 'Needs you', 'Today', 'Yesterday', 'This week', 'Older']" :key="name">{{ name }}</option>
    </select>
    <button v-if="query" class="btn btn-secondary" @click="ui.filePaletteQuery = query; ui.filePalette = true; ui.paletteOpen = true">Find files</button>
  </div>
</template>

<style scoped>
.item.search {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  height: 34px;
  padding: 0 5px 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-ui);
  color: var(--text-muted);
  text-align: left;
  transition: color var(--dur-fast) var(--ease);
  flex: none;
  margin: 0 0 var(--space-sm);
  background: var(--hover);
  box-shadow: inset 0 0 0 1px var(--border);
  cursor: text;
}
.item.search:hover, .search:focus-within { color: var(--text); }
.search:focus-within { box-shadow: inset 0 0 0 1px var(--focus-border); }
.search input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: none;
  color: var(--text);
  font: inherit;
}
.search input::placeholder { color: var(--text-muted); }
.search:focus-within input::placeholder { color: var(--text-faint); }
.history-tools { display: flex; gap: 6px; margin-bottom: var(--space-sm); }
.history-tools select { flex: 1; }
.chats-head {
  position: relative;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  flex: none;
  min-height: 24px;
  row-gap: var(--space-xs);
  container: chats-head / inline-size;
  border-top: 1px solid var(--border-strong);
  padding: var(--space-sm) var(--space-xs) 0 var(--space-sm-md);
  margin: var(--space-sm) 0 var(--space-xs-sm);
}
.collab-row ~ .chats-head { margin-top: var(--space-md); }
.sidebar-content .chats-head .rail-head { color: var(--text); font-weight: 650; }
.chats-head:has(.unfile-drop) > :is(.rail-head, .chats-head-actions) { visibility: hidden; }
.unfile-drop {
  position: absolute;
  inset: 0;
  z-index: 1;
  display: grid;
  place-items: center;
  border: 1px dashed var(--border-strong);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--text-muted);
  font-size: var(--text-xs);
  pointer-events: none;
}
.unfile-drop.over { border-color: var(--accent); background: var(--hover); color: var(--text); }
.chats-head-actions { display: flex; align-items: center; flex: none; gap: var(--space-xs); margin-inline-start: auto; }
/* Secondary actions share the sizing of the other sidebar heading buttons. */
.head-act {
  display: grid;
  place-items: center;
  width: 24px;
  height: 28px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.head-act:hover:not(:disabled), .head-act.on { background: var(--hover); color: var(--text); }
.head-act:disabled { opacity: var(--disabled); }
.chat-activity { display: flex; flex-wrap: wrap; gap: var(--space-xs); margin: 0 var(--space-xs) var(--space-xs-sm); }
.chat-activity .head-act {
  display: inline-flex;
  gap: var(--space-xs);
  width: auto;
  padding: 0 var(--space-sm);
  border-radius: 999px;
  background: var(--surface);
  box-shadow: inset 0 0 0 1px var(--border);
  font-size: var(--text-xs);
  color: var(--text-muted);
}
.chat-activity .head-act[aria-pressed="true"] { background: var(--text); color: var(--bg); box-shadow: none; font-weight: 550; }
</style>
