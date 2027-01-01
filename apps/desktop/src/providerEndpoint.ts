// Custom model endpoints (`providers.<id>` in the engine config) and the "Test connection"
// result: pure checks and wording, so the Providers page stays a thin view.
import type { SettingScope } from "./types.ts";

/** Wire protocols a self-hosted or proxy endpoint usually speaks (`ApiProtocol`, kebab-case). */
export const ENDPOINT_PROTOCOLS = [
  { value: "chat-completions", label: "OpenAI-compatible (Chat Completions)" },
  { value: "responses", label: "OpenAI Responses" },
  { value: "anthropic", label: "Anthropic Messages" },
  { value: "gemini", label: "Google Gemini" },
  { value: "ollama", label: "Ollama native" },
] as const;

export interface EndpointForm {
  id: string;
  label: string;
  baseUrl: string;
  protocol: string;
  apiKeyEnv: string;
  allowInsecure: boolean;
}

export interface EndpointCheck {
  /** Per-field problems that block saving. */
  errors: Partial<Record<"id" | "baseUrl" | "apiKeyEnv" | "protocol", string>>;
  /** Saving works, but the endpoint may not. */
  warnings: string[];
}

/** Mirrors the engine's `is_local_host`: plain HTTP is allowed there without `allow_insecure`. */
export function isLocalHost(host: string): boolean {
  const h = host.replace(/^\[|\]$/g, "").toLowerCase();
  const v4 = h.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (v4) {
    const [a, b] = [Number(v4[1]), Number(v4[2])];
    return a === 127 || a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254);
  }
  if (h.includes(":")) return h === "::1" || /^f[cd]/.test(h) || /^fe[89ab]/.test(h);
  return h === "localhost" || h.endsWith(".localhost") || h.endsWith(".local") || h.endsWith(".docker.internal");
}

/** Whether a base URL points at this computer or the local network, where servers rarely need a key. */
export function localEndpoint(baseUrl: string): boolean {
  try {
    return isLocalHost(new URL(baseUrl.trim()).hostname);
  } catch {
    return false;
  }
}

/** Validate the "Add custom endpoint" form against the providers Dial already knows. */
export function checkEndpoint(form: EndpointForm, existing: Iterable<string>): EndpointCheck {
  const errors: EndpointCheck["errors"] = {};
  const warnings: string[] = [];
  const id = form.id.trim();
  const taken = new Set([...existing].map((p) => p.toLowerCase()));
  if (!id) errors.id = "Give the endpoint a short id, such as my-proxy.";
  else if (!/^[a-z0-9-]+$/.test(id)) errors.id = "Use lowercase letters, digits and dashes only.";
  else if (taken.has(id)) errors.id = `“${id}” is already a provider. Pick another id.`;

  const raw = form.baseUrl.trim();
  let url: URL | null = null;
  try {
    url = raw ? new URL(raw) : null;
  } catch {
    url = null;
  }
  if (!raw) errors.baseUrl = "Enter the server address, such as http://localhost:11434/v1.";
  else if (!url || (url.protocol !== "http:" && url.protocol !== "https:") || !url.hostname) errors.baseUrl = "Start with http:// or https:// and include a host.";
  else if (url.protocol === "http:" && !isLocalHost(url.hostname) && !form.allowInsecure) {
    warnings.push(`Plain http:// to ${url.hostname} is refused unless you allow insecure connections (allow_insecure). Use https:// or tick “Allow plain HTTP”.`);
  }

  if (!ENDPOINT_PROTOCOLS.some((p) => p.value === form.protocol)) errors.protocol = "Pick a protocol.";
  const env = form.apiKeyEnv.trim();
  if (env && !/^[A-Za-z_][A-Za-z0-9_]*$/.test(env)) errors.apiKeyEnv = "A variable name uses letters, digits and underscores, such as MY_PROXY_KEY.";
  return { errors, warnings };
}

