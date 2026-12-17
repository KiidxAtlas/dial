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
dialog {
  margin: auto;
  width: min(420px, 92vw);
  max-height: 90vh;
  padding: var(--space-lg-xl);
  background: var(--surface);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-pop);
}
dialog[open] { display: flex; flex-direction: column; gap: var(--space-lg); }
dialog::backdrop { background: #0006; }
h2 { margin: 0; font-size: var(--text-lg); overflow-wrap: anywhere; }
p { margin: 0; white-space: pre-wrap; overflow: auto; line-height: 1.5; overflow-wrap: anywhere; user-select: text; }
footer { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: var(--space-sm); }
footer .btn { min-width: 80px; height: auto; min-height: var(--control-height); white-space: normal; overflow-wrap: anywhere; }
footer .btn-danger { box-shadow: inset 0 0 0 1px currentColor; }
</style>
