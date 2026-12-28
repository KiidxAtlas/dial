<script setup lang="ts">
// One attached file, the same in the prompt and in an answer to a question.
import { mediaKind } from '../mediaTools';
import { viewAttachment } from '../imageViewer';
import Icon from './Icon.vue';

defineProps<{ name: string; url?: string | null; path?: string | null; disabled?: boolean }>();
defineEmits<{ remove: [] }>();
</script>

<template>
  <div class="thumb file-chip" :title="path || name">
    <button v-if="url" type="button" class="preview-thumb" :aria-label="`Preview ${name}`" :title="`Preview ${name}`" @click="viewAttachment({ name, url })">
      <img :src="url" alt="" decoding="async" />
      <span class="truncate">{{ name }}</span>
    </button>
    <template v-else><Icon :name="mediaKind(name) === 'video' ? 'monitor' : mediaKind(name) === 'audio' ? 'volume' : 'file'" :size="17" /><span class="truncate">{{ name }}</span></template>
    <button type="button" class="remove" :disabled="disabled" :aria-label="`Remove ${name}`" :title="`Remove ${name}`" @click="$emit('remove')">
      <Icon name="cross" :size="14" />
    </button>
  </div>
</template>

<style scoped src="./fileChip.css"></style>
<style scoped>
.thumb {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  max-width: min(100%, 220px);
  padding: 3px 4px 3px 8px;
}
.thumb > svg { flex: none; color: var(--text-muted); }
.thumb:has(.preview-thumb) { padding-left: 3px; }
.preview-thumb { display: flex; align-items: center; gap: var(--space-xs-sm); min-width: 0; padding: 0; border-radius: var(--radius-sm); cursor: zoom-in; }
.preview-thumb:hover { color: var(--accent); }
img { flex: none; width: 44px; height: 34px; object-fit: cover; border-radius: var(--radius-sm); }
.remove { flex: none; display: grid; place-items: center; width: 26px; height: 26px; border-radius: 50%; color: var(--text-muted); }
.remove:is(:hover, :focus-visible) { color: var(--danger); background: color-mix(in srgb, var(--danger) 12%, transparent); }
.remove:disabled { opacity: var(--disabled); }
</style>
