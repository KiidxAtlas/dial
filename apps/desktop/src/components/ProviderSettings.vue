<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { ask } from "../confirmation";
import { canRemoveKey, removeSavedKey } from "../providerKeys";
import { engine, models, openExternal, providerApi, restartQueued, restartWhenIdle, settings, settingsPage, setupApi, type EndpointMethod, type KeyProvider, type ProviderAccount, type ProviderEvent, type StoredAccount } from "../bridge";
import { applySettingsChange, engineCall, readable, settingsApplyNote, type SettingsApply } from "../engineTools";
import { checkEndpoint, editedTable, endpointForm, endpointTable, ENDPOINT_PROTOCOLS, localEndpoint, localServers, testProviderId, testResult, type EndpointForm, type ListedReply, type LocalServer, type TestResult } from "../providerEndpoint";
import type { ModelOption, OpenSnapshot, SettingScope, Snapshot } from "../types";
import { matchProviders, providerDirectory } from "../providerDirectory";
import { chatReadiness, modelDefault, modelKey, usableModels } from "../modelPicker";
import { ui } from "../ui";
import { needsEngineInstall } from "../updates";
import DefaultModel from "./DefaultModel.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";

const props = defineProps<{ snap: Snapshot }>();
const hasProject = computed(() => !!props.snap.workspace);
/** Without a project: the user's own `providers` table, or `null` when setup cannot edit it. */
const globalTables = ref<Record<string, unknown> | null>(null);
const endpointsUnavailable = ref("");
const canTest = computed(() => hasProject.value || !!globalTables.value);
const unavailable = computed(() => {
  const c = props.snap.connection;
  if (c.state === "preview") return "Sign-in is unavailable in the design preview.";
  if (c.state === "failed" && needsEngineInstall(c.problem)) return "Install or choose a working Dial engine in Settings → Updates first.";
  return "";
});
const accounts = ref<ProviderAccount[]>([]), keys = ref<KeyProvider[]>([]);
/** Custom endpoints that take a saved key (`api-key:<id>`); `null` when the engine has no such list. */
const endpointKeys = ref<KeyProvider[] | null>(null);
const endpointKey = (id: string) => endpointKeys.value?.find(k => k.provider === `api-key:${id}`);
/** The key provider a prompt is running for, catalog or custom endpoint. */
const busyKey = computed(() => [...keys.value, ...(endpointKeys.value ?? [])].find(k => k.provider === busy.value));
const accountId = ref(""), keyId = ref("");
const account = computed(() => accounts.value.find(p => p.provider === accountId.value));
const keyProvider = computed(() => keys.value.find(p => p.provider === keyId.value));
const managedControl = ref<HTMLButtonElement | null>(null);
const savedProviders = computed(() => [
  ...accounts.value.filter(p => p.signed_in),
  ...keys.value.filter(p => p.key_saved),
]);

// ── Adding and managing ──────────────────────────────────────────────────────

/** Rows shown before "Show all": enough for the common providers without a wall of names. */
const FIRST = 6;
const providerQuery = ref(""), showAll = ref(false);
const directory = computed(() => providerDirectory(accounts.value, keys.value));
const matches = computed(() => matchProviders(directory.value, providerQuery.value));
const listed = computed(() => showAll.value || providerQuery.value.trim() ? matches.value : matches.value.slice(0, FIRST));

const directoryList = ref<HTMLElement | null>(null);
/** "Show all" goes away once used: continue from the first row it revealed. */
async function showEvery() {
  const row = listed.value.length;
  showAll.value = true;
  await nextTick();
  directoryList.value?.querySelectorAll(".s-row")[row]?.querySelector("button")?.focus();
}

/** The open section for a server that is not in the list. */
const method = ref<"local" | "endpoint" | "">("");
/** The saved provider whose controls are open. */
const managed = ref("");
const managedKey = computed(() => managed.value.startsWith("api-key:"));
const canAddEndpoint = computed(() => hasProject.value || !!globalTables.value);
function show(next: "local" | "endpoint" | "") {
  managed.value = "";
  method.value = next;
  if (next === "endpoint") openForm();
  else if (!editing.value) adding.value = false;
  if (next === "local") void findLocal();
}
function select(provider: string) {
  managed.value = provider;
  if (managedKey.value) keyId.value = provider;
  else accountId.value = provider;
}
async function manage(p: ProviderAccount | KeyProvider) {
  if (managed.value === p.provider) { show(""); return; }
  show("");
  select(p.provider);
  await nextTick();
  const control = managedControl.value;
  control?.focus();
  control?.scrollIntoView({ block: 'center' });
}
/** Connect a provider from the list, then leave its controls open for the next step. */
async function connect(provider: string) {
  if (session === null || busy.value || storedBusy.value) return;
  show("");
  if (provider.startsWith("api-key:")) keyId.value = provider;
  else accountId.value = provider;
  await start(provider);
  if (savedProviders.value.some(p => p.provider === provider)) select(provider);
}
/** Progress and results share one place, above the list that started them. */
const statusArea = ref<HTMLElement | null>(null);
async function showStatus() {
  await nextTick();
  statusArea.value?.scrollIntoView({ block: "nearest" });
  // The button that started this is gone while it runs: continue from the result, not the window.
  if (document.activeElement === document.body) statusArea.value?.focus({ preventScroll: true });
}
const loaded = ref(false), loading = ref(false), error = ref(""), notice = ref("");
const busy = ref(""), signingOut = ref(false), cancelling = ref(false);
const progress = ref(""), url = ref(""), answer = ref("");
const prompt = ref<Extract<ProviderEvent, {event: "auth_prompt"}> | null>(null);
const input = ref<HTMLInputElement | null>(null);
let session: number | null = null, generation = 0;

