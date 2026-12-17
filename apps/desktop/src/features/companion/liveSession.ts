import { computed, onScopeDispose, ref, shallowRef, watch, type Ref } from 'vue';
import { openLiveScreen } from './liveScreen';
import { draftPoint, parseLivePoint } from './livePoint';
import { pointHint, streamingHint, progressCheck, type LiveMode } from './liveInstructions';
import type { Transport, View } from './widgetTransport';
import { useLiveLease } from './liveLease';

export type LiveSource = 'display' | 'picker' | 'guest';

/** One capture lease across chat and Companion. Progress checks, speech and
 * local change hints each require their own consent. */
type LiveTransport = Pick<Transport, 'capture' | 'cancelCapture' | 'point' | 'screenChange' | 'voice'> & {
  guestFrame?: () => Promise<string>;
  abort?: Transport['abort'];
  send?: (...args: Parameters<Transport['send']>) => Promise<boolean | void>;
};
export function useLiveSession(view: Ref<View>, transport: LiveTransport, id: () => string, status: Ref<string>, surface?: 'Chat' | 'Companion') {
  const lease = surface && useLiveLease(surface, () => end());
  const remote = lease?.remote ?? ref<undefined>();
  const consent = ref(false);
  const changeHints = ref(false);
  watch(consent, open => { if (open) changeHints.value = false; }, { flush: 'sync' });
  const source = ref<LiveSource>();
  const opening = ref(false);
  const frame = ref('');
  const preview = shallowRef<MediaStream>();
  const annotation = ref('');
  const available = typeof navigator.mediaDevices?.getDisplayMedia === 'function';
  const provisional = ref('');
  const active = computed(() => !!source.value);
  let epoch = 0;
  let picker: AbortController | undefined;
  let stream: Awaited<ReturnType<typeof openLiveScreen>> | undefined;
  let voiceRequested = false;
  let pending: Promise<string> | undefined;
  let lastHearing = 0;
  let voiceEpoch = 0;
  let waitingForReply = false;
  let previousReply: number | undefined;

  function retireGuidance(generation = view.value.generation) {
    provisional.value = '';
    if (annotation.value && source.value === 'display' && generation !== null) {
      void transport.point?.(generation, null, null).catch(() => {});
    }
    annotation.value = '';
    waitingForReply = false;
  }

  function clear(generation = view.value.generation) {
    ++epoch;
    lease?.release();
    if (source.value === 'display' && generation !== null) {
      if (pending) void transport.cancelCapture?.(generation).catch(() => {});
    }
    retireGuidance(generation);
    stopVoiceCapture();
    source.value = undefined;
    consent.value = opening.value = false;
    changeHints.value = false;
    frame.value = '';
    pending = undefined;
    preview.value = undefined;
    picker?.abort();
    picker = undefined;
    stream = undefined;
  }

  function end(reason?: string) {
    const { generation, voice, live } = view.value;
    // Main chat owns its microphone and turn independently of the screen share.
    const abort = surface !== 'Chat' && active.value && generation !== null && (voiceRequested || voice || live?.working || waitingForReply);
    clear();
    if (reason) status.value = reason;
    if (abort) void transport.abort?.(generation).catch(error => {
      if (view.value.generation === generation) status.value = `Sharing stopped. Could not stop Companion: ${error}`;
    });
  }

  async function sample() {
    if (pending) return pending;
    const token = epoch;
    const { generation } = view.value;
    if (!source.value || generation === null || view.value.capturePaused) throw new Error('Screen sharing stopped.');
    pending = (async () => {
      if (source.value === 'picker' && !stream) throw new Error('No screen selected.');
      const data = source.value === 'guest' ? await transport.guestFrame?.()
        : stream ? await stream.frame() : await transport.capture?.(generation, 'screen');
      if (token !== epoch) throw new Error('Screen sharing stopped.');
      if (!data) throw new Error('No screen frame available.');
      return data;
    })();
    try { return await pending; }
    catch (error) {
      if (token === epoch) end(String(error));
      throw error;
    } finally { if (token === epoch) pending = undefined; }
  }

  async function start(mode: LiveSource) {
    if (active.value || !consent.value || view.value.capturePaused) return;
    const token = ++epoch;
    if (mode !== 'picker') changeHints.value = false;
    consent.value = false;
    source.value = mode;
    opening.value = true;
    status.value = '';
    try {
      if (lease) await lease.acquire();
      if (token !== epoch) return;
      if (mode === 'picker') {
        picker = new AbortController();
        const selected = await openLiveScreen(() => {
          if (token === epoch) end('Screen sharing ended.');
        }, picker.signal);
        if (token !== epoch) return selected.stop();
        stream = selected;
        preview.value = selected.preview;
        // The stream is the preview. Only sample a JPEG for a request.
        return;
      }
      const data = await sample();
      if (token === epoch) frame.value = data;
    } catch (error) {
      if (token === epoch) end(String(error));
    } finally { if (token === epoch) opening.value = false; }
  }

  async function classifyChange(before: string, after: string) {
    const { generation, capturePaused, expanded } = view.value;
    if (!changeHints.value || !transport.screenChange || generation === null || capturePaused
      || !expanded || source.value !== 'picker' || !preview.value?.active) return 'other';
    return transport.screenChange(generation, before, after);
  }

  async function send(text: string, generation: number, submit?: (data: string, hint: string, current: () => boolean) => Promise<boolean>) {
    const token = epoch;
    const onset = lastHearing;
    retireGuidance();
    const data = await sample();
    if (token !== epoch || generation !== view.value.generation) return false;
    frame.value = data;
    waitingForReply = onset === lastHearing;
    previousReply = view.value.reply?.[0];
    try {
      if (!submit && !transport.send) throw new Error('No Live destination.');
      const accepted = submit
        ? await submit(data, streamingHint, () => token === epoch && generation === view.value.generation)
        : await transport.send?.(generation, `${text}\n\n${pointHint}`, [data]);
      if (accepted === false) {
        if (token === epoch) retireGuidance();
        return false;
      }
      if (surface !== 'Chat' && token !== epoch && view.value.generation === generation && !active.value) await transport.abort?.(generation);
      return surface === 'Chat' || token === epoch;
    } catch (error) {
      if (token === epoch) retireGuidance();
      throw error;
    }
  }

  function stopVoiceCapture() {
    ++voiceEpoch;
    voiceRequested = false;
    lastHearing = 0;
  }

  async function startVoice(generation: number) {
    const token = epoch;
    if (!active.value || opening.value || generation !== view.value.generation || view.value.voice || voiceRequested) return;
    voiceRequested = true;
    try {
      await transport.voice(generation, []);
      // A stop can race native image preparation. Retire a late start as well.
      if (token !== epoch && view.value.generation === generation && !active.value) await transport.abort?.(generation);
    } catch (error) {
      if (token === epoch) stopVoiceCapture();
      throw error;
    }
  }

  // A slow capture must not be shared by two utterances. Wait for it to finish
  // and keep only the newest outstanding onset. The engine also checks the id.
  watch(() => view.value.live?.hearingId, async utteranceId => {
    const { generation, voice, live } = view.value;
    const heldSession = surface === 'Companion' && view.value.pttArmed && live?.pushToTalk;
    if (!(voiceRequested || ((surface === 'Chat' || heldSession) && active.value && !opening.value)) || !voice || !live?.utteranceImages || live.wakeWord || generation === null
      || utteranceId == null || !Number.isSafeInteger(utteranceId) || utteranceId <= lastHearing) return;
    lastHearing = utteranceId;
    // Interrupt the old visual cue immediately, even if the next frame is slow.
    retireGuidance();
    const token = voiceEpoch;
    const current = () => token === voiceEpoch && lastHearing === utteranceId && view.value.live?.utteranceImages && !view.value.live.wakeWord
      && (!heldSession || (view.value.pttArmed && view.value.live.pushToTalk));
    try {
      if (pending) await pending;
      if (!current()) return;
      const data = await sample();
      if (!current()) return;
      frame.value = data;
      await transport.voice(generation, [{ id: id(), data, utteranceId }], true);
    } catch (error) {
      if (current()) status.value = `Voice snapshot unavailable: ${error}`;
    }
  });

  watch(view, (next, previous) => {
    if (!active.value && !consent.value) return;
    if (next.generation !== previous.generation || next.chats?.selected !== previous.chats?.selected || next.project !== previous.project) return clear(previous.generation);
    if (next.capturePaused || !next.expanded || (previous.model && next.model !== previous.model)) return end();
    if (!next.voice && previous.voice) stopVoiceCapture();
    if (surface === 'Chat' && next.voice) waitingForReply = false;
    // Only finalized replies can trigger capture, progress checks or native overlays.
    provisional.value = waitingForReply && next.live?.working && !next.voice
      ? draftPoint(next.live.partial ?? '') : '';
    if (next.live?.working) return;
    if (!waitingForReply) return;
    if (!next.reply || next.reply[0] === previousReply) {
      if (previous.live?.working) waitingForReply = false;
      return;
    }
    waitingForReply = false;
    annotation.value = next.reply[1];
    const point = parseLivePoint(annotation.value);
    if (point && source.value === 'display' && next.generation !== null) {
      const token = epoch;
      void transport.point?.(next.generation, point.x, point.y).catch(() => {
        if (token === epoch) status.value = 'Target shown in preview only.';
      });
    }
  }, { flush: 'sync' });
  onScopeDispose(() => clear());
  return { consent, changeHints, classifyChange, active, available, source, frame, preview, annotation, provisional, opening, start, end, clear, send, startVoice, stopVoiceCapture, remote, stopRemote: () => lease?.stopRemote() };
}

