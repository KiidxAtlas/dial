<script setup lang="ts">
// Opens and closes its one child by height, so whatever sits below glides instead of jumping.
// Closing part-way through opening (or the reverse) continues from the height on screen.
import { onBeforeUnmount } from 'vue';
import { clip, closeMs, EASE, openMs, shape, SHUT, still } from '../disclosure';

/** How long `revealing` stays on, for children that stagger in after the height starts moving. */
const STAGGER_MS = 460;
let opening: Animation | null = null;
let closing: { motion: Animation; height: number } | null = null;
let settle = 0;

function enter(node: Element, done: () => void) {
  const el = node as HTMLElement;
  // The element being closed may already be gone; its animation still knows how far it had got.
  const progress = closing?.motion.effect?.getComputedTiming().progress;
  const from = closing && progress != null ? closing.height * (1 - progress) : 0;
  closing?.motion.cancel();
  closing = null;
  clip(el, false);
  if (still(el)) return done();
  const full = shape(el);
  const height = el.offsetHeight;
  clip(el, true);
  el.classList.add('revealing');
  clearTimeout(settle);
  settle = window.setTimeout(() => el.classList.remove('revealing'), STAGGER_MS);
  const start = from ? { ...full, height: `${from}px`, opacity: Math.min(1, from / height) } : SHUT;
  const motion = opening = el.animate([start, full], { duration: openMs(height), easing: EASE });
  motion.onfinish = () => { opening = null; clip(el, false); done(); };
}
function leave(node: Element, done: () => void) {
  const el = node as HTMLElement;
  const from = shape(el);
  opening?.cancel();
  opening = null;
  el.classList.remove('revealing');
  if (still(el)) { clip(el, false); return done(); }
  clip(el, true);
  const height = parseFloat(from.height);
  // Held at zero until Vue has removed or hidden the element, so it cannot flash back.
  const motion = el.animate([from, SHUT], { duration: closeMs(height), easing: EASE, fill: 'forwards' });
  closing = { motion, height };
  motion.onfinish = () => { closing = null; done(); clip(el, false); motion.cancel(); };
}
onBeforeUnmount(() => clearTimeout(settle));
</script>

<template>
  <Transition :css="false" @enter="enter" @leave="leave"><slot /></Transition>
</template>