function close() {
  generation++;
  if (session !== null) void providerApi.close(session).catch(e => { error.value = String(e); });
  session = null;
  answer.value = "";
}
onBeforeUnmount(close);
function event(e: ProviderEvent) {
  if (e.event === "failed") { error.value = e.message; loaded.value = false; return; }
  if (e.provider !== busy.value) return;
  if (e.event === "auth_progress") progress.value = e.message;
  if (e.event === "auth_url") {
    url.value = /^https:\/\//i.test(e.url) ? e.url : "";
    progress.value = e.instructions || "Complete sign-in in your browser.";
  }
  if (e.event === "auth_prompt") {
    prompt.value = e;
    answer.value = "";
    void nextTick(() => input.value?.focus());
  }
}
async function list(id: number) {
  const result = await providerApi.list(id);
  if (id !== session) return;
  tests.value = {}; // A credential change invalidates earlier probes, including in-flight results.
  accounts.value = result.providers;
  keys.value = result.key_providers ?? [];
  endpointKeys.value = result.endpoint_keys ?? null;
  if (managed.value && !savedProviders.value.some(p => p.provider === managed.value)) managed.value = "";
  loaded.value = true;
}
async function load() {
  close();
  const run = generation;
  loaded.value = false;
  globalTables.value = null;
  endpointsUnavailable.value = "";
  error.value = "";
  loading.value = true;
  try {
    const id = await providerApi.open(props.snap.workspace?.root ?? null, e => { if (run === generation) event(e); });
    if (run !== generation) { await providerApi.close(id); return; }
    session = id;
    await list(id);
    if (!hasProject.value && id === session) await loadGlobalEndpoints(id);
  } catch (e) { if (run === generation && !error.value) error.value = String(e); }
  finally { if (run === generation) loading.value = false; }
}
onMounted(() => { if (!unavailable.value) void load(); });

async function start(provider: string, logout = false) {
  const id = session;
  if (id === null || busy.value || storedBusy.value) return;
  if (logout) {
    const ok = await ask(`Sign out of ${account.value?.name ?? provider} in Dial on this computer? This affects all projects and may remove multiple saved sign-ins for this provider.`,
      { title: 'Sign out of Dial?', kind: 'warning', okLabel: 'Sign out', cancelLabel: 'Cancel' }).catch(() => false);
    if (!ok || session !== id || accountId.value !== provider || busy.value || storedBusy.value) return;
  }
  const wasSignedIn = accountId.value === provider && account.value?.signed_in;
  busy.value = provider;
  signingOut.value = logout;
  error.value = notice.value = url.value = next.value = "";
  const key = provider.startsWith("api-key:");
  progress.value = logout ? "Signing out…" : key ? "Preparing secure input…" : "Starting sign-in…";
  void showStatus();
  try {
    await (logout ? providerApi.logout : providerApi.login)(id, provider);
    if (id !== session) return;
    notice.value = logout ? "Signed out." : `${key ? `${keys.value.find(p => p.provider === provider)?.name ?? "API"} key saved.` : "Signed in."}${hasProject.value || !globalTables.value ? "" : " Now choose the model new chats start with."}`;
    if (!logout) next.value = testProviderId(provider);
    void engine.refreshModels();
    await list(id);
    // Signing in again can change the active account without changing signed_in.
    if (wasSignedIn && id === session && provider === accountId.value && account.value?.signed_in) await loadStored();
  } catch (e) { if (id === session) { if (cancelling.value) notice.value = "Setup cancelled."; else error.value = String(e); } }
  finally {
    if (id === session) {
      busy.value = url.value = answer.value = "";
      prompt.value = null;
      cancelling.value = signingOut.value = false;
      void showStatus();
    }
  }
}
async function removeKey(key: KeyProvider | undefined = keyProvider.value) {
  const id = session;
  if (id === null || !key || !canRemoveKey(key) || busy.value) return;
  busy.value = key.provider;
  signingOut.value = true; // Not a cancellable sign-in flow.
  error.value = notice.value = next.value = "";
  progress.value = "Removing saved key…";
  try {
    const removed = await removeSavedKey(key,
      () => ask(`Remove the saved ${key.name} API key from Dial on this computer for every project? This does not revoke the key with the provider, change environment variables, or sign you out.`,
        { title: "Remove saved API key?", kind: "warning", okLabel: "Remove key", cancelLabel: "Cancel" }),
      provider => providerApi.removeKey(id, provider),
      async () => { await list(id); return [...keys.value, ...(endpointKeys.value ?? [])]; }, () => id === session);
    if (removed && id === session) { notice.value = "Saved API key removed from this computer."; void engine.refreshModels(); }
  } catch (e) { if (id === session) error.value = String(e); }
  finally { if (id === session) { busy.value = ""; signingOut.value = false; } }
}
async function submit() {
  const id = session, p = prompt.value;
  if (id === null || !p || (!answer.value && !p.allow_empty)) return;
  const code = answer.value;
  answer.value = "";
  prompt.value = null;
  progress.value = "Waiting for the provider…";
  try { await providerApi.answer(id, p.prompt_id, code); }
  catch (e) { if (session === id && busy.value === p.provider && !prompt.value) { error.value = String(e); prompt.value = p; } }
}
async function cancel() {
  if (session === null || cancelling.value) return;
  cancelling.value = true;
  try { await providerApi.cancel(session, busy.value); }
  catch (e) { if (busy.value) error.value = String(e); cancelling.value = false; }
}

// ── What to do after a change ────────────────────────────────────────────────

