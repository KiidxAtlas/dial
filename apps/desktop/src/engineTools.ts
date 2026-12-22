// Engine features the terminal offers that the desktop reaches through `engine_call`: modes,
// folders, jobs, checks, skills, extensions, memory, schedules, usage, stats and checkpoints.

import { invoke } from "@tauri-apps/api/core";
import { ref } from "vue";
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

/** An engine error as one sentence. The app forwards the engine's message; where a reply still
 *  arrives as `code: message`, the code is dropped. */
export function readable(error: unknown): string {
  const message = error && typeof error === "object" && "message" in error ? error.message : error;
  const text = String(message).replace(/^(busy|invalid_params|failed|not_found|not_pending)\s*:\s*/i, "");
  // The engine's refusal during a turn names RPC verbs ("use steer, abort or approve") the page does not offer.
  return /^agent busy\b/i.test(text) ? "Dial is busy; try again when the turn ends." : text;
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
  settings: { extended_context: boolean; fast_mode: boolean; slow_mode: boolean; turn_optimizer: boolean; service_tier: string };
}

export const modes = ref<ModesState | null>(null);

export async function loadModes() {
  try {
    modes.value = await engineCall<ModesState>("get_modes");
  } catch {
    modes.value = null;
  }
  return modes.value;
}

/** Switch one mode, then re-read every mode (one change can turn another off). */
export async function setMode(params: Record<string, unknown>) {
  const done = await tryEngine("set_mode", params, "Could not change the mode");
  await loadModes();
  return done !== null;
}

export async function setPlanMode(enabled: boolean) {
  const done = await tryEngine("plan", { enabled }, "Could not change plan mode");
  await loadModes();
  return done !== null;
}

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
  running: boolean; stop_requested: boolean; terminal: boolean;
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
