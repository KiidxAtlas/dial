// Row feedback follows the promise for its write, not a refresh or a generic engine toast.
import type { SettingScope } from "./types";
import { reactive } from "vue";

export type RowState = "saving" | "saved" | "unchanged" | "restart" | "failed" | "unconfirmed";

type SettingDestination = { workspace: { root: string }; engineId?: number | null; sessionId?: string | null };

export function settingOwner(snap: SettingDestination) {
  return JSON.stringify([snap.workspace.root, snap.engineId ?? null, snap.sessionId ?? null]);
}

export function settingRowKey(owner: string, scope: SettingScope, key: string) {
  return JSON.stringify([owner, scope, key]);
}
export const ROW_TEXT: Record<RowState, string> = {
  saving: "Saving…",
  saved: "Saved",
  unchanged: "Already reset",
  restart: "Restart needed",
  failed: "Not saved",
  unconfirmed: "Save not confirmed",
};

export const settingFeedback = reactive({
  rows: Object.create(null) as Record<string, RowState>,
  restart: new Map<string, Map<string, string>>(),
});

const latest = new Map<string, symbol>();
const timers = new Map<string, ReturnType<typeof setTimeout>>();

function show(key: string, state: RowState) {
  clearTimeout(timers.get(key));
  timers.delete(key);
  settingFeedback.rows[key] = state;
  if (state === "saving" || state === "restart") return;
  const timer = setTimeout(() => {
    timers.delete(key);
    delete settingFeedback.rows[key];
  }, state === "failed" || state === "unconfirmed" ? 8000 : 3000);
  (timer as unknown as { unref?: () => void }).unref?.();
  timers.set(key, timer);
}

export async function trackSettingChange(
  setting: { owner: string; scope: SettingScope; key: string; label: string; restart: boolean },
  write: () => Promise<unknown>,
  onError: (message: string) => void,
  action: "save" | "reset" = "save",
) {
  const { owner, scope, label, restart } = setting;
  const key = settingRowKey(owner, scope, setting.key);
  const ticket = Symbol();
  latest.set(key, ticket);
  show(key, "saving");
  try {
    const reply = await write() as { saved?: unknown; removed?: unknown } | null;
    const changed = action === "save" ? reply?.saved === true : reply?.removed;
    if (action === "save" ? !changed : typeof changed !== "boolean") {
      throw { code: "unconfirmed", message: "Dial did not confirm the write. Reload settings before trying again." };
    }
    if (changed && restart) {
      if (!settingFeedback.restart.has(owner)) settingFeedback.restart.set(owner, new Map());
      settingFeedback.restart.get(owner)!.set(key, label);
    }
    if (latest.get(key) === ticket) show(key, !changed ? "unchanged" : restart ? "restart" : "saved");
    return true;
  } catch (error) {
    const detail = typeof error === "object" && error !== null && "message" in error ? String(error.message) : String(error);
    const unconfirmed = typeof error === "object" && error !== null && "code" in error && error.code === "unconfirmed";
    if (latest.get(key) === ticket) show(key, unconfirmed ? "unconfirmed" : "failed");
    onError(`${unconfirmed ? "Could not confirm the change to" : `Could not ${action}`} “${label}”: ${detail}`);
    return false;
  } finally {
    if (latest.get(key) === ticket) latest.delete(key);
  }
}
/** Called only after the replacement confirms the requested session. */
export function restartDone(owner: string) {
  const rows = settingFeedback.restart.get(owner);
  if (rows) for (const key of rows.keys()) {
    if (settingFeedback.rows[key] === "restart") delete settingFeedback.rows[key];
  }
  settingFeedback.restart.delete(owner);
}
