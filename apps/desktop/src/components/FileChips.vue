<script setup lang="ts">
// Changed files as chips: the name, the lines added and removed when known, and a click that
// opens the file's diff in the Changes panel.
import type { FileChange } from "../toolFolds";
import { showDiff } from "../workspace";
import Icon from "./Icon.vue";

const props = defineProps<{ files: FileChange[]; /** Paths that no longer differ from the last commit. */ settled?: Set<string> }>();

const name = (path: string) => path.split(/[\\/]/).pop() || path;
</script>

<template>
  <div class="files">
    <button
      v-for="file in files"
      :key="file.path"
      class="file"
      :class="{ settled: props.settled?.has(file.path) }"
      :title="props.settled?.has(file.path) ? `${file.path} · no longer differs from the last commit` : file.sinceCommit ? `Show changes: ${file.path} · lines differ from the last commit (the call that changed it did not report them)` : `Show changes: ${file.path}`"
      @click="showDiff(file.path)"
    >
      <Icon name="file" :size="12" />
      <span class="mono truncate">{{ name(file.path) }}</span>
      <span v-if="file.added" class="added">+{{ file.added }}</span>
      <span v-if="file.removed" class="removed">−{{ file.removed }}</span>
    </button>
  </div>
</template>

<style scoped>
.files { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); }
.file {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  max-width: 260px;
  height: 24px;
  padding: 0 9px 0 7px;
  border-radius: 999px;
  font-size: 12px;
  color: var(--text-muted);
  background: var(--glass-soft, transparent);
  box-shadow: inset 0 0 0 1px var(--border);
  transition: background var(--dur-base) var(--ease), color var(--dur-base) var(--ease), box-shadow var(--dur-base) var(--ease);
}
.file:hover { background: var(--hover); color: var(--text); box-shadow: inset 0 0 0 1px var(--border-strong); }
.file.settled { opacity: 0.6; }
.file .mono { min-width: 0; font-size: 11.5px; }
.added, .removed { flex: none; font-family: var(--font-mono); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
.added { color: var(--success); }
.removed { color: var(--danger); }
</style>
