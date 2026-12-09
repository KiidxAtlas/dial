<script setup lang="ts">
// The plan, checked off as Dial works through it, under the live step of a running turn.
import { computed } from "vue";
import type { Task } from "../types";
import { codeParts } from "../codeParts";
import Icon from "./Icon.vue";

const props = defineProps<{ plan: Task[] }>();
const done = computed(() => props.plan.filter((t) => t.status === "completed").length);
const state = (status: string) =>
  ["abandoned", "cancelled", "blocked"].includes(status) ? "dropped" : status === "completed" || status === "in_progress" ? status : "pending";
</script>

<template>
  <section class="plan-card" aria-label="Plan">
    <header>
      <span class="title">Working through the plan</span>
      <span class="count">{{ done }} of {{ plan.length }}</span>
    </header>
    <ol>
      <li v-for="(task, i) in plan" :key="i" :class="state(task.status)" :aria-current="task.status === 'in_progress' ? 'step' : undefined">
        <span class="mark" aria-hidden="true">
          <span v-if="task.status === 'in_progress'" class="spinner" />
          <Icon v-else-if="task.status === 'completed'" name="check" :size="9" />
        </span>
        <span class="text"><template v-for="(part, j) in codeParts(task.text)" :key="j"><code v-if="part.code">{{ part.text }}</code><template v-else>{{ part.text }}</template></template></span>
      </li>
    </ol>
  </section>
</template>

<style scoped>
.plan-card {
  margin-top: var(--space-md-lg);
  padding: var(--space-sm-md) var(--space-md-lg) var(--space-sm);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
  color: var(--text-muted);
  animation: card-in 320ms var(--ease) both;
}
header { display: flex; align-items: baseline; justify-content: space-between; gap: var(--space-sm); margin-bottom: var(--space-xs-sm); }
.title { color: var(--text); font-weight: 560; }
.count { color: var(--text-faint); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
ol { margin: 0; padding: 0; list-style: none; display: flex; flex-direction: column; gap: 3px; }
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
.in_progress .mark { box-shadow: none; }
.in_progress .text { color: var(--text); }
.spinner { width: 12px; height: 12px; }
.dropped .text { text-decoration: line-through; color: var(--text-faint); }
.text { min-width: 0; overflow-wrap: anywhere; }
code {
  font-family: var(--font-mono);
  font-size: 0.86em;
  padding: 0.1em 0.36em;
  border-radius: 5px;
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
