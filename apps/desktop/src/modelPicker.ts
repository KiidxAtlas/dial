import type { ModelInfo, ModelOption, OpenSnapshot, Setting } from "./types";
import type { ListedRoleModel, Selection } from "./roles";
import { providerName } from "./modelName.ts";

export const DEFAULT_INLINE_LIMIT = 12;
export const DEFAULT_RECENT_LIMIT = 5;

export type PickerFilter = "all" | "favorites" | "on-device" | (string & {});
export type PickerSort = "grouped" | "newest";

export function modelKey(m: Pick<ModelOption, "provider" | "modelId">): string {
  return `${m.provider}/${m.modelId}`;
}

/** Never infer a saved layer from equality: a project can pin the global value. */
export function modelDefault(setting?: Setting) {
  if (!setting || setting.redacted || typeof setting.value !== "string") return null;
  return {
    route: setting.value || null,
    source: setting.source === "project" ? "Project" : setting.source === "global" ? "Global" : null,
  };
}

/** The model and effort the user last chose, even while a running turn still uses the previous ones. */
export function chosenModel(snap: OpenSnapshot | null | undefined, models: ModelOption[]): ModelInfo | null {
  const applied = snap?.model ?? null;
  const pending = snap?.pendingChanges;
  if (!pending?.model && !pending?.thinking) return applied;
  const thinking = pending.thinking && pending.thinking !== "default" ? pending.thinking : null;
  const next = pending.model;
  if (!next || (applied && next.provider === applied.provider && next.modelId === applied.modelId))
    return applied && { ...applied, thinking };
  const option = models.find(m => m.provider === next.provider && m.modelId === next.modelId);
  const levels = option?.thinkingLevels ?? [];
  return {
    provider: next.provider, modelId: next.modelId, label: option?.label ?? next.modelId, local: option?.local,
    thinking, defaultThinking: option?.defaultThinking ?? null, levels, thinkingSettable: levels.length > 0,
    acceptsImages: option?.vision ?? null,
  };
}

export function sessionReasoning(model?: ModelInfo | null) {
  if (!model?.thinkingSettable) return null;
  // An explicit level can equal the default but won't follow changes to it.
  if (model.thinking) return { label: model.thinking, source: "Chat override" };
  if (model.local) return { label: "Auto", source: "Adaptive local effort" };
  return { label: model.defaultThinking ?? "Default", source: "Model default" };
}

/** A declared blank choice is the empty option, not an alias for the factory value. */
export function textChoices(choices: { value: string; label: string }[], fallback: string) {
  return {
    empty: choices.find((choice) => choice.value === "")?.label ?? fallback,
    options: choices.filter((choice) => choice.value !== ""),
  };
}

export function defaultModelOptions(models: ModelOption[]) {
  return usableModels(models).map((model) => ({
    value: modelKey(model), label: model.label, detail: model.provider,
    modelId: model.modelId, provider: model.provider,
  }));
}

/** One hint per mounted project. Only feed confirmed session switches, never recents or restores. */
export function modelDefaultHint() {
  let previous: { session: string; route: string } | undefined;
  let offered = false;
  return (session: string, model: ModelOption, currentDefault: string | null) => {
    if (offered) return false;
    const route = modelKey(model);
    const chat = model.roleReadiness?.chat;
    if (model.catalogOnly || (chat && chat.state !== 'ready') ||
        currentDefault === route || currentDefault === model.modelId) {
      previous = undefined;
      return false;
    }
    offered = previous?.route === route && previous.session !== session;
    previous = { session, route };
    return offered;
  };
}

export interface SavedFavoriteEntry {
  provider: string;
  model: string;
  [key: string]: unknown;
}

/** Add or remove a model in the engine's `model_favorites` array while preserving any extra route metadata on other entries. */
export function toggleFavoriteSelection(
  existing: readonly SavedFavoriteEntry[],
  target: Pick<ModelOption, "provider" | "modelId">,
  wantFavorite: boolean,
): SavedFavoriteEntry[] {
  const matches = (entry: SavedFavoriteEntry) =>
    entry.provider === target.provider && entry.model === target.modelId;
  const kept = existing.filter((entry) => !matches(entry));
  if (!wantFavorite) return kept;
  const current = existing.find(matches);
  return [...kept, current ?? { provider: target.provider, model: target.modelId }];
}

