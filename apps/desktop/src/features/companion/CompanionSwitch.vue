<script setup lang="ts">
import { onScopeDispose, ref, watch } from 'vue';
import { collabApi, showToast } from "../../bridge";

const props = defineProps<{ root: string }>();
const enabled = ref<boolean | null>(null);
const pending = ref(false);
let scope = 0;
let unlisten: (() => void) | undefined;
let disposed = false;
onScopeDispose(() => { disposed = true; scope++; unlisten?.(); });
void collabApi.onWidgetClosed(() => { scope++; pending.value = false; enabled.value = false; }).then((stop) => {
  if (disposed) stop();
  else unlisten = stop;
}).catch(() => {});

watch(() => props.root, async (root) => {
  const request = ++scope;
  enabled.value = null;
  pending.value = false;
  try {
    const status = await collabApi.status(root);
    if (request === scope) enabled.value = status;
  } catch (error) {
    if (request === scope) showToast(`Could not load Companion: ${error}`);
  }
}, { immediate: true, flush: 'sync' });

async function toggle() {
  if (enabled.value === null || pending.value) return;
  const request = scope;
  pending.value = true;
  try {
    const status = await collabApi.set(props.root, !enabled.value);
    if (request === scope) enabled.value = status;
  } catch (error) {
    if (request === scope) showToast(`Could not change Companion: ${error}`);
  } finally {
    if (request === scope) pending.value = false;
  }
}
defineExpose({ enabled, toggle });
</script>

<template>
  <button
    v-if="enabled"
    class="collab-switch"
    role="switch"
    :aria-checked="enabled"
    :aria-disabled="pending"
    :title="enabled ? 'Turn off the Companion' : 'Show the Companion · Screen and microphone stay off until requested'"
    @click="toggle"
  >
    <span>Companion</span>
    <span class="track" aria-hidden="true"><span /></span>
  </button>
</template>

<style scoped>
.collab-switch {
  display: inline-flex;
  align-items: center;
  flex: none;
  gap: 7px;
  padding: 5px 8px;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  font-size: var(--text-sm);
}
@container topbar (max-width: 640px) {
  .collab-switch > span:first-child { position: absolute; clip-path: inset(50%); width: 1px; height: 1px; overflow: hidden; }
  .collab-switch { padding-inline: 2px; }
}
.collab-switch:hover,
.collab-switch[aria-checked="true"] { color: var(--text); }
.collab-switch[aria-disabled="true"] { cursor: wait; }
.track {
  position: relative;
  width: 25px;
  height: 14px;
  border-radius: 999px;
  background: color-mix(in srgb, currentColor 22%, transparent);
}
.track > span {
  position: absolute;
  top: 3px;
  left: 3px;
  width: 8px;
  height: 8px;
  background: currentColor;
  border-radius: 50%;
  transition: transform var(--dur-fast) var(--ease);
}
[aria-checked="true"] .track { background: var(--accent); color: var(--on-accent); }
[aria-checked="true"] .track > span { transform: translateX(11px); }
@media (prefers-reduced-motion: reduce) {
  .track > span { transition: none; }
}
</style>
