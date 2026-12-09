import type { ModelOption } from "./types";
import type { ListedRoleModel, Selection } from "./roles";

export const DEFAULT_INLINE_LIMIT = 12;

export type PickerFilter = "all" | "on-device" | (string & {});
export type PickerSort = "grouped" | "newest";

export interface PickerGroup {
  title: string;
  provider?: string;
  rows: ModelOption[];
  hiddenCount: number;
}

export interface PickerProvider {
  provider: string;
  count: number;
}

const ACCOUNT_SCOPED_PROVIDERS = new Set(["chatgpt"]);

/**
 * Filter out unverified static catalog-only rows that flood the picker with models that do not
 * work:
 * - any catalog-only row for a provider that already has a real live listing,
 * - any catalog-only row for a provider with no configured, local, or listed models at all
 *   (for example disabled or unauthenticated providers from older engine builds),
 * - any catalog-only row for account-scoped subscription providers (ChatGPT).
 */
export function usableModels(
  models: ModelOption[],
  isCurrent: (m: ModelOption) => boolean = () => false,
): ModelOption[] {
  const listedProviders = new Set<string>();
  const activeProviders = new Set<string>();
  for (const m of models) {
    if (m.listed) listedProviders.add(m.provider);
    if (m.listed || m.configured || m.local || isCurrent(m)) {
      activeProviders.add(m.provider);
    }
  }
  return models.filter((m) => {
    if (isCurrent(m) || m.configured || m.local || m.listed) return true;
    if (!m.catalogOnly) return true;
    if (ACCOUNT_SCOPED_PROVIDERS.has(m.provider)) return false;
    if (listedProviders.has(m.provider)) return false;
    return activeProviders.has(m.provider);
  });
}

export function isOnDeviceModel(m: ModelOption): boolean {
  return m.local || m.provider === "apple" || m.provider === "mlx";
}

/** Distinct providers outside the on-device filter, sorted alphabetically. */
export function pickerProviders(models: ModelOption[]): PickerProvider[] {
  const counts = new Map<string, number>();
  for (const m of models) {
    if (isOnDeviceModel(m)) continue;
    counts.set(m.provider, (counts.get(m.provider) ?? 0) + 1);
  }
  return Array.from(counts.entries())
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([provider, count]) => ({ provider, count }));
}

export interface BuildGroupsOptions {
  query: string;
  filter: PickerFilter;
  sort?: PickerSort;
  expandedProviders?: ReadonlySet<string>;
  isCurrent: (m: ModelOption) => boolean;
  inlineLimit?: number;
}

/**
 * Group models for the composer picker.
 * - Typing a query always searches across every matching usable model without collapsing.
 * - Selecting a specific provider shows all of that provider's usable models.
 * - The default "all" view keeps Your models, Downloaded models, and compact providers inline,
 *   while collapsing large catalogs (such as OpenRouter) behind a single expand row until
 *   searched, filtered by provider, or explicitly expanded.
 */
export function buildPickerGroups(
  models: ModelOption[],
  options: BuildGroupsOptions,
): PickerGroup[] {
  const { query, filter, isCurrent } = options;
  const expanded = options.expandedProviders ?? new Set<string>();
  const inlineLimit = options.inlineLimit ?? DEFAULT_INLINE_LIMIT;
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const searching = words.length > 0;
  const matches = (m: ModelOption) => {
    if (!searching) return true;
    const text = `${m.label} ${m.modelId} ${m.provider} ${(m as RolePickerOption).routeLabel ?? ''}`.toLowerCase();
    return words.every((w) => text.includes(w));
  };

  if (options.sort === "newest") {
    const dated: { model: ModelOption; date: number }[] = [];
    const undated: ModelOption[] = [];
    for (const m of models) {
      if (!matches(m)) continue;
      const local = isOnDeviceModel(m);
      if (filter === "on-device" ? !local : filter !== "all" && (local || m.provider !== filter)) continue;
      const date = m.createdAt ?? 0;
      if (Number.isSafeInteger(date) && date > 0) dated.push({ model: m, date });
      else undated.push(m);
    }
    dated.sort((a, b) => b.date - a.date);
    const groups: PickerGroup[] = [];
    if (dated.length) groups.push({ title: "Newest first", rows: dated.map(({ model }) => model), hiddenCount: 0 });
    if (undated.length) groups.push({ title: "Date unavailable", rows: undated, hiddenCount: 0 });
    return groups;
  }

  if (filter === "on-device") {
    const rows = models.filter((m) => isOnDeviceModel(m) && matches(m));
    return rows.length ? [{ title: "On-device models", rows, hiddenCount: 0 }] : [];
  }

  if (filter !== "all") {
    const rows = models.filter((m) => !isOnDeviceModel(m) && m.provider === filter && matches(m));
    return rows.length ? [{ title: filter, provider: filter, rows, hiddenCount: 0 }] : [];
  }

  const rows = models.filter(matches);
  const local = rows.filter((m) => m.local);
  const mine = rows.filter((m) => !m.local && (m.configured || isCurrent(m)));
  const mineSet = new Set(mine);
  const byProvider = new Map<string, ModelOption[]>();
  for (const m of rows) {
    if (m.local || mineSet.has(m)) continue;
    const list = byProvider.get(m.provider);
    if (list) list.push(m);
    else byProvider.set(m.provider, [m]);
  }

  const out: PickerGroup[] = [];
  if (mine.length) out.push({ title: "Your models", rows: mine, hiddenCount: 0 });
  if (local.length) out.push({ title: "Downloaded models", rows: local, hiddenCount: 0 });
  for (const [provider, list] of byProvider) {
    if (searching || list.length <= inlineLimit || expanded.has(provider)) {
      out.push({ title: provider, provider, rows: list, hiddenCount: 0 });
    } else {
      out.push({ title: provider, provider, rows: [], hiddenCount: list.length });
    }
  }
  return out;
}

