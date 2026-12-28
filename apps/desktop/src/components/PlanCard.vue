<script setup lang="ts">
// The plan, checked off as Dial works through it, under the live step of a running turn.
import { computed, ref } from "vue";
import type { Task } from "../types";
import { codeParts } from "../codeParts";
import Icon from "./Icon.vue";

const props = defineProps<{ plan: Task[] }>();
const done = computed(() => props.plan.filter((t) => t.status === "completed").length);
const state = (status: string) =>
  ["abandoned", "cancelled", "skipped"].includes(status) ? "dropped" :
    ["completed", "in_progress", "blocked"].includes(status) ? status : "pending";
const expanded = ref(false);
const current = computed(() => props.plan.find(t => t.status === 'in_progress') ?? props.plan.find(t => state(t.status) === 'pending'));
</script>

<template>
  <details class="plan-card" @toggle="expanded = ($event.target as HTMLDetailsElement).open">
    <!-- Draw the list before the disclosure is measured; `toggle` arrives a task later. -->
    <summary @click="expanded = true">
      <Icon name="chevronDown" :size="12" />
      <span class="title">{{ done === plan.length ? 'Plan complete' : 'Plan' }}</span>
      <span class="count">{{ done }} of {{ plan.length }}</span>
      <span v-if="current && !expanded" class="truncate" :title="current.text"><template v-for="(part, i) in codeParts(current.text)" :key="i"><code v-if="part.code">{{ part.text }}</code><template v-else>{{ part.text }}</template></template></span>
    </summary>
    <ol v-if="expanded" role="list">
      <li v-for="(task, i) in plan" :key="i" :class="state(task.status)" :aria-current="task.status === 'in_progress' ? 'step' : undefined">
        <span class="mark" aria-hidden="true">
          <Icon v-if="task.status === 'completed'" name="check" :size="9" />
        </span>
        <span :class="['dropped', 'blocked'].includes(state(task.status)) ? 'reason' : 'sr-only'">{{ task.status.replaceAll('_', ' ') }}: </span>
        <span class="text"><template v-for="(part, j) in codeParts(task.text)" :key="j"><code v-if="part.code">{{ part.text }}</code><template v-else>{{ part.text }}</template></template></span>
      </li>
    </ol>
  </details>
</template>

<style scoped>
.plan-card {
  margin-top: var(--space-md-lg);
  padding: 0 var(--space-xxs);
  font-size: var(--text-sm);
  color: var(--text-muted);
  animation: card-in 320ms var(--ease) both;
}
summary { display: flex; align-items: center; gap: var(--space-sm); padding: var(--space-xs-sm) 0; cursor: pointer; }
summary::-webkit-details-marker { display: none; }
summary :deep(svg), .title, .count { flex: none; }
details:is(:not([open]), [data-closing]) summary :deep(svg) { transform: rotate(-90deg); }
.title { color: var(--text); font-weight: 560; }
.count { color: var(--text-faint); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
ol { margin: 0; padding: 0; list-style: none; display: flex; flex-direction: column; gap: 3px; }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
/* Marks line up with the first line of a step that wraps, as in the side panel's Plan tab. */
li { display: flex; align-items: flex-start; gap: var(--space-sm); padding: var(--space-xxs) 0; line-height: 18px; transition: color var(--dur-slow) var(--ease); }
.mark {
  position: relative;
  flex: none;
  display: grid;
  place-items: center;
  width: 12px;
  height: 12px;
  margin-top: 3px;
  border-radius: 50%;
  box-shadow: inset 0 0 0 1.5px var(--border-strong);
  transition: background var(--dur-slow) var(--ease), box-shadow var(--dur-slow) var(--ease);
}
/* A finished step turns the theme's success green, with a check so it reads without colour. */
.completed .mark { background: var(--success); color: var(--bg); box-shadow: none; animation: tick 300ms var(--ease) both; }
.completed .mark :deep(svg) { stroke-width: 3.2; }
.completed .text { color: var(--text-faint); }
/* The current step can stay selected while work pauses for a question. */
.in_progress .mark { box-shadow: inset 0 0 0 4px var(--accent); }
.in_progress .text { color: var(--text); }
.reason { flex: none; font-weight: 560; }
.blocked .reason { color: var(--text); }
.dropped .text { text-decoration: line-through; color: var(--text-faint); }
.text { min-width: 0; overflow-wrap: anywhere; }
code {
  font-family: var(--font-mono);
  font-size: 0.86em;
  padding: 0.1em 0.36em;
  border-radius: var(--radius-xs);
  background: var(--active);
  color: var(--code-inline);
}
@keyframes tick { 0% { transform: scale(.4); } 60% { transform: scale(1.15); } }
@keyframes card-in { from { opacity: 0; transform: translateY(6px); filter: blur(2px); } }
@media (prefers-reduced-motion: reduce) {
  .plan-card, .completed .mark { animation: none; }
  li, .mark { transition: none; }
}
</style>
