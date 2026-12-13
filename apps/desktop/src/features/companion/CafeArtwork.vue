<script setup lang="ts">
import { onScopeDispose, ref } from 'vue';
import still from './rainy-day-kissa.png';
import loop from './rainy-day-kissa.mp4';

defineProps<{ animated: boolean }>();
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const allowMotion = ref(!reduced.matches);
const failed = ref(false);
const updateMotion = () => { allowMotion.value = !reduced.matches; };
reduced.addEventListener('change', updateMotion);
onScopeDispose(() => reduced.removeEventListener('change', updateMotion));
</script>

<template>
  <div class="cafe-art" aria-hidden="true">
    <video v-if="animated && allowMotion && !failed" :src="loop" :poster="still" autoplay muted loop playsinline @error="failed = true" />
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
