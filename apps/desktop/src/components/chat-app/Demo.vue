<script setup lang="ts">
import { computed, ref } from 'vue';
import { isTauri } from '@tauri-apps/api/core';
import { snapshot } from '../../bridge';
import type { ChatApp } from '../../chatApp';
import policy from '../../demo.csp?raw';

const props = defineProps<{ app: Extract<ChatApp, { kind: 'demo' }> }>();
// WebView2 injects Wry initialization scripts into child frames too. Fail closed there.
const supported = computed(() => !isTauri() || (!!snapshot.value && snapshot.value.platform !== 'windows'));
const running = ref(false);
const source = computed(() => {
  if (!running.value || !isTauri() || !supported.value) return undefined;
  const bytes = new TextEncoder().encode(props.app.html);
  const encoded = btoa(Array.from(bytes, byte => String.fromCharCode(byte)).join(''))
    .replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  return `dialdemo://localhost/preview?${encoded}`;
});
// Browser preview only. In Desktop the dedicated origin serves the policy as a header so the
// main app can keep its script policy unchanged. Neither frame has a host message bridge.
const srcdoc = computed(() => running.value && !isTauri()
  ? `<!doctype html><meta http-equiv="Content-Security-Policy" content="${policy.trim()}">${props.app.html}`
  : undefined);
</script>

<template>
  <div class="demo">
    <p v-if="!supported">Interactive HTML demos are unavailable in this desktop webview.</p>
    <p v-else-if="!running">This agent-generated demo runs separately from your chat and project.</p>
    <button v-if="supported" type="button" class="btn btn-secondary" @click="running = !running">{{ running ? 'Stop demo' : 'Run demo' }}</button>
    <iframe v-if="running && supported" :title="app.title" :src="source" :srcdoc="srcdoc" sandbox="allow-scripts"
      referrerpolicy="no-referrer" allow="camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'" />
  </div>
</template>

<style scoped>
.demo { padding: var(--space-sm) var(--space-lg) var(--space-md-lg); }
p { color: var(--text-muted); font-size: var(--text-sm); }
iframe { display: block; width: 100%; height: min(360px, 60vh); margin-top: var(--space-sm-md); border: 1px solid var(--border); border-radius: var(--radius-md); background: white; color-scheme: light; }
</style>