/** `reconnect` after an account switch, or the `list_models` provider just signed in to. */
const next = ref(""), reconnecting = ref(false);
const openChat = computed(() => props.snap.workspace && props.snap.connection.state === "live" && !props.snap.historyLoading ? props.snap as OpenSnapshot : null);
const canReconnect = computed(() => next.value === "reconnect" && !!openChat.value);
const selectableModels = computed(() => !openChat.value || !next.value || next.value === "reconnect" ? [] : usableModels(models.value)
  .filter(m => m.provider === next.value && !m.catalogOnly && chatReadiness(m)?.state !== "needs_setup"));
/** Older engines omit readiness. Allow explicit selection of listed rows without claiming verification. */
const suggested = computed(() => {
  const route = modelDefault(settingsPage.value?.settings.find(s => s.key === "model"))?.route;
  const choices = selectableModels.value.filter(m => chatReadiness(m)?.state === "ready" || (!chatReadiness(m) && m.listed));
  return choices.find(m => route === modelKey(m)) ?? (choices.length === 1 ? choices[0] : undefined);
});
async function reconnect() {
  const chat = openChat.value;
  if (!chat || reconnecting.value) return;
  reconnecting.value = !chat.turnRunning;
  try {
    if (await restartWhenIdle(chat)) { next.value = ""; notice.value = "This chat reconnected with the account you chose."; }
  } finally { reconnecting.value = false; }
}
function chooseModel(model?: ModelOption) {
  const chat = openChat.value;
  if (!chat) return;
  if (model) void engine.setModel(chat, model.provider, model.modelId);
  else {
    ui.modelPickerFilter = next.value;
    ui.modelPickerOpen = true;
  }
  next.value = "";
  ui.settingsOpen = false;
}

// ── Stored accounts (`dial auth accounts`) ───────────────────────────────────

/** Sign-ins kept for the chosen provider; empty when it keeps one or the engine has no list. */
const stored = ref<StoredAccount[]>([]), storedBusy = ref(""), storedError = ref("");
let storedRun = 0;
async function loadStored() {
  const run = ++storedRun, provider = accountId.value;
  storedError.value = "";
  stored.value = [];
  if (!provider || !account.value?.signed_in) return;
  // Providers without stored accounts answer with an error; that is simply "none".
  const list = await setupApi.accounts(provider).catch(() => []);
  if (run === storedRun) stored.value = list;
}
watch([accountId, () => account.value?.signed_in], () => void loadStored());
async function changeStored(a: StoredAccount, action: "select" | "remove") {
  const id = session, provider = accountId.value;
  if (id === null || storedBusy.value || busy.value) return;
  if (action === "remove") {
    const ok = await ask(`Remove the stored ${account.value?.name ?? accountId.value} account “${a.detail || a.key}” from this computer? This does not close the account with the provider.`,
      { title: "Remove stored account?", kind: "warning", okLabel: "Remove", cancelLabel: "Cancel" }).catch(() => false);
    if (!ok || id !== session || provider !== accountId.value || storedBusy.value || busy.value || !stored.value.includes(a)) return;
  }
  storedBusy.value = a.key;
  storedError.value = next.value = "";
  try {
    const updated = await setupApi.accounts(provider, action, a.key);
    if (id !== session || provider !== accountId.value) return;
    stored.value = updated;
    notice.value = action === "select" ? `Now using “${a.detail || a.key}”. New chats use it; a running chat keeps the old account until it reconnects.` : "Stored account removed.";
    if (action === "select") next.value = "reconnect";
    void engine.refreshModels();
    if (session !== null) await list(session);
  } catch (e) {
    storedError.value = String(e);
  } finally {
    storedBusy.value = "";
  }
}

// ── Where endpoint requests go ───────────────────────────────────────────────

/** With a project open its engine answers; without one, the setup connection edits the user's own
 *  endpoints. The setup connection reads saved settings for each request, so nothing needs a reload. */
async function endpointCall<T = Record<string, unknown>>(method: EndpointMethod, params: Record<string, unknown>, destination: Snapshot): Promise<T> {
  if (destination.workspace) return engineCall<T>(method, params, destination.workspace.root, { engineId: destination.engineId, sessionId: destination.sessionId });
  if (session === null) throw new Error("Provider setup has closed. Reopen this page.");
  const id = session;
  if (method !== "list_models") return providerApi.endpoint<T>(id, method, params);
  // The setup connection runs one listing at a time and refuses a second.
  const run = listing.then(() => providerApi.endpoint<T>(id, method, params));
  listing = run.catch(() => {});
  return run;
}
let listing: Promise<unknown> = Promise.resolve();
async function applyEndpoints(destination: Snapshot): Promise<SettingsApply> {
  return destination.workspace ? applySettingsChange({ ...destination, workspace: destination.workspace }) : "applied";
}
async function refreshEndpoints(destination: Snapshot): Promise<boolean> {
  if (destination.workspace) return settings.refresh({ ...destination, workspace: destination.workspace });
  return session !== null && loadGlobalEndpoints(session);
}
/** The model picker belongs to an open project. */
function refreshPicker(destination: Snapshot) {
  if (destination.workspace) void engine.refreshModels({ ...destination, workspace: destination.workspace });
}
async function loadGlobalEndpoints(id: number): Promise<boolean> {
  try {
    const reply = await providerApi.endpoint<{ value?: Record<string, unknown> }>(id, "get_settings", { key: "providers" });
    if (id !== session) return false;
    globalTables.value = reply.value ?? {};
    return true;
  } catch (e) {
    if (id !== session) return false;
    // Keep the last list after a failed refresh; the caller says the page is out of date.
    endpointsUnavailable.value = /unknown RPC method/i.test(String(e))
      ? "To test a connection or add a custom endpoint, open a project, or update the engine in Settings → Updates."
      : `Custom endpoints could not be loaded: ${readable(e)}`;
    return false;
  }
}

