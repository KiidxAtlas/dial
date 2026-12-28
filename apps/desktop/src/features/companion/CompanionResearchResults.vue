<script setup lang="ts">
import { computed, ref } from 'vue';
import type { CollabFinding } from "../../types";
import { boardTime, isoTime, shortTime } from './boardPresentation';

const props = defineProps<{
  findings: CollabFinding[];
  panel?: boolean;
  busy?: boolean;
  addToDraft?: (finding: CollabFinding) => void;
  remove?: (id: number) => Promise<boolean>;
}>();
const displayed = computed(() => props.panel ? props.findings : props.findings.slice(0, 5));
const deleting = ref<number | null>(null);
const opened = ref<number | null>(null);
const disclosure = ref<HTMLDetailsElement | null>(null);
function appendReport(finding: CollabFinding) {
  props.addToDraft?.(finding);
  // Make room for the reply when the widget draft grows to multiple lines.
  if (disclosure.value) disclosure.value.open = false;
}
async function removeReport(id: number) {
  if (await props.remove?.(id)) deleting.value = null;
}
const firstLine = (text: string) => text.split('\n').find(line => line.trim()) ?? '';
</script>

<template>
  <!-- The Companion board: one row per report, opened in place. -->
  <ul v-if="panel && displayed.length" class="companion-list" aria-label="Research results">
    <li v-for="finding in displayed" :key="finding.id" class="companion-row">
      <div class="companion-row-head">
        <span :id="`companion-finding-${finding.id}`" class="companion-title" :title="finding.goal">{{ finding.goal }}</span>
        <span class="companion-meta">
          <span class="companion-chip" :data-tone="finding.failed ? 'danger' : 'success'">{{ finding.failed ? 'Failed' : 'Done' }}</span>
          <time v-if="finding.finishedAt != null" :datetime="isoTime(finding.finishedAt)" :title="boardTime(finding.finishedAt)">{{ shortTime(finding.finishedAt) }}</time>
        </span>
      </div>
      <p v-if="opened !== finding.id" class="companion-detail" :title="finding.result">{{ firstLine(finding.result) }}</p>
      <p v-else :id="`companion-report-${finding.id}`" class="companion-body">{{ finding.result }}</p>
      <div class="companion-actions">
        <button type="button" class="btn btn-secondary" :aria-expanded="opened === finding.id" :aria-controls="`companion-report-${finding.id}`"
          :aria-describedby="`companion-finding-${finding.id}`" @click="opened = opened === finding.id ? null : finding.id">{{ opened === finding.id ? 'Hide report' : 'Open report' }}</button>
        <button v-if="addToDraft" type="button" class="btn btn-quiet" :aria-describedby="`companion-finding-${finding.id}`" @click="addToDraft(finding)">Add to draft</button>
        <template v-if="remove">
          <button v-if="deleting !== finding.id" type="button" class="btn btn-quiet" :aria-describedby="`companion-finding-${finding.id}`" :disabled="busy" @click="deleting = finding.id">Delete report…</button>
          <template v-else>
            <span class="companion-confirm">Delete this report?</span><button type="button" class="btn btn-danger" :disabled="busy" @click="removeReport(finding.id)">Delete report</button><button type="button" class="btn btn-quiet" :disabled="busy" @click="deleting = null">Keep report</button>
          </template>
        </template>
      </div>
    </li>
  </ul>
  <!-- The floating widget: a compact disclosure of the latest reports. -->
  <details v-else-if="displayed.length" ref="disclosure" class="research-results" aria-label="Research results">
    <summary>Research results ({{ displayed.length }})</summary>
    <div class="reports">
      <p class="destination">{{ findings.length > displayed.length ? `Latest ${displayed.length} of ${findings.length}. ` : '' }}Saved in Dial → Companion → Research.</p>
      <details v-for="finding in displayed" :key="finding.id" class="report" :class="{ failed: finding.failed }">
        <summary :title="finding.goal">{{ finding.failed ? 'Could not finish' : 'Finished' }}: {{ finding.goal }}</summary>
        <p>{{ finding.result }}</p>
        <div v-if="addToDraft" class="report-actions">
          <button type="button" class="btn btn-secondary" @click="appendReport(finding)">Add to draft</button>
        </div>
      </details>
    </div>
  </details>
</template>

<style scoped>
.research-results {
  min-width: 0;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  color: var(--text);
  font-size: var(--text-xs);
}
summary {
  cursor: pointer;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.research-results > summary { padding: 5px 8px; color: var(--text-muted); font-weight: 500; }
.research-results[open] > summary { border-bottom: 1px solid var(--border); }
.reports {
  max-height: 8rem;
  overflow: auto;
  overscroll-behavior: contain;
}
.destination { margin: var(--space-xs) var(--space-sm); color: var(--text-muted); }
.report { padding: var(--space-xs) var(--space-sm); }
.report + .report { border-top: 1px solid var(--border); }
.report.failed > summary { color: var(--danger); }
.report[open] > summary { white-space: normal; overflow-wrap: anywhere; }
.report p {
  margin: var(--space-xs) 0 0;
  color: var(--text-muted);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  user-select: text;
}
.report-actions { margin-top: var(--space-xs); }
.report-actions .btn { height: 22px; padding: 0 var(--space-sm); font-size: var(--text-xs); }
summary:focus-visible, .btn:focus-visible { outline: 2px solid var(--focus-border); outline-offset: 1px; }
</style>
