<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { setupApi, showToast, type Capability } from '../bridge';
import { capabilitySetup as setup, checkCapabilities, installCapabilities, reviewCapabilities, setupHints } from '../capabilitySetup';
import { mediaKind, missingMediaTools } from '../mediaTools';
import { sendsNatively } from '../attachmentFormats';
import type { Draft } from '../draftInput';
import type { OpenSnapshot } from '../types';

const props = defineProps<{ snap: OpenSnapshot; draft: Draft }>();
const media = computed(() => props.draft.attachments.filter(a => !a.url && !a.skipMedia && mediaKind(a.name)));
const hints = computed(() => setupHints(props.snap.entries));
const context = computed(() => JSON.stringify([media.value.map(a => a.key), hints.value]));
const dismissed = ref(false);
const reviewing = ref(false);
const error = ref('');
const relevant = computed(() => media.value.length > 0 || hints.value.length > 0);
watch(context, () => {
  dismissed.value = false;
  error.value = '';
  if (relevant.value && !setup.installing) void checkCapabilities(true);
}, { immediate: true });

const missing = computed(() => {
  const native = media.value.every(a => sendsNatively(a.name, props.snap.model));
  const reasons = new Map<string, string>();
  for (const tool of missingMediaTools(media.value.map(a => a.name), setup.report)) {
    if (!native) reasons.set(tool.id, tool.why);
    else if (tool.id === 'ffmpeg') reasons.set(tool.id, 'to resize or convert recordings when needed');
  }
  return (setup.report?.capabilities ?? []).filter(c => !c.installed && c.id &&
    (reasons.has(c.id) || hints.value.includes(c.id))).map(c => ({ ...c, reason: reasons.get(c.id) }));
});
async function review(item: Capability) {
  if (reviewing.value || setup.installing) return;
  const origin = context.value;
  reviewing.value = true;
  error.value = '';
  try {
    const plan = await reviewCapabilities([item]);
    const { ask } = await import('../confirmation');
    if (origin !== context.value || !await ask(plan, { title: `Set up ${item.name}?`, okLabel: 'Install', cancelLabel: 'Not now' })) return;
    const result = await installCapabilities([item]);
    if (result.error) error.value = result.error;
    else showToast(result.notice || `${item.name} is ready`);
  } catch (e) {
    error.value = String(e);
  } finally {
    reviewing.value = false;
  }
}
async function cancel() {
  try { await setupApi.cancel(setup.installing); } catch (e) { error.value = String(e); }
}
</script>

<template>
  <section v-if="!dismissed && relevant && (missing.length || setup.error || reviewing || error)" class="chat-setup" aria-label="Suggested setup">
    <div role="status">
      <p v-if="error || setup.error">{{ error || `Couldn't check setup: ${setup.error}` }}</p>
      <p v-if="reviewing">{{ setup.progress || 'Reviewing setup…' }}</p>
    </div>
    <template v-if="!setup.error">
      <div v-for="item in missing" :key="item.id" class="row">
        <span><strong>{{ item.name }}</strong> {{ item.reason ? `is needed ${item.reason}.` : 'is missing.' }} {{ item.setupBlocker || (item.supported === false ? 'Unavailable on this computer.' : '') }}</span>
        <button v-if="!item.setupBlocker && item.supported !== false" class="btn btn-secondary" :disabled="reviewing || !!setup.installing || setup.loading" @click="review(item)">Set up {{ item.name }}…</button>
      </div>
    </template>
    <div class="row">
      <button v-if="reviewing && setup.installing" class="btn btn-secondary" @click="cancel">Stop setup</button>
      <template v-else-if="!reviewing">
        <button class="btn btn-ghost" :disabled="setup.loading || !!setup.installing" @click="error = ''; checkCapabilities(true)">Check again</button>
        <button class="btn btn-ghost" @click="dismissed = true">Not now</button>
      </template>
    </div>
  </section>
</template>

<style scoped>
.chat-setup { flex: none; max-height: min(24vh, 180px); overflow: auto; padding: var(--space-sm) var(--space-sm-md); background: var(--raised); border: 1px solid var(--border-strong); border-radius: var(--radius-md); font-size: var(--text-sm); overflow-wrap: anywhere; }
.row { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-xs); }
.row + .row { margin-top: var(--space-xs); }
span { flex: 1 1 180px; }
p { margin: 0 0 var(--space-xs); }
</style>
