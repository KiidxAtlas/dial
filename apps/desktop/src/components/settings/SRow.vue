<script setup lang="ts">
// One row: what the setting is on the left, its control on the right (or below, `stacked`).
// Long descriptions show two lines until clicked.
import { ref } from "vue";
import Icon from "../Icon.vue";

defineProps<{
  label: string;
  description?: string;
  /** Changed from the default: a dot, and a reset button. */
  modified?: boolean;
  /** Engine comparison is independent of the saved layer and the last write status. */
  comparison?: string;
  restart?: boolean;
  stacked?: boolean;
  /** Hover text for the label (the config key, the default). */
  hint?: string;
  resetTitle?: string;
  /** In search results: the page this row lives on, offered as a link to the row there. */
  foundOn?: string;
  /** The saved layer that sets the value ("This project", "Everywhere"). */
  badge?: { label: string; title?: string } | null;
  /** A short state after saving ("Saved", "Restart needed"); `kind` colours it. */
  status?: { text: string; kind?: "ok" | "warn" | "bad" } | null;
}>();
const emit = defineEmits<{ reset: []; locate: [] }>();
const expanded = ref(false);
const LONG = 150;
</script>

<template>
  <div class="s-row" :class="{ stacked }">
    <div class="s-row-text">
      <div class="s-label" :title="hint">
        <span>{{ label }}</span>
        <span v-if="comparison" class="comparison" :class="{ modified }">{{ comparison }}</span>
        <i v-else-if="modified" class="s-dot" role="img" aria-label="Changed from the default" title="Changed from the default" />
        <span v-if="restart" class="s-tag" title="Takes effect the next time Dial starts">Restart</span>
        <span v-if="badge" class="s-tag scope" :title="badge.title">{{ badge.label }}</span>
        <span v-if="status" class="s-tag" :class="status.kind" role="status">{{ status.text }}</span>
        <button
          v-if="modified || resetTitle"
          class="reset"
          :title="resetTitle ?? 'Reset to the default'"
          :aria-label="resetTitle ?? 'Reset to the default'"
          @click="emit('reset')"
        >
          <Icon name="undo" :size="12" />
        </button>
        <button v-if="foundOn" type="button" class="s-link found-on" :aria-label="`Show ${label} in ${foundOn}`" @click="emit('locate')">Show in {{ foundOn }}</button>
      </div>
      <p
        v-if="description"
        class="s-desc"
        :class="{ clamp: !expanded && description.length > LONG }"
        :title="!expanded && description.length > LONG ? 'Click to read more' : undefined"
        @click="expanded = true"
      >
        {{ description }}
      </p>
      <slot name="below-text" />
    </div>
    <div v-if="$slots.default" class="s-control"><slot /></div>
  </div>
</template>

<style scoped>
/* Preserve room for both the description and picker labels in a narrow Settings pane. */
@container settings-body (max-width: 520px) {
  .s-row:not(.stacked) {
    flex-wrap: wrap;
    row-gap: var(--space-sm);
  }
  .s-row:not(.stacked) > .s-row-text { flex-basis: 200px; }
  .s-row:not(.stacked) > .s-control {
    max-width: 100%;
    justify-content: flex-start;
    flex-wrap: wrap;
  }
}
.s-label {
  flex-wrap: wrap;
  row-gap: var(--space-xs);
  overflow-wrap: anywhere;
}
.comparison {
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.comparison.modified {
  color: var(--text-muted);
  font-weight: 500;
}
.reset {
  display: grid;
  place-items: center;
  width: 20px;
  height: 20px;
  border-radius: var(--radius-xs);
  color: var(--text-faint);
  flex: none;
  opacity: 0.45;
  transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.s-row:hover .reset,
.s-row:focus-within .reset,
.reset:focus-visible {
  opacity: 1;
}
.reset:hover {
  background: var(--hover);
  color: var(--text);
}
.found-on { font-size: var(--text-xs); }
.s-tag.scope {
  color: var(--accent);
  border-color: color-mix(in srgb, var(--accent) 35%, transparent);
}
.s-desc { overflow-wrap: anywhere; }
.s-desc.clamp {
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
  cursor: pointer;
}
.s-desc.clamp:hover {
  color: var(--text-muted);
}
</style>
