<script setup lang="ts">
// A linear walkthrough with a progress bar and checklists that remember what was ticked.
import { computed, reactive, ref, watch, watchEffect } from 'vue';
import type { ChatApp } from '../../chatApp';
import Markdown from '../Markdown.vue';

const props = defineProps<{ app: Extract<ChatApp, { kind: 'guide' }>; workspaceRoot: string; cardScope?: string }>();
const emit = defineEmits<{ meta: [string] }>();
const index = ref(0);
const step = computed(() => props.app.steps[index.value]);
const total = computed(() => props.app.steps.length);

// Never restore content-only ticks: identical guides can belong to unrelated tasks.
function hash(text: string) {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(36);
}
const key = props.cardScope && props.workspaceRoot
  ? `dial.guide.v2.${hash(props.workspaceRoot)}.${hash(props.cardScope)}.${hash(JSON.stringify([props.app.title, props.app.steps]))}`
  : null;
function load(): Record<string, boolean> {
  if (!key) return {};
  try {
    const value = JSON.parse(localStorage.getItem(key) ?? '{}');
    return value && typeof value === 'object' && !Array.isArray(value) ? value : {};
  } catch {
    return {};
  }
}
const ticked = reactive<Record<string, boolean>>(load());
watch(ticked, value => {
  if (!key) return;
  try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* Storage full or unavailable: ticks last this session. */ }
});
const items = computed(() => props.app.steps.reduce((n, s) => n + s.checklist.length, 0));
const done = computed(() => props.app.steps.reduce((n, s, i) => n + s.checklist.filter((_, j) => ticked[`${i}.${j}`]).length, 0));
watchEffect(() => emit('meta', `step ${index.value + 1} of ${total.value}${items.value ? ` · ${done.value}/${items.value} done` : ''}`));
</script>

<template>
  <div class="guide">
    <ol class="progress" aria-label="Steps">
      <li v-for="(s, i) in app.steps" :key="i">
        <button type="button" :class="{ on: i === index, past: i < index }" :aria-current="i === index ? 'step' : undefined" :title="s.title" @click="index = i">
          <span class="sr">{{ s.title }}</span>
        </button>
      </li>
    </ol>
    <Transition name="swap" mode="out-in">
      <div :key="index" class="step">
        <h4><span class="num">{{ String(index + 1).padStart(2, '0') }}</span> {{ step.title }}</h4>
        <Markdown class="text" :text="step.text" :workspace-root="workspaceRoot" nested />
        <ul v-if="step.checklist.length" class="checklist">
          <li v-for="(item, j) in step.checklist" :key="j">
            <label :class="{ ticked: ticked[`${index}.${j}`] }">
              <input v-model="ticked[`${index}.${j}`]" type="checkbox" />
              <span class="box" aria-hidden="true">✓</span>
              <span>{{ item }}</span>
            </label>
          </li>
        </ul>
      </div>
    </Transition>
    <!-- The way through the guide is its main control: real buttons, and Next says where it goes. -->
    <nav v-if="total > 1" class="nav" aria-label="Guide steps">
      <button v-if="index > 0" type="button" class="btn btn-secondary" @click="index--"><span aria-hidden="true">←</span> Back</button>
      <button v-if="index < total - 1" type="button" class="btn btn-secondary next" :title="app.steps[index + 1].title" @click="index++">
        <span class="truncate">Next: {{ app.steps[index + 1].title }}</span> <span aria-hidden="true">→</span>
      </button>
    </nav>
  </div>
</template>

<style scoped>
.progress { display: flex; gap: var(--space-xs); margin: var(--space-sm) var(--space-lg) 0; padding: 0; list-style: none; }
/* Prose spacing between list items would step the segments down. */
.progress li, .checklist li { margin: 0; }
.progress li { flex: 1; }
.progress button { position: relative; display: block; width: 100%; height: 24px; padding: 0; background: none; }
/* A track, and a fill that runs along it as the reader reaches each step. */
.progress button::before, .progress button::after { content: ""; position: absolute; inset-inline: 0; top: 10px; height: 4px; border-radius: 2px; }
.progress button::before { background: var(--border-strong); transition: background var(--dur-fast) var(--ease); }
.progress button::after { background: var(--accent); transform: scaleX(0); transform-origin: left; transition: transform var(--dur-slow) var(--ease-in-out), opacity var(--dur-slow) var(--ease); }
.progress button:is(.past, .on)::after { transform: scaleX(1); }
.progress button.past::after { opacity: .5; }
.progress button:hover::before { background: color-mix(in srgb, var(--accent) 45%, var(--border-strong)); }
.sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
.step { padding: var(--space-xs) var(--space-lg) var(--space-md-lg); }
h4 { display: flex; align-items: baseline; gap: var(--space-sm-md); margin: 0 0 var(--space-xs-sm); font-size: 1em; font-weight: 600; }
.num { font: 500 var(--text-xs) / 1 var(--font-mono); color: var(--accent); }
.text { color: var(--text-muted); }
/* Rows hang into the margin by their padding, so the boxes line up with the text above. */
.checklist { display: grid; gap: var(--space-xxs); margin: 10px -8px 0; padding: 0; list-style: none; }
.checklist label { display: flex; align-items: center; gap: var(--space-sm-md); padding: var(--space-xs) var(--space-sm); border-radius: var(--radius-sm); line-height: 1.45; cursor: pointer; }
.checklist label:hover { background: var(--hover); }
.checklist input { position: absolute; opacity: 0; pointer-events: none; }
.box {
  flex: none; display: grid; place-items: center; width: 16px; height: 16px; border-radius: var(--radius-xs);
  font-size: var(--text-xs); color: transparent; box-shadow: inset 0 0 0 1.5px var(--border-strong);
  transition: background var(--dur-base) var(--ease), color var(--dur-base) var(--ease), box-shadow var(--dur-base) var(--ease);
}
.checklist input:focus-visible + .box { outline: 2px solid var(--focus-border); outline-offset: 2px; }
.ticked .box { color: var(--on-accent); background: var(--accent); box-shadow: none; animation: tick var(--dur-slow) var(--ease); }
@keyframes tick { 40% { transform: scale(.82); } }
.ticked span:last-child { color: var(--text-faint); text-decoration: line-through; text-decoration-color: var(--border-strong); }
.nav { display: flex; gap: var(--space-sm); padding: var(--space-sm) var(--space-md); border-top: 1px solid var(--border); }
.nav .btn { flex: none; min-width: 0; height: 28px; }
.nav .btn.next { flex: 0 1 auto; margin-left: auto; }
.nav .btn.next > :last-child { color: var(--accent); }
.swap-enter-active, .swap-leave-active { transition: opacity var(--dur-base) var(--ease), transform var(--dur-base) var(--ease); }
.swap-enter-from { opacity: 0; transform: translateX(6px); }
.swap-leave-to { opacity: 0; }
@media (prefers-reduced-motion: reduce) {
  .swap-enter-active, .swap-leave-active, .box, .progress button::before, .progress button::after { transition: none; }
  .ticked .box { animation: none; }
}
</style>