/** Record a recently chosen model key at the front of the list, deduplicated and capped. */
export function recordRecentModel(
  recents: readonly string[],
  key: string,
  limit = DEFAULT_RECENT_LIMIT,
): string[] {
  if (!key || limit <= 0) return [];
  return [key, ...recents.filter((item) => item !== key)].slice(0, limit);
}

export interface PickerGroup {
  title: string;
  provider?: string;
  rows: ModelOption[];
  collapsed?: { provider: string; count: number }[];
}

export interface PickerProvider {
  provider: string;
  count: number;
  hasVerifiedChat: boolean;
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
    if (m.listed || m.favorite || m.configured || m.local || isCurrent(m)) {
      activeProviders.add(m.provider);
    }
  }
  return models.filter((m) => {
    if (isCurrent(m) || m.favorite || m.configured || m.local || m.listed) return true;
    if (!m.catalogOnly) return true;
    if (ACCOUNT_SCOPED_PROVIDERS.has(m.provider)) return false;
    if (listedProviders.has(m.provider)) return false;
    return activeProviders.has(m.provider);
  });
}

export function isOnDeviceModel(m: ModelOption): boolean {
  return m.local || m.provider === "apple" || m.provider === "mlx";
}

/** Keep an exact role route's evidence separate from the provider-wide listing. */
export function chatReadiness(m: RolePickerOption) {
  return (m.row ? m.row.role_readiness : m.roleReadiness)?.chat;
}

export function unavailableForChat(m: RolePickerOption): boolean {
  const chat = chatReadiness(m);
  return chat?.state === 'needs_setup' &&
    (chat.reason_code === 'chat_loader_unavailable' || chat.reason_code === 'chat_role_not_supported');
}

/** Only a successful text probe verifies this route, not a declaration or live listing. */
export function verifiedChat(m: RolePickerOption): boolean {
  const chat = chatReadiness(m);
  return !m.catalogOnly && chat?.state === 'ready' && chat.evidence === 'probe';
}

export function pickerProviders(models: ModelOption[]): PickerProvider[] {
  const providers = new Map<string, PickerProvider>();
  for (const m of models) {
    if (isOnDeviceModel(m)) continue;
    const item = providers.get(m.provider) ?? { provider: m.provider, count: 0, hasVerifiedChat: false };
    item.count++;
    item.hasVerifiedChat ||= verifiedChat(m);
    providers.set(m.provider, item);
  }
  return [...providers.values()].sort((a, b) => providerName(a.provider).localeCompare(providerName(b.provider)));
}

export interface BuildGroupsOptions {
  query: string;
  filter: PickerFilter;
  sort?: PickerSort;
  expandedProviders?: ReadonlySet<string>;
  isCurrent: (m: ModelOption) => boolean;
  isFavorite?: (m: ModelOption) => boolean;
  recentKeys?: readonly string[];
  inlineLimit?: number;
}

function floatFavorites(rows: ModelOption[], isFavorite: (m: ModelOption) => boolean): ModelOption[] {
  const favs: ModelOption[] = [];
  const rest: ModelOption[] = [];
  for (const m of rows) {
    if (isFavorite(m)) favs.push(m);
    else rest.push(m);
  }
  return favs.length ? [...favs, ...rest] : rows;
}

/**
 * Group models for the composer picker.
 * - Typing a query always searches across every matching usable model without collapsing.
 * - Selecting a specific provider shows all of that provider's usable models, with favorites first.
 * - The default "all" view leads with Favorites and Recent, then Your models and Local.
 *   Discover combines the remaining catalogs, collapsing large ones until searched or expanded.
 *   Models that need setup come last.
 */
