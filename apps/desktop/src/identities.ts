// Identities: reusable agent personas with AGENTS.md, reference files (PDFs/docs),
// internalized site links, and stack/project documentation.
// Mirrors `src-tauri/src/identities.rs`; Rust owns disk storage and validates every value.

import { reactive, shallowReactive, watch } from "vue";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { ask } from "./confirmation";
import { showToast, snapshot } from "./bridge";
import { ui } from "./ui";
import { promptKey, type IdentityTurn } from "./identityTurns";

export interface IdentityFile {
  id: string;
  name: string;
  storedName: string;
  kind: string;
  size: number;
  note: string;
  added: number;
}

export interface IdentityLink {
  id: string;
  url: string;
  title: string;
  usage: string;
  fetchedAt: number | null;
  fetchError: string | null;
  contentBytes: number;
  added: number;
}

export interface IdentityLinkFull extends IdentityLink {
  content: string;
}

export interface IdentityDoc {
  id: string;
  title: string;
  topic: string;
  enabled: boolean;
  updated: number;
  contentBytes: number;
}

export interface IdentityDocFull extends IdentityDoc {
  content: string;
}

export interface IdentityActionDraft {
  name: string;
  prompt: string;
  onLoad: boolean;
  everyMinutes: number | null;
  scheduledAt?: number | null;
}

export interface IdentityAction extends IdentityActionDraft {
  id: string;
  revision: string;
}

export interface IdentityDef {
  version: number;
  id: string;
  name: string;
  /** Optional typed and spoken name, distinct from the display title. */
  addressName?: string;
  description: string;
  icon: string;
  accent: string;
  created: number;
  updated: number;
  changedByAgent: boolean;
  files: IdentityFile[];
  links: IdentityLink[];
  docs: IdentityDoc[];
  actions: IdentityAction[];
  /** Workspace root this Identity is listed in; empty lists it in every project. */
  project?: string;
}

export interface IdentitySummary {
  id: string;
  name: string;
  addressName?: string;
  description: string;
  icon: string;
  accent: string;
  updated: number;
  changedByAgent: boolean;
  hasAgentsMd: boolean;
  fileCount: number;
  linkCount: number;
  docCount: number;
  /** Workspace root this Identity is listed in; empty lists it in every project. */
  project?: string;
}

export function identityResources(item: IdentitySummary): string {
  const parts: string[] = [];
  if (item.hasAgentsMd) parts.push("AGENTS.md");
  if (item.fileCount) parts.push(`${item.fileCount} ${item.fileCount === 1 ? "file" : "files"}`);
  if (item.linkCount) parts.push(`${item.linkCount} ${item.linkCount === 1 ? "link" : "links"}`);
  if (item.docCount) parts.push(`${item.docCount} ${item.docCount === 1 ? "doc" : "docs"}`);
  return parts.join(" · ");
}

export interface IdentityFull {
  def: IdentityDef;
  agentsMd: string;
  links: IdentityLinkFull[];
  docs: IdentityDocFull[];
  resourcesDir: string;
}

export interface MetaPatch {
  name?: string;
  /** Set to an empty string to keep addressing by the display title. */
  addressName?: string;
  description?: string;
  icon?: string;
  accent?: string;
  agentsMd?: string;
  /** An absolute workspace root to list the Identity only there; "" lists it everywhere. */
  project?: string;
}

export interface LinkPatch {
  url?: string;
  title?: string;
  usage?: string;
  content?: string;
}

export interface DocPatch {
  title?: string;
  topic?: string;
  enabled?: boolean;
  content?: string;
}

export const IDENTITY_ICONS = ["✦", "◆", "⚡", "⌘", "❖", "◎", "▲", "◈", "★", "⬡", "⚙", "✎"] as const;
export const IDENTITY_ACCENTS = [
  "#6366f1", // indigo
  "#0ea5e9", // sky
  "#10b981", // emerald
  "#f59e0b", // amber
  "#ef4444", // rose
  "#a855f7", // purple
  "#14b8a6", // teal
  "#f97316", // orange
] as const;

const SESSION_IDENTITIES_KEY = "dial.session-identities.v1";

