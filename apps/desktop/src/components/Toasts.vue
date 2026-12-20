<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { dismissToast, holdToast, releaseToast, runToastAction, toasts } from "../bridge";
import { ui } from '../ui';
import { confirmation } from '../confirmation';
import Icon from "./Icon.vue";

/** The colour a message reads as: problems red, confirmations green, the rest neutral. */
function tone(message: string) {
  if (/\b(fail|failed|could not|couldn't|cannot|can't|error|denied|unable|not found|invalid)\b/i.test(message)) return "bad";
  if (/\b(copied|saved|done|updated|installed|downloaded|exported|restored|removed|enabled|ready)\b/i.test(message)) return "good";
  return "info";
}

// Keep errors and time-sensitive actions visible even during a burst of confirmations.
const expanded = ref(false);
const held = ref(new Set<number>());
// Keep menu, search and confirmation controls unobstructed without losing Undo.
const obscured = computed(() => !!ui.menu || ui.paletteOpen || ui.shortcutsOpen || !!confirmation.value);
watch([obscured, toasts], ([paused, rows], [wasPaused]) => {
  if (paused) {
    held.value.clear();
    for (const row of rows) holdToast(row.id);
  } else if (wasPaused) {
    for (const row of rows) releaseToast(row.id);
  }
});
const compact = computed(() => toasts.value.filter((t, i, all) =>
  i === all.length - 1 || (!expanded.value && held.value.has(t.id)) || t.action || tone(t.message) !== 'good'));
const hidden = computed(() => toasts.value.length - compact.value.length);
watch(hidden, count => { if (!count) expanded.value = false; });
const visible = computed(() => expanded.value ? toasts.value : compact.value);
watch(visible, (next, previous) => {
  // Removing a hovered row doesn't fire mouseleave.
  for (const row of previous) if (!next.includes(row)) {
    held.value.delete(row.id);
    if (!obscured.value) releaseToast(row.id);
  }
});

function hold(id: number) {
  held.value.add(id);
  holdToast(id);
}
function resume(event: Event, id: number) {
  const row = event.currentTarget as HTMLElement;
  if (event instanceof FocusEvent && event.relatedTarget instanceof Node && row.contains(event.relatedTarget)) return;
  if (row.matches(':hover, :focus-within')) return;
  held.value.delete(id);
  if (!obscured.value) releaseToast(id);
}
</script>

<template>
  <div v-show="!obscured" class="toasts" :class="{ 'avoid-panel': ui.inspectorOpen || ui.settingsOpen, settings: ui.settingsOpen }" aria-live="polite">
    <TransitionGroup name="toast" @before-leave="el => el.setAttribute('inert', '')" @leave-cancelled="el => el.removeAttribute('inert')">
      <div
        v-for="t in visible"
        :key="t.id"
        class="toast"
        :class="tone(t.message)"
        :role="tone(t.message) === 'bad' ? 'alert' : 'status'"
        @mouseenter="hold(t.id)"
        @mouseleave="resume($event, t.id)"
        @focusin="hold(t.id)"
        @focusout="resume($event, t.id)"
      >
        <span class="dot" />
        <span class="message">{{ t.message }}</span>
        <button v-if="hidden && t.id === toasts[toasts.length - 1].id" class="action"
          :aria-expanded="expanded" :aria-label="expanded ? 'Collapse notifications' : `Show ${hidden} earlier notifications`"
          @click="expanded = !expanded">{{ expanded ? 'Less' : `+${hidden}` }}</button>
        <button v-if="t.action" class="action" @click="runToastAction(t.id)">{{ t.action.label }}</button>
        <button class="close" aria-label="Dismiss" title="Dismiss" @click="dismissToast(t.id)">
          <Icon name="cross" :size="12" />
        </button>
      </div>
    </TransitionGroup>
  </div>
</template>

<style scoped>
.toasts {
  position: fixed;
  right: var(--space-lg);
  /* Under the title bar: its title, plan chip and Find button stay in reach while a message shows. */
  top: calc(var(--topbar) + 8px);
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: var(--space-sm);
  pointer-events: none;
  z-index: var(--z-toast);
}
.toasts.avoid-panel { left: var(--space-lg); right: auto; align-items: flex-start; }
/* Settings uses the top left for search and section navigation. */
.toasts.settings { top: auto; bottom: var(--space-lg); }
.toast {
  --tone: var(--info);
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  max-width: min(520px, calc(100vw - 32px));
  padding: var(--space-xs) var(--space-xs-sm) var(--space-xs) var(--space-md);
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop), inset 3px 0 0 var(--tone);
  font-size: var(--text-base);
  pointer-events: auto;
  user-select: text;
  -webkit-user-select: text;
}
.toast.bad {
  --tone: var(--danger);
}
.toast.good {
  --tone: var(--success);
}
.dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--tone);
  flex: none;
}
.message {
  flex: 1;
  min-width: 0;
  max-height: 16vh;
  overflow-y: auto;
  overscroll-behavior: contain;
  overflow-wrap: anywhere;
}
/* Keep the conversation visible during a burst without hiding recovery actions. */
.toasts:has(.toast:nth-child(2)) .message { max-height: 3lh; }
@media (max-height: 600px) {
  .toasts:has(.toast:nth-child(2)) .message { max-height: 2lh; }
}
.action {
  flex: none;
  max-width: 36vw;
  overflow-wrap: anywhere;
  padding: var(--space-xs) var(--space-sm);
  border-radius: var(--radius-sm);
  color: var(--accent);
  font-weight: 600;
}
.action:hover,
.action:focus-visible {
  background: var(--hover);
}
.close {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  flex: none;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.close:hover {
  background: var(--hover);
  color: var(--text);
}
.toast-leave-active { pointer-events: none; }
.toast-enter-active,
.toast-leave-active {
  transition:
    opacity var(--dur-slow) var(--ease),
    transform var(--dur-slow) var(--ease);
}
.toast-move {
  transition: transform var(--dur-slow) var(--ease);
}
.toast-enter-from,
.toast-leave-to {
  opacity: 0;
  transform: translateY(-8px) scale(0.98);
}
</style>
