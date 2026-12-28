<script setup lang="ts">
// Placeholder rows for content that is on its way. They appear only after a short wait, so a fast
// load goes straight to its content without a flicker.
withDefaults(defineProps<{
  /** What is loading, for screen readers: "Loading hooks". */
  label: string;
  rows?: number;
}>(), { rows: 3 });
const WIDTHS = [46, 62, 38, 54, 42];
</script>

<template>
  <div class="loading-rows" role="status" :aria-label="label">
    <span v-for="i in rows" :key="i" class="loading-row" aria-hidden="true">
      <i :style="{ width: `${WIDTHS[(i - 1) % WIDTHS.length]}%` }" />
      <i class="second" :style="{ width: `${WIDTHS[(i + 1) % WIDTHS.length] + 20}%` }" />
    </span>
  </div>
</template>

<style scoped>
.loading-rows {
  display: flex;
  flex-direction: column;
  gap: var(--space-lg);
  width: 100%;
  padding: var(--space-md-lg) var(--space-lg);
  animation: loading-appear var(--dur-base) var(--ease) 200ms backwards;
}
.loading-row { display: flex; flex-direction: column; gap: var(--space-sm); }
i {
  display: block;
  height: 9px;
  border-radius: var(--radius-xs);
  background: var(--active);
}
.second { height: 7px; background: var(--hover); }
@keyframes loading-appear { from { opacity: 0; } }
@keyframes loading-breathe { 50% { opacity: .5; } }
@media (prefers-reduced-motion: no-preference) {
  i { animation: loading-breathe 1.6s ease-in-out infinite; }
}
</style>
