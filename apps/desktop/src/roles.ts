// Model roles and presets, as the terminal's Roles tab and /modelpreset keep them in settings:
// `model_roles.<role>` is one helper model with its thinking level, and `model_presets.<name>`
// a saved set of the conversation model plus every role. Reads come flattened from
// `get_settings`; choices with engine-owned routing use `set_role_model`, while other
// settings writes use `set_setting`. Both are followed by one scoped settings reload.

import { invoke } from "@tauri-apps/api/core";
import { ask } from "./confirmation";
import { applySaved, engineCall, engineTooOld, readable, type SessionScope } from "./engineTools";
import { showToast, snapshot } from "./bridge";
import { listLegacyEmbeddingModels } from "./embeddingModels";
import { imageChoices, type ImageRoute, type RoleModel } from "./imageModels";
import { inventoryRows, legacyInventoryNotice, requestInventory, roleSelectable, type ModelRole } from "./roleInventory";

export const ROLES: { id: string; label: string; detail: string; chat: boolean }[] = [
  { id: "small", label: "Quick jobs", detail: "Summarizes long chats, writes commit messages and looks things up. A fast, cheap model works well. The terminal calls this Small.", chat: true },
  { id: "task", label: "Delegated work", detail: "Does the work Dial hands to helpers, such as building one part of a change. The terminal calls this Task.", chat: true },
  { id: "companion", label: "Companion chat", detail: "Answers in Companion and reports progress. Work it hands off uses Delegated work.", chat: true },
  { id: "coach", label: "Second opinion", detail: "Steps in with advice when the chat model gets stuck. A stronger model works well. The terminal calls this Coach.", chat: true },
  { id: "tester", label: "Review and testing", detail: "Checks changes and runs tests. The terminal calls this Tester.", chat: true },
  { id: "memory", label: "Memory", detail: "Picks out and tidies what Dial remembers. Unassigned, automatic retention uses Quick jobs or pauses. Local memory and Sharpshooter stay inactive.", chat: true },
  { id: "decision", label: "Quick decisions", detail: "Makes small yes-or-no and pick-one choices. Unassigned, it uses Quick jobs, then the main model. The terminal calls this Decision.", chat: true },
  { id: "embedding", label: "Finding by meaning", detail: "Lets memory and search match meaning, not only exact words. This role has no main model fallback. The terminal calls this Embedding.", chat: false },
  { id: "image", label: "Image", detail: "Generates images.", chat: false },
  { id: "listen", label: "Hearing", detail: "Hears replay sound clips when the main model can’t take audio. Without an audio-capable model, Dial can’t listen to these clips.", chat: true },
];

export interface Selection { provider: string; model: string; thinking?: string | null; [key: string]: unknown }
export interface Preset { name: string; main: Selection | null; roles: Record<string, Selection> }

export interface ListedRoleModel extends RoleModel { thinking_levels: string[]; sources: string[] }

export interface DecisionModel extends ListedRoleModel {
  decision_service?: boolean;
}

const legacyDecisionNotice = "Update the Dial engine to discover dedicated decision services. Compatible chat models are still listed.";

/** Older engines only expose the canonical chat list; never infer a dedicated backend from it. */
export async function listDecisionModels(refresh: boolean, root: string, legacyRows?: ListedRoleModel[]): Promise<{ rows: DecisionModel[]; notice: string }> {
  const inventory = legacyRows === undefined ? await requestInventory<DecisionModel>(root, "decision", refresh) : null;
  if (inventory?.inventory_version === 1) return { rows: inventoryRows(inventory.models, "decision"), notice: "" };
  const params = refresh ? { refresh: true } : {};
  let ignoredPurpose: ListedRoleModel[] | undefined;
  try {
    const { models } = inventory ?? await engineCall<{ models: DecisionModel[] }>("list_models", { purpose: "decision", ...params }, root);
    if (models.every(m => typeof m.provider_label === "string")) return { rows: models, notice: legacyInventoryNotice };
    // Some engines ignore unknown purposes and instead return the chat picker rows.
    ignoredPurpose = models;
  } catch (e) {
    if (!/^purpose must be\b/i.test(readable(e))) throw e;
  }
  const [rows, flat] = await Promise.all([
    legacyRows ?? ignoredPurpose ?? engineCall<{ models: ListedRoleModel[] }>("list_models", params, root).then(reply => reply.models),
    readSettings(root),
  ]);
  const selection = rolesIn(flat).decision;
  return {
    rows: rows.filter(m => m.provider !== "laya" && m.provider !== "omni" && m.provider !== "typesafe").map(m => ({
      ...m,
      current: m.provider === selection?.provider && m.model_id === selection.model,
    })),
    notice: legacyDecisionNotice,
  };
}

