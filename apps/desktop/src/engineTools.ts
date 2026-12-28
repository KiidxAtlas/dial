// Engine features the terminal offers that the desktop reaches through `engine_call`: modes,
// folders, jobs, checks, skills, extensions, memory, schedules, usage, stats and checkpoints.

import { invoke } from "@tauri-apps/api/core";
import { computed, ref, shallowRef } from "vue";
import type { OpenSnapshot, PendingChange } from "./types";
import { showToast, snapshot } from "./bridge";

/** Desktop label for the engine's `vibe` session mode. */
export const READ_ONLY_TOOLS_LABEL = "Read-only tools";

/** The session a call was made for. Sent only with calls that must never reach another session. */
export interface SessionScope { sessionId: string | null; engineId?: number | null }

/** Call an engine method the desktop allows in the open project; throws a readable message. With
 *  `scope`, the app refuses the call unless that session is still the one shown when it is sent. */
export async function engineCall<T = Record<string, unknown>>(method: string, params?: Record<string, unknown>, root = snapshot.value?.workspace?.root, scope?: SessionScope): Promise<T> {
  if (!root) throw new Error("Open a folder first");
  return invoke<T>("engine_call", { workspaceRoot: root, method, params: params ?? {}, ...(scope ? { expectSession: scope } : {}) });
}

/** Like `engineCall`, but a failure becomes a toast and `null`. */
export async function tryEngine<T = Record<string, unknown>>(method: string, params?: Record<string, unknown>, what?: string): Promise<T | null> {
  try {
    return await engineCall<T>(method, params);
  } catch (error) {
    showToast(`${what ?? "Dial could not do that"}: ${readable(error)}`);
    return null;
  }
}

/** Change a session now, or as soon as its running turn ends. Until then the change is listed in
 *  `snapshot.pendingChanges`. Resolves to whether it was applied: `false` means that it failed
 *  (already reported) or that a later change replaced it. */
export async function changeSession(snap: OpenSnapshot, method: string, params: Record<string, unknown>, what: string): Promise<boolean> {
  try {
    return await invoke<boolean>("change_session", { ...changeScope(snap), method, params });
  } catch (error) {
    showToast(`${what}: ${readable(error)}`);
    return false;
  }
}

/** Withdraw a change that is still waiting for the turn. */
export async function cancelSessionChange(snap: OpenSnapshot, change: PendingChange) {
  try {
    if (!await invoke<boolean>("change_session", { ...changeScope(snap), method: change.method, params: change.params, cancel: true }))
      showToast("That change was already applied");
  } catch (error) { showToast(readable(error)); }
}

const changeScope = (snap: OpenSnapshot) => ({ workspaceRoot: snap.workspace.root, expectSession: { sessionId: snap.sessionId, engineId: snap.engineId } });

/** An engine error as one sentence. The app forwards the engine's message; where a reply still
 *  arrives as `code: message`, the code is dropped. */
export function readable(error: unknown): string {
  const message = error && typeof error === "object" && "message" in error ? error.message : error;
  const text = String(message).replace(/^(busy|invalid_params|failed|not_found|not_pending)\s*:\s*/i, "");
  // The engine's refusal during a turn names RPC verbs ("use steer, abort or approve") the page does not offer.
  if (/^agent busy\b/i.test(text)) return "Dial is busy; try again when the turn ends.";
  // A script fault describes our code, not the user's problem. Keep it for diagnosis only.
  if (error instanceof TypeError || error instanceof ReferenceError || /^(?:TypeError|ReferenceError):|^Cannot read propert(?:y|ies) of /.test(text)) {
    console.error(error);
    return "Dial got a reply it could not read. Try again; if it keeps happening, restart the engine.";
  }
  return text;
}

/** Whether an error means the running engine is too old to serve the method called. */
export { engineTooOld } from "./integrations";

/** Schedule an apply of saved settings to the running session; not an apply receipt. */
export async function applySaved(workspaceRoot?: string, expectSession?: SessionScope) {
  const accepted = await invoke<unknown>("apply_saved_settings", { workspaceRoot, ...(expectSession ? { expectSession } : {}) });
  if (accepted !== true) throw new Error("Dial did not confirm scheduling a reload");
}

export type SettingsApply = "applied" | "queued" | "unconfirmed";

/** Apply to the original session. A scheduled reload or a page refresh is not confirmation. */
export async function applySettingsChange(destination: import("./types").OpenSnapshot): Promise<SettingsApply> {
  const root = destination.workspace.root;
  const scope = { engineId: destination.engineId, sessionId: destination.sessionId };
  try {
    if (!destination.turnRunning) {
      const reply = await engineCall("apply_settings", {}, root, scope);
      return reply?.applied === "live" || reply?.applied === "rebuild" ? "applied" : "unconfirmed";
    }
  } catch (error) {
    // A turn can start after the UI captures the destination. Never retry a lost reply.
    if (!error || typeof error !== "object" || !("code" in error) || error.code !== "busy") return "unconfirmed";
  }
  try {
    await applySaved(root, scope);
    return "queued";
  } catch {
    return "unconfirmed";
  }
}

