<script setup lang="ts">
// One-shot captures: listen for a few seconds without a console, pin one, and compare the next.
import { computed, ref, watch } from 'vue';
import { invoke } from '@tauri-apps/api/core';
import { boardSignals, compareCaptures } from '../../boardSignals';
import { ENDINGS, quote, UNTRUSTED, type Board, type Ending } from '../../boardConsole';
import { addToPrompt } from '../../workspace';

const props = defineProps<{ board?: Board; baud: number; ending: Ending; live: boolean; locked: boolean }>();
const emit = defineEmits<{ busy: [boolean]; disconnect: [] }>();
type Run = { text: string; bytes: number; capped: boolean; path: string; baud: number };
const last = ref<Run | null>(null), baseline = ref<Run | null>(null);
const busy = ref(false), error = ref(''), command = ref('');
const comparison = computed(() => baseline.value && last.value && last.value !== baseline.value
  ? compareCaptures(baseline.value.text, last.value.text) : null);
// Captures of another device or speed are not comparable.
watch([() => props.board?.path, () => props.baud, () => props.board?.usb_id, () => props.board?.product], () => {
  last.value = null; baseline.value = null; command.value = ''; error.value = '';
});
const canSend = computed(() => !!command.value.trim() && new TextEncoder().encode(command.value + ENDINGS[props.ending]).length <= 512);
async function capture(withLine: boolean) {
  if (!props.board || busy.value || props.locked || props.live || (withLine && !canSend.value)) return;
  const path = props.board.path, baud = props.baud;
  busy.value = true; error.value = ''; emit('busy', true);
  const line = withLine ? { text: command.value, ending: props.ending } : null;
  try { last.value = { ...await invoke<Omit<Run, 'path' | 'baud'>>('board_capture', { path, baud, line }), path, baud }; }
  catch (e) { error.value = String(e); }
  finally { busy.value = false; emit('busy', false); }
}
const signals = computed(() => boardSignals(last.value?.text ?? ''));
function explain() {
  const c = last.value, b = baseline.value;
  if (!c) return;
  const log = (r: Run) => `${r.bytes} bytes${r.capped ? ' (capture limit reached)' : ''}\n${quote(r.text)}`;
  if (b && comparison.value) addToPrompt(`Compare these serial captures from ${c.path} at ${c.baud} baud. What changed? ${UNTRUSTED}\n\nBaseline · ${log(b)}\n\nLatest · ${log(c)}`);
  else addToPrompt(`Explain this serial capture from ${c.path} at ${c.baud} baud. ${UNTRUSTED}\n\n${log(c)}`);
}
</script>

<template>
  <div class="capture">
    <div v-if="!board" class="empty"><strong>No device selected</strong><p>Choose a serial device to capture its output.</p></div>
    <div v-else-if="live" class="empty">
      <strong>The console has the port</strong>
      <p>A capture opens the port on its own for 5 seconds. Disconnect the console to capture, or use the console’s output directly.</p>
      <button :disabled="locked" @click="emit('disconnect')">Disconnect</button>
    </div>
    <template v-else>
      <p v-if="error" class="error" role="alert">{{ error }}</p>
      <p>Listen to the device for 5 seconds, pin the result as a baseline, reproduce a problem, and capture again to see what changed. Each capture opens the port, which can reset some boards.</p>
      <div class="actions">
        <button class="primary" :disabled="busy || locked" @click="capture(false)">{{ busy ? 'Listening…' : 'Capture 5 seconds' }}</button>
      </div>
      <form class="line" @submit.prevent="capture(true)">
        <input v-model="command" type="text" aria-label="Command to send before listening" placeholder="Or send a command and capture the reply" maxlength="512" autocomplete="off" spellcheck="false" :disabled="busy" />
        <button type="submit" :disabled="busy || locked || !canSend">Send</button>
      </form>
      <section v-if="baseline" class="pinned" aria-label="Pinned baseline">
        <div><strong>Baseline pinned</strong> <small>{{ baseline.bytes }} bytes{{ baseline.capped ? ' · limit reached' : '' }}</small></div>
        <button :disabled="busy" @click="baseline = null">Unpin</button>
        <p v-if="!comparison">Reproduce the event, then capture again to compare.</p>
      </section>
    </template>
    <article v-if="comparison" aria-label="Compare captures">
      <h4>Compare captures</h4>
      <template v-if="comparison.difference">
        <p>First different line: <strong>{{ comparison.difference.line }}</strong></p>
        <div class="difference"><small>Baseline</small><code>{{ comparison.difference.before ?? '⟨end of capture⟩' }}</code><small>Latest</small><code>{{ comparison.difference.after ?? '⟨end of capture⟩' }}</code></div>
      </template>
      <p v-else>The captured text lines match.</p>
      <small v-if="comparison.traces.length">Dashed: baseline · Solid: latest · Aligned by sample number</small>
      <figure v-for="s in comparison.traces" :key="s.name"><figcaption>{{ s.name }} <small>{{ s.min }}–{{ s.max }}</small></figcaption><svg viewBox="0 0 100 30" preserveAspectRatio="none" aria-hidden="true"><polyline :points="s.before" class="prior" /><polyline :points="s.after" /></svg></figure>
      <button @click="explain">Add comparison to chat draft</button>
    </article>
    <article v-if="last">
      <h4>Last capture</h4><small>{{ last.path }} · {{ last.baud }} baud · {{ last.bytes }} bytes{{ last.capped ? ' · limit reached' : '' }}</small>
      <template v-if="!comparison"><figure v-for="s in signals" :key="s.name"><figcaption>{{ s.name }} <small>{{ s.min }}–{{ s.max }} · {{ s.count }} samples</small></figcaption><svg viewBox="0 0 100 30" preserveAspectRatio="none" aria-hidden="true"><polyline :points="s.points" /></svg></figure></template>
      <pre v-if="last.text">{{ last.text }}</pre><p v-else>{{ last.bytes ? 'No printable text in this capture.' : 'No bytes received. Check the baud rate and whether the firmware is printing.' }}</p>
      <div class="actions">
        <button v-if="last.text && !baseline" :disabled="busy" @click="baseline = last">Pin as baseline</button>
        <button v-if="last.text && !comparison" @click="explain">Add capture to chat draft</button>
      </div>
    </article>
  </div>
</template>

<style scoped src="./boardBase.css"></style>
<style scoped>
.capture { display: grid; gap: var(--space-sm); min-width: 0; }
.pinned { display: grid; grid-template-columns: 1fr auto; align-items: center; gap: var(--space-xs-sm); padding: var(--space-sm-md); border: 1px solid var(--border-strong); border-radius: var(--radius-md); } .pinned p { grid-column: 1/-1; } .pinned strong { font-size: var(--text-base); }
.difference { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 5px 10px; align-items: baseline; } .difference code { white-space: pre-wrap; overflow-wrap: anywhere; }
figure polyline.prior { stroke: var(--text-muted); stroke-dasharray: 4 3; }
</style>
