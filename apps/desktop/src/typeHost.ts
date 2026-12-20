// What the agent's `types_*` tools see of an open Type's app (`src-tauri/src/types/live.rs`):
// whether it is on screen and loaded, what it logged, and scripts run inside it. Rust evaluates
// fixed calls on `window.__dialTypes` in this window; each answer is a JSON string.

import { shallowRef } from "vue";

// One short-lived frame, keyed separately even when the same Type is open.
export interface Preview { id: string; key: string; narrow: boolean; capture: boolean; error?: string }
export const preview = shallowRef<Preview | null>(null);
let expiry: ReturnType<typeof setTimeout> | undefined;
export interface Log { level: string; text: string }

interface Entry {
  /** The app version (`Full.appVersion`) the frame shows. */
  version: string;
  loaded: boolean;
  dataVersion: string;
  generation: number;
  checks?: unknown;
  logs: Log[];
  canvas: () => HTMLElement | null;
  /** Send a message into the app's frame, while it has one. */
  post: ((message: object) => void) | null;
}

type Outcome = { ok: true; value: unknown } | { ok: false; error: string };
interface Run { id: string; logs: Log[]; outcome: Outcome | null; timer: ReturnType<typeof setTimeout> }

const MAX_LOGS = 200;
const entries = new Map<string, Entry>();
const runs = new Map<number, Run>();
let seq = 0;

/** Follow type `id` while its view is mounted; returns the detach. */
export function attach(id: string, canvas: () => HTMLElement | null): () => void {
  const entry: Entry = { version: "", dataVersion: "", generation: ++seq, loaded: false, logs: [], canvas, post: null };
  fail(id, "The app frame was replaced");
  entries.set(id, entry);
  return () => {
    if (entries.get(id) !== entry) return;
    entries.delete(id);
    fail(id, "The Type was closed while the script ran");
  };
}

export function update(id: string, patch: Partial<Omit<Entry, "logs" | "canvas">>) {
  const entry = entries.get(id);
  if (!entry) return;
  const reloading = patch.loaded === false && entry.loaded;
  if (reloading) entry.generation = ++seq;
  if (patch.loaded === false && (patch.post !== undefined || patch.version !== entry.version)) entry.logs = [];
  Object.assign(entry, patch);
  if (reloading) fail(id, "The app reloaded while the script ran");
}

export function log(id: string, entry: Log) {
  const target = entries.get(id);
  if (!target) return;
  target.logs.push(entry);
  if (target.logs.length > MAX_LOGS) target.logs.splice(0, target.logs.length - MAX_LOGS);
  for (const run of runs.values()) {
    if (run.id === id && !run.outcome) {
      run.logs.push(entry);
      if (run.logs.length > MAX_LOGS) run.logs.splice(0, run.logs.length - MAX_LOGS);
    }
  }
}

export function settle(id: string, key: number, outcome: Outcome) {
  const run = runs.get(key);
  if (run?.id === id && !run.outcome) run.outcome = outcome;
}

function fail(id: string, error: string) {
  for (const run of runs.values()) if (run.id === id && !run.outcome) run.outcome = { ok: false, error };
}

function visible(entry: Entry): boolean {
  const el = entry.canvas();
  if (!el?.isConnected || el.closest("[hidden], [inert]") || document.visibilityState !== "visible") return false;
  const box = el.getBoundingClientRect();
  return box.width > 2 && box.height > 2 && box.right > 0 && box.bottom > 0 && box.left < innerWidth && box.top < innerHeight;
}

export const host = {
  preview(id: string, narrow: boolean, capture: boolean) {
    if (preview.value) return JSON.stringify({ error: "Another Type preview is in progress; retry shortly" });
    const key = `preview:${++seq}`;
    preview.value = { id, key, narrow, capture };
    // Safety net if the calling tool loses its connection.
    expiry = setTimeout(() => host.close(key), 45_000);
    return JSON.stringify({ key });
  },
  close(key: string) {
    if (preview.value?.key === key) {
      clearTimeout(expiry);
      preview.value = null;
    }
    return "null";
  },
  status(id: string) {
    if (preview.value?.key === id && preview.value.error) return JSON.stringify({ error: preview.value.error });
    const entry = entries.get(id);
    if (!entry) return JSON.stringify({ open: false });
    const { loaded, version, dataVersion, generation, checks } = entry;
    return JSON.stringify({ open: visible(entry), loaded, version, dataVersion, generation, checks, preview: preview.value?.key === id });
  },
  logs(id: string) {
    return JSON.stringify(entries.get(id)?.logs ?? []);
  },
  run(id: string, operation: { action: "inspect" | "click" | "fill"; selector: string; value?: string }) {
    const entry = entries.get(id);
    if (!entry?.post || !entry.loaded) return JSON.stringify({ error: "The Type's app is not open; open it with types_open" });
    if (id.startsWith("preview:") && operation.action !== "inspect") return JSON.stringify({ error: "Previews are read-only" });
    const key = ++seq;
    const timer = setTimeout(() => runs.delete(key), 60_000);
    (timer as unknown as { unref?: () => void }).unref?.();
    runs.set(key, { id, logs: [], outcome: null, timer });
    entry.post({ kind: "interact", id: key, operation });
    return JSON.stringify({ key });
  },
  result(key: number) {
    const run = runs.get(key);
    if (!run) return JSON.stringify({ error: "The script's result was lost" });
    if (!run.outcome) return JSON.stringify({ pending: true });
    clearTimeout(run.timer);
    runs.delete(key);
    return JSON.stringify({ ...run.outcome, logs: run.logs });
  },
};

declare global {
  interface Window { __dialTypes?: typeof host }
}
if (typeof window !== "undefined") window.__dialTypes = host;
