<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import Icon from '../../components/Icon.vue';
import type { CompanionChatChange, CompanionChats } from '../../types';
import { openMenu, ui, type MenuItem } from '../../ui';

const props = defineProps<{
  chats: CompanionChats;
  change: (request: CompanionChatChange) => Promise<unknown>;
  compact?: boolean;
  opening?: boolean;
  prepareMenu?: () => Promise<boolean>;
}>();

const trigger = ref<HTMLButtonElement>();
const pending = ref(false);
const preparing = ref(false);
const current = computed(() => props.chats.chats.find(chat => chat.id === props.chats.selected));
const title = computed(() => current.value?.title || 'Companion chat');
const expanded = computed(() => !!trigger.value && ui.menu?.anchor === trigger.value);
const unavailable = computed(() => pending.value || preparing.value || props.opening);

function dismiss() {
  if (expanded.value) ui.menu = null;
}
watch(() => props.chats.selected, dismiss);
onBeforeUnmount(dismiss);

async function change(request: CompanionChatChange) {
  if (unavailable.value || request.expected !== props.chats.selected) return;
  pending.value = true;
  try { await props.change(request); }
  finally { pending.value = false; }
}

async function show(event: MouseEvent) {
  if (unavailable.value) return;
  if (expanded.value) return dismiss();
  const anchor = trigger.value;
  const expected = props.chats.selected;
  if (!anchor) return;
  if (props.prepareMenu) {
    preparing.value = true;
    try {
      if (!await props.prepareMenu()) return;
    } finally { preparing.value = false; }
  }
  if (!anchor.isConnected || expected !== props.chats.selected) return;
  const items: MenuItem[] = props.chats.chats.map(({ id, title }) => ({
    label: title,
    checked: id === expected,
    icon: id === expected ? 'check' : 'chat',
    run: () => { if (id !== expected) void change({ expected, action: 'select', chatId: id }); },
  }));
  const chat = current.value;
  if (chat) items.push({ divider: true }, {
    label: 'Rename current chat…',
    icon: 'pencil',
    prompt: {
      label: 'Companion chat name', placeholder: 'Chat name', initialValue: chat.title, maxLength: 80, confirm: 'Rename',
      submit: (title) => { if (title !== chat.title) void change({ expected, action: 'rename', chatId: chat.id, title }); },
    },
  });
  openMenu(event, items, anchor, 'Companion chats');
}
</script>

<template>
  <div class="companion-chat-controls" :class="{ compact }" role="group" aria-label="Companion chat controls">
    <button
      ref="trigger"
      type="button"
      class="chat-picker"
      :class="{ 'icon-btn': compact }"
      aria-haspopup="menu"
      :aria-expanded="expanded"
      :aria-label="`Switch Companion chats: ${title}`"
      :title="`Switch or rename Companion chat: ${title}`"
      :aria-disabled="unavailable || undefined"
      @click="show"
      @keydown.down.prevent="!expanded && trigger?.click()"
    >
      <Icon name="chat" :size="compact ? 13 : 15" />
      <span v-if="!compact" class="truncate">{{ title }}</span>
      <Icon name="chevronDown" :size="compact ? 9 : 13" />
    </button>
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