/** The `providers.<id>` table saved for a valid form; empty fields are left out. */
export function endpointTable(form: EndpointForm): Record<string, unknown> {
  const table: Record<string, unknown> = {
    label: form.label.trim() || form.id.trim(),
    base_url: form.baseUrl.trim().replace(/\/+$/, ""),
    protocol: form.protocol,
  };
  if (form.apiKeyEnv.trim()) table.api_key_env = form.apiKeyEnv.trim();
  if (form.allowInsecure) table.allow_insecure = true;
  return table;
}

/** A saved `providers.<id>` table as the form shows it, for editing. */
export function endpointForm(id: string, spec: Record<string, unknown>): EndpointForm {
  const text = (v: unknown) => (typeof v === "string" ? v : "");
  return {
    id,
    label: text(spec.label) === id ? "" : text(spec.label),
    baseUrl: text(spec.base_url),
    // A protocol this form does not list is kept as saved (the page offers it as an option).
    protocol: text(spec.protocol) || "chat-completions",
    apiKeyEnv: text(spec.api_key_env),
    allowInsecure: spec.allow_insecure === true,
  };
}

/** Keep only the target layer's leaves, then apply fields the user actually changed. Older
 *  engines can supply just the aggregate layer; in that case use the original table as before. */
export function editedTable(saved: Record<string, unknown>, form: EndpointForm, scope: SettingScope, sources?: Record<string, SettingScope>): Record<string, unknown> | null {
  const before = endpointTable(endpointForm(form.id, saved));
  const after = endpointTable(form);
  const fields = ["label", "base_url", "protocol", "api_key_env", "allow_insecure"];
  const changes = fields.filter(key => before[key] !== after[key]);
  if (!changes.length) return null;
  const selectLayer = (table: Record<string, unknown>, prefix = ""): Record<string, unknown> => Object.fromEntries(
    Object.entries(table).flatMap(([key, value]) => {
      const path = prefix + key;
      if (!sources || sources[path] === scope) return [[key, value]];
      if (!value || typeof value !== "object" || Array.isArray(value)) return [];
      const children = selectLayer(value as Record<string, unknown>, `${path}.`);
      return Object.keys(children).length ? [[key, children]] : [];
    }),
  );
  const table = selectLayer(saved);
  for (const key of changes) {
    if (key in after) table[key] = after[key];
    else if (key === "allow_insecure" && scope === "project") table[key] = false;
    else {
      if (sources?.[key] === "global" && scope === "project") {
        throw new Error("This API key variable is inherited. Clear it in the global configuration instead.");
      }
      delete table[key];
    }
  }
  const containsHidden = (value: unknown): boolean => value === "<redacted>" || (!!value && typeof value === "object" && Object.values(value).some(containsHidden));
  if (containsHidden(table)) throw new Error("This endpoint has hidden settings in the selected layer. Edit its configuration directly to preserve them.");
  return table;
}

/** `list_models` with `refresh: true`: the parts a connection test reads. */
export interface ProviderStatus {
  id: string;
  label?: string;
  base_url?: string | null;
  state: string;
  detail?: string;
  models?: number;
}
export interface ListedReply {
  models?: { provider?: string; model_id?: string; label?: string; sources?: string[] }[];
  checked?: { provider_status?: ProviderStatus[] } | null;
}
export interface TestResult {
  /** null means there was no live result, not that the connection failed. */
  ok: boolean | null;
  text: string;
}

const LIVE_STATES = new Set(["ok", "reachable"]);
const STATE_TEXT: Record<string, string> = {
  "auth-required": "Needs an API key or sign-in",
  "not-set-up": "Not set up",
  unavailable: "Could not connect",
  disabled: "Turned off in the configuration",
};

/** Local servers the Providers page looks for. The engine finds them at their usual addresses, or
 *  at the ones its environment names, so their models need no custom endpoint. */
