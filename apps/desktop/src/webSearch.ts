import type { KeyProvider } from "./providerKeys";
import type { ToolEntry } from './types';
export interface ResearchSource {
  query: string; url: string; host: string; title: string; snippet: string;
  provider: string | null; cached: boolean; intent?: string | null; locked?: string | null;
  branch?: string; claims?: string[];
  /** Optional explicit parent query/source link when supplied by engine receipts. */
  parentId?: string | null;
  /** Optional explicit evidence stance relative to a cited claim or parent source. */
  relation?: 'supports' | 'conflicts' | null;
}

/** Keep each passage's retrieval context. Never infer the service from a requested provider. */
export function researchEvidence(tools: readonly ToolEntry[]) {
  const rows = new Map<string, ResearchSource>();
  const providers = new Set<string>();
  const queries = new Set<string>();
  const notes = new Set<string>();
  let searches = 0, cached = 0;
  for (const tool of tools) {
    if (!tool.search || tool.state !== 'succeeded') continue;
    const { results, provider, note } = tool.search;
    searches++;
    if (tool.search.cached) cached++;
    if (provider) providers.add(provider === 'exa' ? 'Exa' : provider);
    if (note) notes.add(note);
    let query = tool.target.trim();
    if (tool.input?.caption === 'arguments') {
      try {
        const args = JSON.parse(tool.input.text);
        const raw = typeof args?.query === 'string' ? args.query : typeof args?.input?.query === 'string' ? args.input.query : '';
        query = raw.trim();
        // Keep local exclusion URLs out of ordinary refresh, verification and Follow queries.
        if (args?.intent === 'similar' && query.includes('://')) query = query.split('\n').slice(1).join('\n').trim();
      } catch { query = ''; }
    } else if (query.includes('://')) {
      // A compact receipt may only show the seed, not the searchable description.
      query = '';
    }
    if (query) queries.add(query);
    for (const result of results) {
      const url = sourceLink(result.url);
      if (!url) {
        notes.add(`Skipped unsafe or invalid link: ${result.title || 'Untitled'}`);
        continue;
      }
      if (rows.has(url.href)) continue;
      const origin = result.origin;
      if (origin?.provider) providers.add(origin.provider === 'exa' ? 'Exa' : origin.provider);
      rows.set(url.href, { ...result, query, host: url.host, url: url.href,
        provider: origin ? origin.provider : provider, cached: origin?.cached ?? tool.search.cached,
        intent: tool.search.intent, locked: tool.search.locked, branch: origin?.branch });
    }
  }
  if (!searches) return null;
  const count = rows.size;
  const label = [`${count} ${count === 1 ? 'source' : 'sources'}`, ...providers,
    cached === searches ? 'Cached' : cached ? 'Partly cached' : ''].filter(Boolean).join(' · ');
  const sources = [...rows.values()];
  const poweredByExa = sources.length > 0 && sources.every(source => source.provider === 'exa');
  const changes = new Set<string>();
  const checks: { label: string; outcome: ToolEntry['outcome'] }[] = [];
  for (const tool of tools) {
    for (const path of tool.changedPaths ?? []) changes.add(path);
    if (tool.outcome?.startsWith('check')) checks.push({ label: tool.target || tool.label, outcome: tool.outcome });
  }
  return { rows: sources, label, notes: [...notes], queries: [...queries], poweredByExa,
    changes: [...changes], checks, searches };
}

/** Use one canonical destination for the displayed host and the app's link handler. */
export function sourceLink(text: string): URL | null {
  if (!/^https?:\/\//i.test(text) || /[\s\\]/.test(text)) return null;
  try {
    const url = new URL(text);
    return url.username || url.password ? null : url;
  } catch { return null; }
}

/** A search service from `auth_providers.search_keys`. */
export interface SearchKey extends KeyProvider {
  /** The name `web.search_provider` accepts. */
  service: string;
  variable: string;
  in_environment: boolean;
  key_url: string;
}

const FREE: Record<string, string> = { duckduckgo: "DuckDuckGo", startpage: "Startpage", mojeek: "Mojeek", ecosia: "Ecosia" };

/** Which services the next search uses, in words. `pinned` is `web.search_provider`; `custom` is
 *  `web.search_url`, which replaces every service. */
export function searchRoute(pinned: unknown, order: readonly string[], services: readonly SearchKey[], custom?: unknown): string {
  if (typeof custom === "string" && custom.trim()) return "Your own search URL. Remove it from the web settings below to use these services.";
  const name = (id: string) => services.find(s => s.service === id)?.name ?? FREE[id] ?? id;
  if (typeof pinned === "string" && pinned && pinned !== "auto") {
    const service = services.find(s => s.service === pinned);
    return service && !service.key_saved && !service.in_environment
      ? `Only ${service.name}, which has no key yet. Add one below or change Search provider to Automatic.`
      : `Only ${name(pinned)}, chosen under Search provider.`;
  }
  const keyed = order.filter(id => !Object.hasOwn(FREE, id));
  if (!keyed.length) return "Free search engines, starting with DuckDuckGo. They can be blocked at times; a service with a key is steadier.";
  return `${keyed.map(name).join(", then ")}. If ${keyed.length > 1 ? "they fail" : "it fails"}, free search engines.`;
}