// ── Connection tests ─────────────────────────────────────────────────────────

/** The last test per `list_models` provider id; shown under the row that ran it. */
const antigravityProvider = "antigravity-cli";
const tests = ref<Record<string, { busy: boolean; result?: TestResult; error?: string }>>({});
async function testConnection(provider: string, destination = props.snap) {
  if (tests.value[provider]?.busy || !canTest.value || !stillHere(destination)) return;
  tests.value = { ...tests.value, [provider]: { busy: true } };
  const pending = tests.value[provider];
  let next: { busy: boolean; result?: TestResult; error?: string };
  try {
    const reply = await endpointCall<ListedReply>("list_models", { provider, refresh: true }, destination);
    next = { busy: false, result: testResult(reply, provider) };
    if (next.result?.ok && tests.value[provider] === pending && stillHere(destination)) refreshPicker(destination);
  } catch (e) {
    next = { busy: false, error: `Test failed: ${readable(e)}` };
  }
  if (tests.value[provider] === pending && stillHere(destination)) tests.value = { ...tests.value, [provider]: next };
}
const testText = (provider: string) => {
  const t = tests.value[provider];
  return !t ? "" : t.busy ? "Testing…" : t.error ?? t.result?.text ?? "";
};
/** A short tag beside the row's name; the description carries the full result. */
const testStatus = (provider: string) => {
  const t = tests.value[provider];
  if (!t) return null;
  if (t.busy) return { text: "Testing…" };
  if (t.result?.ok === null) return { text: "Unverified" };
  return t.error || !t.result?.ok ? { text: "Failed", kind: "bad" as const } : { text: "Reachable", kind: "ok" as const };
};

// ── Local servers ────────────────────────────────────────────────────────────

const local = ref<LocalServer[] | null>(null), localBusy = ref(false), localError = ref("");
let localRun = 0;
async function findLocal() {
  const run = ++localRun, destination = props.snap;
  const here = () => run === localRun && stillHere(destination);
  local.value = null;
  localBusy.value = true;
  localError.value = "";
  try {
    const reply = await endpointCall<ListedReply>("list_models", { refresh: true }, destination);
    if (!here()) return;
    local.value = localServers(reply);
    if (local.value.some(s => s.running)) refreshPicker(destination);
  } catch (e) {
    if (here()) localError.value = `Could not look for local servers: ${readable(e)}`;
  } finally {
    if (run === localRun) localBusy.value = false;
  }
}
function chooseLocal(id: string) {
  // The picker groups models that run on this computer under On-device.
  ui.modelPickerFilter = models.value.some(m => m.provider === id && m.local) ? "on-device" : id;
  ui.modelPickerOpen = true;
  ui.settingsOpen = false;
}

// ── Custom endpoints (`providers.<id>`) ──────────────────────────────────────

/** The saved `providers` table, and the layer that sets it (when the engine says). */
const providersRow = computed(() => settingsPage.value?.settings.find((s) => s.key === "providers"));
const savedTables = computed<Record<string, Record<string, unknown>>>(() => {
  const table = hasProject.value ? providersRow.value?.value : globalTables.value;
  if (!table || typeof table !== "object" || Array.isArray(table)) return {};
  return Object.fromEntries(Object.entries(table as Record<string, unknown>).filter(([, spec]) => spec && typeof spec === "object" && !Array.isArray(spec))) as Record<string, Record<string, unknown>>;
});
/** Configured providers from the saved `providers` table (loaded with the settings page). */
const configured = computed(() =>
  Object.entries(savedTables.value).flatMap(([id, s]) => {
    if (typeof s.base_url !== "string" || !s.base_url) return [];
    return [{ id, label: typeof s.label === "string" && s.label ? s.label : id, baseUrl: s.base_url }];
  }),
);
/** Use the endpoint's own layer, not the aggregate source of the providers table. */
const scopeOf = (id: string): SettingScope => hasProject.value ? providersRow.value?.memberSources?.[id] ?? providersRow.value?.source ?? "global" : "global";
/** Undefined is the legacy aggregate-source fallback, not a list of invented owners. */
function endpointSources(id: string) {
  if (!hasProject.value) return undefined;
  const prefix = `${id}.`;
  const leaves = Object.entries(providersRow.value?.leafSources ?? {}).filter(([key]) => key.startsWith(prefix));
  return leaves.length ? Object.fromEntries(leaves.map(([key, scope]) => [key.slice(prefix.length), scope])) : undefined;
}
/** Every provider id Dial already knows, so a new endpoint does not replace one. */
const knownIds = computed(() => new Set([
  ...configured.value.map((p) => p.id),
  ...models.value.map((m) => m.provider),
  ...accounts.value.map((p) => testProviderId(p.provider)),
  ...accounts.value.map((p) => p.provider),
  ...keys.value.map((p) => testProviderId(p.provider)),
].filter((id) => id !== editing.value)));
const blank = (): EndpointForm => ({ id: "", label: "", baseUrl: "", protocol: "chat-completions", apiKeyEnv: "", allowInsecure: false });
const adding = ref(false), saving = ref(false), tried = ref(false), formError = ref(""), formNotice = ref("");
/** The endpoint id being edited; `null` while adding a new one. */
const editing = ref<string | null>(null);
const removing = ref("");
const form = ref<EndpointForm>(blank());
/** A saved protocol this form does not list stays selectable (and valid) while editing. */
const savedProtocol = computed(() => {
  const p = editing.value ? savedTables.value[editing.value]?.protocol : undefined;
  return typeof p === "string" && !ENDPOINT_PROTOCOLS.some((x) => x.value === p) ? p : "";
});
const protocols = computed(() => [...ENDPOINT_PROTOCOLS, ...(savedProtocol.value ? [{ value: savedProtocol.value, label: savedProtocol.value }] : [])]);
const check = computed(() => {
  const result = checkEndpoint(form.value, knownIds.value);
  if (savedProtocol.value && form.value.protocol === savedProtocol.value) delete result.errors.protocol;
  return result;
});
const valid = computed(() => Object.keys(check.value.errors).length === 0);

