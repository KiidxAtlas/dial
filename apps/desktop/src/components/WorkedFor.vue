<script setup lang="ts">
// The one line a turn's work folds under: "Worked for 12s · 5 tool calls ›". While the turn
// runs it reads "Working for …", and the live step stays below it.
import Icon from "./Icon.vue";

defineProps<{ label: string; open: boolean; running: boolean }>();
const emit = defineEmits<{ toggle: [] }>();
</script>

<template>
  <button class="worked" :class="{ running }" :aria-expanded="open" :title="open ? 'Hide the work' : 'Show the work'" @click="emit('toggle')">
    <span class="label">{{ label }}</span>
    <Icon class="chevron" name="chevronRight" :size="12" />
  </button>
</template>

<style scoped>
.worked {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  max-width: 100%;
  margin-left: -6px;
  padding: 3px 6px;
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-faint);
  text-align: left;
  transition: color var(--dur-base) var(--ease), background var(--dur-base) var(--ease);
}
.worked:hover { color: var(--text); background: var(--hover); }
.worked:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 1px; }
.label { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-variant-numeric: tabular-nums; }
.chevron { flex: none; transition: transform var(--dur-slow) var(--ease); }
.worked[aria-expanded="true"] .chevron { transform: rotate(90deg); }
.worked.running, .worked[aria-expanded="true"] { color: var(--text-muted); }
.worked[aria-expanded="true"] .chevron { color: var(--text); }
@media (prefers-reduced-motion: reduce) { .chevron { transition: none; } }
</style>
