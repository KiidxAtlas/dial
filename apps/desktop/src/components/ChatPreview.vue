<script setup lang="ts">
/** A chat's status and latest request beside its row, after the pointer rests there. */
import { onBeforeUnmount, ref } from 'vue';
import type { Session } from '../types';
import { chatName } from '../sidebarView';

const shown = ref<{ session: Session; status: string; top: number; left: number } | null>(null);
let timer = 0;

function hide() {
  clearTimeout(timer);
  shown.value = null;
}
function over(event: PointerEvent, session: Session, status: string) {
  hide();
  if (event.pointerType !== 'mouse' || event.buttons) return;
  const row = event.currentTarget as HTMLElement;
  timer = window.setTimeout(() => {
    if (!row.isConnected) return;
    const box = row.getBoundingClientRect();
    shown.value = { session, status, left: box.right + 10, top: Math.max(8, Math.min(box.top, window.innerHeight - 170)) };
  }, 550);
}
onBeforeUnmount(hide);
defineExpose({ over, hide });
</script>

<template>
  <Teleport to="body">
    <!-- Pointer only: the row's own label already gives assistive technology its name and status. -->
    <div v-if="shown" class="chat-preview" aria-hidden="true" :style="{ top: `${shown.top}px`, left: `${shown.left}px` }">
      <strong>{{ shown.session.title && shown.session.title !== 'Untitled session' ? shown.session.title : chatName('', shown.session.empty) }}</strong>
      <span v-if="shown.status" class="status">{{ shown.status }}</span>
      <p v-if="shown.session.lastMessage && shown.session.lastMessage !== shown.session.title">“{{ shown.session.lastMessage }}”</p>
      <small v-if="shown.session.meta">{{ shown.session.meta }}</small>
    </div>
  </Teleport>
</template>

<style scoped>
.chat-preview {
  position: fixed;
  z-index: var(--z-popover);
  display: flex;
  flex-direction: column;
  gap: var(--space-xs);
  width: max-content;
  max-width: min(300px, calc(100vw - 24px));
  padding: var(--space-sm-md);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-lift);
  color: var(--text-muted);
  font-size: var(--text-sm);
  overflow-wrap: anywhere;
  pointer-events: none;
}
.chat-preview strong { color: var(--text); font-weight: 600; }
.chat-preview .status { color: var(--text); }
.chat-preview p { display: -webkit-box; margin: 0; overflow: hidden; -webkit-box-orient: vertical; -webkit-line-clamp: 3; }
.chat-preview small { color: var(--text-faint); font-size: var(--text-xs); }
</style>
