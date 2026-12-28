<script setup lang="ts">
import { waitingForMic } from '../voiceSignal';
import { computed, nextTick, ref, watch } from 'vue';
import { engine, showToast, capturePaused as paused } from '../bridge';
import { engineCall } from '../engineTools';
import { refreshReplay, replayStatus } from '../replay';
import { readSettings } from '../roles';
import { focusComposer } from '../ui';
import { useLiveLease } from '../features/companion/liveLease';
import type { OpenSnapshot } from '../types';
import HearingGuidance from './HearingGuidance.vue';
import Icon from './Icon.vue';

const props = defineProps<{ snap: OpenSnapshot }>();
const anchor = ref<HTMLElement>();
const trigger = ref<HTMLButtonElement>();
const open = ref(false);
const busy = ref(false);
const problem = ref('');
const computer = ref<boolean>();
const recognition = ref('Unknown');
const root = computed(() => props.snap.workspace.root);
const live = computed(() => props.snap.connection.state === 'live');
const replay = computed(() => live.value ? replayStatus.value[root.value] : undefined);
const voice = computed(() => props.snap.voice);
const wake = computed(() => voice.value.wakeWord && voice.value.listening
  ? voice.value.wakeActive ? 'active' : 'standby' : voice.value.companionWake);
const controlling = computed(() => props.snap.entries.some(entry => entry.kind === 'tool'
  && entry.state === 'running' && /^(desktop|computer)$/i.test(entry.label)));
// Observe only: this never acquires the lease, so any Live share, in this window or another, is remote to it.
const { remote: sharing } = useLiveLease('Chat', () => {});
/** Everything in use now, in the order the panel lists it. */
const inUse = computed(() => {
  const names: string[] = [];
  if (sharing.value) names.push('screen sharing');
  if (replay.value?.recording) names.push('screen replay');
  if (voice.value.listening || waitingForMic(voice.value) || wake.value) names.push('microphone');
  if (controlling.value) names.push('computer control');
  return names;
});
const active = computed(() => inUse.value.length > 0);
/** Shown only while something captures, is paused or failed. The composer menu opens it otherwise. */
const relevant = computed(() => active.value || !!pauseRequested.value || !!problem.value);
function show() {
  open.value = true;
  void nextTick(() => trigger.value?.focus());
}
function dismiss() {
  open.value = false;
  if (relevant.value) trigger.value?.focus();
  else focusComposer();
}
defineExpose({ show });
const pauseRequested = computed(() => paused.value ?? replay.value?.capture_paused);
const summary = computed(() => problem.value || (busy.value ? 'Changing capture…' : active.value ? `In use: ${inUse.value.join(', ')}`
  : pauseRequested.value ? 'Capture pause requested' : 'Capture privacy'));
