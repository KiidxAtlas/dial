<script setup lang="ts">
// A dialog over the whole window: the dimmed backdrop, the panel on it, and what every such
// dialog does the same way. Esc or a click on the backdrop asks to close, the panel takes focus
// when it opens (unless its content already did), focus goes back to where it was when it closes
// (unless something else took it), and it is announced as a modal dialog.
// The palette, the shortcuts sheet, slash-command output and the image viewer are built on it.
//
// The slot is the panel's content and is styled by the component that uses it. Listeners and
// attributes given to <Overlay> land on the panel; a `keydown` listener there runs before this
// component's own, so it can take Esc first by calling `preventDefault()`.
import { watch } from "vue";

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    open: boolean;
    /** The dialog's accessible name. */
    label?: string;
    /** The widest the panel gets (a CSS length); it never exceeds the window. */
    width: string;
    /** The tallest the panel gets (a CSS length). */
    maxHeight?: string;
    /** Pinned near the top instead of centred, so content that changes height doesn't move it. */
    top?: boolean;
    /** For pictures: a darker backdrop above the other dialogs, and a panel as small as its content. */
    media?: boolean;
    /** Render under <body> when the component sits inside something that clips or transforms. */
    teleport?: boolean;
  }>(),
  { label: undefined, maxHeight: "80vh" },
);
const emit = defineEmits<{ close: [] }>();

function onKey(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing) return;
  if (event.key === 'Tab' && !event.ctrlKey && !event.metaKey && !event.altKey) {
    const panel = event.currentTarget as HTMLElement;
    const controls = [...panel.querySelectorAll<HTMLElement>('button, input, textarea, select, a[href], [tabindex], [contenteditable=true]')]
      .filter(el => el.tabIndex >= 0 && !el.matches(':disabled') && !el.closest('[inert]') && el.getClientRects().length);
    const index = controls.indexOf(document.activeElement as HTMLElement);
    const next = index < 0 ? (event.shiftKey ? controls.length - 1 : 0) : index + (event.shiftKey ? -1 : 1);
    event.preventDefault();
    const count = controls.length;
    (count ? controls[(next + count) % count] : panel).focus();
    return;
  }
  if (event.key !== 'Escape') return;
  event.preventDefault();
  event.stopPropagation();
  emit("close");
}

/** What had focus when the dialog opened. A dialog reopened while it is still fading out keeps
 *  the first one: by then the focus is on the panel that is about to go. */
let opener: HTMLElement | null = null;
watch(() => props.open, (open) => {
  if (open && !opener && document.activeElement instanceof HTMLElement) opener = document.activeElement;
}, { immediate: true, flush: "sync" });

// Move focus off outgoing controls immediately, even before the next animation frame.
function retire(el: Element) {
  const inside = el.contains(document.activeElement);
  el.setAttribute('inert', '');
  if (inside && opener?.isConnected) opener.focus({ preventScroll: true });
}

// Fall back after the fade when no other action took focus.
function restoreFocus() {
  if (props.open) return; // Reopened during the fade.
  const lost = !document.activeElement || document.activeElement === document.body;
  if (lost && opener?.isConnected) opener.focus({ preventScroll: true });
  opener = null;
}

/** Focus the panel when it opens, so Esc and other keys reach it; content that focused one of its
 *  own fields first (its hooks run before the panel's) keeps the focus. */
const vTakeFocus = {
  mounted(el: HTMLElement) {
    if (!el.contains(document.activeElement)) el.focus({ preventScroll: true });
  },
};
</script>

<template>
  <Teleport to="body" :disabled="!teleport">
    <Transition name="fade" @before-leave="retire" @after-leave="restoreFocus">
      <div v-if="open" class="overlay" :class="{ top, media }" @mousedown.self.prevent="emit('close')">
        <div
          v-bind="$attrs"
          v-take-focus
          class="panel"
          role="dialog"
          aria-modal="true"
          :aria-label="label"
          tabindex="-1"
          :style="{ '--overlay-width': width, '--overlay-max-height': maxHeight }"
          @keydown="onKey"
        >
          <slot />
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.overlay {
  position: fixed;
  inset: 0;
  z-index: var(--z-modal);
  display: grid;
  place-items: center;
  padding: var(--space-xl);
  background: var(--scrim);
  -webkit-backdrop-filter: blur(2px);
  backdrop-filter: blur(2px);
}
.overlay.top {
  align-items: start;
  padding-top: 12vh;
}
.overlay.media {
  z-index: var(--z-viewer);
  grid-template-columns: minmax(0, 1fr);
  grid-template-rows: minmax(0, 1fr);
  padding: 28px;
  background: rgb(0 0 0 / 55%);
  -webkit-backdrop-filter: none;
  backdrop-filter: none;
}
.panel {
  display: flex;
  flex-direction: column;
  width: min(var(--overlay-width), 100%);
  min-height: 0;
  max-height: var(--overlay-max-height);
  overflow: hidden;
  border-radius: var(--radius-lg);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  outline: none;
}
.overlay.media .panel {
  width: auto;
  max-width: min(var(--overlay-width), 100%);
}
.fade-enter-active,
.fade-leave-active {
  transition: opacity var(--dur-base) var(--ease);
}
.fade-enter-active .panel, .fade-leave-active .panel {
  transition: transform var(--dur-base) var(--ease);
}
.fade-leave-active, .fade-leave-active .panel {
  transition-duration: var(--dur-fast);
}
.fade-enter-from .panel, .fade-leave-to .panel {
  transform: translateY(6px) scale(0.985);
}
.top.fade-enter-from .panel, .top.fade-leave-to .panel {
  transform: translateY(-6px) scale(0.985);
}
.fade-enter-from,
.fade-leave-to {
  opacity: 0;
}
</style>