export function settingsApplyNote(outcome: SettingsApply) {
  return outcome === "queued" ? " A reload was scheduled." : outcome === "unconfirmed" ? " Dial could not confirm a reload." : "";
}

// ── Slash commands ────────────────────────────────────────────────────────────

export interface EngineCommand {
  name: string;
  usage: string;
  description: string;
  kind: "builtin" | "custom" | "skill";
  rpc: { surface: "method"; method: string } | { surface: "client" | "terminal"; reason: string };
}

// Older engines may still advertise retired builtins. Custom commands and skills are user-owned.
const RETIRED_BUILTINS = new Set([
  "plan-yolo", "review-file", "rollback", "graphify",
  "prewalk", "guided-goal", "contract", "vibe", "skillful", "ratchet", "tan", "outcome",
]);

export function isRetiredBuiltin(command: EngineCommand): boolean {
  return command.kind === "builtin" && RETIRED_BUILTINS.has(command.name.toLowerCase());
}

/** The engine's slash commands for the open project; empty until loaded. */
export const engineCommands = ref<EngineCommand[]>([]);
let commandsFor = "";

/** Load the command list once per project (custom commands and skills differ by project). */
export async function loadEngineCommands(force = false) {
  const root = snapshot.value?.workspace?.root ?? "";
  if (!root || snapshot.value?.connection.state !== "live" || (!force && commandsFor === root)) return;
  commandsFor = root;
  try {
    engineCommands.value = (await engineCall<{ commands: EngineCommand[] }>("get_available_commands")).commands ?? [];
  } catch {
    commandsFor = "";
  }
}

// ── Modes ─────────────────────────────────────────────────────────────────────

export interface ModesState {
  plan: boolean;
  external_thinking: boolean;
  advisor: { enabled: boolean; completion_only: boolean; model: string | null };
  modes: { vibe: boolean; skillful: unknown; goal: { goal: unknown } };
  tier_support?: { provider: string; fast: boolean; ultra: boolean; slow: boolean };
  settings: { extended_context: boolean; fast_mode: boolean; slow_mode: boolean; turn_optimizer: boolean; service_tier: string };
}

export function fastStatus({ settings }: ModesState) {
  if (settings.service_tier === 'ultrafast') return 'ultra';
  return settings.fast_mode || settings.service_tier === 'priority' ? 'on' : 'off';
}

const appliedModes = ref<ModesState | null>(null);
/** Mode changes made here, from the click until the modes are read again. */
const landing = shallowRef<{ session: string | null; change: PendingChange }[]>([]);

function withChange(state: ModesState, { method, params }: PendingChange): ModesState {
  if (method === "plan") return { ...state, plan: !!params.enabled };
  if (method !== "set_mode") return state;
  const on = params.enabled ?? !["off", "completion"].includes(params.state);
  switch (params.mode) {
    case "external_thinking": return { ...state, external_thinking: on };
    case "advisor": return { ...state, advisor: { ...state.advisor, enabled: params.state !== "off", completion_only: params.state === "completion" } };
    case "vibe": case "skillful": return { ...state, modes: { ...state.modes, [params.mode]: on } };
    case "fast": return { ...state, settings: { ...state.settings, fast_mode: on,
      service_tier: params.state === 'ultra' ? 'ultrafast' : 'none' } };
    case "slow": return { ...state, settings: { ...state.settings, slow_mode: on } };
    case "extended_context": return { ...state, settings: { ...state.settings, extended_context: on } };
    case "drafter": return { ...state, settings: { ...state.settings, turn_optimizer: on } };
    default: return state;
  }
}

/** The session's modes as the user last set them, including changes waiting for the turn to end. */
export const modes = computed<ModesState | null>(() => {
  const state = appliedModes.value;
  if (!state) return null;
  const session = snapshot.value?.sessionId;
  return [...(snapshot.value?.pendingChanges?.changes ?? []), ...landing.value.filter(l => l.session === session).map(l => l.change)]
    .reduce(withChange, state);
});

export async function loadModes() {
  try {
    appliedModes.value = await engineCall<ModesState>("get_modes");
  } catch {
    appliedModes.value = null;
  }
  return modes.value;
}

/** Make a mode change, then re-read every mode (one change can turn another off). `done` is
 *  announced when it applies, and at once when it has to wait for a turn. */
async function changeMode(change: PendingChange, what: string, done?: string) {
  const snap = snapshot.value as OpenSnapshot | null;
  if (!snap?.workspace) return false;
  const entry = { session: snap.sessionId, change };
  landing.value = [...landing.value, entry];
  if (done && snap.turnRunning) showToast(`${done} after this turn`);
  try {
    const applied = await changeSession(snap, change.method, change.params, what);
    if (applied && done && !snap.turnRunning) showToast(done);
    await loadModes();
    return applied;
  } finally {
    landing.value = landing.value.filter(l => l !== entry);
  }
}

