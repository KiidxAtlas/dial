<script setup lang="ts">
import { ref, watch } from 'vue';
import { confirmation } from '../confirmation';
const dialog = ref<HTMLDialogElement>();
const cancel = ref<HTMLButtonElement>();
watch(confirmation, prompt => {
  if (!prompt) return dialog.value?.close();
  // Abort and a new request can share a render. showModal won't refocus an open dialog.
  if (dialog.value?.open) cancel.value?.focus();
  else dialog.value?.showModal();
}, { flush: 'post' });
</script>
<template>
  <dialog ref="dialog" aria-labelledby="confirmation-title" aria-describedby="confirmation-message" @cancel.prevent="confirmation?.finish(false)" @keydown.stop>
    <template v-if="confirmation">
      <h2 id="confirmation-title">{{ confirmation.title }}</h2>
      <p id="confirmation-message">{{ confirmation.message }}</p>
      <!-- Bind clicks to the displayed request, including before Vue patches a replacement. -->
      <footer :key="confirmation.key">
        <button ref="cancel" class="btn btn-secondary" autofocus :onClick="confirmation.finish.bind(null, false)">{{ confirmation.cancelLabel }}</button>
        <button class="btn" :class="confirmation.kind === 'warning' ? 'btn-danger' : 'btn-primary'" :onClick="confirmation.finish.bind(null, true)">{{ confirmation.action }}</button>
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
dialog::backdrop { background: var(--scrim); }
h2 { margin: 0; font-size: var(--text-lg); overflow-wrap: anywhere; }
p { margin: 0; white-space: pre-wrap; overflow: auto; line-height: 1.5; overflow-wrap: anywhere; user-select: text; }
footer { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: var(--space-sm); }
footer .btn { min-width: 80px; height: auto; min-height: var(--control-height); white-space: normal; overflow-wrap: anywhere; }
footer .btn-danger { box-shadow: inset 0 0 0 1px currentColor; }
</style>