function stillHere(destination: Snapshot) {
  return props.snap.workspace?.root === destination.workspace?.root && props.snap.engineId === destination.engineId &&
    props.snap.sessionId === destination.sessionId && !props.snap.historyLoading;
}

watch([() => props.snap.workspace?.root, () => props.snap.engineId, () => props.snap.sessionId, () => props.snap.historyLoading], () => {
  tests.value = {};
  next.value = "";
  // The open section is the user's place on the page; only its results belong to the old chat.
  local.value = null;
  if (method.value === "local") void findLocal();
  adding.value = false;
  editing.value = null;
  formError.value = formNotice.value = "";
});

// Saving or cancelling a new endpoint closes its section.
watch(adding, open => { if (!open && method.value === "endpoint") method.value = ""; });
function openForm(id: string | null = null) {
  if (id && method.value === "endpoint") method.value = "";
  editing.value = id;
  form.value = id && savedTables.value[id] ? endpointForm(id, savedTables.value[id]) : blank();
  tried.value = false;
  formError.value = formNotice.value = "";
  adding.value = true;
}
async function saveEndpoint() {
  tried.value = true;
  if (!valid.value || saving.value || removing.value) return;
  const id = form.value.id.trim(), edit = editing.value;
  const where: SettingScope = edit ? scopeOf(edit) : "global";
  const destination = { ...props.snap };
  const name = form.value.label.trim() || id;
  const keyNote = form.value.apiKeyEnv.trim() ? ` Dial reads its key from $${form.value.apiKeyEnv.trim()} when it starts.` : "";
  let apply = false, askKey = false;
  saving.value = true;
  formError.value = formNotice.value = "";
  try {
    // Replace only the selected layer, not the merged effective endpoint.
    const value = edit ? editedTable(savedTables.value[edit] ?? {}, form.value, where, endpointSources(edit)) : endpointTable(form.value);
    if (value === null) { adding.value = false; editing.value = null; return; }
    const reply = await endpointCall("set_setting", { key: `providers.${id}`, value, scope: where }, destination);
    if (reply?.saved !== true) throw new Error("Dial did not confirm the save");
    if (!stillHere(destination)) return;
    adding.value = false;
    editing.value = null;
    const saved = `Saved “${name}”${where === "project" ? " for this project" : " for every project"}.`;
    formNotice.value = `${saved} Applying…`;
    const applied = await applyEndpoints(destination);
    const fresh = await refreshEndpoints(destination);
    if (!stillHere(destination)) return;
    if (session !== null) await list(session).catch(() => {});
    if (!stillHere(destination)) return;
    formNotice.value = saved + keyNote + settingsApplyNote(applied) + (fresh ? "" : " The settings page could not be refreshed.");
    apply = applied === "applied";
    // A new remote server usually needs a key. Ask now, unless a variable supplies it.
    askKey = !edit && !form.value.apiKeyEnv.trim() && !!endpointKey(id) && !endpointKey(id)?.key_saved && !localEndpoint(form.value.baseUrl);
  } catch (e) {
    if (stillHere(destination)) formError.value = `Could not save the endpoint: ${readable(e)}`;
  } finally {
    saving.value = false;
  }
  if (askKey) await start(`api-key:${id}`);
  if (apply && stillHere(destination)) await testConnection(id, destination);
}
async function removeEndpoint(p: { id: string; label: string }) {
  if (removing.value || saving.value) return;
  const destination = { ...props.snap };
  const where = scopeOf(p.id);
  const ok = await ask(
    `Remove the “${p.label}” endpoint (providers.${p.id}) from Dial’s configuration ${where === "project" ? "for this project" : "for every project"}? Sessions using its models need another model afterwards. The server itself and any API key variable are untouched.${endpointKey(p.id)?.key_saved ? " Its saved key stays on this computer; use Remove key first to delete it." : ""}`,
    { title: "Remove endpoint?", kind: "warning", okLabel: "Remove", cancelLabel: "Cancel" },
  ).catch(() => false);
  if (!ok || !stillHere(destination) || removing.value || saving.value) return;
  removing.value = p.id;
  formError.value = formNotice.value = "";
  try {
    const reply = await endpointCall("reset_setting", { key: `providers.${p.id}`, scope: where }, destination);
    if (typeof reply?.removed !== "boolean") throw new Error("Dial did not confirm the removal");
    if (!stillHere(destination)) return;
    const applied = reply.removed ? await applyEndpoints(destination) : null;
    const fresh = await refreshEndpoints(destination);
    if (!stillHere(destination)) return;
    if (session !== null) await list(session).catch(() => {});
    if (!stillHere(destination)) return;
    if (applied === "applied") refreshPicker(destination);
    const nextLayer = providersRow.value?.memberSources?.[p.id] ?? providersRow.value?.source;
    const left = fresh && nextLayer && nextLayer !== where && configured.value.some((c) => c.id === p.id);
    const { [p.id]: __, ...tested } = tests.value;
    tests.value = tested;
    formNotice.value = (left && reply.removed
      ? `Removed “${p.label}” ${where === "project" ? "from this project" : "from every project"}; an endpoint with that ID is still saved ${nextLayer === "project" ? "for this project" : "for every project"}.`
      : reply.removed ? `Removed “${p.label}”.` : "No endpoint was removed from that layer.") + (applied ? settingsApplyNote(applied) : "") + (fresh ? "" : " The settings page could not be refreshed.");
  } catch (e) {
    if (stillHere(destination)) formError.value = `Could not remove the endpoint: ${readable(e)}`;
  } finally {
    removing.value = "";
  }
}

