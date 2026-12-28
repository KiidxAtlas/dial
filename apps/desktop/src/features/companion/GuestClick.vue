<script setup lang="ts">
import { ref } from 'vue';
import type { useLiveGuest } from './liveGuest';
type Target = NonNullable<ReturnType<typeof useLiveGuest>['target']['value']>;
const props = defineProps<{ target: Target }>();
const emit = defineEmits<{ approve: [target: Target] }>();
const dialog = ref<HTMLDialogElement>();
const loaded = ref(false);
function ready(event: Event) {
  const img = event.target as HTMLImageElement;
  loaded.value = img.naturalWidth === props.target.frame.width && img.naturalHeight === props.target.frame.height;
}
</script>
<template>
  <button type="button" class="btn btn-secondary" @click="dialog?.showModal()">Review click</button>
  <dialog ref="dialog" aria-labelledby="guest-click-title" @keydown.stop>
    <strong id="guest-click-title">{{ target.run.guestTarget }} · {{ target.run.runId }} · One left click at {{ target.x }}, {{ target.y }}</strong>
    <p>{{ target.draft ? 'Draft target — the answer may still change.' : 'Check the marked target before approving.' }} A click can have real effects.</p>
    <div class="shot">
      <img :src="`data:image/png;base64,${target.frame.image}`" @load="ready" alt="Captured App guest with the click marked by a yellow ring">
      <span :style="{ left: `${100 * (target.x + .5) / target.frame.width}%`, top: `${100 * (target.y + .5) / target.frame.height}%` }" />
    </div>
    <footer>
      <button type="button" class="btn btn-secondary" autofocus @click="dialog?.close()">Cancel</button>
      <button type="button" class="btn btn-primary" :disabled="!loaded" @click="emit('approve', target)">Click once in guest</button>
    </footer>
  </dialog>
</template>
<style scoped>
dialog { margin: auto; max-width: 94vw; padding: 18px; color: var(--text); background: var(--surface); border: 1px solid var(--border); border-radius: 12px; }
dialog::backdrop { background: var(--scrim); }
.shot { position: relative; width: fit-content; margin: 14px auto; }
img { display: block; max-width: 84vw; max-height: 60vh; }
span { position: absolute; width: 24px; height: 24px; border: 3px solid #ffda55; border-radius: 50%; box-shadow: 0 0 0 2px black, inset 0 0 0 1px black; transform: translate(-50%, -50%); }
footer { display: flex; justify-content: flex-end; gap: 10px; }
</style>
