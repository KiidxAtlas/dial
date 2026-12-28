<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { settings, settingsPage, type ProviderAccount } from '../bridge';
import { sameSessionWorker } from '../draftInput';
import { applySettingsChange, engineCall, readable, settingsApplyNote } from '../engineTools';
import type { OpenSnapshot } from '../types';

const props = defineProps<{ snap: OpenSnapshot }>();
const official = 'https://api.anthropic.com/v1';
const billing = computed(() => {
  const row = settingsPage.value?.settings.find(s => s.key === 'providers');
  if (!row) return null;
  const table = row.value ?? (row.modified ? null : {});
  if (!table || typeof table !== 'object' || Array.isArray(table)) return null;
  const spec = 'anthropic' in table ? table.anthropic : undefined;
  if (spec !== undefined && (!spec || typeof spec !== 'object' || !('base_url' in spec) || spec.base_url !== official ||
    ('protocol' in spec && spec.protocol && spec.protocol !== 'anthropic') ||
    ('headers' in spec && spec.headers && Object.keys(spec.headers).length))) return null;
  const method = spec && 'auth' in spec ? spec.auth : 'auto';
  if (method !== 'auto' && method !== 'oauth' && method !== 'api-key') return null;
  const scope = row.leafSources?.['anthropic.auth'] ?? row.memberSources?.anthropic ?? 'global';
  return { method, scope, configured: !!spec };
});
// The worker's local sign-in state predicts Auto's route, not the credential used on a past turn.
const autoRoute = ref('Checking Claude sign-in…');
watch(() => billing.value?.method, async (method, _, onCleanup) => {
  if (method !== 'auto') return;
  let current = true;
  onCleanup(() => { current = false; });
  autoRoute.value = 'Checking Claude sign-in…';
  const target = props.snap;
  try {
    const reply = await engineCall<{ providers: ProviderAccount[] }>('auth_providers', {}, target.workspace.root,
      { engineId: target.engineId, sessionId: target.sessionId });
    const signedIn = reply.providers?.find(provider => provider.provider === 'anthropic')?.signed_in;
    if (typeof signedIn !== 'boolean') throw new Error('No sign-in status');
    if (current) autoRoute.value = signedIn ? 'Claude subscription (signed in)' : 'Anthropic API key required (no sign-in detected)';
  } catch {
    if (current) autoRoute.value = 'Sign-in unknown. Check Providers before sending.';
  }
}, { immediate: true });
const savedLabel = computed(() => {
  switch (billing.value?.method) {
    case 'oauth': return 'Claude subscription';
    case 'api-key': return 'Anthropic API key';
    default: return `Auto · ${autoRoute.value}`;
  }
});
const draft = ref('');
const busy = ref(false);
const notice = ref('');
watch(() => billing.value?.method, method => { draft.value = method ?? ''; }, { immediate: true });

async function save() {
  const target = props.snap;
  const choice = billing.value;
  const method = draft.value;
  if (!choice || busy.value || target.turnRunning || method === choice.method) return;
  busy.value = true;
  notice.value = '';
  try {
    // Never round-trip the redacted provider table. A new provider also needs its URL.
    const change = choice.configured
      ? { key: 'providers.anthropic.auth', value: method }
      : { key: 'providers.anthropic', value: { base_url: official, auth: method } };
    const reply = await engineCall('set_setting', { ...change, scope: choice.scope }, target.workspace.root,
      { engineId: target.engineId, sessionId: target.sessionId });
    if (reply.saved !== true) throw new Error('Dial did not confirm the save.');
    if (!sameSessionWorker(props.snap, target)) return;
    const outcome = await applySettingsChange(target);
    const refreshed = await settings.refresh(target);
    notice.value = refreshed && billing.value?.method === method
      ? `Saved.${settingsApplyNote(outcome)}` : 'Saved, but could not verify the billing setting. Check before sending.';
  } catch (error) {
    notice.value = readable(error);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div v-if="billing" class="billing">
    <div class="saved">Saved billing: {{ savedLabel }}</div>
    <label>Billing · {{ billing.scope === 'project' ? 'This project' : 'Everywhere' }}
      <select v-model="draft" class="s-select" aria-label="Anthropic billing" :disabled="busy || snap.turnRunning" @change="notice = ''">
        <option value="auto">Auto (sign-in first)</option>
        <option value="oauth">Claude subscription</option>
        <option value="api-key">Anthropic API key</option>
      </select>
    </label>
    <button v-if="draft !== billing.method || busy" class="btn btn-secondary" :disabled="busy || snap.turnRunning" @click="save">{{ busy ? 'Saving…' : 'Save' }}</button>
    <div v-if="notice || snap.turnRunning || draft !== billing.method" role="status">
      {{ notice || (snap.turnRunning ? 'Wait for the turn to finish to switch billing.' : draft === 'oauth' ? 'Unofficial integration. Subscription use may violate Anthropic’s terms.' : draft === 'api-key' ? 'API usage is billed separately.' : 'Uses an API key if signed out.') }}
    </div>
  </div>
</template>

<style scoped>
.billing, label { display: flex; align-items: center; flex-wrap: wrap; gap: var(--space-sm); }
.billing { align-items: flex-end; padding: 0 var(--space-lg) var(--space-sm); font-size: var(--text-xs); color: var(--text-muted); }
label { flex: 1; justify-content: space-between; }
.saved, [role=status] { width: 100%; overflow-wrap: anywhere; }
</style>
