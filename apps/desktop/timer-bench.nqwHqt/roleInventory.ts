import { ask } from "./confirmation";
import { snapshot } from "./bridge";
import { engineCall, engineTooOld, readable } from "./engineTools";
import type { ImageModelsChecked, RoleModel } from "./imageModels";
import { modelRowName } from "./modelName.ts";

export type ModelRole = "chat" | "image" | "embedding" | "decision";
export interface Readiness {
  state: "ready" | "needs_setup" | "unverified";
  reason_code?: string;
  detail?: string;
  evidence?: string;
  checked_at?: number;
  capabilities?: {
    vision?: boolean;
    tools?: boolean;
    text_to_image?: boolean;
    image_edit?: boolean;
    shared_judgment?: boolean;
    active_message_steering?: boolean;
    dimension?: number;
  };
}
export type RoleReadiness = Partial<Record<ModelRole, Readiness>>;
export const legacyInventoryNotice = "This Dial engine does not report role readiness. Using its legacy model choices; update the engine to verify models for a role.";

export function inventoryRows<T extends RoleModel>(rows: T[], role: ModelRole): T[] {
  return rows.filter(row => !!row.role_readiness?.[role]);
}
export function roleSelectable(row: RoleModel, role: ModelRole): boolean {
  return row.role_readiness === undefined ? row.enabled !== false : row.role_readiness[role]?.state === "ready";
}
/**
 * Whether a role picker offers this row: compatible with the role and reachable now (downloaded,
 * installed, or on a configured provider). Routes that need setup are not offered, and
 * rows whose purpose nobody declared are not offered as image or embedding models. Unverified
 * rows are checked when picked.
 */
export function roleOffered(row: RoleModel, role: ModelRole): boolean {
  if (row.role_readiness === undefined) return row.enabled !== false;
  const readiness = row.role_readiness[role];
  if (!readiness || readiness.state === "needs_setup") return false;
  if (readiness.state === "ready" || row.current) return true;
  // A local image checkpoint still missing components is a download, not a choice.
  if (readiness.reason_code === "checkpoint_unavailable") return false;
  // Unknown-kind rows qualify for every role in the engine; only declared purposes are offered.
  if (role === "embedding") return row.kind === "embedding";
  if (role === "image") return makesImages(row);
  return true;
}
/** Any engine signal that the model generates images (not just reads them). */
function makesImages(row: RoleModel): boolean {
  if (row.image_api === "disabled" || row.image_capability === "incapable") return false;
  return row.kind === "image" || row.image_output === true || typeof row.image_api === "string"
    || row.image_capability === "capable" || row.image_capability === "candidate"
    || !!row.output_modalities?.includes("image") || row.provider === "chatgpt";
}
/** The library isn't a setup or diagnostics list. Only offer usable or checkable routes. */
export function libraryRoleOffered(row: RoleModel, role: ModelRole): boolean {
  if (!roleOffered(row, role)) return false;
  if (!row.role_readiness || roleSelectable(row, role)) return true;
  if (role === 'embedding' && row.kind !== 'embedding') return false;
  if (role === 'image' && !makesImages(row)) return false;
  if (role === 'decision' && row.sources?.includes('decision')) return true;
  return !!row.sources?.some(source => ['listing', 'installed', 'local', 'current'].includes(source));
}

/** Selecting a library model authorizes checking that route, not configuring it. */
export async function prepareLibraryRole<T extends RoleModel>(role: ModelRole, row: T, root: string): Promise<T | null> {
  if (!libraryRoleOffered(row, role)) return null;
  if (roleSelectable(row, role)) return row;
  const readiness = await verifyModelRole(role, row, root, { confirm: false });
  if (readiness?.state !== 'ready') {
    throw new Error(`${modelRowName(row)} did not pass the ${role} check${readiness?.detail ? `: ${readiness.detail}` : '.'}`);
  }
  return { ...row, role_readiness: { ...row.role_readiness, [role]: readiness } };
}

