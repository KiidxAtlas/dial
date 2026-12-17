import type { RoleReadiness } from "./roleInventory";
import { displayModelName } from "./modelName.ts";

export interface RoleModel {
  provider: string;
  provider_label?: string;
  model_id: string;
  label: string;
  base_url?: string | null;
  account_id?: string | null;
  route_id?: string;
  image_api?: unknown;
  image_capability?: "capable" | "candidate" | "incapable";
  image_capability_source?: "verified" | "metadata" | "documented" | "candidate";
  image_checked_at?: number;
  enabled?: boolean;
  setup_hint?: string;
  current?: boolean;
  output_modalities?: string[];
  /** Where the engine found the row: `listing`, `local`, `installed`, `catalog`, `main`, … */
  sources?: string[];
  /** Declared purpose from provider or checkpoint metadata (`unknown` when none said). */
  kind?: string;
  /** The engine's own judgement that the row generates images. */
  image_output?: boolean;
  role_readiness?: RoleReadiness;
}

export interface ImageModelsChecked {
  providers: number;
  capable: number;
  candidates: number;
  checked_at?: number;
}

export interface ImageRoute {
  ok: boolean;
  model?: string;
  api?: string;
  role: { provider: string; model: string } | null;
}

/** An assigned image role identifies its provider explicitly. For an automatic
 * route, only the active catalog row identifies the conversation model. */
export function matchesImageRoute(row: RoleModel, route?: ImageRoute): boolean {
  if (!route?.ok || !route.model || row.model_id !== route.model) return false;
  return route.role
    ? route.role.provider === row.provider && route.role.model === row.model_id
    : row.current === true;
}

/** Display label for an image model option, annotating verified vs unverified candidates. */
export function imageModelLabel(row: RoleModel, fallback?: string): string {
  const base = displayModelName(row.label || fallback || row.model_id);
  if (row.role_readiness !== undefined) return base;
  if (row.image_capability_source === "verified") return `${base} · verified`;
  if (row.image_capability === "candidate") return `${base} · unverified`;
  return base;
}

export function imageChoices(image: RoleModel[], catalog: RoleModel[], route?: ImageRoute): RoleModel[] {
  type Listing = { image?: RoleModel; catalog?: RoleModel };
  const listings = new Map<string, Listing>();
  function collect(rows: RoleModel[], source: keyof Listing) {
    for (const row of rows) {
      if (!row.provider || !row.model_id) continue;
      const key = `${row.provider}\u0000${row.model_id}`;
      const listing = listings.get(key) ?? {};
      listing[source] ??= row;
      listings.set(key, listing);
    }
  }
  collect(image, "image");
  collect(catalog, "catalog");

  const choices: RoleModel[] = [];
  for (const listing of listings.values()) {
    if (Object.values(listing).some(m => m.enabled === false || m.image_capability === "incapable")) continue;
    const specific = listing.image, general = listing.catalog;
    const row = specific && general ? { ...general, ...specific } : (specific ?? general)!;
    // A null API identifies local generators only in the purpose-specific listing.
    // Older engines may return chat rows there; vision input isn't image output.
    if ((specific && "image_api" in specific) || general?.image_api ||
        specific?.output_modalities?.includes("image") || general?.output_modalities?.includes("image") ||
        row.image_capability === "capable" || row.image_capability === "candidate" ||
        (general && matchesImageRoute(general, route))) choices.push(row);
  }
  return choices;
}
