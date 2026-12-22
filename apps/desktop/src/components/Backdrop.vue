<script setup lang="ts">
// The background behind the conversation pane: built-in artwork painted to the pane's size (or
// animated), or the user's image, under a scrim that darkens it while a conversation is on screen.
// A reactive preset (Dial Live) follows the session: what the agent is doing tunes it.
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { background, CAFE, customUrl, motionAllowed, motionChanged, preset, show, windowTheme } from "../backgrounds";
import CafeArtwork from "../features/companion/CafeArtwork.vue";
import { resolvedTheme } from "../appearance";
import { LiveSignal, type SignalSource } from "../liveSignal";

const props = defineProps<{
  /** A conversation is on screen; darken for legibility. */
  dimmed: boolean;
  paused?: boolean;
  /** The session on screen, for backgrounds that react to it. */
  snap?: SignalSource | null;
}>();

const blur = computed(() => props.dimmed ? background.blur : 0);
const canvas = ref<HTMLCanvasElement | null>(null);
let stop = () => {};

const live = new LiveSignal();
// A new object per change is not guaranteed, so follow the fields the signal reads.
const observed = ref(0);
watch(
  () => {
    const s = props.snap;
    const last = s?.entries[s.entries.length - 1];
    return [s?.sessionId, s?.engineId, s?.turnRunning, s?.entries.length, last?.kind, last && "state" in last ? last.state : null,
      last?.kind === "assistant" && !!last.text.trim(), s?.approvals?.length, !!s?.question];
  },
  () => {
    live.observe(props.snap ?? null, performance.now());
    observed.value++;
  },
  { immediate: true },
);
const feed = (now: number, still: boolean) => live.sample(now, windowTheme(), still);
// Still pictures repaint when the station changes; moving ones pick it up on the next frame.
const stillKey = computed(() => (observed.value, preset.value?.reactive && !(background.motion && motionAllowed()) ? live.still : ""));

watch(
  [canvas, preset, () => background.motion, motionChanged, resolvedTheme, stillKey, () => props.paused],
  ([el, p]) => {
    stop();
    stop = el && p ? show(el, p, props.paused, p.reactive ? feed : undefined) : () => {};
  },
  { flush: "post" },
);
onBeforeUnmount(() => stop());
</script>
<template>
  <div class="backdrop" aria-hidden="true" :class="{ reading: dimmed }" :style="{ '--dim': background.dim }">
    <div class="artwork" :class="{ softened: blur > 0 }" :style="{ '--scene-blur': `${blur}px` }">
      <slot>
        <canvas v-if="preset" ref="canvas" />
        <CafeArtwork v-else-if="background.id === CAFE.id" :animated="background.motion && !paused" />
        <img v-else-if="customUrl" :src="customUrl" alt="" />
      </slot>
    </div>
    <div class="scrim" />
    <div class="floor" />
  </div>
</template>

<style scoped>
.backdrop {
  position: absolute;
  inset: 0;
  z-index: -1;
  overflow: hidden;
  pointer-events: none;
  animation: fade 500ms var(--ease) both;
}
.artwork {
  position: absolute;
  inset: 0;
}
/* Composite the actual painting rather than filtering a tiled, pane-sized wrapper.
   Keep the blur's transparent fringe outside the clipped conversation bounds. */
.softened > :deep(*) {
  filter: blur(var(--scene-blur));
  transform: translateZ(0);
}
.artwork.softened {
  inset: calc(-3 * var(--scene-blur));
}
canvas,
img {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  object-fit: cover;
}
/* Keep the edges of built-in scenes vivid while quieting the area behind the prompt. */
canvas {
  opacity: 0.78;
}
.backdrop:not(.reading) canvas {
  mask-image: radial-gradient(ellipse at center, rgb(0 0 0 / 44%) 14%, black 78%);
}
.scrim {
  position: absolute;
  inset: 0;
  background: var(--bg);
  opacity: 0;
  transition: opacity var(--dur-slow) var(--ease);
}
.reading .scrim {
  opacity: var(--dim);
}
@media (prefers-contrast: more), (prefers-reduced-transparency: reduce) {
  .reading .scrim {
    opacity: 1;
  }
}
@media (prefers-reduced-motion: reduce) {
  .backdrop { animation: none; }
  .scrim { transition: none; }
}
/* Keeps the composer and its caption readable over bright artwork. */
.floor {
  position: absolute;
  inset: auto 0 0;
  height: 180px;
  background: linear-gradient(to top, rgb(0 0 0 / 35%), transparent);
}
:root[data-theme="light"] :is(.conversing, .paper-art) .floor {
  background: linear-gradient(to top, rgb(250 249 245 / 45%), transparent);
}
@keyframes fade {
  from {
    opacity: 0;
  }
}
</style>
