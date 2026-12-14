<script setup lang="ts">
defineProps<{ text: string }>();
</script>

<template>
  <span class="preview" dir="auto"><span>{{ text }}</span></span>
</template>

<style scoped>
/* Keep the newest words visible even in the narrow floating island. */
.preview { display: flex; justify-content: flex-end; overflow: hidden; white-space: nowrap; }
.preview > span { flex: none; min-width: 100%; text-align: start; }
</style>
