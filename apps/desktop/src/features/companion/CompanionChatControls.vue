<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import Icon from '../../components/Icon.vue';
import { ask } from '../../confirmation';
import type { CompanionChatChange, CompanionChats } from '../../types';
import { openMenu, ui, type MenuItem } from '../../ui';

const props = defineProps<{
  chats: CompanionChats;
  change: (request: CompanionChatChange) => Promise<unknown>;
  compact?: boolean;
  discardDraft?: boolean;
  opening?: boolean;
  startFresh?: () => void;
  prepareMenu?: () => Promise<boolean>;
}>();

const trigger = ref<HTMLButtonElement>();
const menuAnchor = ref<HTMLElement>();
const pending = ref(false);
const preparing = ref(false);
const current = computed(() => props.chats.chats.find(chat => chat.id === props.chats.selected));
const title = computed(() => current.value?.title || 'Companion chat');
const expanded = computed(() => !!menuAnchor.value && ui.menu?.anchor === menuAnchor.value);
const unavailable = computed(() => pending.value || preparing.value || props.opening);
let deletePrompt: AbortController | undefined;

function dismiss() {
  if (expanded.value) ui.menu = null;
  deletePrompt?.abort();
}
watch(() => props.chats.selected, dismiss);
onBeforeUnmount(dismiss);

async function change(request: CompanionChatChange) {
  if (unavailable.value || request.expected !== props.chats.selected) return;
  pending.value = true;
  try { await props.change(request); }
  finally { pending.value = false; }
}

function renameItem(expected: string, chat: CompanionChats['chats'][number], label = 'Rename…'): MenuItem {
  return {
    label,
    icon: 'pencil',
    prompt: {
      label: 'Companion chat name', placeholder: 'Chat name', initialValue: chat.title, maxLength: 80, confirm: 'Rename',
      submit: title => { if (title !== chat.title) void change({ expected, action: 'rename', chatId: chat.id, title }); },
    },
  };
}

async function confirmDelete(expected: string, chat: CompanionChats['chats'][number]) {
  if (deletePrompt || unavailable.value || expected !== props.chats.selected) return;
  const prompt = deletePrompt = new AbortController();
  try {
    const draft = props.discardDraft && chat.id === expected ? ' The unsent widget draft will also be lost.' : '';
    const confirmed = await ask(`Delete “${chat.title}” and its chat history and memory?${draft} This can’t be undone.`, {
      title: 'Delete Companion chat?', kind: 'warning', okLabel: 'Delete',
    }, prompt.signal);
    if (confirmed) await change({ expected, action: 'delete', chatId: chat.id, title: chat.title });
  } finally { deletePrompt = undefined; }
}

function chatActions(expected: string, chat: CompanionChats['chats'][number]): MenuItem[] {
  return [renameItem(expected, chat), {
    label: 'Delete…', icon: 'trash', danger: true,
    run: () => void confirmDelete(expected, chat),
  }];
}

async function show(event: MouseEvent, switchOnly = false) {
  if (unavailable.value) return;
  if (event.type === 'click' && expanded.value) return dismiss();
  const anchor = event.currentTarget as HTMLElement | null;
  const expected = props.chats.selected;
  if (!anchor) return;
  if (props.prepareMenu) {
    preparing.value = true;
    try {
      if (!await props.prepareMenu()) return;
    } finally { preparing.value = false; }
  }
  if (!anchor.isConnected || expected !== props.chats.selected) return;
  menuAnchor.value = anchor;
  if (event.type === 'contextmenu' && current.value) {
    const items = chatActions(expected, current.value);
    if (props.startFresh) items.push({ divider: true }, { label: 'Start fresh…', icon: 'refresh', run: props.startFresh });
    openMenu(event, items, anchor, current.value.title);
    return;
  }
  const items: MenuItem[] = props.chats.chats.map(chat => ({
    label: chat.title,
    checked: chat.id === expected,
    icon: chat.id === expected ? 'check' : 'chat',
    run: () => { if (chat.id !== expected) void change({ expected, action: 'select', chatId: chat.id }); },
    context: switchOnly ? undefined : { label: chat.title, submenu: chatActions(expected, chat) },
  }));
  if (!switchOnly && current.value) {
    items.push({ divider: true }, renameItem(expected, current.value, 'Rename current chat…'),
      { label: 'Manage current chat…', icon: 'more', submenu: chatActions(expected, current.value) });
  }
  openMenu(event, items, anchor, 'Companion chats');
}
</script>

<template>
  <div class="companion-chat-controls" :class="{ compact }" role="group" aria-label="Companion chat controls">
    <slot name="trigger" :title="title" :manage="show" :expanded="expanded" :unavailable="unavailable"
      :switch-chats="(event: MouseEvent) => show(event, true)">
    <button
      ref="trigger"
      type="button"
      class="chat-picker"
      :class="{ 'icon-btn': compact }"
      aria-haspopup="menu"
      :aria-expanded="expanded"
      :aria-label="`Switch Companion chats: ${title}`"
      :title="`Switch Companion chats · right-click to manage ${title}`"
      :aria-disabled="unavailable || undefined"
      @click="show"
      @contextmenu.prevent.stop="show"
      @keydown.down.prevent="!expanded && trigger?.click()"
    >
      <Icon name="chat" :size="compact ? 13 : 15" />
      <span v-if="!compact" class="truncate">{{ title }}</span>
      <Icon name="chevronDown" :size="compact ? 9 : 13" />
    </button>
    </slot>
    <button
      type="button"
      class="icon-btn new-chat"
      aria-label="New Companion chat"
      title="New Companion chat"
      :aria-disabled="unavailable || undefined"
      @click="change({ expected: chats.selected, action: 'create' })"
    ><Icon name="plus" :size="compact ? 14 : 16" /></button>
  </div>
</template>

<style scoped>
.companion-chat-controls { display: flex; align-items: center; min-width: 0; gap: var(--space-xxs); }
.chat-picker {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: var(--space-xs-sm);
  min-width: 0;
  height: 30px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  font: var(--text-sm) / 1.3 var(--font-label);
}
.chat-picker svg, .new-chat { flex: none; }
.chat-picker:hover, .chat-picker[aria-expanded="true"] { background: var(--hover); color: var(--text); }
.companion-chat-controls button[aria-disabled="true"] { opacity: 0.5; }
.compact .icon-btn { width: 24px; height: 24px; }
.compact .chat-picker { width: 34px; padding: 0; gap: var(--space-xxs); }
</style>
