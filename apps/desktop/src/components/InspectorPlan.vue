<script setup lang="ts">
import { computed } from "vue";
import type { OpenSnapshot } from "../types";
import Icon from "./Icon.vue";
import LoadingRows from './LoadingRows.vue';
import { statusText } from '../activityWatch';
import { codeParts } from "../codeParts";

const props = defineProps<{ snap: OpenSnapshot }>();
const done = computed(() => props.snap.plan.filter((t) => t.status === "completed").length);
const progress = computed(() => (props.snap.plan.length ? (done.value / props.snap.plan.length) * 100 : 0));

function taskClass(status: string) {
  if (["abandoned", "cancelled", "canceled", "skipped"].includes(status)) return "dropped";
  return status;
}
</script>

<template>
  <div class="body">
    <LoadingRows v-if="snap.historyLoading && !snap.plan.length" label="Loading plan" />
    <div v-else-if="!snap.plan.length" class="empty">
      <strong>No plan yet</strong>
      <span>Dial shares its task list here as it works.</span>
    </div>
    <template v-else>
      <!-- The tab already says "Plan": the head carries only the progress. -->
      <div class="head progress-head">
        <div class="bar"><span :style="{ width: `${progress}%` }" /></div>
        <span class="faint">{{ done }} of {{ snap.plan.length }} done</span>
      </div>
      <ul class="tasks">
        <li v-for="(task, i) in snap.plan" :key="i" :class="taskClass(task.status)">
          <span class="mark">
            <Icon v-if="task.status === 'completed'" name="check" :size="11" />
            <span v-else-if="task.status === 'in_progress'" class="spinner" />
            <Icon v-else-if="taskClass(task.status) === 'dropped'" name="cross" :size="14" />
          </span>
          <span class="text"><strong v-if="task.status === 'blocked' || taskClass(task.status) === 'dropped'">{{ statusText(task.status) }} · </strong><template v-for="(part, j) in codeParts(task.text)" :key="j"><code v-if="part.code">{{ part.text }}</code><template v-else>{{ part.text }}</template></template></span>
        </li>
      </ul>
    </template>
  </div>
</template>

<style scoped src="./inspectorBody.css"></style>
<style scoped>
.progress-head { gap: var(--space-md); margin-bottom: var(--space-md); }
.progress-head .faint { flex: none; }
.bar {
  flex: 1;
  height: 4px;
  border-radius: 2px;
  background: var(--raised);
  overflow: hidden;
}
/* Green means done here and in the plan card of the conversation. */
.bar span {
  display: block;
  height: 100%;
  border-radius: 2px;
  background: var(--success);
  transition: width var(--dur-slow) var(--ease);
}
.tasks {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
}
.tasks li {
  display: flex;
  gap: var(--space-sm-md);
  font-size: var(--text-ui);
  line-height: 1.45;
  overflow-wrap: anywhere;
  color: var(--text-muted);
}
.mark {
  display: grid;
  place-items: center;
  width: 18px;
  height: 18px;
  margin-top: 1px;
  border-radius: 50%;
  flex: none;
  border: 1.4px solid var(--border-strong);
}
.completed .mark, .in_progress .mark, .dropped .mark { border: none; }
.completed .mark { background: var(--success); color: var(--bg); }
.in_progress .mark { color: var(--accent); }
.in_progress .text { color: var(--text); }
.dropped .mark { color: var(--text-faint); }
.blocked .mark { border-color: var(--warning); }
.blocked strong { color: var(--warning); }
.tasks .text { min-width: 0; }
.tasks code {
  font-family: var(--font-mono);
  font-size: 0.86em;
  padding: 0.1em 0.36em;
  border-radius: var(--radius-xs);
  background: var(--active);
  color: var(--code-inline);
}
</style>
