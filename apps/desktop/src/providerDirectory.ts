// Every provider Dial can connect, as one list: an account and an API key for the same provider id
// are two ways into one entry, not two entries.
import type { KeyProvider } from "./providerKeys";

export interface ProviderEntry {
  id: string;
  name: string;
  /** How it can still be connected, in words. */
  detail: string;
  /** The `auth_providers` id to sign in with, when that is offered and not done. */
  account?: string;
  /** The `api-key:<id>` to save a key for, when that is offered and not done. */
  key?: string;
  /** Extra text search matches, such as "ChatGPT" for OpenAI. */
  words: string;
}

/** Listed first; everything else follows by name. */
const COMMON = ["anthropic", "openai", "gemini", "copilot", "openrouter"];

/** What is left to connect. A provider with nothing left to add is not listed. */
export function providerDirectory(accounts: readonly { provider: string; name: string; signed_in: boolean }[], keys: readonly KeyProvider[]): ProviderEntry[] {
  const ids = new Set([...accounts.map(a => a.provider), ...keys.map(k => k.provider.replace(/^api-key:/, ""))]);
  const rank = (id: string) => COMMON.includes(id) ? COMMON.indexOf(id) : COMMON.length;
  return [...ids].flatMap(id => {
    const account = accounts.find(a => a.provider === id), key = keys.find(k => k.provider === `api-key:${id}`);
    const signIn = account && !account.signed_in, addKey = key && !key.key_saved;
    if (!signIn && !addKey) return [];
    const name = key?.name ?? account?.name ?? id;
    // "Claude subscription" says more than "account" when the entry carries the company's name.
    const way = account && account.name !== name ? account.name : "Account";
    return [{ id, name, detail: [signIn && way, addKey && "API key"].filter(Boolean).join(" or "),
      account: signIn ? account.provider : undefined, key: addKey ? key.provider : undefined, words: `${id} ${account?.name ?? ""}` }];
  }).sort((a, b) => rank(a.id) - rank(b.id) || a.name.localeCompare(b.name));
}

export function matchProviders(entries: readonly ProviderEntry[], query: string): ProviderEntry[] {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  return entries.filter(e => terms.every(t => `${e.name} ${e.words}`.toLowerCase().includes(t)));
}