</script>

<template>
  <p v-if="unavailable" class="s-note">{{ unavailable }}</p>
  <template v-else>
    <SGroup v-if="!loaded" title="Providers">
      <SRow :label="loading ? 'Loading providers…' : 'Could not load provider accounts'" :description="loading ? undefined : 'Try again or check the engine in Settings → Updates.'">
        <button v-if="!loading" class="btn btn-secondary" @click="load">Try again</button>
      </SRow>
    </SGroup>
    <SGroup v-else-if="savedProviders.length" title="Connected providers">
      <SRow v-for="p in savedProviders" :key="p.provider" :label="p.name" :status="{ text: 'signed_in' in p ? 'Signed in' : 'API key saved' }">
        <button class="btn btn-secondary" :aria-expanded="managed === p.provider" :aria-label="`Manage ${p.name} ${'signed_in' in p ? 'account' : 'API key'}`" :disabled="!!busy || !!storedBusy" @click="manage(p)">{{ managed === p.provider ? "Done" : "Manage" }}</button>
      </SRow>
    </SGroup>
    <SGroup v-if="managed && !managedKey && loaded && account" :title="account.name" description="Testing checks model listings, not whether a chat will work.">
      <SRow label="Account" :description="[account.signed_in ? 'Signed in' : 'Not signed in', account.signed_in && testText(testProviderId(account.provider))].filter(Boolean).join(' · ')" :status="account.signed_in ? testStatus(testProviderId(account.provider)) : null">
        <button v-if="account.signed_in && canTest" class="btn btn-secondary" :disabled="!!busy || tests[testProviderId(account.provider)]?.busy" @click="testConnection(testProviderId(account.provider))">Test connection</button>
        <button ref="managedControl" class="btn btn-secondary" :disabled="!!busy || !!storedBusy" @click="start(accountId, account.signed_in)">{{ account.signed_in ? 'Sign out' : 'Sign in' }}</button>
      </SRow>
      <template v-if="account.signed_in && stored.length">
        <SRow v-for="a in stored" :key="a.key" :label="a.detail || a.key" :description="a.detail ? a.key : undefined" :status="a.active ? { text: 'Active', kind: 'ok' } : null">
          <button v-if="!a.active" class="btn btn-secondary" :disabled="!!storedBusy || !!busy" @click="changeStored(a, 'select')">{{ storedBusy === a.key ? "Switching…" : "Use this account" }}</button>
          <button class="btn btn-danger" :disabled="!!storedBusy || !!busy" @click="changeStored(a, 'remove')">Remove</button>
        </SRow>
        <SRow label="Add another account" description="Sign in again to keep a second account for this provider and switch between them here.">
          <button class="btn btn-secondary" :disabled="!!busy || !!storedBusy" @click="start(accountId)">Sign in to another</button>
        </SRow>
      </template>
      <template v-if="storedError" #after><p role="alert" class="s-note bad">{{ storedError }}</p></template>
    </SGroup>
    <SGroup v-if="managedKey && loaded && keyProvider" :title="keyProvider.name" description="Testing checks model listings, not whether a chat will work.">
      <SRow label="API key" :description="[!keyProvider.key_saved ? 'No saved key' : canRemoveKey(keyProvider) ? 'Key saved' : 'Key saved. This engine does not support removing saved keys from Desktop.', testText(testProviderId(keyProvider.provider))].filter(Boolean).join(' · ')" :status="testStatus(testProviderId(keyProvider.provider))">
        <button ref="managedControl" class="btn btn-secondary" :disabled="!!busy" @click="start(keyId)">{{ keyProvider.key_saved ? 'Replace key' : 'Add key' }}</button>
        <button v-if="canTest" class="btn btn-secondary" :disabled="!!busy || tests[testProviderId(keyProvider.provider)]?.busy" @click="testConnection(testProviderId(keyProvider.provider))">Test connection</button>
        <button v-if="canRemoveKey(keyProvider)" class="btn btn-danger" :disabled="!!busy" @click="removeKey()">Remove key</button>
      </SRow>
    </SGroup>
    <div ref="statusArea" class="status-area" tabindex="-1">
      <SGroup v-if="busy" :title="busyKey?.name ?? account?.name">
        <SRow :label="prompt?.message || progress" stacked>
          <form v-if="prompt" class="answer" @submit.prevent="submit">
            <input ref="input" v-model="answer" class="s-input grow" :aria-label="prompt.message" :placeholder="prompt.placeholder || undefined" :type="prompt.secret ? 'password' : 'text'" autocomplete="off" spellcheck="false" />
            <button class="btn btn-primary" :disabled="cancelling || (!answer && !prompt.allow_empty)">{{ busyKey ? 'Save key' : 'Continue' }}</button>
          </form>
          <button v-if="url" class="btn btn-secondary" @click="openExternal(url)">Open sign-in page</button>
          <button v-if="!signingOut" class="btn btn-secondary" :disabled="cancelling" @click="cancel">Cancel</button>
        </SRow>
      </SGroup>
      <p v-if="error" role="alert" class="s-note">{{ error }}</p>
      <p v-if="notice" role="status" class="s-note">{{ notice }}</p>
      <div v-if="canReconnect || selectableModels.length" class="next">
        <button v-if="canReconnect" class="btn btn-secondary" :disabled="reconnecting" @click="reconnect">{{ reconnecting ? "Reconnecting…" : restartQueued(snap) ? "Cancel reconnect" : snap.turnRunning ? "Reconnect when this turn ends" : "Reconnect now" }}</button>
        <template v-else>
          <button v-if="suggested" class="btn btn-primary" @click="chooseModel(suggested)">Use {{ suggested.label }}</button>
          <button class="btn btn-secondary" @click="chooseModel()">Choose a model</button>
        </template>
      </div>
    </div>
    <DefaultModel v-if="!hasProject && globalTables && loaded && !busy && (savedProviders.length || configured.length)" :key="savedProviders.map(p => p.provider).join()" :prefer="next" :auto="savedProviders.length > 0" :list="() => endpointCall<ListedReply>('list_models', { refresh: true }, snap)" />
    <SGroup v-if="loaded && !busy" :title="savedProviders.length ? 'Add another provider' : 'Add a provider'" description="Use an account you already have, or paste an API key. Both are saved on this computer for every project.">
      <div v-if="directory.length > FIRST" class="s-card-pad">
        <input v-model="providerQuery" type="search" class="s-input provider-search" aria-label="Search providers" :placeholder="`Search ${directory.length} providers`" autocomplete="off" spellcheck="false" />
      </div>
      <div v-if="listed.length" ref="directoryList" class="directory">
        <SRow v-for="p in listed" :key="p.id" :label="p.name" :description="p.detail">
          <button v-if="p.account" class="btn btn-secondary" :aria-label="`Sign in to ${p.name}`" :disabled="!!storedBusy || saving" @click="connect(p.account)">Sign in</button>
          <button v-if="p.key" class="btn btn-secondary" :aria-label="`Add key for ${p.name}`" :disabled="!!storedBusy || saving" @click="connect(p.key)">Add key</button>
        </SRow>
      </div>
      <SRow v-if="directory.length && !matches.length" label="No other provider matches" description="Connected providers are listed above. For a server that is not in the list, add a custom endpoint below." />
      <button v-if="listed.length < matches.length" type="button" class="s-row show-all" @click="showEvery">Show all {{ matches.length }} providers</button>
      <SRow v-if="!keys.length" label="API-key setup unavailable" description="Update the engine in Settings → Updates to add a key here." />
    </SGroup>
    <SGroup v-if="loaded && !busy" title="Other ways to connect" aria-label="Other ways to connect">
      <SRow v-if="canTest" label="Local server" description="Ollama or LM Studio running on this computer.">
        <button class="btn btn-secondary" :aria-expanded="method === 'local'" :disabled="!!storedBusy || saving" @click="show(method === 'local' ? '' : 'local')">Look for servers</button>
      </SRow>
      <SRow v-if="canAddEndpoint" label="Custom endpoint" description="A company proxy, vLLM or another compatible server.">
        <button class="btn btn-secondary" :aria-expanded="method === 'endpoint'" :disabled="!!storedBusy || saving" @click="show(method === 'endpoint' ? '' : 'endpoint')">Add endpoint</button>
      </SRow>
      <SRow label="Antigravity CLI" description="Signs in outside Dial: install Google’s CLI and run agy in a terminal, then check it here to load its models." :status="testStatus(antigravityProvider)" stacked>
        <template #below-text>
          <p v-if="testText(antigravityProvider)" class="s-desc">{{ testText(antigravityProvider) }}</p>
          <p v-else-if="!canTest && loaded" class="s-desc">Open a project to check the CLI.</p>
        </template>
        <button class="btn btn-secondary" @click="openExternal('https://antigravity.google/cli')">Antigravity CLI setup</button>
        <button class="btn btn-secondary" :disabled="!canTest || snap.historyLoading || tests[antigravityProvider]?.busy" @click="testConnection(antigravityProvider)">Check CLI</button>
      </SRow>
    </SGroup>
    <SGroup v-if="method === 'local'" title="Local server" description="Dial checks server addresses for model listings. This does not check which runtimes are installed.">
      <SRow v-if="localBusy && !local" label="Checking local servers…" />
      <SRow v-for="s in local ?? []" :key="s.id" :label="s.name" :description="s.text" :status="s.running ? { text: 'Reachable', kind: 'ok' } : { text: 'Not connected' }">
        <button v-if="s.models && openChat" class="btn btn-secondary" :aria-label="`Choose a model from ${s.name}`" @click="chooseLocal(s.id)">Choose a model</button>
      </SRow>
      <SRow label="Not listed?" description="Use a custom endpoint for another server or address.">
        <button class="btn btn-secondary" :disabled="localBusy" @click="findLocal">{{ localBusy ? "Checking…" : "Check again" }}</button>
        <button v-if="canAddEndpoint" class="btn btn-secondary" @click="show('endpoint')">Enter an address</button>
      </SRow>
      <template v-if="localError" #after><p role="alert" class="s-note bad">{{ localError }}</p></template>
    </SGroup>
    <p v-if="!hasProject && loaded && !canTest" class="s-note">Accounts and keys are saved for every project. {{ endpointsUnavailable }}</p>
    <SGroup v-if="canAddEndpoint && (configured.length || adding)" title="Custom endpoints" description="OpenAI-compatible and self-hosted servers: Ollama, LM Studio, vLLM, OpenRouter or a company proxy. New ones are saved for every project.">
      <SRow v-for="p in configured" :key="p.id" :label="p.label" :description="[p.baseUrl, endpointKey(p.id)?.key_saved && 'Key saved', testText(p.id)].filter(Boolean).join(' · ')" :hint="`providers.${p.id}${scopeOf(p.id) === 'project' ? ' · this project' : ''}`" :status="testStatus(p.id)">
        <button class="btn btn-secondary" :disabled="tests[p.id]?.busy || saving || !!removing" @click="testConnection(p.id)">Test connection</button>
        <button v-if="endpointKey(p.id)" class="btn btn-secondary" :disabled="!!busy || removing === p.id" title="Dial stores the key on this computer; it is never written to the settings file" @click="start(`api-key:${p.id}`)">{{ endpointKey(p.id)?.key_saved ? "Replace key" : "Add key" }}</button>
        <button v-if="endpointKey(p.id)?.key_saved && endpointKey(p.id)?.can_remove" class="btn btn-danger" :disabled="!!busy || removing === p.id" @click="removeKey(endpointKey(p.id))">Remove key</button>
        <button class="btn btn-secondary" :disabled="saving || removing === p.id || (adding && editing === p.id)" @click="openForm(p.id)">Edit</button>
        <button class="btn btn-danger" :disabled="saving || !!removing" @click="removeEndpoint(p)">{{ removing === p.id ? "Removing…" : "Remove" }}</button>
      </SRow>
      <SRow v-if="adding" :label="editing ? `Edit “${configured.find((c) => c.id === editing)?.label ?? editing}”` : 'Add custom endpoint'" :description="editing ? `Saved ${scopeOf(editing) === 'project' ? 'for this project' : 'for every project'}; other keys in its table are kept.` : undefined" stacked>
        <form class="endpoint" novalidate @submit.prevent="saveEndpoint">
          <label>Id
            <input v-model="form.id" placeholder="my-proxy" autocomplete="off" spellcheck="false" class="s-input mono" :readonly="!!editing" :title="editing ? 'The id names the provider in model ids; remove and add again to change it' : undefined" :aria-invalid="tried && !!check.errors.id" />
            <span v-if="tried && check.errors.id" class="s-error">{{ check.errors.id }}</span>
          </label>
          <label>Name
            <input v-model="form.label" class="s-input" :placeholder="form.id || 'My proxy'" autocomplete="off" />
          </label>
          <label class="wide">Base URL
            <input v-model="form.baseUrl" placeholder="http://localhost:11434/v1" autocomplete="off" spellcheck="false" class="s-input mono" :aria-invalid="tried && !!check.errors.baseUrl" />
            <span v-if="tried && check.errors.baseUrl" class="s-error">{{ check.errors.baseUrl }}</span>
            <span v-for="w in check.warnings" :key="w" class="s-warn">{{ w }}</span>
          </label>
          <label>Protocol
            <select v-model="form.protocol" class="s-select"><option v-for="p in protocols" :key="p.value" :value="p.value">{{ p.label }}</option></select>
          </label>
          <details class="wide" :open="!endpointKeys || !!form.apiKeyEnv || undefined">
            <summary>Advanced</summary>
            <label>API key variable (optional)
              <input v-model="form.apiKeyEnv" placeholder="MY_PROXY_API_KEY" autocomplete="off" spellcheck="false" class="s-input mono" :aria-invalid="tried && !!check.errors.apiKeyEnv" />
              <span v-if="tried && check.errors.apiKeyEnv" class="s-error">{{ check.errors.apiKeyEnv }}</span>
            </label>
          </details>
          <label class="check wide"><input v-model="form.allowInsecure" type="checkbox" /> Allow plain HTTP to a non-local host (allow_insecure)</label>
          <p v-if="endpointKeys" class="s-note wide">After you save a remote endpoint, Dial asks for its key and stores it on this computer, never in the settings file. Cancel if it needs none. For a local server that needs a key, choose <b>Add key</b> on its row. The variable under Advanced is only for a key you already keep in your environment.</p>
          <p v-else class="s-note wide">The key itself is never stored here: set the variable in your shell (for example <code>export MY_PROXY_API_KEY=…</code>) before starting Dial, or update the engine in Settings → Updates to save a key from this page. Local servers usually need no key.</p>
          <div class="actions wide">
            <button class="btn btn-secondary" type="button" :disabled="saving" @click="adding = false; editing = null">Cancel</button>
            <button class="btn btn-primary" type="submit" :disabled="saving || (tried && !valid)">{{ saving ? "Saving…" : editing ? "Save changes" : "Save endpoint" }}</button>
          </div>
        </form>
      </SRow>
    </SGroup>
    <p v-if="formError" role="alert" class="s-note s-note-error">{{ formError }}</p>
    <p v-if="formNotice" role="status" class="s-note">{{ formNotice }}</p>
  </template>
