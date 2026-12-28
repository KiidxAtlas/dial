<script setup lang="ts">
// One Settings page: a title, a sentence about what it is for, optional actions, then groups.
// An empty title drops the header (the overview sits under the panel's own "Settings").
import { inject } from "vue";
import { PAGE_SCOPE } from "../../settingScope";

defineProps<{ title: string; description?: string }>();
/** Where the whole page saves, when Settings says it has one place. */
const saves = inject(PAGE_SCOPE, null);
</script>

<template>
  <div class="s-page">
    <header v-if="title || $slots.actions" class="s-head">
      <div>
        <div v-if="title" class="s-title">
          <h2>{{ title }}</h2>
          <span v-if="saves" class="s-tag" :title="saves.title">{{ saves.label }}</span>
        </div>
        <p v-if="description">{{ description }}</p>
      </div>
      <div v-if="$slots.actions" class="s-head-actions"><slot name="actions" /></div>
    </header>
    <slot />
  </div>
</template>
