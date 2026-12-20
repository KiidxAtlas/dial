<script setup lang="ts">
// A diagram whose nodes open explanations. The diagram stays an inert image; clickable areas are
// laid over it from the node boxes in the rendered SVG.
import { computed, onBeforeUnmount, ref, shallowRef, watch, watchEffect } from 'vue';
import { motionReduced, useOnScreen } from '../../autoplay';
import type { ChatApp } from '../../chatApp';
import { nodeBoxes, renderDiagram, type NodeBox } from '../../diagram';
import { revealIn, trackOverflow } from '../../scrollFade';
import { addToPrompt } from '../../workspace';
import Markdown from '../Markdown.vue';

const props = defineProps<{ app: Extract<ChatApp, { kind: 'explore' }>; workspaceRoot: string }>();
const emit = defineEmits<{ meta: [string] }>();
const stage = ref<HTMLElement | null>(null);
const scroller = ref<HTMLElement | null>(null);
const boxes = shallowRef<NodeBox[]>([]);
const failed = ref(false);
const rendered = ref(false);
const selected = ref<string | null>(null);
const node = computed(() => (selected.value ? props.app.nodes[selected.value] : undefined));
const label = computed(() => boxes.value.find(b => b.id === selected.value)?.label ?? selected.value);
/** Nodes with an explanation, in diagram order, for prev/next. */
const explorable = computed(() => boxes.value.filter(b => Object.hasOwn(props.app.nodes, b.id)));
const sequence = computed(() => props.app.playback?.every(id => explorable.value.some(box => box.id === id))
  ? props.app.playback : undefined);
const playIndex = ref(-1);
const playing = ref(false);
const position = computed(() => sequence.value ? playIndex.value : explorable.value.findIndex(b => b.id === selected.value));
const lastStep = computed(() => Boolean(sequence.value && playIndex.value === sequence.value.length - 1));
watchEffect(() => {
  const count = sequence.value?.length ?? explorable.value.length;
  emit('meta', !count ? '' : position.value < 0 ? `${count} ${sequence.value ? 'steps' : 'nodes'}` : `${position.value + 1} of ${count}`);
});

function go(index: number) {
  playIndex.value = index;
  selected.value = sequence.value![index];
}

function select(id: string) {
  touched = true;
  playing.value = false;
  if (selected.value === id) {
    selected.value = null;
    playIndex.value = -1;
  } else {
    selected.value = id;
    playIndex.value = sequence.value?.indexOf(id) ?? -1;
  }
}

function togglePlay() {
  touched = true;
  if (playing.value) { playing.value = false; return; }
  if (!sequence.value) return;
  if (playIndex.value < 0 || lastStep.value) go(0);
  playing.value = true;
}

const root = ref<HTMLElement | null>(null);
const onScreen = useOnScreen(root, '0px');
watch([playing, playIndex, onScreen], ([running, index, visible], _, cleanup) => {
  if (!running || !visible || !sequence.value) return;
  if (lastStep.value) { playing.value = false; return; }
  const timer = setTimeout(() => go(index + 1), 2400);
  cleanup(() => clearTimeout(timer));
});

// A walkthrough plays once by itself when it comes on screen, pauses while scrolled away, and
// leaves everything to the reader from their first click. Reduced motion keeps it still.
let touched = false;
let autoPlaying = false;
watch([onScreen, rendered, sequence, motionReduced], ([on, ready, steps, reduced]) => {
  if (touched || !ready || !steps) return;
  if (!on || reduced) {
    if (playing.value) playing.value = false;
    return;
  }
  if (playing.value) return;
  if (playIndex.value < 0) { go(0); autoPlaying = true; }
  if (autoPlaying && !lastStep.value) playing.value = true;
});

let alive = true;
let stopTracking = () => {};
onBeforeUnmount(() => { alive = false; stopTracking(); });
renderDiagram(props.app.diagram).then(diagram => {
  if (!alive || !stage.value) return;
  stage.value.prepend(...diagram.images);
  boxes.value = nodeBoxes(diagram.svg);
  rendered.value = true;
  stopTracking = trackOverflow(scroller.value!);
}, () => { failed.value = true; });

