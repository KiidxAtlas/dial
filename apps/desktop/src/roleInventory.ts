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
export const legacyInventoryNotice = "This Dial engine does not report role compatibility. Using its legacy model choices.";

export function inventoryRows<T extends RoleModel>(rows: T[], role: ModelRole): T[] {
  return rows.filter(row => !!row.role_readiness?.[role]);
}
export function roleSelectable(row: RoleModel, role: ModelRole): boolean {
  if (!row.role_readiness) return row.enabled !== false;
  const readiness = row.role_readiness[role];
  if (!readiness || readiness.state === "needs_setup") return false;
  // New engines resolve exact routes and eligibility together, including account scope.
  if (row.role_selectable) return row.role_selectable[role] === true;
  if (role !== "image") {
    if (readiness.state === "ready") return true;
    if (readiness.state !== "unverified" || readiness.checked_at != null) return false;
    if (role === "embedding" && row.kind !== "embedding" && !row.current) return false;
    if (!readiness.reason_code) return true;
    return role === "decision" ? readiness.reason_code === "decision_probe_required"
      : ["listing_unverified", "probe_required", "operation_unverified"].includes(readiness.reason_code);
  }
  if (row.image_api === "disabled" || row.image_capability === "incapable") return false;
  // Image assignment uses route eligibility, not evidence of a paid generation.
  if (row.image_selectable !== undefined) return row.image_selectable;
  return readiness.state === "ready" || (readiness.state === "unverified" &&
    (readiness.reason_code === "image_probe_required" || (!readiness.reason_code && makesImages(row))));
}
// Pickers and the library use the same eligibility rule as assignment.
export const roleOffered = roleSelectable;
export function libraryRoleOffered(row: RoleModel, role: ModelRole): boolean {
  if (!roleSelectable(row, role)) return false;
  if (row.role_selectable || role === "image" || row.role_readiness?.[role]?.state !== "unverified") return true;
  if (role === "decision" && row.sources?.includes("decision")) return true;
  return !!row.sources?.some(source => ["listing", "installed", "local", "current"].includes(source));
}

/** Any engine signal that the model generates images (not just reads them). */
function makesImages(row: RoleModel): boolean {
  if (row.image_api === "disabled" || row.image_capability === "incapable") return false;
  return row.kind === "image" || row.image_output === true || typeof row.image_api === "string"
    || row.image_capability === "capable" || row.image_capability === "candidate"
    || !!row.output_modalities?.includes("image") || row.provider === "chatgpt";
}

export function readinessLabel(readiness?: Readiness): string {
  if (!readiness) return "";
  return { ready: "Ready", needs_setup: "Needs setup", unverified: "" }[readiness.state] ?? "";
}
/** Unlike a saved role name, a picker row reports even inconclusive evidence. */
export function pickerReadinessLabel(readiness?: Readiness): string {
  return readiness?.state === "unverified" ? "Unverified" : readinessLabel(readiness);
}
export function roleOptionLabel(row: RoleModel, role: ModelRole, label = modelRowName(row)): string {
  const state = readinessLabel(row.role_readiness?.[role]);
  return state ? `${label} · ${state}` : !row.role_readiness && row.enabled === false ? `${label} · Needs setup` : label;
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
