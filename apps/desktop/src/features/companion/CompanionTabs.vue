<script setup lang="ts">
import { computed, ref } from 'vue';
import { collabApi, type CompanionBoardAction } from '../../bridge';
import type { CollabMind, OpenSnapshot } from '../../types';
import CompanionMemoryPanel from './CompanionMemoryPanel.vue';
import CompanionResearchPanel from './CompanionResearchPanel.vue';
import CompanionWorkPanel from './CompanionWorkPanel.vue';
import { inProgress, needsYou } from './boardPresentation';

const props = defineProps<{ snap: OpenSnapshot; mind: CollabMind }>();
const active = ref<'memory' | 'research' | 'work' | null>(null);
const buttons = ref<HTMLDivElement>();
const busy = ref(false);
const error = ref('');
const attention = computed(() => props.mind.delegations.filter(needsYou).length);
const working = computed(() => props.mind.delegations.filter(inProgress).length);
const tabs = computed(() => [
  { id: 'memory', label: 'Memory', count: props.mind.notes.length + (props.mind.episodes?.length ?? 0) + props.mind.leads.length + props.mind.proposals.length },
  { id: 'research', label: 'Research', count: props.mind.tasks.length + props.mind.findings.length },
  { id: 'work', label: 'Working on', count: attention.value + working.value },
] as const);

function close() {
  if (!active.value) return false;
  buttons.value?.querySelector<HTMLButtonElement>(`#companion-pill-${active.value}`)?.focus();
  active.value = null;
  return true;
}
function openMemory() {
  error.value = '';
  active.value = 'memory';
  buttons.value?.querySelector<HTMLButtonElement>('#companion-pill-memory')?.focus();
}
defineExpose({ close, openMemory });

function toggle(id: NonNullable<typeof active.value>) {
  error.value = '';
  if (active.value === id) close();
  else active.value = id;
}

function moveFocus(event: KeyboardEvent) {
  const pills = [...(buttons.value?.querySelectorAll('button') ?? [])];
  const index = pills.findIndex(pill => pill === event.target);
  if (index < 0) return;
  const next = { ArrowLeft: (index + 2) % 3, ArrowRight: (index + 1) % 3, Home: 0, End: 2 }[event.key];
  if (next === undefined) return;
  event.preventDefault();
  pills[next]?.focus();
}

async function run(action: () => Promise<unknown>) {
  if (busy.value) return false;
  busy.value = true;
  error.value = '';
  try {
    await action();
    return true;
  } catch (cause) {
    error.value = String(cause);
    return false;
  } finally {
    busy.value = false;
  }
}

const root = computed(() => props.snap.workspace.root);
const manage = (action: CompanionBoardAction) => run(() => collabApi.manage(root.value, action));
const removeNote = (id: number) => run(() => collabApi.removeNote(root.value, id));
const research = (topic: string) => run(() => collabApi.research(root.value, topic));
const autonomy = () => run(() => collabApi.setAutonomy(root.value, props.mind.held));
</script>

<template>
  <section class="companion-board" aria-label="Companion workspace">
    <!-- A disclosure group, not an ARIA tablist: all panels can be closed. -->
    <div ref="buttons" class="companion-pills" role="group" aria-label="Companion panels" @keydown="moveFocus">
      <button v-for="tab in tabs" :id="`companion-pill-${tab.id}`" :key="tab.id" type="button"
        :aria-expanded="active === tab.id" aria-controls="companion-board-panel" @click="toggle(tab.id)">
        {{ tab.label }}
        <span class="companion-count" :class="{ attention: tab.id === 'work' && attention, empty: !tab.count }">
          {{ tab.count }}<span v-if="tab.id === 'work' && attention" class="companion-visually-hidden">, {{ attention }} waiting for you</span>
        </span>
      </button>
    </div>
    <div class="delegation-notice" role="status">{{ mind.delegationNotice }}</div>
    <div v-show="active" id="companion-board-panel" class="companion-board-panel" role="region"
      :aria-labelledby="active ? `companion-pill-${active}` : undefined">
      <p v-if="error" class="companion-action-error" role="alert">{{ error }}</p>
      <CompanionMemoryPanel v-if="active === 'memory'" :mind="mind" :busy="busy" :can-resolve="snap.canSend" :manage="manage" :remove-note="removeNote" />
      <CompanionResearchPanel v-else-if="active === 'research'" :mind="mind" :busy="busy" :snap="snap" :manage="manage" :research="research" :autonomy="autonomy" />
      <CompanionWorkPanel v-else-if="active === 'work'" :mind="mind" :busy="busy" :manage="manage" />
    </div>
  </section>
</template>

<style src="./companionBoard.css"></style>
<style scoped>
.delegation-notice:not(:empty) {
  padding: 0 clamp(10px, 3%, 24px) var(--space-sm);
  max-height: 8rem;
  overflow: auto;
  overflow-wrap: anywhere;
  white-space: pre-line;
  color: var(--text-muted);
  font-size: var(--text-sm);
}
</style>
