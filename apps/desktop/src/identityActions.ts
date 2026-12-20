import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { watch } from "vue";
import { engine, showToast, snapshot } from "./bridge";
import { readyForFollowUp } from "./draftInput";
import { activeIdentityId, identities, identityApi, identitySwitchedByAgent, settleIdentitySelection, type IdentityAction } from "./identities";
import type { OpenSnapshot } from "./types";

export function identityActionTarget(id: string): OpenSnapshot | null {
  const snap = snapshot.value;
  if (!snap?.workspace || (snap.collabSessionId && snap.sessionId === snap.collabSessionId) ||
      activeIdentityId() !== id || !readyForFollowUp(snap, { workspace: snap.workspace, sessionId: snap.sessionId, engineId: snap.engineId })) return null;
  return snap;
}

let sending = false;
export async function runIdentityAction(id: string, action: IdentityAction, scheduled = false) {
  const snap = identityActionTarget(id);
  if (!snap || sending) return false;
  sending = true;
  try {
    return await engine.send(action.prompt, [], {
      workspaceRoot: snap.workspace.root, sessionId: snap.sessionId, engineId: snap.engineId,
      identityAction: { identityId: id, actionId: action.id, revision: action.revision, ...(scheduled ? { scheduled: true } : {}) },
    });
  } finally { sending = false; }
}

/** One activation belongs to the visible chat. A fresh chat receiving its session id is
 * still the same activation. Never catch up multiple missed ticks or retry a refused send. */
export class ActionTiming {
  private initialized = false;
  private pending = new Set<string>();
  private next = new Map<string, number>();
  private attempted = new Set<string>();

  sync(actions: IdentityAction[], now: number) {
    const revisions = new Set(actions.map(a => a.revision));
    for (const key of this.pending) if (!revisions.has(key)) this.pending.delete(key);
    for (const key of this.next.keys()) if (!revisions.has(key)) this.next.delete(key);
    for (const key of this.attempted) if (!revisions.has(key)) this.attempted.delete(key);
    for (const action of actions) {
      if (!this.initialized && action.onLoad) this.pending.add(action.revision);
      if (action.everyMinutes && !this.next.has(action.revision)) {
        this.next.set(action.revision, now + action.everyMinutes * 60_000);
      }
    }
    this.initialized = true;
  }

  needsClock(actions: IdentityAction[]) {
    return this.pending.size > 0 || this.next.size > 0 ||
      actions.some(a => a.scheduledAt != null && !this.attempted.has(a.revision));
  }

  take(actions: IdentityAction[], now: number): { action: IdentityAction; scheduled: boolean } | undefined {
    const startup = actions.find(a => this.pending.has(a.revision));
    const dated = !startup && actions.find(a => a.scheduledAt != null && a.scheduledAt <= now && !this.attempted.has(a.revision));
    if (dated) {
      this.attempted.add(dated.revision);
      return { action: dated, scheduled: true };
    }
    const action = startup ?? actions.find(a => (this.next.get(a.revision) ?? Infinity) <= now);
    if (!action) return;
    this.pending.delete(action.revision);
    if (action.everyMinutes) this.next.set(action.revision, now + action.everyMinutes * 60_000);
    return { action, scheduled: false };
  }
}

export function startIdentityActions() {
  if (!isTauri()) return () => {};
  let stopped = false;
  let request = 0;
  let actions: IdentityAction[] = [];
  let scopeUpdate = 0;
  let settledScope = 0;
  let previous: readonly [string | undefined, string | null | undefined, number | null | undefined, string | null] | undefined;
  let loaded = false;
  let timing = new ActionTiming();
  let timer: number | undefined;
  // Keep checking wall time across sleep and clock changes, but only for automatic actions.
  function updateClock() {
    if (loaded && timing.needsClock(actions)) {
      timer ??= window.setInterval(tick, 1000);
    } else {
      window.clearInterval(timer);
      timer = undefined;
    }
  }
  const tick = () => {
    const id = activeIdentityId();
    const target = id && identityActionTarget(id);
    if (!loaded || !id || !target || sending || scopeUpdate !== settledScope || previous?.[3] !== id ||
        previous[0] !== target.workspace.root || previous[1] !== target.sessionId ||
        identitySwitchedByAgent(target.workspace.root, target.sessionId)) return;
    const due = timing.take(actions, Date.now());
    if (due) {
      updateClock();
      void runIdentityAction(id, due.action, due.scheduled);
    }
  };
  async function refresh(id: string) {
    const token = ++request;
    loaded = false;
    updateClock();
    try {
      const full = await identityApi.get(id);
      if (stopped || token !== request || activeIdentityId() !== id) return;
      actions = full.def.actions ?? [];
      timing.sync(actions, Date.now());
      loaded = true;
      updateClock();
      tick();
    } catch (error) {
      if (!stopped && token === request) showToast(String(error));
    }
  }
  const stopScope = watch(
    () => [snapshot.value?.workspace?.root, snapshot.value?.sessionId, snapshot.value?.engineId,
      identities.preferencesLoaded ? activeIdentityId() : null] as const,
    () => {
      const update = ++scopeUpdate;
      // App's session handoff persists a draft Identity before this fresh chat owns it.
      void settleIdentitySelection().then(() => {
        if (stopped || update !== scopeUpdate) return;
        settledScope = update;
        const snap = snapshot.value;
        const scope = [snap?.workspace?.root, snap?.sessionId, snap?.engineId,
          identities.preferencesLoaded ? activeIdentityId() : null] as const;
        const [root, session, worker, id] = scope;
        const [oldRoot, oldSession, oldWorker, oldId] = previous ?? [];
        previous = scope;
        if (root === oldRoot && id === oldId && (session === oldSession || (!oldSession && !!session && worker === oldWorker))) return;
        ++request;
        loaded = false;
        timing = new ActionTiming();
        if (id) void refresh(id);
        else updateClock();
      });
    }, { immediate: true },
  );
  const unlisten = listen<string | null>("identities-changed", ({ payload }) => {
    const id = activeIdentityId();
    if (id && (!payload || payload === id)) void refresh(id);
  }).catch(error => { if (!stopped) showToast(String(error)); });
  return () => {
    stopped = true;
    stopScope();
    window.clearInterval(timer);
    void unlisten.then(stop => stop?.());
  };
}
