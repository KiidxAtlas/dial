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
/** The frame cannot report its own height (it has no channel to the app), so the reader sets it. */
const tall = ref(false);
const running = computed(() => choice.value === 'run' || (choice.value === null && autoStarted.value));
// Uncaught errors from the demo's own scripts (a syntax slip in generated code) show inside the
// frame instead of leaving it blank. WebKit may redact the script's origin and exception in
// sandboxed frames. In that case accept only the generic error, never other scripts' details.
const REPORT_ERRORS = `<script>addEventListener('error',e=>{`
  + `if(e.filename!==location.href&&!(e.filename===''&&e.message==='Script error.'&&e.error===null))return;`
  + `let p=document.getElementById('dial-demo-errors');`
  + `if(!p){p=document.createElement('pre');p.id='dial-demo-errors';p.style.cssText='position:fixed;inset:auto 0 0;z-index:2147483647;max-height:50%;overflow:auto;margin:0;padding:6px 8px;background:#fde8e6;color:#8a1c12;font:12px ui-monospace,monospace;white-space:pre-wrap';`
  + `(document.body||document.documentElement).append(p)}p.textContent+=(p.textContent?'\\n':'')+'Demo error: '+(e.message||'script failed')})<\/script>`;
// WebKit can prefer the OS scheme inside sandboxed frames. Capture Dial's scheme on
// launch; changing the iframe URL mid-demo would reset the reader's interaction.
const page = computed(() => {
  if (!running.value) return '';
  const scheme = document.documentElement.dataset.theme === 'light' ? 'light' : 'dark';
  const defaults = `<style>:where(html){color-scheme:${scheme};background:Canvas;color:CanvasText}:where(body){font:14px/1.5 system-ui,sans-serif}</style>`;
  return defaults + REPORT_ERRORS + props.app.html;
});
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
  <div ref="root" class="demo" :class="{ tall }">
    <header>
      <strong>{{ app.title }}</strong>
      <button v-if="running && supported" type="button" class="size" :aria-pressed="tall" @click="tall = !tall">{{ tall ? 'Shorter' : 'Taller' }}</button>
      <button v-if="supported" type="button" @click="choice = running ? 'stop' : 'run'">
        <span aria-hidden="true" :class="{ playing: running }"></span>{{ running ? 'Stop demo' : 'Run demo' }}
      </button>
    </header>
    <p v-if="!supported">Interactive HTML demos are unavailable in this desktop webview.</p>
    <p v-else-if="!running && (motionReduced || choice === 'stop')">This agent-generated demo runs separately from your chat and project.</p>
    <iframe v-if="running && supported" :title="app.title" :src="source" :srcdoc="srcdoc" sandbox="allow-scripts"
      referrerpolicy="no-referrer" allow="camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'" />
    <!-- Reserve autoplay space before intersection so starting the frame cannot push earlier cards off screen. -->
    <div v-else-if="supported && !motionReduced && !choice" class="placeholder" aria-hidden="true" />
  </div>
</template>

<style scoped>
.demo { padding: 0 var(--space-md) var(--space-md); }
header { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); padding: var(--space-sm-md) var(--space-xs); }
strong { font-size: var(--text-base); color: var(--text-strong); overflow-wrap: anywhere; }
button { flex: none; display: flex; align-items: center; gap: var(--space-xs-sm); padding: 6px 9px; border-radius: var(--radius-sm); font-size: var(--text-xs); color: var(--text-muted); }
button:hover { background: var(--hover); color: var(--text); }
button span { border: 5px solid transparent; border-left: 8px solid var(--accent); border-right: none; }
button .playing { border: none; width: 8px; height: 8px; background: currentColor; border-radius: 2px; }
p { color: var(--text-muted); font-size: var(--text-sm); }
iframe, .placeholder { display: block; width: 100%; height: min(280px, 45vh); border: 1px solid var(--border); border-radius: var(--radius-md); }
.tall iframe { height: min(560px, 70vh); }
iframe { transition: height var(--dur-slow) var(--ease-in-out); }
.size { margin-inline-start: auto; }
@media (prefers-reduced-motion: reduce) { iframe { transition: none; } }
iframe { background: var(--bg); color-scheme: inherit; }
.placeholder { background: var(--hover); }
</style>
