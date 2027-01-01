<script setup lang="ts">
// One line of status text whose old words lift away as the new ones arrive. The live element always
// holds only the current text, so screen readers and search never see both.
import { onBeforeUnmount, ref, watch } from 'vue';
import { BASE_MS, EASE, SLOW_MS, still } from '../disclosure';

const props = defineProps<{ text: string }>();
const box = ref<HTMLElement | null>(null);
const words = ref<HTMLElement | null>(null);
let ghost: HTMLElement | null = null;
let entrance: Animation | undefined;
function clear() { ghost?.remove(); ghost = null; }

watch(() => props.text, (_, old) => {
  const el = words.value, parent = box.value;
  // A burst of quick steps lets the current entrance finish instead of flickering.
  if (!el || !parent || !old || still(el) || document.hidden || entrance?.playState === 'running') return;
  clear();
  const last = ghost = document.createElement('span');
  last.className = 'ghost';
  last.textContent = old;
  last.setAttribute('aria-hidden', 'true');
  parent.append(last);
  last.animate([{ opacity: 1, transform: 'none' }, { opacity: 0, transform: 'translateY(-7px)' }],
    { duration: BASE_MS, easing: 'ease-in', fill: 'forwards' }).onfinish = () => { if (ghost === last) clear(); };
  entrance = el.animate([{ opacity: 0, transform: 'translateY(7px)' }, { opacity: 1, transform: 'none' }],
    { duration: SLOW_MS, delay: 60, easing: EASE, fill: 'backwards' });
}, { flush: 'post' });
onBeforeUnmount(() => { entrance?.cancel(); clear(); });
</script>

<template>
  <span ref="box" class="swap"><span ref="words" class="words" role="status" :title="text">{{ text }}</span></span>
</template>

<style scoped>
.swap { position: relative; display: block; min-width: 0; }
.words, .swap :deep(.ghost) { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.swap :deep(.ghost) { position: absolute; inset: 0; pointer-events: none; }
</style>
