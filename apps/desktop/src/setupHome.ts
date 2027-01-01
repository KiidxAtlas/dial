// What Settings › Home says about each part of the setup. Wording only: the component reads the state.
import type { ConnectorRow } from "./connectors";
import type { SearchKey } from "./webSearch";

export interface HomeRow {
  /** The Settings page the button opens. */
  page: "providers" | "extensions" | "skills" | "websearch";
  label: string;
  detail: string;
  status?: { text: string; kind?: "ok" | "warn" | "bad" };
  action?: string;
  /** Dial cannot answer without this, so its button leads. */
  primary?: boolean;
}
/** What one check found: `null` while it runs. */
export type Check<T> = { value: T } | { error: string } | null;

const FAILED = { text: "Could not check", kind: "warn" } as const;
const listed = (names: string[]) => names.length > 3 ? `${names.slice(0, 3).join(", ")} and ${names.length - 3} more` : names.join(", ");

/** `model` is the open chat's model, `chosen` the saved default to show without a project; `unconfirmed` means nothing shows how that model is reached. */
export function modelRow(model: string, unconfirmed: boolean, connected: Check<string[]>, project: boolean, chosen = ""): HomeRow {
  const row = { page: "providers", label: "AI model" } as const;
  const names = connected && "value" in connected ? connected.value : [];
  const via = names.length ? `Connected: ${listed(names)}.` : "";
  if (model && !unconfirmed) return { ...row, detail: [`This chat uses ${model}.`, via].filter(Boolean).join(" "), status: { text: "Ready", kind: "ok" }, action: "Manage" };
  if (names.length && !project && chosen) return { ...row, detail: `New chats start with ${chosen}. ${via}`, status: { text: "Ready", kind: "ok" }, action: "Manage" };
  if (names.length) return { ...row, detail: `${via} ${project ? "Choose a model for this chat from the model menu." : "Choose the model new chats start with."}`, status: { text: "Connected", kind: "ok" }, action: "Manage" };
  if (!connected) return { ...row, detail: "Checking…" };
  if ("error" in connected) return { ...row, detail: connected.error, status: FAILED, action: "Open" };
  return { ...row, detail: "Sign in to an account you already have, add an API key, or run a model on this computer.", status: { text: "Not set up", kind: "warn" }, action: "Connect a model", primary: true };
}

export function connectorsRow(rows: Check<ConnectorRow[]>): HomeRow {
  const row = { page: "extensions", label: "Connectors" } as const;
  const about = "Let Dial use apps such as GitHub, Slack or your calendar.";
  if (!rows) return { ...row, detail: "Checking…" };
  if ("error" in rows) return { ...row, detail: rows.error, status: FAILED, action: "Open" };
  const added = rows.value.filter(r => r.origin === "installed"), on = added.filter(r => r.state === "enabled");
  if (!added.length) return { ...row, detail: about, status: { text: "None yet" }, action: "Add a connector" };
  return { ...row, detail: on.length ? `${listed(on.map(r => r.title || r.id))}.` : "Every connector you added is turned off.", status: { text: `${on.length} on` }, action: "Manage" };
}

export function skillsRow(skills: Check<{ on: boolean }[]>): HomeRow {
  const row = { page: "skills", label: "Skills" } as const;
  const about = "Ready-made instructions for bigger tasks.";
  if (!skills) return { ...row, detail: "Checking…" };
  if ("error" in skills) return { ...row, detail: skills.error, status: FAILED, action: "Open" };
  if (!skills.value.length) return { ...row, detail: about, status: { text: "None yet" }, action: "Add a skill" };
  return { ...row, detail: `${about} Dial picks one when it fits.`, status: { text: `${skills.value.filter(s => s.on).length} on` }, action: "Manage" };
}

/** `keys` is `null` for an engine that cannot store search keys. `pinned` is `web.search_provider`
 *  and `custom` is `web.search_url`. */
export function webSearchRow(keys: Check<SearchKey[] | null>, pinned: unknown, custom: unknown): HomeRow {
  const row = { page: "websearch", label: "Web search" } as const;
  if (typeof custom === "string" && custom.trim()) return { ...row, detail: "Uses your own search URL.", action: "Manage" };
  if (!keys) return { ...row, detail: "Checking…" };
  if ("error" in keys) return { ...row, detail: keys.error, status: FAILED, action: "Open" };
  const ready = (keys.value ?? []).filter(k => k.key_saved || k.in_environment);
  const only = keys.value?.find(k => k.service === pinned);
  if (only && !ready.includes(only)) return { ...row, detail: `Set to use only ${only.name}, which has no key.`, status: { text: "Needs a key", kind: "warn" }, action: "Fix" };
  if (only) return { ...row, detail: `Uses ${only.name}.`, status: { text: "Key added" }, action: "Manage" };
  if (ready.length) return { ...row, detail: `Keys for ${listed(ready.map(k => k.name))}.`, status: { text: "Key added" }, action: "Manage" };
  return { ...row, detail: "Uses free search engines. A search service with a key is steadier.", status: { text: "No key needed" }, action: keys.value ? "Add a key" : "Open" };
}
