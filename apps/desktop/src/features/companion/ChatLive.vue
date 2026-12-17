<script setup lang="ts">
import { computed, onScopeDispose, ref, watch } from 'vue';
import { capturePaused, engine, showToast } from '../../bridge';
import type { OpenSnapshot } from '../../types';
import { useLiveSession, useLiveProgress } from './liveSession';
import { idle, type View } from './widgetTransport';
import LivePreview from './LivePreview.vue';
import { liveModes as modes, progressCheck, restrictTools } from './liveInstructions';
import { stopTurn } from '../../queue';
import LiveProgressOptions from './LiveProgressOptions.vue';
import Icon from '../../components/Icon.vue';
import GuestClick from './GuestClick.vue';
import { useLiveGuest } from './liveGuest';
import { guestHint } from './liveInstructions';

const props = defineProps<{ snap: OpenSnapshot; blocked: boolean; draftBusy: boolean }>();
const mode = ref<keyof typeof modes>('Guide');
const speech = computed(() => mode.value === 'Collaborate');
const status = ref('');
watch(status, message => { if (message) showToast(message); });
const scope = computed(() => ({ workspaceRoot: props.snap.workspace.root, sessionId: props.snap.sessionId, engineId: props.snap.engineId }));
const view = computed<View>(() => {
  const { engineId, entries, model, voice, turnRunning, connection, historyLoading } = props.snap;
  // A completion notice can follow the final assistant entry in the same snapshot.
  let index = entries.length - 1;
  while (index >= 0 && entries[index].kind === 'notice') index--;
  const last = entries[index];
  return {
    generation: engineId ?? null, revision: entries.length, project: JSON.stringify(scope.value),
    expanded: !props.blocked && !historyLoading && connection.state === 'live' && model?.acceptsImages !== false && (speech.value || voice.phase === 'off'),
    capturePaused: capturePaused.value !== false, model: JSON.stringify([model?.provider, model?.modelId]),
    voice: voice.phase === 'off' ? null : voice.phase,
    live: { ...idle, working: turnRunning, hearingId: voice.hearingId, utteranceImages: speech.value && voice.utteranceImages, wakeWord: voice.wakeWord,
      partial: last?.kind === 'assistant' && last.streaming && !last.abandoned ? last.text : null },
    reply: !turnRunning && last?.kind === 'assistant' && !last.abandoned && !last.streaming ? [index, last.text] : null,
  };
});
const guest = useLiveGuest(() => props.snap, showToast);
const { target, clicking, run } = guest;
const session = useLiveSession(view, {
  guestFrame: guest.capture,
  capture: () => engine.liveSnapshot(scope.value),
  screenChange: (_, before, after) => engine.liveChange(scope.value, before, after),
  async voice(_, images) {
    const frame = images?.[0];
    if (frame?.utteranceId) await engine.liveSpeech(props.snap, frame.data, frame.utteranceId);
  },
}, () => crypto.randomUUID(), status, 'Chat');
const { active, opening, remote, consent, changeHints, frame, annotation, provisional, preview, source } = session;
watch(source, next => { if (next !== 'guest') guest.reset(); }, { flush: 'sync' });
const guestActive = computed(() => source.value === 'guest');
const livePreview = ref<InstanceType<typeof LivePreview>>();
const canStart = computed(() => view.value.expanded && !view.value.voice && !view.value.capturePaused && !props.snap.turnRunning && !!scope.value.sessionId && scope.value.engineId != null);
if (capturePaused.value === undefined) void engine.capturePaused().then(paused => { capturePaused.value ??= paused; }).catch(error => showToast(String(error)));
watch(remote, owner => { if (owner) consent.value = false; });
const { automatic, follow, stream, streaming, canPause, label, busy, canCheck, arm, pause, checkProgress, autoCheck } = useLiveProgress(
  session, view, mode, () => !props.draftBusy && props.snap.canSend,
  (frame, hint, current) => engine.send(progressCheck, [], scope.value, {
    frame, guide: true, instruction: `${modes.Guide} ${hint}`, current,
  }), status,
);
function takeOver() {
  const snap = props.snap;
  session.end();
  if (snap.turnRunning) void stopTurn(snap);
}
function toggle() {
  if (remote.value) return session.stopRemote();
  if (active.value || consent.value) return session.end();
  if (canStart.value) { mode.value = 'Guide'; consent.value = true; }
}
function key(event: KeyboardEvent) {
  if (event.key !== 'Escape' || (!active.value && !consent.value)) return;
  event.preventDefault();
  event.stopImmediatePropagation();
  if (active.value) takeOver();
  else session.end();
}
window.addEventListener('keydown', key, true);
onScopeDispose(() => window.removeEventListener('keydown', key, true));
async function send(...[text, attachments, destination]: Parameters<typeof engine.send>) {
  const generation = view.value.generation;
  if (generation === null || busy.value || !active.value) return false;
  pause();
  try {
    return await session.send(text, generation, async (data, hint, current) => {
      arm();
      if (guestActive.value) return guest.submit(text, () => engine.send(text, attachments, destination, {
        frame: data, current, guide: true, instruction: guestHint,
      }));
      const accepted = await engine.send(text, attachments, destination, {
        frame: data, current, guide: restrictTools(mode.value), instruction: `${modes[mode.value]} ${hint}`,
      });
      if (!accepted && current()) pause();
      return accepted;
    });
  } catch (error) {
    pause();
    if (active.value) showToast(String(error));
    return false;
  }
}
const open = computed(() => !!(active.value || consent.value || remote.value));
defineExpose({ active, opening: computed(() => busy.value || clicking.value), speech, send, open, canStart, toggle });
</script>

