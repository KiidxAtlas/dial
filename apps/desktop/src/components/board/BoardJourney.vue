<script setup lang="ts">
// The project on the board: which step it is at, and the one thing to do next.
import { computed } from 'vue';
import { boardLive } from '../../boardLive';
import { boardProgress, type Stage } from '../../boardProgress';
import { snapshot } from '../../bridge';
import BoardGoal from '../workspace/BoardGoal.vue';
import BoardCard from './BoardCard.vue';
import BoardReadings from './BoardReadings.vue';

defineProps<{ board: { name: string; port: string; abilities: string[] } | null }>();
const progress = computed(() => boardProgress(snapshot.value?.entries ?? []));
const STAGES: { id: Stage; label: string }[] = [{ id: 'wire', label: 'Wire' }, { id: 'upload', label: 'Upload' }, { id: 'run', label: 'Running' }];
const at = computed(() => STAGES.findIndex(s => s.id === progress.value?.stage));
</script>

<template>
  <template v-if="progress">
    <ol class="stages" aria-label="Project steps">
      <li v-for="(s, i) in STAGES" :key="s.id" :class="{ past: i < at, now: i === at }" :aria-current="i === at ? 'step' : undefined">{{ s.label }}</li>
    </ol>
    <BoardCard :key="progress.entry.key" :entry="progress.entry" current :wired="progress.wired" :running="!!snapshot?.turnRunning" panel />
    <p v-if="progress.stage === 'upload' && progress.entry.board.kind === 'wiring'">{{ snapshot?.turnRunning ? 'Dial is checking the connection and preparing the firmware.' : 'The parts are connected. Dial writes and uploads the firmware next; ask it to continue in the chat.' }}</p>
  </template>
  <template v-else>
    <BoardReadings v-if="boardLive.path" />
    <BoardGoal :board="board" />
  </template>
</template>

<style scoped>
.stages { display: flex; gap: var(--space-xs-sm); margin: 0; padding: 0; list-style: none; }
.stages li { flex: 1; padding-top: 6px; border-top: 3px solid var(--border); font-size: 12px; color: var(--text-faint); }
.stages .past { border-color: var(--success); color: var(--text-muted); } .stages .now { border-color: var(--accent); color: var(--text-strong); font-weight: 600; }
p { margin: 0; font-size: 12px; line-height: 1.45; color: var(--text-muted); }
</style>
