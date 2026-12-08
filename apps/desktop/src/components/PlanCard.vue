<script setup lang="ts">
// The plan, checked off as Dial works through it, under the live step of a running turn.
import { computed } from "vue";
import type { Task } from "../types";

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
        <span class="mark" aria-hidden="true"><span v-if="task.status === 'in_progress'" class="spinner" /></span>
        <span class="text">{{ task.text }}</span>
      </li>
    </ol>
  </section>
</template>

<style scoped>
.plan-card {
  margin-top: 14px;
  padding: 10px 14px 8px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
  color: var(--text-muted);
  animation: card-in 320ms var(--ease) both;
}
header { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; margin-bottom: 6px; }
.title { color: var(--text); font-weight: 560; }
.count { color: var(--text-faint); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
ol { margin: 0; padding: 0; list-style: none; display: flex; flex-direction: column; gap: 3px; }
li { display: flex; align-items: center; gap: 8px; min-height: 22px; transition: color 240ms var(--ease); }
.mark {
  position: relative;
  flex: none;
  display: grid;
  place-items: center;
  width: 12px;
  height: 12px;
  border-radius: 50%;
  box-shadow: inset 0 0 0 1.5px var(--border-strong);
  transition: background 240ms var(--ease), box-shadow 240ms var(--ease);
}
.completed .mark { background: var(--text); box-shadow: none; animation: tick 300ms var(--ease) both; }
.completed .text { color: var(--text-faint); }
.in_progress .mark { box-shadow: none; }
.in_progress .text { color: var(--text); }
.spinner { width: 12px; height: 12px; }
.dropped .text { text-decoration: line-through; color: var(--text-faint); }
.text { min-width: 0; overflow-wrap: anywhere; }
@keyframes tick { 0% { transform: scale(.4); } 60% { transform: scale(1.15); } }
@keyframes card-in { from { opacity: 0; transform: translateY(6px); filter: blur(2px); } }
@media (prefers-reduced-motion: reduce) {
  .plan-card, .completed .mark { animation: none; }
  li, .mark { transition: none; }
}
</style>
