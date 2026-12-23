<script setup lang="ts">
import { computed } from "vue";

/**
 * One line of text that, when it does not fit, shortens in the middle and keeps its end:
 * "a-really-long-proj…ing-a" rather than "a-really-long-proj…". Names that share a long prefix
 * (project folders, branches) stay distinguishable. Pure CSS, so it follows the available width;
 * assistive technology reads the full text once.
 */
const props = withDefaults(defineProps<{ text: string; tail?: number }>(), { tail: 8 });

const parts = computed(() => {
  const chars = Array.from(props.text);
  // Short text never needs a split; keep it as one run so nothing differs from plain text.
  if (chars.length <= props.tail * 2) return { head: props.text, tail: "" };
  return { head: chars.slice(0, -props.tail).join(""), tail: chars.slice(-props.tail).join("") };
});
</script>

<template>
  <span class="middle-truncate">
    <span class="whole">{{ text }}</span>
    <span class="head" aria-hidden="true">{{ parts.head }}</span><span v-if="parts.tail" class="tail" aria-hidden="true">{{ parts.tail }}</span>
  </span>
</template>

<style scoped>
.middle-truncate {
  position: relative;
  display: inline-flex;
  min-width: 0;
  max-width: 100%;
  /* Not `pre` here: that would turn the template's line break into a visible gap. */
  white-space: nowrap;
}
.head, .tail {
  /* A space at the split must survive as the edge of either half. */
  white-space: pre;
}
.head {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.tail { flex: none; }
/* The full text for assistive technology and find-in-page; the visible halves are aria-hidden. */
.whole {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
</style>
