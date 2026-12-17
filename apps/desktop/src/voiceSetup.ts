import { ref } from 'vue';

export type VoiceTarget = 'microphone' | 'speaker';
export type VoiceSetupReport = {
  ready: boolean;
  options: { id: string; label: string; installed?: boolean; selected?: boolean }[];
  problem?: string;
  setupBlocker?: string | null;
};
export type VoiceProgress = { done: number; total: number } | null;
export type VoiceSetupRequest = (kind: VoiceTarget, choice?: string, progress?: (event: VoiceProgress) => void) => Promise<VoiceSetupReport>;

// Dial home is fixed for the lifetime of the native process. Never persist checks
// across launches; scope them by workspace (Companion exposes its generation).
export function createVoiceReadiness() {
  type Entry = { result: Promise<VoiceSetupReport>; expires: number };
  const checks = new Map<string, Entry>();
  const installs = new Map<string, { choice: string; result: Promise<VoiceSetupReport> }>();
  let channel = typeof window !== 'undefined' && typeof window.BroadcastChannel === 'function'
    ? new window.BroadcastChannel('dial-voice-config') : null;
  if (channel) channel.onmessage = () => checks.clear();

  function invalidate() {
    checks.clear();
    channel?.postMessage(null);
  }

  function request(scope: string | number, kind: VoiceTarget | 'wake', choice: string | undefined, load: () => Promise<VoiceSetupReport>): Promise<VoiceSetupReport> {
    const key = JSON.stringify([scope, kind]);
    const running = installs.get(key);
    if (running) {
      if (choice === running.choice) return running.result;
      if (choice) return Promise.reject(new Error('Voice setup is already running.'));
      // Dismissing the prompt doesn't stop native setup. Probe only after it settles.
      const retry = () => request(scope, kind, undefined, load);
      return running.result.then(retry, retry);
    }
    if (choice) {
      invalidate();
      const result = load().finally(() => {
        installs.delete(key);
        invalidate(); // A failed write can still leave a newly installed model.
      });
      installs.set(key, { choice, result });
      return result;
    }
    const now = Date.now();
    for (const [id, entry] of checks) if (entry.expires <= now) checks.delete(id);
    const cached = checks.get(key);
    if (cached) return cached.result;
    const entry: Entry = {
      expires: Infinity,
      result: load().then(report => {
        // Keep the full report so explicit configuration can still offer ready options.
        if (report.ready) entry.expires = Date.now() + 30_000;
        else if (checks.get(key) === entry) checks.delete(key);
        return report;
      }, error => {
        if (checks.get(key) === entry) checks.delete(key);
        throw error;
      }),
    };
    checks.set(key, entry);
    return entry.result;
  }
  function close() {
    channel?.close();
    channel = null;
  }
  return { request, invalidate, close };
}

export const isPiperModelChoice = (choice: string | undefined) => choice?.startsWith('piper:') === true;

/** Expansion and downloads are user actions, separate from checking the current configuration. */
export function useVoiceSetup() {
  const prompt = ref<(Omit<VoiceSetupReport, 'ready'> & { kind: VoiceTarget }) | null>(null);
  const busy = ref(false);
  const progress = ref<VoiceProgress>(null);
  const error = ref('');
  let revision = 0;
  let action: { request: VoiceSetupRequest; resume: () => unknown } | undefined;

  function clear() {
    revision++;
    action = undefined;
    prompt.value = null;
    busy.value = false;
    progress.value = null;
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
      const report = await request(kind, choice, event => {
        if (expected === revision) progress.value = event;
      });
      if (!report.ready) throw new Error(report.setupBlocker || report.problem || 'Voice is not ready yet.');
      if (expected !== revision) return;
      await resume();
      if (expected === revision) clear();
    } catch (cause) {
      if (expected === revision) error.value = String(cause);
    } finally {
      if (expected === revision) {
        busy.value = false;
        progress.value = null;
      }
    }
  }
  return { prompt, busy, progress, error, check, apply, clear };
}
