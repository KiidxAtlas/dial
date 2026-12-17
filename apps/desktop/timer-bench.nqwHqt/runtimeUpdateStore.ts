// Runtime update state for every workspace and session shown, kept outside the Settings page so a
// running update, its result and the restart prompt outlive the page (it unmounts on a tab change).

import { reactive, watch } from "vue";
import { snapshot } from "./bridge";
import { engineCall, engineTooOld, readable } from "./engineTools";
import { engineStopped, newRuntimeState, runtimeMessage, scopeKey, type RuntimeHost, type RuntimeScope, type RuntimeState } from "./runtimeUpdates";

const states = new Map<string, { engineId?: number | null; state: RuntimeState }>();

/** The workspace and session on screen. */
export function shownScope(): RuntimeScope | null {
  const snap = snapshot.value;
  return snap?.workspace ? { root: snap.workspace.root, sessionId: snap.sessionId ?? null } : null;
}

function checkReadySnapshot(snap: typeof snapshot.value): boolean {
  return !!snap?.workspace && snap.connection.state === "live" && !snap.historyLoading;
}

/** Checks run alongside a turn; review and apply need the idle actor. */
export function runtimeCheckReady(): boolean {
  return checkReadySnapshot(snapshot.value);
}

function readySnapshot(snap: typeof snapshot.value): boolean {
  return checkReadySnapshot(snap) && !snap?.turnRunning;
}

export function runtimeReady(): boolean {
  return readySnapshot(snapshot.value);
}

/** The state of `scope`, created on first use; without a project, an empty one nothing writes to. */
export function runtimeState(scope: RuntimeScope | null): RuntimeState {
  const key = scopeKey(scope);
  let entry = states.get(key);
  if (!entry) states.set(key, (entry = { engineId: scopeKey(shownScope()) === key ? snapshot.value?.engineId : undefined, state: reactive(newRuntimeState()) }));
  return entry.state;
}

/** Only the current apply can consume this engine's last published counter. */
export function runtimePhase(state: RuntimeState): string {
  const progress = snapshot.value?.runtimeProgress;
  return state.updating && progress && progress.id === state.progressId ? progress.phase : '';
}

export function runtimeHost(scope: RuntimeScope): RuntimeHost {
  const key = scopeKey(scope);
  const shown = () => scopeKey(shownScope()) === key;
  const engineId = snapshot.value?.engineId;
  const current = () => shown() && snapshot.value?.engineId === engineId;
  return {
    call: <T>(params: Record<string, unknown>) => engineCall<T>("runtime_update", params, scope.root, { sessionId: scope.sessionId, engineId }),
    shown,
    checkReady: () => current() && runtimeCheckReady(),
    ready: () => current() && runtimeReady(),
    explain: (error) => {
      const message = readable(error);
      return engineTooOld(message) ? "Update the Dial engine to manage its runtimes here." : runtimeMessage(error, message);
    },
  };
}

// A connection belongs to an engine tab, not a project. An unrelated tab opening (or failing)
// cannot clear another engine's receipts or restart prompt. A remapped scope invalidates its old
// state when it comes back on screen, even if the old worker retired while in the background.
watch(snapshot, (now, before) => {
  const key = scopeKey(shownScope());
  const left = scopeKey(before?.workspace ? { root: before.workspace.root, sessionId: before.sessionId ?? null } : null);
  if (key !== left) {
    const entry = states.get(left);
    if (entry) { entry.state.pending = null; entry.state.visit++; }
  } else if (readySnapshot(before) && !readySnapshot(now)) {
    const entry = states.get(key);
    if (entry) entry.state.visit++;
  }
  if (!now?.workspace || now.engineId == null) return;
  const entry = states.get(key);
  const changedEngine = !now.historyLoading && entry && entry.engineId !== now.engineId;
  const stopped = now.connection.state !== 'live' && (before?.engineId !== now.engineId || before.connection.state === 'live');
  if (changedEngine) {
    if (entry.engineId !== undefined && !stopped) engineStopped(entry.state);
    entry.engineId = now.engineId;
  }
  if (stopped) {
    for (const entry of states.values()) if (entry.engineId === now.engineId) engineStopped(entry.state);
  }
}, { flush: 'sync' });