const LOCAL_SERVERS = [
  { id: "ollama", name: "Ollama" }, { id: "lm-studio", name: "LM Studio" },
  { id: "mlx-serve", name: "MLX-Serve" }, { id: "llama-cpp", name: "llama.cpp" },
];
export interface LocalServer {
  id: string;
  name: string;
  running: boolean;
  models: number;
  text: string;
}
export function localServers(reply: ListedReply): LocalServer[] {
  const statuses = reply.checked?.provider_status ?? [];
  // Keep the two setup shortcuts on older engines; show other servers only when probed.
  return LOCAL_SERVERS.filter(({ id }) => id === "ollama" || id === "lm-studio" || statuses.some(s => s.id === id)).map(({ id, name }) => {
    const seen = statuses.filter((s) => s.id === id);
    const up = seen.find((s) => s.state === "reachable");
    const count = Number(up?.models ?? 0);
    const text = up
      ? [up.base_url, count ? plural(count) : `No models yet. Load a model in ${name}, then check again.`].filter(Boolean).join(" · ")
      : seen.some((s) => s.state === "auth-required")
        ? "This endpoint asks for a key. Add it as a custom endpoint to save one."
        : `Start ${name}, then check again.`;
    return { id, name, running: !!up, models: count, text };
  });
}

const plural = (n: number) => `${n} model${n === 1 ? "" : "s"}`;

/** Model discovery can establish endpoint reachability, not successful chat or a working key. */
export function testResult(reply: ListedReply, provider: string): TestResult {
  // Prefer live evidence to a cached catalog, even when the catalog has more rows.
  const rank = (s: ProviderStatus) => (LIVE_STATES.has(s.state) ? 2 : 0) + (Number(s.models ?? 0) > 0 ? 1 : 0);
  const status = (reply.checked?.provider_status ?? [])
    .filter((s) => s.id === provider)
    .reduce<ProviderStatus | undefined>((best, s) => (!best || rank(s) > rank(best) ? s : best), undefined);
  // An agy model can be saved in config even when the engine cannot find the binary.
  if (!status && provider === "antigravity-cli" && Array.isArray(reply.checked?.provider_status)) {
    return { ok: false, text: "The engine did not report Antigravity CLI. Check that agy is installed and visible to Dial, and that the engine supports it." };
  }
  if (status) {
    const detail = status.detail?.trim();
    const models = Number(status.models ?? 0);
    if (status.state === "cached" || status.state === "ready") {
      const source = status.state === "cached" ? "Cached catalog" : "Configured";
      return { ok: null, text: `${source}${models ? ` · ${plural(models)}` : ""}. Connection not confirmed.${detail ? ` ${detail}` : ""}` };
    }
    if (LIVE_STATES.has(status.state)) {
      return models > 0
        ? { ok: true, text: `✓ Connected · ${plural(models)}` }
        : { ok: true, text: `Connected, but no models were listed${detail ? `: ${detail}` : ""}` };
    }
    const head = STATE_TEXT[status.state] ?? status.state;
    return { ok: false, text: detail ? `${head}: ${detail}` : head };
  }
  const rows = (reply.models ?? []).filter(m => m.provider === provider);
  if (rows.length) {
    const listed = rows.filter(m => m.sources?.includes("listing")).length;
    const catalogOnly = rows.every(m => m.sources?.length && m.sources.every(s => s === "catalog"));
    const source = listed ? `${plural(listed)} listed` : catalogOnly ? "Catalog only" : "Known models";
    return { ok: null, text: `${source}. Connection not confirmed.` };
  }
  if (Array.isArray(reply.checked?.provider_status)) {
    return { ok: null, text: "Dial did not check this provider. If you just added it, restart the engine (Settings › Updates) and test again." };
  }
  return { ok: false, text: "No models found" };
}

/** The `list_models` provider id behind a Providers-page entry: an API key's `api-key:openai`
 *  is `openai`; the ChatGPT account (`openai` in `auth_providers`) lists as `chatgpt`. */
export function testProviderId(entry: string): string {
  if (entry.startsWith("api-key:")) return entry.slice("api-key:".length);
  return entry === "openai" ? "chatgpt" : entry;
}
