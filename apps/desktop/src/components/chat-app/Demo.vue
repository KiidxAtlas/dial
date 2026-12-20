<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { isTauri } from '@tauri-apps/api/core';
import { snapshot } from '../../bridge';
import type { ChatApp } from '../../chatApp';
import { motionReduced, useOnScreen } from '../../autoplay';
import policy from '../../demo.csp?raw';

const props = defineProps<{ app: Extract<ChatApp, { kind: 'demo' }> }>();
// WebView2 injects Wry initialization scripts into child frames too. Fail closed there.
const supported = computed(() => !isTauri() || (!!snapshot.value && snapshot.value.platform !== 'windows'));
// A demo starts by itself the first time it comes on screen, unless the system asks to reduce
// motion, and then keeps running. Once the reader runs or stops it, their choice wins.
const root = ref<HTMLElement | null>(null);
const onScreen = useOnScreen(root);
const choice = ref<'run' | 'stop' | null>(null);
const autoStarted = ref(false);
watch([onScreen, motionReduced], ([on, reduced]) => {
  if (on && !reduced) autoStarted.value = true;
});
const running = computed(() => choice.value === 'run' || (choice.value === null && autoStarted.value));
// Uncaught errors from the demo's own scripts (a syntax slip in generated code) show inside the
// frame instead of leaving it blank. WebKit may redact the script's origin and exception in
// sandboxed frames. In that case accept only the generic error, never other scripts' details.
const REPORT_ERRORS = `<script>addEventListener('error',e=>{`
  + `if(e.filename!==location.href&&!(e.filename===''&&e.message==='Script error.'&&e.error===null))return;`
  + `let p=document.getElementById('dial-demo-errors');`
  + `if(!p){p=document.createElement('pre');p.id='dial-demo-errors';p.style.cssText='position:fixed;inset:auto 0 0;z-index:2147483647;max-height:50%;overflow:auto;margin:0;padding:6px 8px;background:#fde8e6;color:#8a1c12;font:12px ui-monospace,monospace;white-space:pre-wrap';`
  + `(document.body||document.documentElement).append(p)}p.textContent+=(p.textContent?'\\n':'')+'Demo error: '+(e.message||'script failed')})<\/script>`;
const page = computed(() => REPORT_ERRORS + props.app.html);
const source = computed(() => {
  if (!running.value || !isTauri() || !supported.value) return undefined;
  const bytes = new TextEncoder().encode(page.value);
  const encoded = btoa(Array.from(bytes, byte => String.fromCharCode(byte)).join(''))
    .replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  return `dialdemo://localhost/preview?${encoded}`;
});
// Browser preview only. In Desktop the dedicated origin serves the policy as a header so the
// main app can keep its script policy unchanged. Neither frame has a host message bridge.
const srcdoc = computed(() => running.value && !isTauri()
  ? `<!doctype html><meta http-equiv="Content-Security-Policy" content="${policy.trim()}">${page.value}`
  : undefined);
</script>

<template>
  <div ref="root" class="demo">
    <p v-if="!supported">Interactive HTML demos are unavailable in this desktop webview.</p>
    <p v-else-if="!running && (motionReduced || choice === 'stop')">This agent-generated demo runs separately from your chat and project.</p>
    <button v-if="supported" type="button" class="btn btn-secondary" @click="choice = running ? 'stop' : 'run'">{{ running ? 'Stop demo' : 'Run demo' }}</button>
    <iframe v-if="running && supported" :title="app.title" :src="source" :srcdoc="srcdoc" sandbox="allow-scripts"
      referrerpolicy="no-referrer" allow="camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'" />
    <!-- Reserve autoplay space before intersection so starting the frame cannot push earlier cards off screen. -->
    <div v-else-if="supported && !motionReduced && !choice" class="placeholder" aria-hidden="true" />
  </div>
</template>

<style scoped>
.demo { padding: var(--space-sm) var(--space-lg) var(--space-md-lg); }
p { color: var(--text-muted); font-size: var(--text-sm); }
iframe, .placeholder { display: block; width: 100%; height: min(360px, 60vh); margin-top: var(--space-sm-md); border: 1px solid var(--border); border-radius: var(--radius-md); }
iframe { background: white; color-scheme: light; }
.placeholder { background: var(--hover); }
</style>
