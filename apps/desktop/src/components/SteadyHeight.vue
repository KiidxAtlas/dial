<script setup lang="ts">
// Keeps what is below still while live content comes and goes. It grows at once; when it gets shorter
// it keeps its height: a line or two for as long as it is on, more until things are calm.
import { onBeforeUnmount, ref, watch } from 'vue';
import { MOVE, openMs, still } from '../disclosure';

const props = defineProps<{ on: boolean }>();
const CALM_MS = 1800;
/** A progress line or a shorter note: closing this would only open again at the next call. */
const SMALL = 48;
/** A drop this large would leave a hole, so it closes right away. */
const HOLE = 96;
const outer = ref<HTMLElement | null>(null);
const inner = ref<HTMLElement | null>(null);
let held = 0;
let timer = 0;

function hold(height: number, ease = false) {
  clearTimeout(timer);
  timer = 0;
  held = height;
  const el = outer.value;
  if (!el) return;
  el.style.transition = ease && !still(el) ? `min-height ${openMs(HOLE)}ms ${MOVE}` : 'none';
  el.style.minHeight = height || ease ? `${height}px` : '';
}
function measure() {
  const height = inner.value?.offsetHeight ?? 0;
  if (height >= held) return hold(height);
  clearTimeout(timer);
  const release = () => hold(inner.value?.offsetHeight ?? 0, true);
  if (held - height > HOLE) release();
  else if (held - height > SMALL) timer = window.setTimeout(release, CALM_MS);
}
watch([inner, () => props.on], ([el, on], _, onCleanup) => {
  if (!el || !on) return hold(0, held > 0);
  const observer = new ResizeObserver(measure);
  observer.observe(el);
  onCleanup(() => observer.disconnect());
}, { flush: 'post' });
onBeforeUnmount(() => clearTimeout(timer));
</script>

<template><div ref="outer"><div ref="inner" class="inner"><slot /></div></div></template>

<style scoped>
.inner { display: flow-root; }
</style>