// A tall or wide diagram scrolls inside the card; keep the chosen part in view there.
watch(selected, () => {
  const target = stage.value?.querySelector<HTMLElement>('.hotspot.on');
  if (target && scroller.value) revealIn(scroller.value, target);
}, { flush: 'post' });

function step(by: number) {
  touched = true;
  if (sequence.value) {
    playing.value = false;
    go(Math.min(sequence.value.length - 1, Math.max(0, playIndex.value + by)));
    return;
  }
  const list = explorable.value;
  if (!list.length) return;
  selected.value = list[((position.value < 0 ? (by > 0 ? -1 : 0) : position.value) + by + list.length) % list.length].id;
}
</script>

<template>
  <div ref="root" class="explore" :class="{ walkthrough: sequence }">
    <div v-if="failed" class="fallback">
      <p class="hint" role="status">Diagram preview unavailable. Choose a part to read its explanation.</p>
      <div class="parts">
        <button v-for="(part, id) in app.nodes" :key="id" type="button" :aria-pressed="selected === id"
          @click="select(id)">{{ part.title ?? id }}</button>
      </div>
    </div>
    <div v-else class="canvas">
      <div ref="scroller" class="scroller scroll-x">
        <div ref="stage" class="stage">
          <template v-for="box in boxes" :key="box.id">
            <button
              v-if="Object.hasOwn(app.nodes, box.id)"
              type="button"
              class="hotspot"
              :class="{ on: box.id === selected }"
              :style="{ left: `${box.left}%`, top: `${box.top}%`, width: `${box.width}%`, height: `${box.height}%` }"
              :aria-label="`Explore ${box.label}`"
              :aria-pressed="box.id === selected"
              @click="select(box.id)"
            />
          </template>
        </div>
      </div>
    </div>
    <div v-if="!failed || node || app.intro" class="detail" aria-live="polite">
      <Transition name="swap" mode="out-in">
        <div v-if="node" :key="selected!" class="entry">
          <h4><span class="dot" aria-hidden="true">◉</span> {{ node.title ?? label }}</h4>
          <Markdown class="text" :text="node.text" :workspace-root="workspaceRoot" nested />
          <button v-if="node.ask" type="button" class="ask" @click="addToPrompt(node.ask)">Ask Dial about this <span aria-hidden="true">↗</span></button>
        </div>
        <div v-else key="intro" class="entry intro">
          <Markdown v-if="app.intro" class="text" :text="app.intro" :workspace-root="workspaceRoot" nested />
          <p v-if="sequence" class="hint">Play the walkthrough or choose a node to explore.</p>
          <p v-else-if="explorable.length" class="hint">Click a highlighted node to explore.</p>
          <p v-else-if="rendered" class="hint">No node in this diagram has an explanation.</p>
        </div>
      </Transition>
    </div>
    <nav v-if="sequence || explorable.length > 1" class="nav" :aria-label="sequence ? 'Walkthrough controls' : 'Diagram parts'">
      <button type="button" class="btn btn-secondary" :disabled="!!sequence && playIndex <= 0" @click="step(-1)"><span aria-hidden="true">←</span> Previous</button>
      <button v-if="sequence" type="button" class="btn btn-secondary play" @click="togglePlay">
        {{ playing ? 'Pause' : lastStep ? 'Replay' : playIndex < 0 ? 'Play walkthrough' : 'Resume' }}
      </button>
      <button type="button" class="btn btn-secondary next" :disabled="lastStep" @click="step(1)">Next <span aria-hidden="true">→</span></button>
    </nav>
  </div>
</template>

<style scoped>
.canvas {
  margin-top: var(--space-sm);
  border-block: 1px solid var(--border);
}
/* Readable size first: a big diagram scrolls inside the card (both ways, edges fading) instead of
 * shrinking, and stays short enough that the explanation below remains in view. */
