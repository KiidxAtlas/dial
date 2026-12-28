import { computed, ref, watch } from 'vue';
import type { CompanionChats, VoiceView } from './types';

/** The selected Companion owns wake capture; “Hey Dial” routes to the foreground chat. */
export function wakeMicrophoneOwner(catalog?: CompanionChats) {
  const title = catalog?.chats.find(chat => chat.id === catalog.selected)?.title.trim();
  return title ? `Companion mic: ${title}` : 'Companion mic';
}

export function waitingForMic(voice: VoiceView) {
  if (voice.micPending === 'recovering') {
    return `Reconnecting microphone${voice.micAttempt ? ` · Attempt ${voice.micAttempt}` : ''}…`;
  }
  if (voice.micPending || (voice.phase === 'starting' && !voice.listening && !voice.problem)) {
    return 'Waiting for microphone audio…';
  }
  return null;
}

/** Observe the engine's meter, never acquire a second microphone in the webview. */
export function useVoiceSignal(current: () => VoiceView) {
  const source = computed(() => {
    const v = current();
    if (!v.listening || v.phase === 'off') return null;
    // External recorders can report their executable path instead of a device name.
    const name = v.source?.trim();
    return name && !/[/\\\p{Cc}]/u.test(name) ? name : null;
  });
  const quiet = ref(false);
  // A low rounded meter reading is a hint, not proof of missing samples or denied access.
  const low = computed(() => {
    const v = current();
    return v.phase === 'listening' && v.listening && !v.wakeWord && !v.problem &&
      !v.hearing && v.hearingId == null && !v.queued.length && v.level < 6;
  });
  watch([low, () => current().source], ([isLow], _, cleanup) => {
    quiet.value = false;
    if (!isLow) return;
    const timer = setTimeout(() => { quiet.value = true; }, 5000);
    cleanup(() => clearTimeout(timer));
  }, { immediate: true });
  return { source, quiet };
}

/** Rolling input envelope for the dock only. Settings needs no animation timer. */
export function useVoiceWaveform(current: () => VoiceView) {
  const levels = ref<number[]>([]);
  const active = computed(() => {
    const v = current();
    return v.phase !== 'off' && v.listening && !v.micPending;
  });
  watch([active, () => current().source], ([live], _, cleanup) => {
    levels.value = [];
    if (!live) return;
    const sample = () => {
      const level = current().level;
      if (levels.value.length === 24 && levels.value.every(n => n === level)) return;
      levels.value = [...levels.value.slice(-23), level];
    };
    sample();
    const timer = setInterval(sample, 100);
    cleanup(() => clearInterval(timer));
  }, { immediate: true });
  return levels;
}