</template>

<style scoped>
/* Inputs and selects use the shared .s-input / .s-select (settings.css). */
.status-area { display: flex; flex-direction: column; gap: var(--space-sm); scroll-margin: var(--space-lg); outline: none; }
.status-area:not(:empty) { margin-top: 26px; }
.provider-search { width: 100%; }
.directory > * + * { border-top: 1px solid var(--border); }
.show-all { width: 100%; justify-content: center; font-size: var(--text-sm); color: var(--accent); }
.show-all:hover { background: var(--hover); }
form { display: flex; align-items: center; flex-wrap: wrap; gap: var(--space-sm); }
.answer { flex: 1 1 320px; }
.grow { flex: 1 1 140px; }
.endpoint { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); align-items: start; gap: var(--space-sm-md) var(--space-md); width: 100%; }
.endpoint label { display: flex; flex-direction: column; gap: var(--space-xs); font-size: var(--text-sm); color: var(--text-muted); }
.endpoint label.check { flex-direction: row; align-items: center; gap: var(--space-xs-sm); }
.endpoint .wide { grid-column: 1 / -1; }
.endpoint .actions { display: flex; justify-content: flex-end; gap: var(--space-sm); }
.endpoint .s-input, .endpoint .s-select { width: 100%; max-width: 100%; }
.mono { font-family: var(--font-mono); }
.next { display: flex; flex-wrap: wrap; gap: var(--space-sm); }
.s-warn { font-size: var(--text-sm); color: var(--warning); }
</style>