/** A decision service's route is engine-owned and has no chat thinking level. */
export function assignDecisionModel(model: DecisionModel, thinking: string | null, root: string) {
  return saveListedRole("decision", model, model.decision_service ? null : thinking, root);
}

export function assignListedRole(role: "embedding" | "image", model: RoleModel, root: string) {
  return saveListedRole(role, model, null, root);
}

async function saveListedRole(role: string, model: RoleModel, thinking: string | null, root: string) {
  if (!isCompanionChatRole(role) && !roleSelectable(model, readinessRole(role))) return false;
  const snap = snapshot.value;
  if (!snap || snap.workspace?.root !== root) return false;
  const scope = { sessionId: snap.sessionId, engineId: snap.engineId };
  // Older engines require a running server for inventory writes, but their dedicated
  // Omni selector can save the preference before startup. Keep exact routes intact.
  const legacyOmni = role === "decision" && model.provider === "omni" && !model.route_id
    && !model.role_selectable && model.role_readiness?.decision?.reason_code === "decision_probe_required";
  try {
    await engineCall("set_role_model", { role, provider: model.provider, model_id: model.model_id, thinking,
      ...(model.role_readiness !== undefined && !legacyOmni && { inventory: true }), ...(model.route_id && { route_id: model.route_id }) }, root, scope);
  } catch (error) {
    showToast(engineTooOld(readable(error)) ? "Update the Dial engine to assign discovered role models." : `Could not assign the role: ${readable(error)}`);
    return false;
  }
  await applyRoleSaved(root, scope);
  return true;
}

async function applyRoleSaved(root: string, scope: SessionScope) {
  try {
    await applySaved(root, scope);
  } catch (error) {
    showToast(`Role saved, but the original chat couldn't reload settings: ${readable(error)}`);
  }
}

export function readinessRole(role: string): ModelRole {
  return role === "image" || role === "embedding" || role === "decision" ? role : "chat";
}

export function isCompanionChatRole(role: string) {
  return role === "companion" || role === "task";
}

export async function assignChatRole(role: string, model: ListedRoleModel, thinking: string | null, root: string) {
  if (isCompanionChatRole(role)) return saveListedRole(role, model, thinking, root);
  if (!roleSelectable(model, "chat")) return false;
  return model.role_readiness === undefined
    ? assignRole(role, model.provider, model.model_id, thinking, root)
    : saveListedRole(role, model, thinking, root);
}

/** Use the exact chat inventory without replacing the legacy role catalog used elsewhere. */
export async function loadCompanionRoutes(refresh: boolean, root: string) {
  const reply = await requestInventory<ListedRoleModel>(root, "chat", refresh, true);
  return reply?.inventory_version === 1 ? reply.models : [];
}

