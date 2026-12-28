<script setup lang="ts">
import { computed, ref } from "vue";
import { sidebarWidth, sidebarWidthLimit, setSidebarWidth } from "../workspace";
import { SIDEBAR_MIN } from "../layoutRoom";

const width = computed(sidebarWidth);
const widthLimit = computed(sidebarWidthLimit);
const resizeDrag = ref<{ id: number; x: number; width: number } | null>(null);

function startResize(event: PointerEvent) {
  if (event.button !== 0 || resizeDrag.value) return;
  const handle = event.currentTarget as HTMLElement;
  handle.focus();
  handle.setPointerCapture(event.pointerId);
  resizeDrag.value = { id: event.pointerId, x: event.clientX, width: width.value };
}

function moveResize(event: PointerEvent) {
  const drag = resizeDrag.value;
  if (drag?.id === event.pointerId) setSidebarWidth(drag.width + event.clientX - drag.x);
}

function endResize(event: PointerEvent) {
  if (resizeDrag.value?.id === event.pointerId) resizeDrag.value = null;
}

function resizeByKey(event: KeyboardEvent) {
  const step = event.shiftKey ? 64 : 16;
  if (event.key === "ArrowLeft") setSidebarWidth(width.value - step);
  else if (event.key === "ArrowRight") setSidebarWidth(width.value + step);
  else if (event.key === "Home") setSidebarWidth(SIDEBAR_MIN);
  else if (event.key === "End") setSidebarWidth(widthLimit.value);
  else return;
  event.preventDefault();
}
</script>

<template>
  <div class="sidebar-resize" :class="{ active: resizeDrag }"
    role="separator" tabindex="0" aria-orientation="vertical" aria-label="Resize sidebar"
    :aria-valuemin="SIDEBAR_MIN" :aria-valuemax="widthLimit" :aria-valuenow="width"
    title="Drag or use the arrow keys to resize"
    @pointerdown.stop.prevent="startResize" @pointermove.stop="moveResize"
    @pointerup.stop="endResize" @pointercancel.stop="endResize" @lostpointercapture.stop="endResize"
    @keydown="resizeByKey"
  />
</template>

<style scoped>
.sidebar-resize {
  position: absolute;
  inset: 0 0 0 auto;
  width: 8px;
  z-index: 2;
  cursor: col-resize;
  touch-action: none;
}
.sidebar-resize::after {
  content: "";
  position: absolute;
  inset: 0 0 0 auto;
  width: 2px;
  background: transparent;
  transition: background-color var(--dur-fast) var(--ease);
}
.sidebar-resize:hover::after { background: var(--border-strong); }
.sidebar-resize.active::after { background: var(--accent); }
.sidebar-resize:focus-visible { outline-offset: -2px; }
:global(.shell:has(.sidebar-resize.active) > .inspector) { transition: none; }
</style>