.scroller {
  max-height: min(62vh, 560px);
  overflow-y: auto;
  overscroll-behavior-y: contain;
  padding: var(--space-md-lg) var(--space-md);
  background: radial-gradient(circle, var(--border-strong) 1px, transparent 1.4px) center / 18px 18px;
}
/* Shrink-wraps the diagram, so the hotspots' percentages match it as it scales or scrolls. */
.stage { position: relative; width: fit-content; margin: 0 auto; }
.stage :deep(img) { display: block; max-width: 100%; height: auto; padding: 0; border: 0; border-radius: 0; background: none; }
.stage :deep(img.diagram-light) { display: none; }
:root[data-theme="light"] .stage :deep(img.diagram-light) { display: block; }
:root[data-theme="light"] .stage :deep(img.diagram-dark) { display: none; }
:root[data-theme="light"] .has-backdrop:not(.conversing, .paper-art) .stage :deep(img.diagram-light) { display: none; }
:root[data-theme="light"] .has-backdrop:not(.conversing, .paper-art) .stage :deep(img.diagram-dark) { display: block; }
.hotspot {
  position: absolute;
  border-radius: var(--radius-md);
  background: transparent;
  box-shadow: 0 0 0 1.5px color-mix(in srgb, var(--accent) 45%, transparent);
  cursor: pointer;
  animation: beckon 2.4s var(--ease) 0.8s 2;
  transition: box-shadow var(--dur-base) var(--ease), background var(--dur-base) var(--ease);
}
.hotspot:hover { background: color-mix(in srgb, var(--accent) 10%, transparent); box-shadow: 0 0 0 2px var(--accent); }
.hotspot.on { background: color-mix(in srgb, var(--accent) 16%, transparent); box-shadow: 0 0 0 2px var(--accent), 0 0 0 6px color-mix(in srgb, var(--accent) 18%, transparent); animation: none; }
.hotspot:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
@keyframes beckon { 50% { box-shadow: 0 0 0 4px color-mix(in srgb, var(--accent) 30%, transparent); } }
.detail { min-height: 64px; padding: var(--space-md) var(--space-lg) var(--space-md-lg); }
h4 { display: flex; align-items: center; gap: var(--space-sm); margin: 0 0 var(--space-xs-sm); font-size: 1em; font-weight: 600; }
.dot { font-size: var(--text-xs); color: var(--accent); }
.text { color: var(--text-muted); }
.hint { margin: 0; font-size: var(--text-sm); line-height: 1.4; color: var(--text-faint); }
.intro .text + .hint { margin-top: var(--space-sm); }
.fallback { padding: var(--space-sm) var(--space-lg) var(--space-md); }
.parts { display: flex; flex-wrap: wrap; gap: var(--space-sm); margin-top: var(--space-sm); }
.parts button { padding: var(--space-xs) var(--space-sm); border: 1px solid var(--border); border-radius: var(--radius-sm); overflow-wrap: anywhere; }
.parts button:is(:hover, [aria-pressed="true"]) { background: var(--hover); color: var(--accent); }
.ask { margin-top: var(--space-sm-md); padding: var(--space-xs) var(--space-sm-md); border-radius: 999px; font-size: var(--text-sm); color: var(--text-muted); box-shadow: inset 0 0 0 1px var(--border-strong); }
.ask span { color: var(--accent); }
.ask:hover { color: var(--text); background: color-mix(in srgb, var(--accent) 9%, transparent); box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 55%, transparent); }
.nav { display: flex; flex-wrap: wrap; gap: var(--space-sm); padding: var(--space-sm) var(--space-md); border-top: 1px solid var(--border); }
.nav .play { margin-inline: auto; }
.walkthrough .hotspot { animation: none; }
.nav .btn { height: 28px; }
.nav .btn.next { margin-left: auto; }
.nav .btn.next > :last-child { color: var(--accent); }
.swap-enter-active, .swap-leave-active { transition: opacity var(--dur-base) var(--ease), transform var(--dur-base) var(--ease); }
.swap-enter-from { opacity: 0; transform: translateY(4px); }
.swap-leave-to { opacity: 0; }
@media (prefers-reduced-motion: reduce) {
  .hotspot { animation: none; transition: none; }
  .swap-enter-active, .swap-leave-active { transition: none; }
}
</style>
