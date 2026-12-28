<script setup lang="ts">
import { onScopeDispose, ref, watch } from 'vue';
import { useDocumentVisible } from '../../documentVisible';
import still from './rainy-day-kissa.png';
import loop from './rainy-day-kissa.mp4';

const props = defineProps<{ animated: boolean; paused?: boolean }>();
const video = ref<HTMLVideoElement | null>(null);
watch([video, () => props.paused], ([el, paused]) => {
  if (paused) el?.pause();
  // A refused resume leaves the current frame up, which is what a pause shows anyway.
  else if (el?.paused) void el.play().catch(() => {});
}, { flush: 'post' });
const visible = useDocumentVisible();
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const allowMotion = ref(!reduced.matches);
const failed = ref(false);
const updateMotion = () => { allowMotion.value = !reduced.matches; };
reduced.addEventListener('change', updateMotion);
onScopeDispose(() => reduced.removeEventListener('change', updateMotion));
</script>

<template>
  <div class="cafe-art" aria-hidden="true">
    <video ref="video" v-if="visible && animated && allowMotion && !failed" :src="loop" :poster="still" autoplay muted loop playsinline @error="failed = true" />
    <img v-else :src="still" alt="" />
  </div>
</template>

<style scoped>
.cafe-art {
  position: absolute;
  inset: 0;
  pointer-events: none;
}
img, video {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
  object-position: 35% center;
}
</style>