export const setMode = (params: Record<string, unknown>, done?: string) =>
  changeMode({ method: "set_mode", params }, "Could not change the mode", done);

export const setPlanMode = (enabled: boolean, done?: string) =>
  changeMode({ method: "plan", params: { enabled } }, "Could not change plan mode", done);

// ── Goal ──────────────────────────────────────────────────────────────────────

/** The session's persistent goal; `status` is active, paused, budget-limited, complete or dropped. */
export interface Goal { id: string; objective: string; status: string; token_budget: number | null; tokens_used: number; time_used_secs: number }

export const goal = ref<Goal | null>(null);

/** Keep the goal from any `goal` reply (`{goal: {goal: …}}`). */
export function noteGoal(reply: any) {
  const state = reply?.goal;
  if (state && typeof state === "object" && "goal" in state) goal.value = (state.goal as Goal | null) ?? null;
}

export async function loadGoal() {
  try {
    noteGoal(await engineCall("goal", { action: "get" }));
  } catch {
    goal.value = null;
  }
}

/** Pause, resume, drop, set or re-budget the goal; resuming or setting one starts a turn. */
export async function goalAction(params: Record<string, unknown>) {
  const reply = await tryEngine("goal", params, "Could not change the goal");
  if (reply !== null) noteGoal(reply);
  else await loadGoal();
  return reply !== null;
}

// ── Jobs ──────────────────────────────────────────────────────────────────────

export interface Job {
  name: string; instance?: string; command: string; status: string;
  running: boolean; stop_requested: boolean; terminal: boolean; stdin?: boolean;
  elapsed_secs?: number; activity?: string; typical_secs?: number; output?: string[];
}

export interface JobList {
  jobs: Job[];
  persistent_jobs?: { name: string; status: string; lifetime_secs: number | null }[];
  persistent_error?: string;
}
export async function listJobs(root: string, scope: SessionScope, { output = false, persistent = true } = {}): Promise<JobList> {
  // An attached controller may browse its registry even when persistent discovery is refused.
  const jobs = await engineCall<JobList>("list_jobs", output ? { output } : {}, root, scope);
  if (!persistent) return jobs;
  try {
    const { persistent_jobs, persistent_error } = await engineCall<JobList>("list_jobs", { include_persistent: true }, root, scope);
    return { ...jobs, persistent_jobs, persistent_error };
  } catch (error) {
    return { ...jobs, persistent_error: readable(error) };
  }
}

// ── Checkpoints ───────────────────────────────────────────────────────────────

export interface Checkpoint { turn: number; label: string; files: number | string[] }
export interface CheckpointFile { path: string; writers: unknown; later_turns: unknown; overlap: boolean }

/** Bytes as a short size. */
export function bytes(n: number) {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v < 10 ? 1 : 0)} ${units[i]}`;
}

/** A token count as `1.2k`, `3.4M`, `5.6B`. */
export function count(n: number | null | undefined) {
  if (n == null || !Number.isFinite(n)) return "—";
  const abs = Math.abs(n);
  if (abs < 1000) return String(Math.round(n));
  if (abs < 1e6) return `${(n / 1e3).toFixed(abs < 1e4 ? 1 : 0)}k`;
  if (abs < 1e9) return `${(n / 1e6).toFixed(abs < 1e7 ? 1 : 0)}M`;
  return `${(n / 1e9).toFixed(abs < 1e10 ? 1 : 0)}B`;
}

export function usd(n: number | null | undefined) {
  if (n == null) return "—";
  return n < 0.01 && n > 0 ? "<$0.01" : `$${n.toFixed(2)}`;
}

/** Observed spend for one set of usage counters: live `usage::Counts` or recorded `stats::Totals`.
 * Recorded totals say `cost_usd: 0` when nothing was priced, so that zero is unknown, not free. */
export function costLabel(c: any): { value: string; note: string } {
  const n = (key: string) => (Number.isFinite(c?.[key]) ? (c[key] as number) : 0);
  const cost = c?.observed_cost_usd ?? (n("priced_requests") ? c.cost_usd : null);
  const billable = n("requests") - Math.min(n("errors"), n("requests"));
  const unbilled = n("local_requests") + n("subscription_requests");
  if (cost != null) {
    const partial = c.cost_coverage === "partial" || n("unpriced_requests") + unbilled > 0
      || (c.cost_usd != null && n("priced_requests") < billable);
    return partial
      ? { value: `${usd(cost)} (partial)`, note: "Observed for priced requests only. Other requests had no price, ran locally or used a subscription." }
      : { value: usd(cost), note: "Observed from priced requests. Not an invoice total." };
  }
  if (!n("requests")) return { value: "—", note: "No requests yet." };
  if (billable > 0 && unbilled >= billable) return { value: "Not billed per request", note: "These requests ran locally or used a subscription." };
  return { value: "Unknown", note: "No price was recorded for these requests." };
}