function audio(enabled?: boolean, error?: string | null, seconds?: number) {
  if (!replay.value) return 'Unknown';
  if (!replay.value.recording) return 'Off';
  if (enabled === undefined) return 'Unknown';
  if (!enabled) return 'Off';
  return error ? 'Unavailable' : seconds ? 'Recording' : 'Waiting for audio';
}
// An opening read can outlive a local toggle or another window's privacy event.
let pauseRevision = 0;
watch([paused, busy], () => { pauseRevision++; }, { flush: 'sync' });
watch([open, root, live, () => props.snap.engineId], ([shown, project, connected], _, cleanup) => {
  let current = true;
  const outside = (e: Event) => { if (!anchor.value?.contains(e.target as Node)) open.value = false; };
  cleanup(() => {
    current = false;
    document.removeEventListener('pointerdown', outside);
    document.removeEventListener('focusin', outside);
  });
  if (!shown) return;
  document.addEventListener('pointerdown', outside);
  document.addEventListener('focusin', outside);
  const revision = pauseRevision;
  if (!busy.value) void engine.capturePaused().then(value => {
    if (current && revision === pauseRevision) paused.value = value;
  }).catch(() => {});
  computer.value = undefined;
  recognition.value = 'Unknown';
  if (!connected) return;
  void refreshReplay(project);
  void engineCall<{ enabled: boolean }>('computer_status', {}, project).then(status => {
    if (current) computer.value = status.enabled;
  }).catch(() => {});
  void readSettings(project).then(settings => {
    if (!current) return;
    const backend = settings.get('voice.stt.backend');
    recognition.value = backend === 'auto' ? 'Auto · may use remote OpenAI'
      : backend === 'openai' ? 'Remote · OpenAI'
      : backend === 'whisper-cpp' || backend === 'mlx-whisper' ? `Local · ${backend}` : 'Unknown';
  }).catch(() => {});
});
watch(paused, () => {
  if (live.value) void refreshReplay(root.value);
});
async function changePause(next: boolean) {
  if (busy.value) return;
  busy.value = true;
  problem.value = '';
  try {
    const revision = pauseRevision;
    await engine.setCapturePaused(next);
    // A privacy event (including another window's decision) may precede the reply.
    if (revision === pauseRevision) paused.value = next;
  } catch (error) {
    problem.value = `${next ? 'Pause' : 'Resume'} not confirmed in this window. ${error}`;
    showToast(problem.value);
    const revision = pauseRevision;
    const status = await engine.capturePaused().catch(() => undefined);
    if (revision === pauseRevision) paused.value = status;
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div v-show="relevant || open" ref="anchor" class="privacy" @keydown.esc.stop="dismiss">
    <button ref="trigger" type="button" class="privacy-trigger" :class="{ active, paused: pauseRequested, problem }"
      aria-label="Capture privacy" :aria-expanded="open" :title="summary" @click.stop="open = !open">
      <Icon name="privacy" :size="16" />
    </button>
    <section v-if="open" class="privacy-panel" aria-label="Capture privacy">
      <header><strong>Capture privacy</strong>
        <button type="button" class="btn btn-secondary" :disabled="busy" @click="changePause(!pauseRequested)">
          {{ busy ? 'Updating…' : pauseRequested ? 'Resume capture' : 'Pause all capture' }}
        </button>
      </header>
      <p v-if="problem" role="alert">{{ problem }}</p>
      <p>Pause stops Live screen sharing, Desktop voice, wake standby and replay across projects and clears replay history. Resume restores saved replay and wake settings. Other windows sync separately. Tasks and computer tools continue.</p>
      <strong>This chat and project</strong>
      <dl>
        <dt>Screen sharing</dt><dd>{{ sharing ? `Sharing · ${sharing.surface}` : 'Off' }}</dd>
        <dt>Screen replay</dt><dd>{{ !replay ? 'Unknown' : replay.capture_paused ? 'Paused' : replay.error ? 'Unavailable' : replay.recording ? 'Recording' : 'Off' }}</dd>
        <dt>System audio</dt><dd>{{ audio(replay?.audio, replay?.audio_error, replay?.audio_secs) }}</dd>
        <dt>Replay microphone</dt><dd>{{ audio(replay?.microphone, replay?.microphone_error, replay?.microphone_secs) }}</dd>
        <dt>Voice microphone</dt><dd>{{ waitingForMic(voice) ?? (voice.listening || wake ? 'Listening' : voice.phase === 'paused' ? 'Paused' : 'Not listening') }}</dd>
        <dt>Wake word</dt><dd>{{ wake === 'active' ? 'Heard · local' : wake ? 'Standby · local' : 'Not listening' }}</dd>
        <dt>Recognition setting</dt><dd>{{ recognition }}</dd>
        <dt>Computer control</dt><dd>{{ controlling ? 'Running' : computer == null ? 'Unknown' : computer ? 'Enabled' : 'Disabled in settings' }}</dd>
      </dl>
      <HearingGuidance :snap="snap" @drafted="open = false" />
    </section>
  </div>
</template>

<style scoped>
.privacy { position: relative; }
.privacy-trigger { display: grid; place-items: center; width: 28px; height: 28px; border-radius: var(--radius-sm); color: var(--text-muted); }
.privacy-trigger:hover, .privacy-trigger[aria-expanded=true] { background: var(--hover); color: var(--text); }
.privacy-trigger.paused { color: var(--accent); }
.privacy-trigger.active, .privacy-trigger.problem { position: relative; color: var(--warning); }
.privacy-trigger.active::after, .privacy-trigger.problem::after {
  content: ""; position: absolute; top: 5px; right: 5px; width: 5px; height: 5px; border-radius: 50%;
  background: var(--warning); box-shadow: 0 0 0 2px var(--glass, var(--surface));
}
.privacy-trigger.active:hover, .privacy-trigger.problem:hover { background: color-mix(in srgb, var(--warning) 12%, transparent); color: var(--warning); }
.privacy-panel {
  position: absolute; right: -36px; bottom: calc(100% + var(--pop-gap)); z-index: var(--z-popover);
  width: min(352px, calc(100vw - 32px)); max-height: min(70vh, 540px); overflow-y: auto;
  border-radius: var(--radius-md); background: var(--raised); box-shadow: var(--shadow-pop);
  padding: 14px; color: var(--text); font-size: var(--text-sm); line-height: 1.45; white-space: normal;
}
header { display: flex; align-items: center; justify-content: space-between; }
p, dt { color: var(--text-muted); }
p { margin: 8px 0 12px; }
p[role=alert] { color: var(--warning); }
dl { display: grid; grid-template-columns: auto 1fr; gap: 4px 8px; margin: 6px 0 12px; }
dd { margin: 0; text-align: right; }
</style>