export function readinessLabel(readiness?: Readiness): string {
  if (!readiness) return "";
  return { ready: "Ready", needs_setup: "Needs setup", unverified: "Unverified" }[readiness.state] ?? "Unverified";
}
export function roleOptionLabel(row: RoleModel, role: ModelRole, label = modelRowName(row)): string {
  const state = readinessLabel(row.role_readiness?.[role]);
  return state ? `${label} · ${state}` : row.enabled === false ? `${label} · Needs setup` : label;
}
export function roleCapabilities(readiness: Readiness): string[] {
  const caps = readiness.capabilities;
  if (!caps) return [];
  const flags = [
    [caps.vision, "Vision input"], [caps.tools, "Tool calling"], [caps.text_to_image, "Text to image"],
    [caps.image_edit, "Image editing"], [caps.shared_judgment, "Shared judgments"],
    [caps.active_message_steering, "Active-message steering"],
  ] as const;
  return [
    ...flags.flatMap(([supported, label]) => supported === undefined ? [] : [supported ? label : `No ${label.toLowerCase()}`]),
    ...(caps.dimension ? [`${caps.dimension} dimensions`] : []),
  ];
}

interface Inventory<T extends RoleModel> { inventory_version?: number; models: T[]; checked?: ImageModelsChecked }
export async function requestInventory<T extends RoleModel>(root?: string, purpose?: ModelRole, refresh = false, exact = false): Promise<Inventory<T> | null> {
  const snap = snapshot.value;
  const scope = snap && (!root || snap.workspace?.root === root) ? { sessionId: snap.sessionId, engineId: snap.engineId } : undefined;
  try {
    const reply = await engineCall<Inventory<T>>("list_models", {
      inventory: true, ...(purpose && { purpose }), ...(refresh && { refresh: true }), ...(exact && { exact_routes: true }),
    }, root, scope);
    if (reply?.inventory_version === 1 && !Array.isArray(reply.models)) throw new Error("Invalid model inventory reply.");
    return Array.isArray(reply?.models) ? reply : null;
  } catch (error) {
    // Do not turn a connection, scan or role-probe error into a legacy/Ready result.
    if (engineTooOld(error) || /^purpose must be\b/i.test(readable(error)) || /\b(?:inventory|exact_routes)\b.*\b(unknown|unsupported|unexpected)\b|(?:unknown|unsupported|unexpected)\b.*\b(?:inventory|exact_routes)\b/i.test(readable(error))) return null;
    throw error;
  }
}

export async function readInventory<T extends RoleModel>(root?: string, purpose?: ModelRole, refresh = false): Promise<T[] | null> {
  const reply = await requestInventory<T>(root, purpose, refresh);
  return reply?.inventory_version === 1 ? reply.models : null;
}
/** The engine checks the exact route; only the invoking surface updates its local row. */
export async function verifyModelRole(role: ModelRole, row: RoleModel, root: string, { confirm = true } = {}): Promise<Readiness | null> {
  if (row.role_readiness?.[role]?.state !== "unverified") return null;
  const snap = snapshot.value;
  if (snap?.workspace?.root !== root || snap.connection.state !== "live") return null;
  const scope = { sessionId: snap.sessionId, engineId: snap.engineId };
  if (confirm && !await ask(`Check ${modelRowName(row)} for the ${role} role? Dial may start a local runtime or send a small request to ${row.provider_label ?? row.provider}. This can use compute or provider credits. It won't change your assignment.`, {
    title: "Verify for this role?", okLabel: "Verify", cancelLabel: "Cancel",
  })) return null;
  const reply = await engineCall<{ role: ModelRole; readiness: Readiness }>("verify_model_role", {
    role, provider: row.provider, model_id: row.model_id, ...(row.route_id && { route_id: row.route_id }),
  }, root, scope);
  if (reply?.role !== role || !["ready", "needs_setup", "unverified"].includes(reply.readiness?.state)) {
    throw new Error("The engine did not return a valid result for this role.");
  }
  return reply.readiness;
}

export function withReadiness<T extends RoleModel>(rows: T[], model: RoleModel, role: ModelRole, readiness: Readiness): T[] {
  return rows.map(row => row.provider === model.provider && row.model_id === model.model_id && row.route_id === model.route_id
    ? { ...row, role_readiness: { ...row.role_readiness, [role]: readiness } } : row);
}
