import { computed, onScopeDispose, ref, watch, type Ref } from 'vue';
import { createVoiceReadiness, useVoiceSetup, type VoiceTarget } from '../../voiceSetup';
import type { useLiveProgress, useLiveSession } from './liveSession';
import type { LiveMode } from './liveInstructions';
import type { Transport, View } from './widgetTransport';

// Voice capture and its pending image updates outlive either presentation of the widget.
export function useWidgetVoice(
  view: Ref<View>, transport: Transport, status: Ref<string>,
  act: <T>(run: (generation: number) => Promise<T>) => Promise<T | undefined>,
  images: Ref<{ id: string; data: string }[]>, session: ReturnType<typeof useLiveSession>,
  liveMode: Ref<LiveMode>, progress: ReturnType<typeof useLiveProgress>,
) {
  const { active: sharing, opening } = session;
  const { checking, pause } = progress;
  let disposed = false;
  const startingVoice = ref(false);
  const setup = useVoiceSetup();
  const voiceReadiness = createVoiceReadiness();
  function checkVoice(kind: VoiceTarget, resume: () => unknown) {
    const generation = view.value.generation;
    if (generation === null || setup.busy.value) return;
    if (!view.value.expanded) void act(g => transport.expand(g, true));
    void setup.check(kind, (target, choice, progress) => voiceReadiness.request(generation, target, choice,
      () => transport.voiceSetup(generation, target, choice, progress)), resume);
  }

  const pttAvailable = computed(() => sharing.value && !opening.value && liveMode.value === 'Collaborate' && view.value.expanded && !view.value.capturePaused);
  let pttRevision = 0;
  let pttOwner: number | undefined;
  function disarm() {
    ++pttRevision;
    const generation = pttOwner ?? (view.value.pttArmed ? view.value.generation : null);
    pttOwner = undefined;
    if (generation !== null) void transport.ptt?.(generation, false).catch(error => {
      status.value = `Could not disable hold to talk: ${error}`;
    });
  }
  watch(pttAvailable, available => { if (!available) disarm(); }, { flush: 'sync' });
  onScopeDispose(disarm);
  function togglePtt() {
    if (view.value.pttArmed) return disarm();
    const token = ++pttRevision;
    checkVoice('microphone', async () => {
      const { generation, voice } = view.value;
      if (token !== pttRevision || !pttAvailable.value || generation === null || voice || !transport.ptt) return;
      pause();
      pttOwner = generation;
      try { await transport.ptt(generation, true); }
      catch (error) {
        voiceReadiness.invalidate();
        if (token === pttRevision) { disarm(); status.value = String(error); }
      }
    });
  }

  const voiceImages = () => images.value.map(({ id, data }) => ({ id, data }));
  let voiceImageUpdate: Promise<unknown> = Promise.resolve();
  function syncVoiceImages() {
    const { generation } = view.value;
    if (generation === null || (!view.value.voice && !startingVoice.value)) return;
    voiceImageUpdate = voiceImageUpdate.then(() => {
      if (!disposed && view.value.generation === generation) {
        return act(g => transport.voice(g, voiceImages(), true));
      }
    });
  }

  function toggleVoice() {
    if (view.value.voice) return void switchMicrophone();
    if (sharing.value && (liveMode.value !== 'Collaborate' || checking.value)) return;
    checkVoice('microphone', sharing.value ? startLiveVoice : switchMicrophone);
  }

  async function startLiveVoice() {
    const { generation } = view.value;
    if (!sharing.value || liveMode.value !== 'Collaborate' || checking.value || generation === null || startingVoice.value || view.value.voice) return;
    startingVoice.value = true;
    try {
      await session.startVoice(generation);
    } catch (error) {
      voiceReadiness.invalidate();
      if (view.value.generation === generation) status.value = String(error);
    } finally {
      if (view.value.generation === generation) startingVoice.value = false;
    }
  }

  async function switchMicrophone() {
    const { generation, voice } = view.value;
    if (generation === null || startingVoice.value) return;
    if (voice && sharing.value) session.stopVoiceCapture();
    startingVoice.value = true;
    const pending = voice ? undefined : voiceImages();
    voiceImageUpdate = voiceImageUpdate.then(() => {
      if (view.value.generation === generation && !!view.value.voice === !!voice) return voiceAction(g => transport.voice(g, pending));
    });
    await voiceImageUpdate;
    if (view.value.generation === generation) startingVoice.value = false;
  }

  async function voiceAction(run: (generation: number) => Promise<unknown>) {
    const ok = await act(g => run(g).then(() => true));
    if (!ok) voiceReadiness.invalidate();
  }

  function toggleSpeech() {
    const next = !view.value.speakReplies;
    if (next) checkVoice('speaker', () => voiceAction(generation => transport.prefs(generation, true)));
    else void act(generation => transport.prefs(generation, false));
  }

  function resetVoice() {
    startingVoice.value = false;
    setup.clear();
  }

  onScopeDispose(() => {
    disposed = true;
    setup.clear();
    voiceReadiness.close();
  });

  return { startingVoice, setup, resetVoice, pttAvailable, togglePtt, toggleVoice, switchMicrophone, syncVoiceImages, toggleSpeech };
}
