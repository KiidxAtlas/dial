<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { saveSettingRow } from '../../bridge';
import { parseTrigger, triggerMode, triggerValues, PERCENT_KEY, TOKENS_KEY, type TriggerMode } from '../../compactionSettings';
import { ROW_TEXT, settingFeedback, settingOwner, settingRowKey } from '../../settingsFeedback';
import type { OpenSnapshot, Setting, SettingScope } from '../../types';
import SRow from './SRow.vue';
import SSegmented from './SSegmented.vue';

const props = defineProps<{ percent: Setting; tokens: Setting; snap: OpenSnapshot; scope: SettingScope }>();
const options: { value: TriggerMode; label: string }[] = [
  { value: 'auto', label: 'Auto' }, { value: 'percent', label: 'Percentage' }, { value: 'tokens', label: 'Tokens' },
];
const descriptions = {
  auto: 'Let Dial choose a trigger based on the context window and room for the next response.',
  percent: 'Use a share of the model’s available context window. For example, 80% of 200,000 tokens is 160,000 tokens.',
  tokens: 'Use a fixed token count. Dial caps it below the available context window if the model has less room.',
};
const savedMode = computed(() => triggerMode(props.percent.value, props.tokens.value));
const savedText = computed(() => savedMode.value === 'auto' ? 'Auto'
  : savedMode.value === 'percent' ? `${props.percent.value}% of context` : `${Number(props.tokens.value).toLocaleString()} tokens`);
const mode = ref<TriggerMode>('auto');
const draft = ref('');
const pending = ref(false);
const active = computed(() => mode.value === 'tokens' ? props.tokens : props.percent);
const value = computed(() => parseTrigger(draft.value, active.value.control));
const label = computed(() => mode.value === 'tokens' ? 'Compaction trigger (tokens)' : 'Compaction trigger (%)');
const shadowed = computed(() => props.scope === 'global' && [props.tokens, props.percent].some(s => s.source === 'project'));
const slotsMatch = computed(() => {
  const values = triggerValues(mode.value, value.value ?? 0);
  return props.percent.value === values[PERCENT_KEY] && props.tokens.value === values[TOKENS_KEY];
});
const alreadySaved = computed(() => slotsMatch.value && [props.percent, props.tokens].every(s => s.source === props.scope || (!s.source && props.scope === 'global')));
const canSave = computed(() => !pending.value && !alreadySaved.value && (mode.value === 'auto' || value.value !== undefined));
const status = computed(() => {
  const state = settingFeedback.rows[settingRowKey(settingOwner(props.snap), props.scope, PERCENT_KEY)];
  return state ? { text: ROW_TEXT[state], kind: state === 'saved' ? 'ok' : state === 'failed' ? 'bad' : undefined } as const : null;
});

function choose(next: TriggerMode) {
  mode.value = next;
  const saved = next === 'tokens' ? props.tokens.value : props.percent.value;
  draft.value = next !== 'auto' && typeof saved === 'number' ? String(saved) : '';
}
watch([() => props.percent.value, () => props.tokens.value], () => choose(savedMode.value), { immediate: true });

async function apply() {
  if (!canSave.value) return;
  const values = triggerValues(mode.value, value.value ?? 0);
  pending.value = true;
  try {
    await saveSettingRow(props.snap, { ...props.percent, label: 'Compaction trigger', restart: props.percent.restart || props.tokens.restart },
      values[PERCENT_KEY], props.scope, { [TOKENS_KEY]: values[TOKENS_KEY] });
  } finally {
    pending.value = false;
  }
}
</script>

<template>
  <SRow label="Compaction trigger" :description="descriptions[mode]" :status="status" :restart="percent.restart || tokens.restart" stacked>
    <template #below-text>
      <p class="s-note">Saved trigger: {{ savedText }}. Model or agent overrides can take precedence.</p>
      <p v-if="shadowed" class="s-note">This project has its own trigger settings. Editing Everywhere won’t remove them. To inherit, reset the two trigger values in the “this project” list.</p>
    </template>
    <form class="trigger" @submit.prevent="apply">
      <SSegmented :model-value="mode" :options="options" label="Compaction trigger mode" :disabled="pending" @update:model-value="choose($event as TriggerMode)" />
      <input v-if="mode !== 'auto'" v-model="draft" class="s-input mono" :inputmode="mode === 'tokens' ? 'numeric' : 'decimal'"
        :aria-label="label" :placeholder="mode === 'tokens' ? 'e.g. 120000' : 'e.g. 80'" :disabled="pending" />
      <button type="submit" class="btn btn-secondary" :disabled="!canSave">Apply trigger</button>
      <small v-if="mode !== 'auto' && draft && value === undefined" class="s-error" role="status">
        {{ mode === 'tokens' ? 'Enter a positive whole token count within the supported range.' : 'Enter a percentage greater than 0 and at most 100.' }}
      </small>
    </form>
  </SRow>
</template>

<style scoped>
.trigger { display: flex; align-items: center; flex-wrap: wrap; gap: var(--space-sm); }
.trigger input { width: 112px; }
.trigger small { flex-basis: 100%; }
.s-note { margin-block: var(--space-xs-sm) 0; }
</style>
