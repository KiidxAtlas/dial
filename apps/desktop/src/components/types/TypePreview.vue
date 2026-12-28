<script setup lang="ts">
import { shallowRef } from "vue";
import { typeApi, type Full } from "../../savedTypes";
import { preview, type Preview } from "../../typeHost";
import AppFrame from "./AppFrame.vue";

// No session, navigation or focus changes. Only pixel capture needs to composite
// this isolated frame on top of the window; DOM inspection stays offscreen.
const props = defineProps<{ request: Preview; platform: string }>();
const full = shallowRef<Full | null>(null);
void typeApi.get(props.request.id).then((data) => {
  if (data.def.id !== props.request.id) throw new Error("Type preview returned the wrong app");
  if (!data.hasApp) throw new Error("This Type has no app yet");
  full.value = data;
}).catch((error) => {
  if (preview.value?.key === props.request.key) preview.value.error = String(error);
});
</script>

<template>
  <div v-if="full" class="type-preview" :class="{ narrow: request.narrow, offscreen: !request.capture }"
       :data-type-capture="request.capture ? request.id : undefined" data-type-preview aria-hidden="true">
    <AppFrame :preview-key="request.key" :full="full" :platform="platform" />
  </div>
</template>

<style scoped>
.type-preview {
  position: fixed;
  inset: 0;
  margin: auto;
  z-index: var(--z-fullscreen);
  display: flex;
  flex-direction: column;
  width: min(1080px, 100vw);
  height: min(760px, 100vh);
  overflow: hidden;
  /* Never composite a transparent app over the user's conversation. */
  background-color: Canvas;
  background-image: linear-gradient(var(--surface), var(--surface));
}
.narrow { width: min(360px, 100vw); }
.offscreen { inset: 0 auto auto -2000px; pointer-events: none; }
</style>
