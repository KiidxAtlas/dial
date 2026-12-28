<script setup lang="ts">
import LivePreview from './LivePreview.vue';
import LiveProgressOptions from './LiveProgressOptions.vue';
import type { useLiveProgress, useLiveSession } from './liveSession';
import { liveModes, type LiveMode } from './liveInstructions';
import type { View } from './widgetTransport';

const { session, progress } = defineProps<{
  view: View;
  session: ReturnType<typeof useLiveSession>;
  progress: ReturnType<typeof useLiveProgress>;
  canShare: boolean;
  canCapture: boolean;
  screenChange: boolean;
  pttAvailable: boolean;
  voiceBusy: boolean;
}>();
const emit = defineEmits<{ togglePtt: [] }>();
const liveMode = defineModel<LiveMode>({ required: true });
const { active: sharing, remote, consent, changeHints, opening, frame, annotation, provisional, source } = session;
const { automatic, follow, stream, streaming, canPause, label: progressLabel, checking, canCheck, pause, checkProgress, autoCheck } = progress;
</script>

<template>
  <div v-if="consent && !remote" class="live-consent" role="group" aria-label="Dial Live">
    <strong>Share with {{ view.model || 'your Companion model' }}</strong>
    <div class="live-modes"><button v-for="(_, name) in liveModes" :key="name" type="button" class="btn btn-secondary" :aria-pressed="liveMode === name" @click="liveMode = name">{{ name }}</button></div>
    <p>{{ liveModes[liveMode] }} {{ liveMode === 'Collaborate' ? 'Mic: ordinary permissions, snapshots on speech where supported.' : 'Mic off.' }}</p>
    <p>Sent screenshots are saved and may go to a remote model. Stop Live or Esc ends sharing.</p>
    <LiveProgressOptions v-model:automatic="automatic" v-model:follow="follow" v-model:stream="stream" :mode="liveMode" :picker="session.available" />
    <label v-if="session.available && screenChange" class="change-hints">
      <input v-model="changeHints" type="checkbox" />
      <span>Use local Omni for this share. Compare before/after previews locally when a picker target changes.</span>
    </label>
    <div class="live-sources">
      <button v-if="session.available" class="btn btn-secondary" :disabled="!canShare" @click="session.start('picker')">Choose source</button>
      <button v-if="canCapture" class="btn btn-secondary" :disabled="!canShare" @click="session.start('display')">Share main display</button>
      <span v-if="!session.available && !canCapture">Screen sharing unavailable in this webview.</span>
      <button class="btn btn-secondary" @click="consent = false">Cancel</button>
    </div>
  </div>
  <div v-if="sharing" class="live-strip">
    <span role="status">{{ liveMode }} · {{ opening ? 'Connecting…' : source === 'display' ? 'Main display' : 'Selected source' }} · {{ progressLabel || (!view.voice ? 'Snapshot on send' : view.live?.utteranceImages ? 'Snapshot on speech' : 'Voice without screen') }}</span>
    <div v-if="pttAvailable">
      <button class="btn btn-secondary" type="button" :aria-pressed="!!view.pttArmed"
        :disabled="!view.pttArmed && (!!view.voice || voiceBusy || checking)" @click="emit('togglePtt')">
        {{ view.pttArmed ? 'Disable' : 'Enable' }} global hold to talk · Ctrl/⌘ Alt Shift V
      </button>
      <span v-if="view.pttHeld" role="status">Release to finish speaking</span>
    </div>
    <LivePreview :frame="frame" :reply="annotation" :provisional="provisional" :preview="session.preview.value" :observe-changes="streaming"
      :classify="changeHints ? session.classifyChange : undefined" @changed="autoCheck" />
    <button v-if="canPause" type="button" class="btn btn-secondary" @click="pause">Pause checks</button>
    <button v-if="canCheck" type="button" class="btn btn-secondary" title="Send a fresh screenshot for guidance without tools" @click="checkProgress()">Check progress</button>
  </div>
</template>

<style scoped>
.live-strip, .live-consent { max-height: 42vh; overflow: auto; flex: none; background: var(--surface); border-radius: var(--radius-md); padding: 8px; font-size: var(--text-sm); }
.live-strip { max-height: 50vh; text-align: center; color: var(--text-muted); }
.live-consent { max-height: 65vh; padding-bottom: 0; }
.live-sources { position: sticky; bottom: 0; padding: 4px 0; background: var(--surface); }
.live-sources button.btn { padding: 4px 6px; font-size: var(--text-xs); }
.live-consent .live-modes button { padding: 4px 7px; font-size: var(--text-xs); }
.live-consent p { margin: 6px 0; line-height: 1.4; }
.live-consent button { margin: 2px; }
.live-modes { display: flex; flex-wrap: wrap; margin-top: 4px; }
.live-modes button[aria-pressed='true'] { background: var(--text); color: var(--surface); }
.live-strip .btn { margin: 2px; }
.change-hints { display: flex; align-items: start; gap: 6px; margin-bottom: 6px; line-height: 1.4; }
</style>
<style scoped src="./widgetControls.css"></style>
