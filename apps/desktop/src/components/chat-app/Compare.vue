<script setup lang="ts">
// Options side by side as tabs, each with Markdown (prose, code, tables).
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import type { ChatApp } from '../../chatApp';
import Markdown from '../Markdown.vue';

const props = defineProps<{ app: Extract<ChatApp, { kind: 'compare' }>; workspaceRoot: string }>();
const active = ref(0);
// Each fenced card mounts in its own Vue root, so useId() repeats across cards.
const uid = crypto.randomUUID();

// One highlight slides between tabs, so the change reads as a move from one option to the other.
const list = ref<HTMLElement | null>(null);
const thumb = ref<{ left: string; width: string } | null>(null);
const forward = ref(true);
function place() {
  const tab = list.value?.querySelectorAll<HTMLElement>('[role="tab"]')[active.value];
  if (tab) thumb.value = { left: `${tab.offsetLeft}px`, width: `${tab.offsetWidth}px` };
}
watch(active, (now, before) => { forward.value = now > before; place(); });
let sizes: ResizeObserver | null = null;
onMounted(() => {
  place();
  if (list.value && typeof ResizeObserver === 'function') (sizes = new ResizeObserver(place)).observe(list.value);
});
onBeforeUnmount(() => sizes?.disconnect());

// Arrow keys move between tabs, as in a native tab list.
function onKey(event: KeyboardEvent) {
  const n = props.app.tabs.length;
  const next = ({ ArrowRight: active.value + 1, ArrowLeft: active.value - 1, Home: 0, End: n - 1 } as Record<string, number>)[event.key];
  if (next === undefined) return;
  event.preventDefault();
  active.value = (next + n) % n;
  const list = event.currentTarget as HTMLElement;
  void nextTick(() => list.querySelectorAll<HTMLElement>('[role="tab"]')[active.value]?.focus());
}
</script>

<template>
  <div class="compare">
    <div ref="list" class="tabs" role="tablist" @keydown="onKey">
      <span v-if="thumb" class="thumb" :style="thumb" aria-hidden="true" />
      <button
        v-for="(tab, i) in app.tabs"
        :id="`tab-${uid}-${i}`"
        :key="i"
        type="button"
        role="tab"
        :aria-selected="i === active"
        :aria-controls="`panel-${uid}`"
        :tabindex="i === active ? 0 : -1"
        :class="{ on: i === active }"
        @click="active = i"
      >{{ tab.label }}</button>
    </div>
    <Transition :name="forward ? 'swap' : 'swap-back'" mode="out-in">
      <div :id="`panel-${uid}`" :key="active" class="panel" role="tabpanel" :aria-labelledby="`tab-${uid}-${active}`">
        <Markdown :text="app.tabs[active].text" :workspace-root="workspaceRoot" nested />
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.tabs {
  position: relative;
  display: flex;
  gap: var(--space-xxs);
  margin: var(--space-sm) var(--space-lg) 0;
  padding: 3px;
  overflow-x: auto;
  border-radius: var(--radius-md);
  background: var(--hover);
  box-shadow: inset 0 0 0 1px var(--border);
}
/* Drawn once the tabs are measured; the labels sit above it. */
.thumb {
  position: absolute;
  inset-block: 3px;
  border-radius: var(--radius-sm);
  background: var(--surface);
  box-shadow: 0 0 0 1px var(--border-strong), inset 0 -2px 0 var(--accent);
  transition: left var(--dur-slow) var(--ease), width var(--dur-slow) var(--ease);
}
.tabs button {
  position: relative;
  flex: 1 0 auto;
  padding: var(--space-xs-sm) var(--space-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-base);
  font-weight: 500;
  line-height: 1.3;
  color: var(--text-muted);
  white-space: nowrap;
  transition: background var(--dur-base) var(--ease), color var(--dur-base) var(--ease);
}
.tabs button:hover { color: var(--text); }
.tabs button.on {
  color: var(--text-strong);
}
.panel { padding: var(--space-md) var(--space-lg) var(--space-md-lg); }
.swap-enter-active, .swap-leave-active, .swap-back-enter-active, .swap-back-leave-active { transition: opacity var(--dur-fast) var(--ease), transform var(--dur-base) var(--ease); }
.swap-enter-from, .swap-back-leave-to { opacity: 0; transform: translateX(8px); }
.swap-leave-to, .swap-back-enter-from { opacity: 0; transform: translateX(-8px); }
@media (prefers-reduced-motion: reduce) { .tabs button, .thumb, .swap-enter-active, .swap-leave-active, .swap-back-enter-active, .swap-back-leave-active { transition: none; } }
</style>
