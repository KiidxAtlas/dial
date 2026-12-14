import { ref } from 'vue';

export type VoiceTarget = 'microphone' | 'speaker';
export type VoiceSetupReport = {
  ready: boolean;
  options: { id: string; label: string; installed?: boolean; selected?: boolean }[];
  problem?: string;
  setupBlocker?: string | null;
};
export type VoiceSetupRequest = (kind: VoiceTarget, choice?: string) => Promise<VoiceSetupReport>;

export const isPiperModelChoice = (choice: string | undefined) => choice?.startsWith('piper:') === true;

/** Expansion and downloads are user actions, separate from checking the current configuration. */
export function useVoiceSetup() {
  const prompt = ref<(Omit<VoiceSetupReport, 'ready'> & { kind: VoiceTarget }) | null>(null);
  const busy = ref(false);
  const error = ref('');
  let revision = 0;
  let action: { request: VoiceSetupRequest; resume: () => unknown } | undefined;

  function clear() {
    revision++;
    action = undefined;
    prompt.value = null;
    busy.value = false;
    error.value = '';
  }

  async function check(kind: VoiceTarget, request: VoiceSetupRequest, resume: () => unknown, { offerReadyOptions = false } = {}) {
    if (busy.value) return;
    clear();
    const expected = revision;
    busy.value = true;
    action = { request, resume };
    try {
      const report = await request(kind);
      if (expected !== revision) return;
      if (report.ready && !(offerReadyOptions && report.options.length)) await resume();
      else prompt.value = { kind, options: report.options, problem: report.problem, setupBlocker: report.setupBlocker };
    } catch (cause) {
      if (expected === revision) {
        prompt.value = { kind, options: [] };
        error.value = String(cause);
      }
    } finally {
      if (expected === revision) busy.value = false;
    }
  }

  async function apply(choice: string) {
    if (busy.value || !action || !prompt.value) return;
    const { kind } = prompt.value;
    const { request, resume } = action;
    const expected = revision;
    busy.value = true;
    error.value = '';
    try {
      const report = await request(kind, choice);
      if (!report.ready) throw new Error(report.setupBlocker || report.problem || 'Voice is not ready yet.');
      if (expected !== revision) return;
      await resume();
      if (expected === revision) clear();
    } catch (cause) {
      if (expected === revision) error.value = String(cause);
    } finally {
      if (expected === revision) busy.value = false;
    }
  }
  return { prompt, busy, error, check, apply, clear };
}
