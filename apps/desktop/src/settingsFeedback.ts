// Row feedback follows the promise for its write, not a refresh or a generic engine toast.
import type { Setting, SettingScope } from "./types";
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

type ChangeTarget = Pick<Setting, 'key' | 'label' | 'restart'> & { owner: string; scope: SettingScope };
export type SettingChange = ChangeTarget & {
  id: number; time: number; action: 'save' | 'reset';
  delta?: { before: number | boolean; after: number | boolean; inherited: boolean };
};
let nextChange = 0;

// Keep metadata only for complex, linked and sensitive settings. Never retain free text.
function reversible(setting: Partial<Setting> & ChangeTarget, after: unknown): SettingChange['delta'] {
  const before = setting.value;
  if (setting.redacted !== false || !['toggle', 'number'].includes(setting.control?.type ?? '')) return;
  if (!/^(ui\.|retry\.(max_attempts|max_delay_secs|max_elapsed_secs)$|(?:local_|cloud_)?context_window$|harness\.(max_steps|max_tokens|temperature)$)/.test(setting.key)) return;
  if (!(typeof before === 'boolean' && typeof after === 'boolean') &&
      !(typeof before === 'number' && typeof after === 'number' && Number.isFinite(before) && Number.isFinite(after))) return;
  const inherited = setting.scope === 'project' && setting.source === 'global';
  if (!inherited && (setting.source !== setting.scope || before === after)) return;
  return { before, after, inherited };
}

export const settingFeedback = reactive({
  rows: Object.create(null) as Record<string, RowState>,
  restart: new Map<string, Map<string, string>>(),
  history: [] as SettingChange[],
});

const latest = new Map<string, symbol>();
const timers = new Map<string, ReturnType<typeof setTimeout>>();

export function canRestore(change: SettingChange, owner: string, row?: Setting) {
  return !!change.delta && owner === change.owner && row?.key === change.key &&
    row.source === change.scope && row.redacted === false && row.value === change.delta.after &&
    !latest.has(settingRowKey(owner, change.scope, row.key)) &&
    settingFeedback.history.find(item => item.owner === owner && item.key === row.key)?.id === change.id;
}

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

export async function confirmReplayWrite(
  values: Record<string, unknown>, scope: SettingScope, ask: typeof import('./confirmation').ask,
) {
  const sources = [];
  if (values['replay.enabled'] === true) sources.push('your whole screen');
  if (values['replay.desktop_only'] === false) sources.push('replay in standalone terminal and RPC sessions');
  if (values['replay.audio'] === true) sources.push('computer audio');
  if (values['replay.microphone'] === true) sources.push('microphone audio, including nearby voices');
  if (!sources.length) return true;
  const where = scope === 'global' ? 'every project by default' : 'this project';
  return ask(`Allow Dial to record ${sources.join(' and ')} for ${where}? While Screen replay is on, Dial continuously keeps recent recordings in memory. Agents can access replay history and send it to your model. Enabling the screen also starts any replay audio sources already selected.`,
    { title: 'Allow replay recording?', kind: 'warning', okLabel: 'Allow recording' });
}

export async function trackSettingChange(
  setting: Partial<Setting> & ChangeTarget,
  write: () => Promise<unknown>,
  onError: (message: string) => void,
  action: "save" | "reset" = "save",
  singleValue?: unknown,
) {
  const { owner, scope, label, restart } = setting;
  const key = settingRowKey(owner, scope, setting.key);
  const ticket = Symbol();
  latest.set(key, ticket);
  const delta = reversible(setting, singleValue);
  show(key, "saving");
  try {
    const reply = await write() as { saved?: unknown; removed?: unknown } | null;
    const changed = action === "save" ? reply?.saved === true : reply?.removed;
    if (action === "save" ? !changed : typeof changed !== "boolean") {
      throw { code: "unconfirmed", message: "Dial did not confirm the write. Reload settings before trying again." };
    }
    if (changed && latest.get(key) === ticket && !setting.redacted) {
      settingFeedback.history.unshift({ id: ++nextChange, time: Date.now(), owner, key: setting.key,
        label, scope, restart, action, delta });
      settingFeedback.history.splice(30);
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
