<script setup lang="ts">
import type { LiveMode } from './liveInstructions';

defineProps<{ mode: LiveMode; picker: boolean }>();
const automatic = defineModel<boolean>('automatic', { required: true });
const follow = defineModel<boolean>('follow', { required: true });
const stream = defineModel<boolean>('stream', { required: true });
</script>

<template>
  <div v-if="mode !== 'Dry run' && (picker || mode === 'Act')" class="progress-options">
    <label><input v-model="automatic" type="checkbox" @change="follow = stream = false">
      <span>Auto-check progress. Save and send one extra screenshot without tools
        {{ mode === 'Act' ? 'after each typed reply.' : 'on marked changes (picker only).' }}</span>
    </label>
    <label v-if="automatic && picker"><input v-model="follow" type="checkbox" @change="stream = false">
      <span>Follow marked steps. Send up to five checks total per typed request as the selected source changes. Picker only.</span>
    </label>
    <label v-if="automatic && picker"><input v-model="stream" type="checkbox" @change="follow = false">
      <span>Stream changes instead. Save and send large picker changes even without a target, up to 30 screenshots in 5 minutes per typed request. Provider charges may apply.</span>
    </label>
  </div>
</template>

<style scoped>
.progress-options { margin-bottom: 6px; }
label { display: flex; align-items: baseline; gap: 6px; line-height: 1.4; }
label + label { margin: 4px 0 0 16px; }
</style>
