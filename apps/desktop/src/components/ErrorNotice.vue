<script setup lang="ts">
// One layout for a failed load or action: what failed, what is safe, what to do next, and the
// original message on demand. The message is shown outright when there is no guidance to replace it.
import { computed } from 'vue';
import { paneError } from '../paneErrors';

const props = defineProps<{
  /** What failed, in the reader's words: "Could not load hooks". */
  title: string;
  error: unknown;
  /** What the failure left untouched, when that is known. */
  safe?: string;
  busy?: boolean;
  retryLabel?: string;
}>();
const emit = defineEmits<{ retry: [] }>();
const known = computed(() => paneError(props.error));
</script>

<template>
  <div class="error-notice" role="alert">
    <strong>{{ title }}</strong>
    <p v-if="known.hint">{{ known.title }}. {{ known.hint }}</p>
    <p v-else class="raw">{{ known.detail }}</p>
    <p v-if="safe">{{ safe }}</p>
    <details v-if="known.hint">
      <summary>Details</summary>
      <p class="raw mono">{{ known.detail }}</p>
    </details>
    <div class="actions">
      <button type="button" class="btn btn-secondary" :disabled="busy" @click="emit('retry')">{{ busy ? 'Trying again…' : retryLabel ?? 'Try again' }}</button>
      <slot />
    </div>
  </div>
</template>

<style scoped>
.error-notice {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: var(--space-xs-sm);
  padding: var(--space-md-lg) var(--space-lg);
  font-size: var(--text-sm);
  line-height: 1.5;
  color: var(--text-muted);
}
strong { font-size: var(--text-base); font-weight: 600; color: var(--danger); }
p { margin: 0; }
.raw { white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; }
summary { width: fit-content; cursor: pointer; color: var(--text-faint); }
summary:hover { color: var(--text); }
.actions { display: flex; flex-wrap: wrap; gap: var(--space-sm); margin-top: var(--space-xs); }
</style>
