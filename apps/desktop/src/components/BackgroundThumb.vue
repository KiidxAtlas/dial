<script setup lang="ts">
// A preset's thumbnail: the same painter as the backdrop, at tile size. A moving one is held
// still until the pointer is over it, so a page of them does not animate all at once.
import { onBeforeUnmount, ref, watch } from "vue";
import { background, motionChanged, show, type Preset } from "../backgrounds";

const props = defineProps<{ preset: Preset }>();
const canvas = ref<HTMLCanvasElement | null>(null);
const hovered = ref(false);
let stop = () => {};

watch(
  [canvas, () => props.preset, hovered, () => background.motion, motionChanged],
  ([el, p, over]) => {
    stop();
    stop = el ? show(el, p, !over) : () => {};
  },
  { flush: "post" },
);
onBeforeUnmount(() => stop());
</script>

<template>
  <canvas ref="canvas" @pointerenter="hovered = true" @pointerleave="hovered = false" />
</template>