function loadSessionMap(): Record<string, string> {
  try {
    const raw = localStorage.getItem(SESSION_IDENTITIES_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, string> = {};
    for (const [k, v] of Object.entries(parsed)) {
      if (typeof v === "string" && v.trim()) out[k] = v;
    }
    return out;
  } catch {
    return {};
  }
}

interface Selection {
  id: string | null;
  changedByAgent: boolean;
}

interface Preferences {
  agentLocked: boolean;
  selections: Record<string, Selection>;
}

function sessionKey(root: string, sessionId: string): string {
  return `${root}\0${sessionId}`;
}

let preferenceWork: Promise<unknown> = Promise.resolve();

function queuePreferences<T>(run: () => Promise<T>): Promise<T> {
  const next = preferenceWork.then(run);
  preferenceWork = next.catch(() => {});
  return next;
}

export async function settleIdentitySelection() {
  await preferenceWork;
}

async function refreshPreferences() {
  const legacy = identities.preferencesLoaded ? null : loadSessionMap();
  const prefs = await invoke<Preferences>("identities_preferences", { legacy });
  identities.agentLocked = prefs.agentLocked;
  identities.selections = prefs.selections;
  identities.preferencesLoaded = true;
  identities.preferencesError = null;
}

function preferencesFailed(error: unknown) {
  identities.preferencesError = String(error);
}

export function refreshIdentityPreferences() {
  return queuePreferences(refreshPreferences).catch((error) => {
    preferencesFailed(error);
    throw error;
  });
}

export function setAgentIdentityLock(locked: boolean) {
  return queuePreferences(async () => {
    await invoke("identities_set_agent_lock", { locked });
    await refreshPreferences();
  });
}

// --- Which prompts went out with an Identity, and what it carried (identityTurns.ts reads them) ---
const IDENTITY_TURNS_KEY = "dial.identity-turns.v1";

function loadTurns(): Record<string, IdentityTurn[]> {
  try {
    const parsed = JSON.parse(localStorage.getItem(IDENTITY_TURNS_KEY) ?? "{}");
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

function saveTurns(map: Record<string, IdentityTurn[]>) {
  try {
    // Bounded: the 300 most recently used sessions, 200 turns each.
    const entries = Object.entries(map).slice(-300).map(([k, v]) => [k, v.slice(-200)] as const);
    localStorage.setItem(IDENTITY_TURNS_KEY, JSON.stringify(Object.fromEntries(entries)));
  } catch {
    // Storage full: the marks still show for this run.
  }
}

/**
 * Remember that `prompt` went out with Identity `id`, and the resources Rust packed for it, so
 * the answer can name the Identity and what it drew on. A fresh session (no id yet) waits under its
 * project until `syncSessionIdentity` gives it one.
 */
export async function recordIdentityTurn(root: string, sessionId: string | null, id: string, prompt: string) {
  if (!isTauri()) return;
  const carried = await invoke<Omit<IdentityTurn, "prompt"> | null>("identities_turn_sources", { id }).catch(() => null);
  if (!carried) return;
  const turn: IdentityTurn = { ...carried, prompt: promptKey(prompt) };
  // A fresh session may have got its id while the sources were read.
  const snap = snapshot.value;
  sessionId ??= snap?.workspace?.root === root ? (snap.sessionId ?? null) : null;
  const key = sessionId ? sessionKey(root, sessionId) : `${root}\0`;
  const list = identities.turns[key] ?? [];
  delete identities.turns[key];
  identities.turns[key] = [...list, turn];
  if (sessionId) saveTurns(identities.turns);
}

/** The recorded Identity turns of a session, oldest first. */
export function identityTurnsFor(root: string, sessionId: string | null): IdentityTurn[] {
  return identities.turns[sessionId ? sessionKey(root, sessionId) : `${root}\0`] ?? [];
}

/** A refresh may be caused by another resource, or arrive while a save is in flight.
 * Only replace fields that still match the last snapshot, scoped to this Identity. */
export function useResourceDrafts<K extends string>(
  owner: () => string,
  items: () => ({ id: string } & Record<K, string>)[],
  fields: K[],
) {
  const drafts = shallowReactive<Record<string, Record<K, string>>>({});
  watch([owner, items], ([id, rows], [previousId, previous]) => {
    const baseline = new Map(previousId === id ? previous?.map(row => [row.id, row]) : []);
    const present = new Set(rows.map(row => row.id));
    for (const key of Object.keys(drafts)) if (!present.has(key)) delete drafts[key];
    for (const row of rows) {
      const before = baseline.get(row.id);
      if (!before) drafts[row.id] = shallowReactive({} as Record<K, string>);
      const draft = drafts[row.id];
      for (const field of fields) {
        if (!before || draft[field] === before[field]) draft[field] = row[field];
      }
    }
  }, { immediate: true });

  // Adopt native trimming and length limits without losing typing during the request.
  async function save(key: string, update: (values: Record<K, string>) => Promise<Record<K, string>>) {
    const draft = drafts[key];
    const submitted = { ...draft };
    const saved = await update(submitted);
    for (const field of fields) {
      if (draft[field] === submitted[field]) draft[field] = saved[field];
    }
  }
  return { drafts, save };
}

export function confirmResourceRemoval(kind: "file" | "link" | "doc" | "action", label: string) {
  // A doc exists only here. A file is a copy, and links and actions are entries in a list.
  const verb = kind === "doc" ? "Delete" : "Remove";
  return ask(`${verb} “${label}” from this Identity? This cannot be undone.`, {
    title: `${verb} ${kind}?`, okLabel: verb, kind: "warning",
  });
}

// Match MAX_FILE_BYTES in identities.rs before allocating a data URL or sending it over IPC.
function readIdentityFile(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    if (file.size > 64 * 1024 * 1024) throw new Error("Files are limited to 64 MiB each");
    const reader = new FileReader();
    reader.onload = () => {
      const str = String(reader.result ?? "");
      resolve(str.slice(str.indexOf(",") + 1));
    };
    reader.onerror = () => reject(reader.error ?? new Error("Could not read file"));
    reader.onabort = () => reject(new Error("File read cancelled"));
    reader.readAsDataURL(file);
  });
}

// Native sends identities-changed per item. Defer those reloads until the batch settles.
const importing = new Map<string, number>();
export async function importIdentityResources(id: string, files: (string | File)[], kind: "file" | "doc") {
  if (!files.length) return;
  importing.set(id, (importing.get(id) ?? 0) + 1);
  const failures: string[] = [];
  try {
    for (const file of files) {
      try {
        if (typeof file !== "string") await identityApi.addFileData(id, file.name, await readIdentityFile(file));
        else if (kind === "file") await identityApi.addFile(id, file);
        else await identityApi.importDoc(id, file);
      } catch (error) {
        const name = typeof file === "string" ? file.split(/[\\/]/).pop() : file.name;
        failures.push(`${name}: ${error}`);
      }
    }
  } finally {
    const pending = (importing.get(id) ?? 1) - 1;
    if (pending) importing.set(id, pending);
    else {
      importing.delete(id);
      await Promise.all([refreshIdentities(), ui.identityEditorId === id && loadIdentity(id)]);
    }
  }
  const added = files.length - failures.length;
  const summary = `${kind === "file" ? "Attached" : "Imported"} ${added} ${kind}${added === 1 ? "" : "s"}`;
  return failures.length ? `${summary}; ${failures.length} failed. ${failures.join("; ")}` : summary;
}

export const identityApi = {
  list: () => invoke<IdentitySummary[]>("identities_list"),
  get: (id: string) => invoke<IdentityFull>("identities_get", { id }),
  create: (name: string, opts?: { description?: string; icon?: string; accent?: string }) =>
    invoke<IdentityFull>("identities_create", {
      name,
      description: opts?.description ?? null,
      icon: opts?.icon ?? null,
      accent: opts?.accent ?? null,
    }),
  duplicate: (id: string) => invoke<IdentityFull>("identities_duplicate", { id }),
  export: (id: string) => invoke<boolean>("identities_export", { id }),
  import: () => invoke<IdentityFull | null>("identities_import"),
  update: (id: string, patch: MetaPatch) => invoke<IdentityFull>("identities_update", { id, patch }),
  saveAction: (id: string, actionId: string | null, draft: IdentityActionDraft) =>
    invoke<IdentityAction>("identities_save_action", { id, actionId, draft }),
  removeAction: (id: string, actionId: string) => invoke<void>("identities_remove_action", { id, actionId }),
  remove: (id: string) => invoke<void>("identities_delete", { id }),
  importAgentsMd: (id: string, path: string) => invoke<IdentityFull>("identities_import_agents_md", { id, path }),
  addFile: (id: string, path: string, note?: string) =>
    invoke<IdentityFile>("identities_add_file", { id, path, note: note ?? null }),
  addFileData: (id: string, name: string, data: string, note?: string) =>
    invoke<IdentityFile>("identities_add_file_data", { id, name, data, note: note ?? null }),
  updateFile: (id: string, fileId: string, note: string) =>
    invoke<IdentityFile>("identities_update_file", { id, fileId, note }),
  removeFile: (id: string, fileId: string) => invoke<void>("identities_remove_file", { id, fileId }),
  openFile: (id: string, fileId: string) =>
    invoke<void>("identities_open_file", { id, fileId }).catch((e) => showToast(String(e))),
  addLink: (id: string, url: string, opts?: { title?: string; usage?: string; fetchNow?: boolean }) =>
    invoke<IdentityLinkFull>("identities_add_link", {
      id,
      url,
      title: opts?.title ?? null,
      usage: opts?.usage ?? null,
      fetchNow: opts?.fetchNow ?? true,
    }),
  fetchLink: (id: string, linkId: string) =>
    invoke<IdentityLinkFull>("identities_fetch_link", { id, linkId }),
  /** Each link's text exactly as the next turn sends it to the model. */
  linkExcerpts: (id: string) => invoke<{ id: string; text: string }[]>("identities_link_excerpts", { id }),
  updateLink: (id: string, linkId: string, patch: LinkPatch) =>
    invoke<IdentityLinkFull>("identities_update_link", { id, linkId, patch }),
  removeLink: (id: string, linkId: string) => invoke<void>("identities_remove_link", { id, linkId }),
  addDoc: (id: string, title: string, content: string, topic?: string) =>
    invoke<IdentityDocFull>("identities_add_doc", { id, title, topic: topic ?? null, content }),
  importDoc: (id: string, path: string, topic?: string) =>
    invoke<IdentityDocFull>("identities_import_doc", { id, path, topic: topic ?? null }),
  updateDoc: (id: string, docId: string, patch: DocPatch) =>
    invoke<IdentityDocFull>("identities_update_doc", { id, docId, patch }),
  removeDoc: (id: string, docId: string) => invoke<void>("identities_remove_doc", { id, docId }),

  async pickFiles(): Promise<string[]> {
    const picked = await openDialog({
      multiple: true,
      title: "Attach reference files (PDFs, specs, guides…)",
    });
    return Array.isArray(picked) ? picked : picked ? [picked] : [];
  },

  async pickAgentsMd(): Promise<string | null> {
    const picked = await openDialog({
      multiple: false,
      title: "Import AGENTS.md",
      filters: [{ name: "Markdown / Text", extensions: ["md", "markdown", "txt"] }],
    });
    return typeof picked === "string" ? picked : null;
  },

  async pickDocFiles(): Promise<string[]> {
    const picked = await openDialog({
      multiple: true,
      title: "Import documentation files",
      filters: [{ name: "Documentation", extensions: ["md", "markdown", "txt", "rst", "adoc", "json", "yaml", "yml", "toml"] }],
    });
    return Array.isArray(picked) ? picked : picked ? [picked] : [];
  },
};

export const identities = reactive({
  list: [] as IdentitySummary[],
  loaded: false,
  listError: null as string | null,
  /** Per-chat choice: workspace root + session id, including explicit Default Dial. */
  selections: Object.fromEntries(Object.entries(loadSessionMap()).map(([key, id]) => [key, { id, changedByAgent: false }])) as Record<string, Selection>,
  agentLocked: true,
  preferencesLoaded: false,
  preferencesError: null as string | null,
  /** Identity chosen for a fresh session before it receives a sessionId, keyed by workspace root. */
  draftByRoot: {} as Record<string, string | null>,
  /** Full record for the Identity currently open in IdentityEditor. */
  current: null as IdentityFull | null,
  loadingId: null as string | null,
  loadError: null as string | null,
  /** Prompts sent with an Identity: `${workspaceRoot}\0${sessionId}` (or `${root}\0` for a fresh session). */
  turns: loadTurns(),
});

function resolveScope(root?: string | null, sessionId?: string | null) {
  const snap = snapshot.value;
  return {
    root: root !== undefined ? root : (snap?.workspace?.root ?? null),
    sessionId: sessionId !== undefined ? sessionId : (snap?.sessionId ?? null),
  };
}

/** The active Identity id for `(root, sessionId)` (defaults to the session on screen), or `null`. */
export function activeIdentityId(root?: string | null, sessionId?: string | null): string | null {
  const scope = resolveScope(root, sessionId);
  if (!scope.root) return null;
  const candidate = scope.sessionId
    ? (identities.selections[sessionKey(scope.root, scope.sessionId)]?.id ?? null)
    : (identities.draftByRoot[scope.root] ?? null);
  if (!candidate) return null;
  if (identities.loaded && !identities.list.some((item) => item.id === candidate)) {
    return null;
  }
  return candidate;
}

/** Identities listed in `root`: those for every project plus those scoped to it. */
export function identitiesForProject(root: string | null | undefined): IdentitySummary[] {
  return identities.list.filter((item) => !item.project || item.project === root);
}

/** Lists an Identity only in `root`, or in every project when `root` is empty. */
export async function setIdentityProject(id: string, root: string) {
  const full = await identityApi.update(id, { project: root });
  const item = identities.list.find((entry) => entry.id === id);
  if (item) item.project = full.def.project ?? root;
  await refreshIdentities();
}

export function identitySwitchedByAgent(root: string, sessionId: string | null): boolean {
  return !!sessionId && !!identities.selections[sessionKey(root, sessionId)]?.changedByAgent;
}

/** The summary for the active Identity on `(root, sessionId)`, or `null`. */
export function activeIdentitySummary(root?: string | null, sessionId?: string | null): IdentitySummary | null {
  const id = activeIdentityId(root, sessionId);
  if (!id) return null;
  return identities.list.find((item) => item.id === id) ?? null;
}

/** Switch the active Identity for a session (or the current fresh session). Pass `null` for default Dial. */
export async function setActiveIdentity(id: string | null, root?: string | null, sessionId?: string | null) {
  const scope = resolveScope(root, sessionId);
  if (!scope.root) return;
  if (scope.sessionId) {
    await saveSelection(scope.root, scope.sessionId, id, false);
  } else {
    identities.draftByRoot[scope.root] = id;
  }
}

async function writeSelection(root: string, session: string, id: string | null, draft: boolean) {
  if (!isTauri()) {
    const key = sessionKey(root, session);
    if (!draft || !identities.selections[key]) identities.selections[key] = { id, changedByAgent: false };
    return;
  }
  if (!identities.preferencesLoaded) await refreshPreferences();
  await invoke("identities_select", { root, session, id, draft });
  await refreshPreferences();
}

function saveSelection(root: string, session: string, id: string | null, draft: boolean) {
  return queuePreferences(() => writeSelection(root, session, id, draft));
}

/** Reserve the selection before the new chat is shown so its first send awaits the default. */
export function selectIdentityForNewSession(root: string, created: Promise<string>, id: string) {
  return queuePreferences(async () => {
    const session = await created;
    if (identities.loaded && !identities.list.some(item => item.id === id)) return session;
    try { await writeSelection(root, session, id, true); }
    catch (error) { showToast(`Could not set the folder's default Identity: ${String(error)}`); }
    return session;
  });
}

/** When a fresh session receives its real sessionId on first turn, carry its chosen Identity over. */
export function syncSessionIdentity(
  root: string | null | undefined,
  sessionId: string | null | undefined,
  prevRoot: string | null | undefined,
  prevSessionId: string | null | undefined,
  freshDestination: boolean,
) {
  if (!root || !sessionId) return;
  const pending = identities.turns[`${root}\0`];
  if (freshDestination && root === prevRoot && !prevSessionId && pending) {
    const key = sessionKey(root, sessionId);
    identities.turns[key] = [...pending, ...(identities.turns[key] ?? [])];
    delete identities.turns[`${root}\0`];
    saveTurns(identities.turns);
  }
  if (freshDestination && root === prevRoot && !prevSessionId && Object.hasOwn(identities.draftByRoot, root)) {
    const id = identities.draftByRoot[root];
    delete identities.draftByRoot[root];
    void saveSelection(root, sessionId, id, true).catch((error) => showToast(String(error)));
  }
}

export async function refreshIdentities() {
  if (!isTauri()) {
    identities.loaded = true;
    return;
  }
  try {
    identities.list = await identityApi.list();
    identities.listError = null;
    identities.loaded = true;
  } catch (error) {
    identities.listError = String(error);
  }
}

export async function loadIdentity(id: string): Promise<IdentityFull | null> {
  identities.loadingId = id;
  identities.loadError = null;
  try {
    const full = await identityApi.get(id);
    if (ui.identityEditorId === id) {
      identities.current = full;
    }
    return full;
  } catch (error) {
    if (ui.identityEditorId === id) {
      identities.loadError = String(error);
    }
    return null;
  } finally {
    if (identities.loadingId === id) identities.loadingId = null;
  }
}

export async function openIdentityEditor(id: string) {
  ui.identityEditorId = id;
  ui.settingsOpen = false;
  await loadIdentity(id);
}

export function closeIdentityEditor() {
  // Closing (outside click, ×, Esc) keeps what the focused field holds: blurring it first runs
  // the field's save-on-leave while the editor is still open.
  const focused = document.activeElement;
  if (focused instanceof HTMLElement && focused.closest(".identity-sheet")) focused.blur();
  ui.identityEditorId = null;
  identities.current = null;
  identities.loadError = null;
}

export async function createIdentity(
  name: string,
  opts?: { description?: string; icon?: string; accent?: string; activate?: boolean; openEditor?: boolean },
): Promise<IdentityFull> {
  const scope = resolveScope();
  const full = await identityApi.create(name, opts);
  await refreshIdentities();
  if (opts?.activate !== false) {
    await setActiveIdentity(full.def.id, scope.root, scope.sessionId);
  }
  if (opts?.openEditor !== false) {
    ui.identityEditorId = full.def.id;
    identities.current = full;
    identities.loadError = null;
  }
  return full;
}

export async function duplicateIdentity(id: string): Promise<IdentityFull> {
  const full = await identityApi.duplicate(id);
  await refreshIdentities();
  return full;
}

export async function importIdentity(): Promise<IdentityFull | null> {
  const full = await identityApi.import();
  if (full) await refreshIdentities();
  return full;
}

export async function deleteIdentity(id: string, name: string): Promise<boolean> {
  if (!await ask(
    `“${name}” and all of its files, links, and documentation will be permanently deleted.`,
    { title: "Delete Identity?", okLabel: "Delete", kind: "warning" },
  )) return false;
  await identityApi.remove(id);
  for (const [root, v] of Object.entries(identities.draftByRoot)) {
    if (v === id) delete identities.draftByRoot[root];
  }
  if (ui.identityEditorId === id) closeIdentityEditor();
  await refreshIdentities();
  return true;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

let initialized = false;
export function initIdentities() {
  if (initialized) return;
  initialized = true;
  void refreshIdentities();
  if (isTauri()) {
    void queuePreferences(async () => {
      await listen("identity-preferences-changed", () => {
        void queuePreferences(refreshPreferences).catch(preferencesFailed);
      });
      await refreshPreferences();
    }).catch(preferencesFailed);
    void listen<{ name: string; id: string; reply: string }>("identity-delete-request", async ({ payload }) => {
      const confirmed = await ask(`The agent asked to permanently delete “${payload.name}” (${payload.id}) and all its resources.`, {
        title: "Delete Identity?", okLabel: "Delete Identity", kind: "warning",
      }, AbortSignal.timeout(55_000));
      await emit(payload.reply, confirmed);
    }, { target: { kind: 'Webview', label: 'main' } });
    void listen<string | null>("identities-changed", ({ payload }) => {
      if (payload && importing.has(payload)) return;
      if (!payload) {
        for (const [root, id] of Object.entries(identities.draftByRoot)) {
          if (id) void refreshIdentities().then(() => {
            if (identities.draftByRoot[root] === id && !identities.list.some((item) => item.id === id)) {
              delete identities.draftByRoot[root];
            }
          });
        }
      }
      void refreshIdentities();
      if (ui.identityEditorId && (!payload || payload === ui.identityEditorId)) {
        void loadIdentity(ui.identityEditorId);
      }
    });
  }
}