<template>
  <section v-if="open" class="chat-live" :class="{ compact: active }" aria-label="Dial Live" @click.stop>
    <div class="header">
      <LivePreview v-if="active" ref="livePreview" compact :frame="frame" :reply="annotation" :provisional="provisional" :preview="preview" :observe-changes="streaming" :classify="changeHints ? session.classifyChange : undefined" @changed="autoCheck" />
      <button v-if="active" type="button" class="details" :disabled="!frame && !preview"
        :aria-expanded="!!livePreview?.expanded" @click="livePreview?.toggle()">
        <strong class="live-label">Live · {{ guestActive ? 'App guest' : mode }}</strong>
        <span>{{ opening ? 'Connecting…' : guestActive ? `${run?.guestTarget} · ${run?.runId}` : source === 'picker' ? 'Selected source' : 'Main display' }}</span>
        <span>{{ label || (view.voice ? view.live?.utteranceImages ? 'Snapshot on speech' : 'Voice without screen' : 'Snapshot on send') }}</span>
        <Icon v-if="frame || preview" name="chevronDown" :size="13" />
      </button>
      <strong v-else-if="consent">Share with {{ snap.model?.label || 'this chat' }}</strong>
      <GuestClick v-if="target" :key="`${target.frame.token}:${target.x}:${target.y}:${target.draft}`" :target="target" @approve="guest.approve" />
      <button v-if="canPause" type="button" class="btn btn-secondary" @click="pause">Pause checks</button>
      <button v-if="canCheck" type="button" class="btn btn-secondary" title="Send a fresh screenshot for guidance without tools" @click="checkProgress()">Check progress</button>
      <button v-if="active && snap.turnRunning" type="button" class="btn btn-secondary sharing" @click="takeOver">Take over</button>
      <button type="button" class="btn btn-secondary" :class="{ sharing: active || remote }" @click="toggle">
        {{ remote ? `Stop Live · ${remote.surface}` : active ? 'Stop Live' : 'Cancel' }}
      </button>
    </div>
    <template v-if="consent && !remote">
      <div class="line"><button v-for="(_, name) in modes" :key="name" class="btn btn-secondary" :aria-pressed="mode === name" @click="mode = name">{{ name }}</button></div>
      <p>{{ modes[mode] }} {{ speech ? 'Voice uses normal permissions. Starting the mic also shares snapshots on speech where supported.' : 'Starting voice ends this share.' }}</p>
      <p>Dial saves screenshots on send{{ speech ? ' or speech' : '' }}. They can enter history and go to a remote model. Stop Live ends sharing. Esc also requests cancellation of the running turn. Neither stops the mic.</p>
      <LiveProgressOptions v-model:automatic="automatic" v-model:follow="follow" v-model:stream="stream" :mode="mode" :picker="session.available" />
      <label v-if="session.available"><input v-model="changeHints" type="checkbox"> Use local Omni for this picker share. Send before and after previews to the local Decision model when a target becomes stale.</label>
      <div class="line">
        <button v-if="session.available" class="btn btn-primary" :disabled="!canStart" @click="session.start('picker')">Choose source</button>
        <button v-if="snap.platform === 'macos'" class="btn btn-secondary" :disabled="!canStart" @click="session.start('display')">Share main display</button>
        <span v-if="!session.available && snap.platform !== 'macos'">Screen sharing unavailable in this webview.</span>
      </div>
      <div v-if="mode === 'Guide'" class="line">
        <button type="button" class="btn btn-secondary" :disabled="!canStart" @click="session.start('guest')">Use App guest</button>
        <span>Running guest with Agent access only. No auto-checks or model tools. Review each click, even mid-answer.</span>
      </div>
    </template>
  </section>
</template>

<style scoped>
.chat-live {
  margin: -6px 0 10px -8px;
  padding: 6px 10px;
  background: var(--hover);
  border-radius: var(--radius-md);
  max-height: 42vh;
  overflow: auto;
  cursor: default;
  font-size: var(--text-sm);
}
.header { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
.header button.btn { margin-left: auto; }
.chat-live.compact { padding: 3px 6px; margin-bottom: 6px; }
.compact .header { gap: 6px; }
.details {
  display: flex;
  flex: 1 1 150px;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px 10px;
  padding: 4px;
  color: var(--text-muted);
  font-size: var(--text-xs);
  line-height: 1.4;
}
.details:hover { color: var(--text); }
.details[aria-expanded='true'] :deep(svg) { transform: rotate(180deg); }
.compact .sharing { padding: 3px 8px; font-size: var(--text-xs); }
.live-label { display: flex; align-items: center; gap: 6px; color: var(--text); }
.live-label::before { content: ''; width: 7px; height: 7px; border-radius: 50%; background: var(--success); }
.header + .line { margin-top: 8px; }
@media (prefers-reduced-motion: no-preference) {
  .chat-live { animation: rise var(--dur-base) var(--ease); }
}
.line { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
.line + .line, label + .line { margin-top: 8px; }
p { margin: 6px 0; line-height: 1.4; }
label { display: flex; gap: 6px; align-items: baseline; }
.sharing { color: var(--danger); }
[aria-pressed='true'] { box-shadow: inset 0 0 0 1px currentColor; }
</style>