/** Only a user request starts a sequence. Automatic follow-ups always use Guide,
 * never tool-capable turns. Unmarked scenes require explicit streaming consent. */
export function useLiveProgress(
  session: ReturnType<typeof useLiveSession>, view: Ref<View>, mode: Ref<LiveMode>,
  ready: () => boolean, submit: (data: string, hint: string, current: () => boolean) => Promise<boolean>,
  status: Ref<string>,
) {
  const { active, source, annotation, opening, consent } = session;
  const automatic = ref(false);
  const follow = ref(false);
  const stream = ref(false);
  const budget = computed(() => source.value !== 'picker' ? 1 : stream.value ? 30 : follow.value ? 5 : 1);
  const remaining = ref(0);
  const checking = ref(false);
  const busy = computed(() => opening.value || checking.value);
  const eligible = () => active.value && !document.hidden && !view.value.voice && !view.value.live?.working
    && view.value.expanded && !view.value.capturePaused && ready();
  const canCheck = computed(() => source.value !== 'guest' && !busy.value && !!annotation.value && annotation.value === view.value.reply?.[1]
    && eligible());
  const pendingAuto = ref(false);
  const canPause = computed(() => remaining.value > 0 || pendingAuto.value);
  const streaming = computed(() => stream.value && source.value === 'picker' && remaining.value > 0);
  const label = computed(() => checking.value ? 'Checking progress…' : remaining.value
    ? `${streaming.value ? 'Streaming changes' : 'Auto-checks left'}: ${remaining.value}` : '');
  let expiry: number | undefined;
  let deferred: number | undefined;
  let nextCheck = 0;
  let revision = 0;
  function pause() {
    revision++;
    window.clearTimeout(expiry);
    window.clearTimeout(deferred);
    nextCheck = 0;
    remaining.value = 0;
    pendingAuto.value = false;
  }
  function reset() { automatic.value = follow.value = stream.value = false; pause(); }
  watch([consent, mode], () => { if (consent.value) reset(); }, { flush: 'sync' });
  watch(active, sharing => { if (!sharing) reset(); }, { flush: 'sync' });
  watch(() => view.value.voice, voice => { if (voice) pause(); }, { flush: 'sync' });
  function visibilityChanged() { if (document.hidden) pause(); }
  document.addEventListener('visibilitychange', visibilityChanged);
  onScopeDispose(() => { pause(); document.removeEventListener('visibilitychange', visibilityChanged); });
  function arm() {
    pause();
    if (!automatic.value || source.value === 'guest' || mode.value === 'Dry run' || document.hidden || view.value.voice) return;
    if (mode.value !== 'Act' && source.value !== 'picker') return;
    remaining.value = budget.value;
    if (streaming.value) expiry = window.setTimeout(pause, 300_000);
  }
  async function checkProgress(auto = false) {
    if (checking.value) return;
    if (auto && !remaining.value) return;
    const { generation, reply } = view.value;
    if (!canCheck.value || !eligible() || generation === null || !reply) return pause();
    if (!auto) pause();
    if (streaming.value) nextCheck = performance.now() + 10_000;
    remaining.value = auto ? remaining.value - 1 : 0;
    const token = revision;
    pendingAuto.value = auto;
    checking.value = true;
    const currentReply = () => token === revision && eligible() && view.value.reply?.[0] === reply[0] && view.value.reply[1] === reply[1];
    try {
      const sent = await session.send(progressCheck, generation, (data, hint, current) => {
        if (!currentReply()) return Promise.resolve(false);
        return submit(data, hint, () => current() && currentReply());
      });
      if (!sent) pause();
    } catch (error) {
      pause();
      if (active.value) status.value = String(error);
    } finally { checking.value = pendingAuto.value = false; }
  }
  function autoCheck() {
    if (!remaining.value) return;
    const delay = nextCheck - performance.now();
    if (delay <= 0) return void checkProgress(true);
    if (!eligible()) return pause();
    const id = view.value.reply?.[0];
    window.clearTimeout(deferred);
    deferred = window.setTimeout(() => {
      if (view.value.reply?.[0] !== id) return pause();
      void checkProgress(true);
    }, delay);
  }
  watch(annotation, reply => {
    if (!reply || !remaining.value) return;
    if (mode.value === 'Act' && remaining.value === budget.value) autoCheck();
    else if (!streaming.value && !parseLivePoint(reply)) pause();
  }, { flush: 'post' });
  watch(() => view.value.reply?.[0], () => {
    if (annotation.value && annotation.value !== view.value.reply?.[1]) pause();
  });
  return { automatic, follow, stream, streaming, canPause, checking, busy, canCheck, label, arm, pause, checkProgress, autoCheck };
}
