<script setup lang="ts">
import type { CollabFinding } from "../../types";

defineProps<{ findings: CollabFinding[]; addToDraft?: (finding: CollabFinding) => void }>();
</script>

<template>
  <details v-if="findings.length" class="research-results" aria-label="Research results">
    <summary>Research results ({{ findings.length }})</summary>
    <div class="reports">
      <details v-for="finding in findings" :key="finding.id" class="report">
        <summary>{{ finding.failed ? 'Could not finish' : 'Finished' }}: {{ finding.goal }}</summary>
        <p>{{ finding.result }}</p>
        <button v-if="addToDraft" type="button" class="btn btn-secondary" @click="addToDraft(finding)">Add to draft</button>
      </details>
    </div>
  </details>
</template>

<style scoped>
.research-results {
  min-width: 0;
  padding: 5px 8px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  color: var(--text);
  font-size: var(--text-xs);
}
summary {
  cursor: pointer;
  overflow-wrap: anywhere;
}
.reports {
  max-height: 8rem;
  overflow: auto;
  overscroll-behavior: contain;
  margin-top: 4px;
}
.report { padding: 4px 0; }
.report p {
  margin: 4px 0 0 8px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  user-select: text;
}
</style>
