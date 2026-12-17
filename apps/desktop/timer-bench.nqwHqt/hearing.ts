import type { ReplayStatus } from './replay';
import type { ModelInfo } from './types';

/** Suggest only questions supported by the actual history, not just saved switches. */
export function hearingExamples(status?: ReplayStatus): string[] {
  if (!status?.enabled || status.capture_paused || !status.recording) return [];
  const system = status.audio && !status.audio_error && status.audio_secs;
  const mic = status.microphone && !status.microphone_error && status.microphone_secs;
  if (!system && !mic) return [];
  const examples = ['What was that sound?', 'Did someone just say something?'];
  if (status.frames && !status.error) examples.push('What happened on my screen when that error sound played?');
  return examples;
}

/** Only tool clips use the Hearing fallback; sending a WAV attachment is a separate path. */
export function hearingRoute(model: Pick<ModelInfo, 'acceptsAudio' | 'label' | 'local'> | null, role: ReplayStatus['hearing_role']) {
  if (model?.acceptsAudio) return { model: model.label, local: model.local, main: true };
  if (!model || model.acceptsAudio === undefined || role === undefined) return undefined;
  return role && { ...role, main: false };
}