/** One provider scan for all roles. Older engines still use their purpose-specific cached listings. */
export async function loadRoleModels(refresh: boolean, root: string) {
  const reply = await requestInventory<DecisionModel>(root, undefined, refresh);
  const inventory = reply?.inventory_version === 1 ? reply.models : null;
  if (inventory !== null) return {
    listed: inventory.filter(row => !!row.role_readiness?.chat),
    decision: { rows: inventory.filter(row => !!row.role_readiness?.decision), notice: "", error: "" },
    embeddingError: "",
    forRole: { embedding: inventory.filter(row => !!row.role_readiness?.embedding), image: inventory.filter(row => !!row.role_readiness?.image) },
    notice: "",
  };
  const image = (params: Record<string, unknown>) => engineCall<{ models: RoleModel[] }>("list_models", { purpose: "image", ...params }, root);
  const cachedImages = () => image({}).catch(() => ({ models: [] }));
  const images = refresh && !reply ? await image({ refresh: true }).catch(cachedImages) : cachedImages();
  const [imageReply, models, embedding, route] = await Promise.all([
    images,
    reply ?? engineCall<{ models: ListedRoleModel[] }>("list_models", undefined, root),
    listLegacyEmbeddingModels(false, root).then(rows => ({ rows, error: "" }), e => ({ rows: [], error: readable(e) })),
    engineCall<ImageRoute>("image_settings", undefined, root).catch(() => undefined),
  ]);
  const listed = models.models ?? [];
  const decision = await listDecisionModels(false, root, listed).then(
    result => ({ ...result, error: "" }),
    e => ({ rows: [], notice: "", error: readable(e) }),
  );
  return {
    listed,
    decision,
    embeddingError: embedding.error,
    forRole: { embedding: embedding.rows, image: imageChoices(imageReply.models ?? [], listed, route) },
    notice: legacyInventoryNotice,
  };
}
type Flat = Map<string, unknown>;

/** Engine settings as `key → value`, leaving out redacted values. */
export async function readSettings(root?: string): Promise<Flat> {
  const reply = await engineCall<{ settings: { key: string; value: unknown; redacted: boolean }[] }>("get_settings", undefined, root);
  return new Map(reply.settings.filter((s) => !s.redacted).map((s) => [s.key, s.value]));
}

/** The keys under `prefix.` as a nested object (`a.b.c` → `{a: {b: {c}}}`). */
const UNSAFE_KEYS = new Set(["__proto__", "constructor", "prototype"]);
export function nest(flat: Flat, prefix: string): Record<string, any> {
  const out: Record<string, any> = Object.create(null);
  const head = `${prefix}.`;
  for (const [key, value] of flat) {
    if (!key.startsWith(head)) continue;
    const path = key.slice(head.length).split(".");
    if (path.some((part) => !part || UNSAFE_KEYS.has(part))) continue;
    let at: Record<string, any> = out;
    let ok = true;
    for (const part of path.slice(0, -1)) {
      const cur = at[part];
      if (cur === undefined) at = at[part] = Object.create(null);
      else if (cur && typeof cur === "object" && !Array.isArray(cur)) at = cur;
      else { ok = false; break; }
    }
    if (ok) at[path[path.length - 1]] = value;
  }
  return out;
}

function selection(value: any): Selection | null {
  return value && typeof value.provider === "string" && typeof value.model === "string" ? value : null;
}

/** Each assigned helper role. */
export function rolesIn(flat: Flat): Record<string, Selection> {
  const out: Record<string, Selection> = {};
  for (const [id, value] of Object.entries(nest(flat, "model_roles"))) {
    const s = selection(value);
    if (s?.provider === 'inherit' && !s.model) continue;
    if (s) out[id] = s;
    else if (id === 'task' || id === 'companion') {
      const model = value?.model;
      if (typeof model === 'string' && model) out[id] = { provider: '', model };
    }
  }
  for (const id of ['task', 'companion']) {
    const bare = flat.get(`model_roles.${id}`);
    if (!out[id] && typeof bare === 'string' && bare) out[id] = { provider: '', model: bare };
  }
  return out;
}

