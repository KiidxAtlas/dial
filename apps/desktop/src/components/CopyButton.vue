<script setup lang="ts">
// An icon button that copies text and confirms on itself: the icon turns into a tick for a moment.
import { onBeforeUnmount, ref } from 'vue';
import { copyText } from '../sessionActions';
import Icon from './Icon.vue';

const props = defineProps<{ text: string; label: string; /** Words beside or instead of the icon. */ words?: string }>();
const copied = ref(false);
let timer: ReturnType<typeof setTimeout> | undefined;
async function copy() {
  if (!await copyText(props.text, null)) return;
  copied.value = true;
  clearTimeout(timer);
  timer = setTimeout(() => { copied.value = false; }, 1600);
}
onBeforeUnmount(() => clearTimeout(timer));
</script>

<template>
  <button type="button" :title="copied ? 'Copied' : label" :aria-label="label" @click="copy">
    <template v-if="words">{{ copied ? 'Copied' : words }}</template>
    <Icon v-else :name="copied ? 'check' : 'copy'" :size="14" />
    <span class="sr-only" role="status">{{ copied ? 'Copied' : '' }}</span>
  </button>
</template>

<style scoped>
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
</style>
