<script setup lang="ts">
import { computed, ref } from 'vue';
import { type CompanionBoardAction } from '../../bridge';
import { draftFor } from '../../drafts';
import { focusComposer } from '../../ui';
import type { CollabFinding, CollabMind, OpenSnapshot } from '../../types';
import CompanionResearchResults from './CompanionResearchResults.vue';
import { stateText, stateTone } from './boardPresentation';

const props = defineProps<{
  snap: OpenSnapshot;
  mind: CollabMind;
  busy: boolean;
  manage: (action: CompanionBoardAction) => Promise<boolean>;
  research: (topic: string) => Promise<boolean>;
  autonomy: () => Promise<boolean>;
}>();
const topic = ref('');
const draft = computed(() => draftFor(props.snap));
// Running first, then the queue in its own order.
const tasks = computed(() => [...props.mind.tasks].sort((a, b) => Number(b.state === 'running') - Number(a.state === 'running')));
async function start() {
  const submitted = topic.value;
  if (await props.research(submitted) && topic.value === submitted) topic.value = '';
}
function addToDraft(finding: CollabFinding) {
  const target = draft.value;
  if (target.loading || target.sending) return;
  const report = `${finding.failed ? 'Research failure' : 'Research result'}: ${finding.goal}\n${finding.result}`;
  target.text += (target.text ? '\n\n' : '') + report;
  focusComposer();
}
</script>

<template>
  <div>
    <div class="companion-panel-head">
      <h2>Background research</h2>
      <span class="companion-chip" :data-tone="mind.held ? 'attention' : 'neutral'">{{ mind.held ? 'Paused' : 'On' }}</span>
      <button type="button" class="btn btn-quiet companion-push" :disabled="busy"
        :aria-label="mind.held ? 'Resume background research' : 'Pause background research'" @click="autonomy()">{{ mind.held ? 'Resume' : 'Pause' }}</button>
    </div>
    <p class="companion-hint">Research is read-only. Reports are saved under Finished for this project. Add to draft copies a report without sending it. Pause holds the queue and Companion’s automatic updates; use Stop research for a running task.</p>
    <form class="companion-toolbar" @submit.prevent="start">
      <input v-model="topic" type="text" placeholder="Topic, or leave empty for a project review" aria-label="Research topic" />
      <button class="btn btn-primary" :disabled="busy">Start research</button>
    </form>
    <section class="companion-section" aria-labelledby="companion-research-active">
      <div class="companion-section-head"><h3 id="companion-research-active">Running &amp; queued</h3><span class="companion-tally">{{ tasks.length }}</span></div>
      <p v-if="!tasks.length" class="companion-empty">Nothing running. Start a topic above, or Companion queues leads it finds.</p>
      <ul v-else class="companion-list">
        <li v-for="task in tasks" :key="task.id" class="companion-row">
          <div class="companion-row-head">
            <span :id="`companion-task-${task.id}`" class="companion-title" :title="task.goal">{{ task.goal }}</span>
            <span class="companion-meta"><span class="companion-chip" :data-tone="stateTone(task.state)">{{ task.state === 'queued' && mind.held ? 'Paused' : stateText(task.state) }}</span></span>
          </div>
          <div class="companion-actions">
            <button type="button" class="btn btn-quiet" :aria-describedby="`companion-task-${task.id}`" :disabled="busy" @click="manage({ kind: task.state === 'running' ? 'stopResearch' : 'removeQueuedTask', id: task.id })">{{ task.state === 'running' ? 'Stop research' : 'Remove from queue' }}</button>
          </div>
        </li>
      </ul>
    </section>
    <section class="companion-section" aria-labelledby="companion-research-finished">
      <div class="companion-section-head"><h3 id="companion-research-finished">Finished</h3><span class="companion-tally">{{ mind.findings.length }}</span></div>
      <p v-if="!mind.findings.length" class="companion-empty">Completed reports and failures will appear here.</p>
      <CompanionResearchResults v-else panel :findings="mind.findings" :busy="busy" :add-to-draft="draft.loading || draft.sending ? undefined : addToDraft" :remove="id => manage({ kind: 'removeReport', id })" />
    </section>
  </div>
</template>
