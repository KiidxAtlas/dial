import { watch } from 'vue';
import { readyForFollowUp } from './draftInput';
import type { OpenSnapshot, Snapshot } from './types';

/** Resolve the requested launch to a real, sendable journal. A switch or failure cancels this
 * submission permanently; a later reconnect must not replay it. */
export async function startupDestination(target: OpenSnapshot, current: () => Snapshot | null, signal: AbortSignal): Promise<OpenSnapshot | null> {
  const destination = (): OpenSnapshot | null | undefined => {
    const s = current();
    if (signal.aborted || !target.startupDraftKey || !s?.workspace || s.workspace.root !== target.workspace.root || s.startupDraftKey !== target.startupDraftKey) return null;
    if (s.connection.state === 'starting' || (s.connection.state === 'live' && s.historyLoading)) return undefined;
    return s.sessionId && readyForFollowUp(s, { workspace: s.workspace, sessionId: s.sessionId, engineId: s.engineId }) ? s : null;
  };
  const initial = destination();
  if (initial !== undefined) return initial;
  const resolved = await new Promise<OpenSnapshot | null>(resolve => {
    const finish = (snap: OpenSnapshot | null) => { stop(); signal.removeEventListener('abort', abort); resolve(snap); };
    const abort = () => finish(null);
    const stop = watch(destination, snap => { if (snap !== undefined) finish(snap); }, { flush: 'sync' });
    signal.addEventListener('abort', abort, { once: true });
  });
  const latest = destination();
  return resolved && latest && readyForFollowUp(latest, resolved) ? latest : null;
}
