// Screen replay (engine setting `replay.enabled`): whether the engine is recording the screen,
// and "Look back", which saves the replay as one contact sheet attached to the draft.

import { ref } from "vue";
import { engineCall } from "./engineTools";
import { showToast } from "./bridge";
import { addFileData, addImageData } from "./attachments";
import type { Draft } from "./drafts";

export interface ReplayStatus {
  enabled: boolean;
  recording: boolean;
  capture_paused?: boolean;
  seconds: number;
  frames: number;
  span_secs: number;
  error?: string | null;
  /** System audio kept alongside the frames (`replay.audio`). */
  audio?: boolean;
  audio_secs?: number;
  audio_error?: string | null;
  /** Microphone audio is an independent opt-in; absent on older engines. */
  microphone?: boolean;
  microphone_secs?: number;
  microphone_error?: string | null;
  /** Only used when the conversation route cannot accept audio. Missing on older engines. */
  hearing_role?: { model: string; local: boolean } | null;
}

interface SavedReplay {
  media_type: string;
  data: string;
  frames: number;
  span_secs: number;
  audio?: { media_type: string; data: string; secs: number };
}

/** The latest status per project root; absent until the engine answers. */
export const replayStatus = ref<Record<string, ReplayStatus>>({});

/** Ask the engine, which also applies a just-saved replay setting. Older engines lack the method. */
export async function refreshReplay(root: string): Promise<ReplayStatus | null> {
  try {
    const status = await engineCall<ReplayStatus>("replay_status", {}, root);
    replayStatus.value = { ...replayStatus.value, [root]: status };
    return status;
  } catch {
    const { [root]: _, ...rest } = replayStatus.value;
    replayStatus.value = rest;
    return null;
  }
}

/** Attach the last `seconds` of the screen replay to the draft: one labelled image, plus a WAV
 *  when the replay has audio (sent natively to audio models, else transcribed). */
export async function lookBack(draft: Pick<Draft, "attachments">, root: string, seconds?: number) {
  try {
    const saved = await engineCall<SavedReplay>("replay_save", seconds ? { seconds } : {}, root);
    addImageData(draft, `Screen replay (last ${saved.span_secs}s).jpg`, saved.media_type, saved.data);
    if (saved.audio) addFileData(draft, `Screen replay sound (last ${saved.audio.secs}s).wav`, saved.audio.data);
  } catch (error) {
    showToast(`Could not save the screen replay: ${error}`);
  }
}
