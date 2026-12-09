<script setup lang="ts">
import { ref, watch } from 'vue';
import { confirmation } from '../confirmation';
const dialog = ref<HTMLDialogElement>();
watch(confirmation, prompt => { if (prompt) dialog.value?.showModal(); else dialog.value?.close(); }, { flush: 'post' });
</script>
<template>
  <dialog ref="dialog" aria-labelledby="confirmation-title" aria-describedby="confirmation-message" @cancel.prevent="confirmation?.finish(false)" @keydown.stop>
    <template v-if="confirmation">
      <h2 id="confirmation-title">{{ confirmation.title }}</h2>
      <p id="confirmation-message">{{ confirmation.message }}</p>
      <footer>
        <button class="btn btn-secondary" autofocus @click="confirmation.finish(false)">{{ confirmation.cancelLabel }}</button>
        <button class="btn" :class="confirmation.kind === 'warning' ? 'btn-danger' : 'btn-primary'" @click="confirmation.finish(true)">{{ confirmation.action }}</button>
      </footer>
    </template>
  </dialog>
</template>
<style scoped>
dialog { margin: auto; width: min(380px, 90vw); padding: var(--space-lg-xl); background: var(--surface); color: var(--text); border: 1px solid var(--border); border-radius: 12px; box-shadow: 0 12px 48px #0004; }
dialog::backdrop { background: #0006; }
h2 { margin: 0; font-size: 17px; }
p { white-space: pre-wrap; max-height: 55vh; overflow: auto; line-height: 1.5; overflow-wrap: anywhere; }
footer { display: flex; justify-content: flex-end; gap: var(--space-sm); margin-top: 18px; }
</style>