export interface ChatRoleChoice<T> {
  /** The chat picker group the row appears under ("Your models", "Downloaded models", a provider). */
  group: string;
  option: ModelOption;
  /** The role listing's row for the same route (readiness, thinking levels), when it has one. */
  row?: T;
}

/**
 * Chat role pickers (Companion conversation and work models, helper roles) offer exactly the
 * composer picker's models, in its grouping. `listed` only adds readiness and thinking levels to
 * routes the picker already shows; it never adds or removes a model. Rows match on provider and
 * model id together, so a ChatGPT and an OpenRouter route for the same model stay distinct.
 */
export function chatRoleChoices<T extends { provider: string; model_id: string }>(
  models: ModelOption[],
  listed: T[],
  isCurrent: (m: ModelOption) => boolean,
): ChatRoleChoice<T>[] {
  const byRoute = new Map(listed.map((row) => [JSON.stringify([row.provider, row.model_id]), row]));
  return buildPickerGroups(usableModels(models, isCurrent), {
    query: "",
    filter: "all",
    inlineLimit: Infinity,
    isCurrent,
  }).flatMap((group) => group.rows.map((option) => ({
    group: group.title,
    option,
    row: byRoute.get(JSON.stringify([option.provider, option.modelId])),
  })));
}

/** A role option's label names its provider, so the closed picker shows where the route goes. */
export function chatRoleLabel(option: Pick<ModelOption, "label" | "provider">): string {
  return `${option.label} · ${option.provider}`;
}

export interface RolePickerOption extends ModelOption {
  row?: ListedRoleModel;
  routeLabel?: string;
}

/** Keep the composer's display metadata; expand only the endpoint/account identities. */
export function rolePickerOptions(models: ModelOption[], routes: ListedRoleModel[], isCurrent: (option: ModelOption) => boolean): RolePickerOption[] {
  const byModel = new Map<string, ListedRoleModel[]>();
  for (const row of routes) {
    const key = JSON.stringify([row.provider, row.model_id]);
    const matching = byModel.get(key) ?? [];
    matching.push(row);
    byModel.set(key, matching);
  }
  return usableModels(models, isCurrent).flatMap((option): RolePickerOption[] => {
    const matching = byModel.get(JSON.stringify([option.provider, option.modelId]));
    if (!matching?.length) return [option];
    const labels = matching.map(row => [row.base_url, row.account_id && `Account ${row.account_id}`].filter(Boolean).join(' · '));
    return matching.map((row, index) => ({
      ...option, row,
      routeLabel: labels.filter(label => label === labels[index]).length > 1
        ? `${labels[index] ? `${labels[index]} · ` : ''}Route ${index + 1}` : labels[index] || undefined,
    }));
  });
}

/** Never guess which advertised route an ambiguous pre-route assignment meant. */
export function savedRoleRoute(options: RolePickerOption[], role: string, saved?: Selection) {
  const matching = saved ? options.filter(o => (!saved.provider || saved.provider === o.provider) && saved.model === o.modelId) : [];
  const pinned = matching.find(o => o.row?.route_id && o.row.sources.includes(`role:${role}`));
  const ambiguous = !!saved && !pinned && (matching.length > 1 || matching.some(o => o.row?.role_readiness?.chat?.reason_code === 'ambiguous_route'));
  return { selected: pinned ?? (ambiguous ? undefined : matching[0]), ambiguous };
}