/** Saved presets, by name. */
export function presetsIn(flat: Flat): Preset[] {
  return Object.entries(nest(flat, "model_presets"))
    .map(([name, p]: [string, any]) => ({
      name,
      main: selection(p?.main),
      roles: Object.fromEntries(Object.entries(p?.roles ?? {}).filter(([, v]) => selection(v))) as Record<string, Selection>,
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** The terminal's rule: a letter, then letters, digits, `-` or `_`. */
export function validPresetName(name: string) {
  return /^[A-Za-z][A-Za-z0-9_-]*$/.test(name);
}

async function write(key: string, value: unknown, root?: string) {
  await engineCall("set_setting", { key, value, scope: "global" }, root);
}

async function remove(key: string, root?: string) {
  return (await engineCall<{ removed: boolean }>("reset_setting", { key, scope: "global" }, root)).removed;
}

/** Apply saved settings without forcing a new provider scan. */
async function run(what: string, work: () => Promise<unknown>, done?: string, root = snapshot.value?.workspace?.root) {
  try {
    await work();
    await applySaved(root);
    if (done) showToast(done);
    return true;
  } catch (error) {
    showToast(`${what}: ${readable(error)}`);
    return false;
  }
}

/** Assign a chat helper role (not a purpose-specific catalog selection). */
export function assignRole(role: string, provider: string, model: string, thinking: string | null, root?: string) {
  const value: Selection = { provider, model };
  if (thinking) value.thinking = thinking;
  return run("Could not assign the role", () => write(`model_roles.${role}`, value, root), undefined, root);
}

export async function unassignRole(role: string, root = snapshot.value?.workspace?.root) {
  const snap = snapshot.value;
  if (!root || !snap || snap.workspace?.root !== root || !ROLES.some(r => r.id === role)) return false;
  const session = { sessionId: snap.sessionId, engineId: snap.engineId };
  const key = `model_roles.${role}`;
  try {
    const { scope } = await engineCall<{ scope?: "project" | "global" }>("get_settings", { key }, root, session);
    if (scope === "project" || scope === undefined) {
      // Older engines don't report the layer. Never assume global and delete settings for all projects.
      if (!(await ask("Unassign this role in the current project? Its global assignment, if any, will stay in effect in other projects.", { title: "Unassign project role", okLabel: "Unassign" }))) return false;
      // Replace the whole table: inherit masks any global role without leaving old route fields.
      await engineCall("set_setting", { key, scope: "project", value: { provider: "inherit", model: "" } }, root, session);
    } else if (scope === "global") {
      const { removed } = await engineCall<{ removed: boolean }>("reset_setting", { key, scope }, root, session);
      if (!removed) throw new Error("No global assignment was removed. Check the role and try again.");
    } else {
      throw new Error("Dial couldn't determine which settings layer assigns this role.");
    }
  } catch (error) {
    showToast(`Could not unassign the role: ${readable(error)}`);
    return false;
  }
  await applyRoleSaved(root, session);
  return true;
}

/** Save the conversation model and every role as preset `name`. */
export function savePreset(name: string, main: Selection, roles: Record<string, Selection>) {
  return run("Could not save the preset", () => write(`model_presets.${name}`, { main, roles }), `Saved preset ${name}`);
}

export function deletePreset(name: string) {
  return run("Could not delete the preset", async () => {
    if (!(await remove(`model_presets.${name}`))) throw new Error(`${name} is defined in the project config; change it there`);
  }, `Deleted preset ${name}`);
}

export function renamePreset(preset: Preset, to: string) {
  return run("Could not rename the preset", async () => {
    await write(`model_presets.${to}`, { ...(preset.main ? { main: preset.main } : {}), roles: preset.roles });
    await remove(`model_presets.${preset.name}`);
  }, `Renamed to ${to}`);
}

/** Use a preset: its roles everywhere, and its conversation model and level in this session. */
export async function applyPreset(preset: Preset, workspaceRoot: string, sessionId: string, engineId: number) {
  try {
    // `false`: another preset replaced this one while a turn was running.
    if (await invoke("apply_model_preset", { workspaceRoot, expectSession: { sessionId, engineId }, name: preset.name, roles: preset.roles, main: preset.main }) === false) return false;
    showToast(`Using preset ${preset.name}`);
    return true;
  } catch (error) {
    showToast(`Could not apply the preset: ${readable(error)}`);
    return false;
  }
}