export function buildPickerGroups(
  models: ModelOption[],
  options: BuildGroupsOptions,
): PickerGroup[] {
  const { query, filter, isCurrent } = options;
  const isFavorite = options.isFavorite ?? ((m: ModelOption) => !!m.favorite);
  const recentKeys = options.recentKeys ?? [];
  const expanded = options.expandedProviders ?? new Set<string>();
  const inlineLimit = options.inlineLimit ?? DEFAULT_INLINE_LIMIT;
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const searching = words.length > 0;
  const matches = (m: ModelOption) => {
    if (!searching) return true;
    const text = `${m.label} ${m.modelId} ${m.provider} ${providerName(m.provider)} ${(m as RolePickerOption).routeLabel ?? ''}`.toLowerCase();
    return words.every((w) => text.includes(w));
  };

  if (options.sort === "newest") {
    const dated: { model: ModelOption; date: number }[] = [];
    const undated: ModelOption[] = [];
    for (const m of models) {
      if (!matches(m)) continue;
      if (filter === "favorites") {
        if (!isFavorite(m)) continue;
      } else {
        const local = isOnDeviceModel(m);
        if (filter === "on-device" ? !local : filter !== "all" && (local || m.provider !== filter)) continue;
      }
      const date = m.createdAt ?? 0;
      if (Number.isSafeInteger(date) && date > 0) dated.push({ model: m, date });
      else undated.push(m);
    }
    dated.sort((a, b) => b.date - a.date);
    const groups: PickerGroup[] = [];
    if (dated.length) groups.push({ title: "Newest first", rows: dated.map(({ model }) => model) });
    if (undated.length) groups.push({ title: "Date unavailable", rows: undated });
    return groups;
  }

  if (filter === "favorites") {
    const rows = models.filter((m) => isFavorite(m) && matches(m));
    return rows.length ? [{ title: "Favorites", rows }] : [];
  }

  if (filter === "on-device") {
    const rows = floatFavorites(models.filter((m) => isOnDeviceModel(m) && matches(m)), isFavorite);
    return rows.length ? [{ title: "Local", rows }] : [];
  }

  if (filter !== "all") {
    const rows = floatFavorites(
      models.filter((m) => !isOnDeviceModel(m) && m.provider === filter && matches(m)),
      isFavorite,
    );
    return rows.length ? [{ title: filter, provider: filter, rows }] : [];
  }

  const rows = models.filter(matches);
  const favorites = rows.filter(isFavorite);
  const favoriteSet = new Set(favorites);
  const recent: ModelOption[] = [];
  if (recentKeys.length) {
    const byKey = new Map<string, ModelOption>();
    for (const m of rows) {
      if (favoriteSet.has(m)) continue;
      const key = modelKey(m);
      if (!byKey.has(key)) byKey.set(key, m);
    }
    for (const key of recentKeys) {
      const hit = byKey.get(key);
      if (hit) recent.push(hit);
    }
  }
  const topSet = new Set([...favorites, ...recent]);
  const blocked: ModelOption[] = [];
  const local: ModelOption[] = [];
  const mine: ModelOption[] = [];
  const byProvider = new Map<string, ModelOption[]>();
  for (const m of rows) {
    if (topSet.has(m)) continue;
    if (!isCurrent(m) && chatReadiness(m)?.state === 'needs_setup') blocked.push(m);
    else if (isOnDeviceModel(m)) local.push(m);
    else if (m.configured || isCurrent(m)) mine.push(m);
    else {
      const list = byProvider.get(m.provider) ?? [];
      list.push(m);
      byProvider.set(m.provider, list);
    }
  }

  const out: PickerGroup[] = [];
  if (favorites.length) out.push({ title: "Favorites", rows: favorites });
  if (recent.length) out.push({ title: "Recent", rows: recent });
  if (mine.length) out.push({ title: "Your models", rows: mine });
  if (local.length) out.push({ title: "Local", rows: local });
  if (byProvider.size) {
    const discover: ModelOption[] = [];
    const collapsed = [];
    for (const [provider, list] of byProvider) {
      if (!searching && list.length > inlineLimit && !expanded.has(provider)) {
        collapsed.push({ provider, count: list.length });
      } else {
        for (const m of list) discover.push(m);
      }
    }
    discover.sort((a, b) => Number(verifiedChat(b)) - Number(verifiedChat(a)));
    out.push({ title: 'Discover', rows: discover, collapsed });
  }
  const setup = blocked.filter(m => !unavailableForChat(m));
  const unavailable = blocked.filter(unavailableForChat);
  if (setup.length) out.push({ title: "Needs setup", rows: setup });
  if (unavailable.length) out.push({ title: "Unavailable for chat", rows: unavailable });
  return out;
}

export interface ChatRoleChoice<T> {
  /** The chat picker group the row appears under (Your models, Local, Discover, etc.). */
  group: string;
  option: ModelOption;
  /** The role listing's row for the same route (readiness, thinking levels), when it has one. */
  row?: T;
}

/**
 * Chat role pickers (Companion and Task models, helper roles) offer exactly the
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
  return `${option.label} · ${providerName(option.provider)}`;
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
