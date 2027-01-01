<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { ask } from "../confirmation";
import { openExternal, providerApi, showToast, type ProviderEvent } from "../bridge";
import { mcpLoginRequest, words as commandWords } from "../commandRunner";
import { applySaved, changeSession, engineCall, readable } from "../engineTools";
import { toolsProgress } from "../setupTools";
import type { OpenSnapshot } from "../types";
import { openMenu, ui, type MenuItem } from "../ui";
import { addToPrompt } from "../workspace";
import { connectorBlock, connectorCategory, connectorPrompt, connectorTags, matchesConnector, mentionable, oneClick, reviewConnectors, type ConnectorReview, type ConnectorRow } from "../connectors";
import SGroup from "./settings/SGroup.vue";
import SSwitch from "./settings/SSwitch.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { reloadFailed, usePendingChanges, useProjectOperation, useProjectPage, setupCall, type SetupPageProps } from "./projectPage";

const props = defineProps<SetupPageProps>();
/** `null` with no project open. Connectors are saved for every project either way. */
const root = computed(() => props.snap.workspace?.root ?? null);
const { data, load, page, loading, live, current, checkpoint } = useProjectPage(props, loadConnectors);
const { waitingChanges, undoChange } = usePendingChanges(props);
const { operation, releaseOperation } = useProjectOperation("extensions", root.value, load);
const { busy, error: mcpError, phase: installPhase } = operation;

const installStatus = computed(() => busy.value.startsWith("install:") || busy.value === "form" || busy.value === "custom" ? installPhase.value : "");
interface Form { submit: string; target: string; title: string; note?: string; error?: string; fields: { key: string; label: string; hint?: string; required: boolean; secret: boolean }[] }
const catalogQuery = ref("");
interface ConnectorCatalog { rows: ConnectorRow[]; page: number; more: boolean; message?: string; error?: string | null }
const catalog = ref<ConnectorCatalog | null>(null);
const form = ref<Form | null>(null);
const formValues = ref<Record<string, string>>({});
const installForm = ref<HTMLFormElement>();
const mcpLocked = computed(() => !!busy.value || loading.value || !!form.value || !!signing.value);
const category = ref("");
const connectorRows = computed<ConnectorRow[]>(() => data.value?.mcp ?? []);
const connectorReview = ref<ConnectorReview | null>(null);
const reviewError = ref("");
const connectorTests = ref(new Map<string, { ok: boolean; message: string }>());
watch(root, () => {
  savedListings.value.clear();
  form.value = null;
  formValues.value = {};
  catalog.value = null;
  mcpError.value = "";
});
async function loadConnectors(latest: () => boolean) {
  connectorTests.value.clear();
  const from = root.value;
  const scope = { sessionId: props.snap.sessionId, engineId: props.snap.engineId };
  connectorReview.value = null;
  reviewError.value = "";
  const result = await setupCall<{ mcp?: ConnectorRow[] }>(from, "list_extensions", {}, scope);
  if (!latest()) return;
  data.value = result;
  // Blocking a connector is a rule of one chat.
  if (from === null || !result.mcp?.some(row => row.deny_selector)) return;
  try {
    const review = await reviewConnectors(from, scope);
    if (latest()) connectorReview.value = review;
  } catch (e) {
    if (latest()) reviewError.value = readable(e);
  }
}
function blockChange(row: ConnectorRow) {
  return waitingChanges.value.find(({ method, params }) => method === "add_permission_rule" ? params.effect === "deny" && params.tool === row.deny_selector
    : method === "remove_permission_rule" && params.expected?.rule.tool === row.deny_selector);
}
function blockFor(row: ConnectorRow) {
  return connectorBlock(row, connectorReview.value);
}
async function changeBlock(row: ConnectorRow) {
  const review = connectorReview.value, selector = row.deny_selector;
  if (!review || !selector || mcpLocked.value) return;
  const snap = { ...props.snap as OpenSnapshot, sessionId: review.session_id };
  const rule = blockFor(row);
  if (rule && (rule.saved !== false || rule.tool !== selector)) return;
  const verb = rule ? "Unblock" : "Block";
  const affected = connectorRows.value.filter(other => other.deny_selector?.startsWith(selector.slice(0, -1)));
  const names = affected.map(other => other.id).join(", ");
  if (!await ask(`${verb} tool calls for ${names} in this chat?\n\nThis affects every tool matching ${selector}, including future tools sharing this prefix. It does not disconnect servers or stop running calls. Other permission rules still apply.`,
    { title: `${verb} connector calls`, kind: "warning", okLabel: verb })) return;
  if (!current() || review !== connectorReview.value || mcpLocked.value) return;
  // During a turn the change waits for it to end, and the other connectors stay usable.
  const locks = !props.snap.turnRunning;
  if (locks) busy.value = `change:${row.id}`;
  mcpError.value = "";
  try {
    if (rule) {
      const { index, saved, tool, effect, paths, command_prefix } = rule;
      const expected = { session_id: review.session_id, saved, rule: { tool, effect, paths, command_prefix } };
      await changeSession(snap, "remove_permission_rule", { index, expected, persist: false }, `${verb} failed`);
    } else {
      await changeSession(snap, "add_permission_rule", { effect: "deny", tool: selector, persist: false }, `${verb} failed`);
    }
  } finally {
    if (locks) busy.value = "";
    releaseOperation();
    if (review === connectorReview.value) await load();
  }
}
const installedRows = computed(() => connectorRows.value.filter(row => row.origin === "installed" &&
  (row.id === signing.value?.server || matchesConnector(row, catalogQuery.value))));
const curated = computed(() => connectorRows.value.filter(row => row.origin === "curated"));
const categories = computed(() => [...new Set(curated.value.map(connectorCategory))].sort());
const listings = computed(() => catalog.value?.rows ?? curated.value.filter(row =>
  (!category.value || connectorCategory(row) === category.value) && matchesConnector(row, catalogQuery.value)));
watch(catalogQuery, () => { catalog.value = null; });
watch(categories, names => { if (!names.includes(category.value)) category.value = ""; });
function useConnector(id: string) {
  ui.settingsOpen = false;
  addToPrompt(connectorPrompt(id));
}
// A remote listing's id need not match the local config name. Keep the save receipt while
// browsing, even if the scheduled reload has not reached list_extensions yet.
const savedListings = ref(new Set<string>());
const installedMcp = computed(() => {
  const ids = new Set(savedListings.value);
  for (const row of data.value?.mcp ?? []) if (row.origin === "installed") ids.add(row.id);
  return ids;
});
// The snapshot retains the last phase. Only follow new events during this install.
const progressNow = computed(() => root.value === null ? toolsProgress.value : props.snap.extensionProgress);
watch(() => progressNow.value?.revision, () => {
  const progress = progressNow.value;
  if (progress && progress.revision !== operation.revision && (busy.value.startsWith("install:") || busy.value === "form")) {
    operation.revision = progress.revision;
    installPhase.value = progress.phase;
  }
}, { immediate: true });
/** Pass a saved change to the open project's chats. Without one, the next chat reads it. */
async function reload(from: string | null) {
  if (from !== null) await applySaved(from).catch(reloadFailed);
}
async function runChange<T>(key: string, phase: string, failure: string, change: () => Promise<T>) {
  busy.value = key;
  installPhase.value = phase;
  mcpError.value = "";
  try {
    return await change();
  } catch (e) {
    mcpError.value = `${failure}: ${readable(e)}`;
    showToast(mcpError.value);
    return null;
  } finally {
    busy.value = installPhase.value = "";
    releaseOperation();
  }
}
async function act(intent: Record<string, unknown>, what: string, key: string, quiet = false): Promise<{ sign_in?: string | null } | null> {
  const from = root.value;
  operation.revision = progressNow.value?.revision ?? 0;
  const phase = intent.op === "smithery_key" ? "Checking API key…" : "Installing connector…";
  return runChange(key, phase, `${what} failed`, async () => {
    const reply = await setupCall<{ ok: boolean; message?: string; apply_settings?: boolean; form?: Form | null; sign_in?: string | null }>(
      from, "extension_action", { intent, confirm: true },
    );
    if (reply.form) {
      if (!current(from)) {
        mcpError.value = "Setup needs more information. Choose Install again to continue.";
        showToast(mcpError.value);
        return null;
      }
      form.value = reply.form;
      formValues.value = {};
      await nextTick();
      installForm.value?.querySelector("input")?.focus();
      installForm.value?.scrollIntoView({ block: "nearest" });
      return null;
    }
    if (!reply.ok) throw new Error(reply.message || "The engine did not confirm the change.");
    installPhase.value = "Refreshing connectors…";
    if (reply.message && !(quiet && reply.sign_in)) showToast(reply.message);
    form.value = null;
    formValues.value = {};
    if (reply.apply_settings) {
      if (from === root.value) {
        if (intent.op === "remove_mcp") savedListings.value.clear();
        else if (key.startsWith("install:") || key === "form") savedListings.value.add(String(intent.id ?? intent.name));
      }
      await reload(from);
    }
    if (current(from)) await load();
    return reply;
  });
}

// A test is a point-in-time receipt, not a live session connection or a settings change.
async function testConnector(id: string) {
  if (mcpLocked.value) return;
  const latest = checkpoint();
  busy.value = `test:${id}`;
  connectorTests.value.delete(id);
  try {
    const result = await setupCall<{ ok: boolean; message: string }>(root.value, "extension_action", { intent: { op: "test_mcp", id }, confirm: true });
    if (latest()) connectorTests.value.set(id, result);
  } catch (e) {
    if (latest()) connectorTests.value.set(id, { ok: false, message: readable(e) });
  } finally {
    busy.value = "";
    releaseOperation();
  }
}
async function extension(x: any, intent: Record<string, unknown>, verb?: string) {
  if (mcpLocked.value) return;
  if (intent.op === "toggle_mcp" && intent.enable === false &&
      !await ask(`Turn off ${x.title ?? x.id}? Dial stops using it in every chat until you turn it on again.`, { title: "Turn off connector", kind: "warning", okLabel: "Turn off" })) return;
  if (verb === "Remove" && !(await ask(`Remove ${x.title ?? x.id} from Dial?`, { title: "Remove connector", kind: "warning", okLabel: "Remove" }))) return;
  if (current() && !mcpLocked.value) await act(intent, verb ?? "Change", `change:${x.id}`);
}
async function browseCatalog(append = false) {
  if (mcpLocked.value) return;
  busy.value = "catalog";
  mcpError.value = "";
  const query = catalogQuery.value;
  const previous = append ? catalog.value : null;
  const page = previous ? previous.page + 1 : 1;
  const reply = await setupCall<{ catalog: ConnectorCatalog }>(root.value, "extension_action", { intent: { op: "catalog_browse", tab: "Mcp", query: query.trim(), page } })
    .catch(e => { showToast(`Search failed: ${readable(e)}`); return null; });
  busy.value = "";
  releaseOperation();
  const next = reply?.catalog;
  if (!current() || catalogQuery.value !== query || !next || (previous && previous !== catalog.value)) return;
  if (!previous) {
    catalog.value = next;
  } else if (next.error) {
    mcpError.value = next.error;
  } else {
    // Registry pages can overlap. Preserve the listing the user already reviewed.
    const rows = new Map(previous.rows.map(row => [row.id, row]));
    for (const row of next.rows) if (!rows.has(row.id)) rows.set(row.id, row);
    catalog.value = { ...next, rows: [...rows.values()] };
  }
}
/** It saves the project's folder, and none is open. */
const blockedHere = (row: ConnectorRow) => root.value === null && !!row.needs_project;
async function installCatalog(row: ConnectorRow) {
  if (mcpLocked.value || installedMcp.value.has(row.id)) return;
  const from = root.value;
  const connect = oneClick(row);
  if (connect) {
    const target = (row.details ?? []).find(d => d.startsWith("connects to:")) ?? "";
    if (!(await ask([`Connect ${row.title ?? row.id}?`, "Your browser opens so you can sign in and choose what to allow. No API key is needed.", target].filter(Boolean).join("\n\n"),
      { title: "Connect app", okLabel: "Connect" }))) return;
  } else {
    const command = (row.details ?? []).find((d: string) => d.startsWith("install:") || d.startsWith("runs:")) ?? "";
    const requirements = connectorTags(row).map(tag => tag.text).join(" · ");
    if (!(await ask([`Install ${row.title ?? row.id}?`, requirements, command].filter(Boolean).join("\n\n"), { title: "Install connector", okLabel: "Install" }))) return;
  }
  if (!current(from) || mcpLocked.value) return;
  const intent = row.origin === "curated" ? { op: "install_curated_mcp", id: row.id }
    : row.tags?.[0] === "smithery" ? { op: "smithery_install", name: row.id }
    : { op: "install_mcp", id: row.id };
  const reply = await act(intent, connect ? "Connect" : "Install", `install:${row.id}`, connect);
  // The engine saved the server and reported that it is waiting for authorization.
  if (connect && reply?.sign_in && current(from)) await signIn(reply.sign_in);
}
async function submitForm() {
  const f = form.value;
  if (!f || busy.value || loading.value) return;
  const values = Object.fromEntries(Object.entries(formValues.value).filter(([, v]) => v.trim()));
  const intent = f.submit === "smithery_key" ? { op: f.submit, name: f.target, key: values.api_key }
    : f.submit === "smithery_deploy" ? { op: f.submit, name: f.target, values }
    : { op: f.submit, id: f.target, values };
  await act(intent, "Install", "form");
}
async function signOut(server: string) {
  const from = root.value;
  const scope = { sessionId: props.snap.sessionId, engineId: props.snap.engineId };
  if (mcpLocked.value || !await ask(`Sign out of ${server} in Dial on this computer? The connector stays in your list. To withdraw access completely, also remove Dial in that app's own settings.`,
    { title: "Sign out of connector", kind: "warning", okLabel: "Sign out" })) return;
  if (!current(from) || mcpLocked.value) return;
  await runChange(`change:${server}`, "", "Sign-out failed", async () => {
    const result = await setupCall<{ removed: boolean }>(from, "mcp_logout", { server }, scope);
    showToast(result.removed ? `Signed out of ${server}` : `${server} was not signed in`);
    if (from !== null) await engineCall("apply_settings", { reconnect: true }, from, scope).catch(reloadFailed);
    if (current(from)) await load();
  });
}
/** Remote servers are the ones that can need a browser sign-in (`/mcp login`). */
const remote = (x: any) => (x.details ?? []).some((d: string) => d.includes("remote MCP endpoint"));
// Sign-in runs the engine's `mcp_login` on the separate connection provider sign-in uses, so its
// prompts show here and never enter the conversation.
interface SignIn { server: string; progress: string; url: string; prompt: Extract<ProviderEvent, { event: "auth_prompt" }> | null; answer: string; cancelling: boolean }
const signing = ref<SignIn | null>(null);
/** The less common actions for one connector. */
function manage(event: MouseEvent, x: ConnectorRow) {
  const locked = mcpLocked.value, block = blockFor(x);
  const items: MenuItem[] = [{ label: "Test connection", disabled: locked, run: () => void testConnector(x.id) }];
  if (!blockChange(x) && x.deny_selector && connectorReview.value && (!block || (block.saved === false && block.tool === x.deny_selector)))
    items.push({ label: block ? "Unblock in chat" : "Block in chat", disabled: locked, run: () => void changeBlock(x) });
  if (remote(x)) items.push(
    { label: "Sign in…", disabled: locked || !!signing.value, run: () => void signIn(String(x.id)) },
    { label: "Sign out", disabled: locked, run: () => void signOut(x.id) },
  );
  items.push({ divider: true }, { label: "Remove", danger: true, disabled: locked, run: () => void extension(x, { op: "remove_mcp", id: x.id }, "Remove") });
  openMenu(event, items, event.currentTarget as HTMLElement, x.title ?? x.id);
}
let signInSession: number | null = null;
function closeSignIn() {
  if (signInSession !== null) void providerApi.close(signInSession).catch(() => {});
  signInSession = null;
  signing.value = null;
}
async function signIn(server: string) {
  if (signing.value) return;
  signing.value = { server, progress: "Starting sign-in…", url: "", prompt: null, answer: "", cancelling: false };
  const mine = () => (signing.value?.server === server ? signing.value : null);
  try {
    const id = await providerApi.open(root.value, (e) => {
      const s = mine();
      if (!s) return;
      if (e.event === "failed") {
        showToast(`Could not sign in to ${server}: ${e.message}`);
        return closeSignIn();
      }
      if (e.provider !== `mcp:${server}`) return;
      if (e.event === "auth_progress") s.progress = e.message;
      if (e.event === "auth_url") {
        s.url = /^https:\/\//i.test(e.url) ? e.url : "";
        s.progress = e.instructions || "Complete sign-in in your browser.";
      }
      if (e.event === "auth_prompt") {
        s.prompt = e;
        s.answer = "";
      }
    });
    if (!mine()) return void providerApi.close(id).catch(() => {});
    signInSession = id;
    const reply = await providerApi.mcpLogin(id, server);
    if (!mine()) return;
    showToast(reply.message || `Signed in to ${server}`);
    // The grant applies when the server reconnects.
    if (root.value !== null) await engineCall("apply_settings", { reconnect: true }).catch(reloadFailed);
    await load();
  } catch (e) {
    const s = mine();
    if (s) showToast(s.cancelling ? "Sign-in cancelled" : `Could not sign in to ${server}: ${readable(e)}`);
  } finally {
    if (mine()) closeSignIn();
  }
}
async function answerSignIn() {
  const s = signing.value, id = signInSession, p = s?.prompt;
  if (!s || id === null || !p || (!s.answer && !p.allow_empty)) return;
  const code = s.answer;
  s.answer = "";
  s.prompt = null;
  s.progress = "Waiting for the server…";
  try { await providerApi.answer(id, p.prompt_id, code); }
  catch (e) { if (signing.value === s && !s.prompt) { s.prompt = p; showToast(readable(e)); } }
}
async function cancelSignIn() {
  const s = signing.value;
  if (!s || s.cancelling) return;
  if (signInSession === null) return closeSignIn();
  s.cancelling = true;
  try { await providerApi.cancel(signInSession, `mcp:${s.server}`); }
  catch (e) { s.cancelling = false; showToast(readable(e)); }
}
// `/mcp login <server>` typed in the composer opens this page and starts here.
watch([mcpLoginRequest, live], ([server, connected]) => {
  if (!server || !connected) return;
  mcpLoginRequest.value = "";
  void signIn(server);
}, { immediate: true });
const customName = ref("");
const customKind = ref<"command" | "url">("command");
const customTarget = ref("");
const customSandbox = ref(false);
/** Save a server that is not in the catalog: a command to run, or a remote address. */
async function addCustomServer() {
  if (mcpLocked.value) return;
  const name = customName.value.trim();
  const target = customTarget.value.trim();
  if (!/^[A-Za-z][\w-]*$/.test(name)) return showToast("Name the connector with letters, digits, - or _, starting with a letter");
  let value: Record<string, unknown>;
  if (customKind.value === "url") {
    if (!/^https?:\/\/\S+$/i.test(target)) return showToast("Enter the server's address, starting with https://");
    value = { url: target };
  } else {
    const [program, ...args] = commandWords(target);
    if (!program) return showToast("Enter the command that starts the server");
    value = customSandbox.value ? { program, args, sandbox: true } : { program, args };
  }
  const verb = connectorRows.value.some(row => row.id === name) ? "Replace" : "Add";
  const what = customKind.value === "url" ? "connects to this address"
    : customSandbox.value ? "runs this command inside Dial's OS sandbox" : "runs this command on your computer";
  if (!await ask(`${verb} the connector ${name}?\n\n${target}\n\nDial ${what} whenever a chat starts, in every project.`,
    { title: `${verb} connector`, kind: "warning", okLabel: verb })) return;
  if (!current() || mcpLocked.value) return;
  await runChange("custom", "Adding connector…", "Could not add the connector", async () => {
    const from = root.value;
    await setupCall(from, "set_setting", { key: `mcp.${name}`, value, scope: "global" });
    await reload(from);
    customName.value = customTarget.value = "";
    customSandbox.value = false;
    showToast(`Added ${name}`);
    await load();
  });
}
onBeforeUnmount(closeSignIn);
</script>

<template>
  <ProjectToolPage which="extensions" v-bind="page" :busy="busy" :phase="installStatus">
    <SGroup title="Find a connector" description="Type to filter this page. Search online also looks in public catalogs, so only install what you trust.">
      <form class="s-row" @submit.prevent="browseCatalog()">
        <input v-model="catalogQuery" class="s-input grow" type="search" aria-label="Filter connectors" placeholder="Search by app or task" />
        <button class="btn btn-secondary" :disabled="mcpLocked">{{ busy === 'catalog' ? 'Searching…' : 'Search online' }}</button>
      </form>
      <p v-if="mcpError" class="s-card-pad bad small" role="alert">{{ mcpError }}</p>
      <form v-if="form" ref="installForm" class="s-row stacked" @submit.prevent="submitForm">
        <b class="s-label">{{ form.title }}</b>
        <p v-if="form.note" class="s-desc">{{ form.note }}</p>
        <p v-if="form.error" class="bad small">{{ form.error }}</p>
        <label v-for="f in form.fields" :key="f.key" class="form-field">
          <span>{{ f.label }}<template v-if="f.required"> *</template></span>
          <input v-model="formValues[f.key]" class="s-input" :type="f.secret ? 'password' : 'text'" :placeholder="f.hint ?? ''" :required="f.required" autocomplete="off" />
        </label>
        <div class="inline">
          <button class="btn btn-primary" :disabled="!!busy || loading">{{ busy === "form" ? "Working…" : "Continue" }}</button>
          <button type="button" class="btn btn-secondary" :disabled="!!busy" @click="form = null; formValues = {}; mcpError = ''">Cancel</button>
        </div>
      </form>
    </SGroup>
    <SGroup v-if="installedRows.length" title="Your connectors" description="Dial uses these when a task needs them, or type @ in a chat to pick one. What they return may be sent to your model provider.">
      <p v-if="reviewError" class="s-card-pad bad small" role="alert">Chat permissions unavailable: {{ reviewError }}</p>
      <template v-for="x in installedRows" :key="x.id">
          <div class="s-row connector-row" :class="{ dim: busy === `change:${x.id}` }">
            <div class="s-row-text">
              <div class="s-label"><b>{{ x.title ?? x.id }}</b><span v-if="x.state !== 'enabled'" class="s-tag">{{ x.state === 'disabled' ? 'Off' : x.state }}</span></div>
              <p class="s-desc">{{ x.summary || (x.details ?? []).join(' · ') }}</p>
              <p v-if="blockFor(x)" class="s-desc">{{ blockFor(x)?.saved ? 'Blocked by project rule' : 'Blocked in this chat' }} · {{ blockFor(x)?.tool }}</p>
              <p v-if="connectorTests.has(x.id)" class="s-desc" :class="{ bad: !connectorTests.get(x.id)?.ok }" :role="connectorTests.get(x.id)?.ok ? 'status' : 'alert'">Last test: {{ connectorTests.get(x.id)?.message }} <button v-if="remote(x) && !connectorTests.get(x.id)?.ok" type="button" class="s-link" :disabled="mcpLocked || !!signing" @click="signIn(String(x.id))">Sign in</button></p>
            </div>
            <div class="s-control connector-actions">
              <button v-if="root !== null && mentionable(x) && !blockFor(x) && (!x.deny_selector || connectorReview)" class="s-link" :disabled="mcpLocked" @click="useConnector(x.id)">Use in chat</button>
              <button v-if="blockChange(x)" class="s-link" title="Applies when this turn ends" @click="undoChange(blockChange(x)!)">{{ blockChange(x)!.method === 'add_permission_rule' ? 'Blocks after this turn · Undo' : 'Unblocks after this turn · Undo' }}</button>
              <button class="s-link" aria-haspopup="menu" :aria-label="`Manage ${x.title ?? x.id}`" @click="manage($event, x)">{{ busy === `test:${x.id}` ? 'Testing…' : signing?.server === x.id ? 'Signing in…' : 'Manage' }}</button>
              <SSwitch :model-value="x.state === 'enabled'" :label="x.title ?? x.id" :disabled="mcpLocked" :title="x.state === 'enabled' ? 'Turn off' : 'Turn on'" @update:model-value="extension(x, { op: 'toggle_mcp', id: x.id, enable: x.state !== 'enabled' })" />
            </div>
          </div>
          <form v-if="signing && signing.server === x.id" class="s-row stacked" @submit.prevent="answerSignIn">
            <p class="s-desc" role="status">{{ signing.prompt?.message || signing.progress }}</p>
            <input v-if="signing.prompt" v-model="signing.answer" class="s-input" :aria-label="signing.prompt.message" :placeholder="signing.prompt.placeholder || undefined" :type="signing.prompt.secret ? 'password' : 'text'" autocomplete="off" spellcheck="false" />
            <div class="inline">
              <button v-if="signing.prompt" class="btn btn-primary" :disabled="signing.cancelling || (!signing.answer && !signing.prompt.allow_empty)">Continue</button>
              <button v-if="signing.url" type="button" class="btn btn-secondary" @click="openExternal(signing.url)">Open sign-in page</button>
              <button type="button" class="btn btn-secondary" :disabled="signing.cancelling" @click="cancelSignIn">Cancel</button>
            </div>
          </form>
      </template>
    </SGroup>
    <SGroup :title="catalog ? 'Search results' : 'Popular connectors'" plain>
      <template #aside>
        <button v-if="catalog" class="s-link" @click="catalog = null">Back to popular</button>
        <select v-else v-model="category" class="s-select" aria-label="Connector category">
          <option value="">All categories</option>
          <option v-for="name in categories" :key="name">{{ name }}</option>
        </select>
      </template>
      <p v-if="catalog?.message" class="s-desc" role="status">{{ catalog.message.replace(' · n loads more', '') }}</p>
      <p v-if="catalog?.error" class="bad small" role="alert">{{ catalog.error }}</p>
      <div v-if="!listings.length" class="s-empty"><template v-if="catalog">Nothing found. Try another word, or add it below.</template><template v-else>Not in this list. Choose “Search online” to look further.</template></div>
      <div class="connector-grid">
        <article v-for="row in listings" :key="`${row.origin}:${row.id}`" class="card connector-card">
          <div class="s-label"><strong>{{ row.title || row.id }}</strong>
            <span class="s-muted small">{{ connectorCategory(row) || row.origin }}</span>
          </div>
          <p class="s-desc">{{ row.summary }}</p>
          <div class="connector-tags">
            <span v-for="tag in connectorTags(row)" :key="tag.text" class="s-tag" :class="{ warn: tag.warn }">{{ tag.text }}</span>
            <span v-if="blockedHere(row)" class="s-tag">Works on one project’s files</span>
          </div>
          <div class="connector-footer">
            <details v-if="row.details?.length">
              <summary>Setup details</summary>
              <p v-for="(detail, i) in row.details" :key="i" class="s-desc">{{ detail }}</p>
            </details>
            <button class="btn btn-secondary" :disabled="mcpLocked || !row.id || installedMcp.has(row.id) || blockedHere(row) || row.tags?.includes('manual setup')" @click="installCatalog(row)">{{ installedMcp.has(row.id) ? 'Installed' : blockedHere(row) ? 'Open a project first' : row.tags?.includes('manual setup') ? 'Manual setup' : busy === `install:${row.id}` ? (oneClick(row) ? 'Connecting…' : 'Installing…') : oneClick(row) ? 'Connect' : 'Install' }}</button>
          </div>
        </article>
      </div>
      <button v-if="catalog?.more" class="btn btn-secondary" :disabled="mcpLocked" @click="browseCatalog(true)">Load more connectors</button>
    </SGroup>
    <SGroup title="Add your own connector">
      <form class="s-row stacked" @submit.prevent="addCustomServer">
        <p class="s-desc">For an MCP server that is not in the lists above. Its documentation gives the command or address to enter. It is saved for every project.</p>
        <div class="inline">
          <input v-model="customName" class="s-input" aria-label="Connector name" required placeholder="Name, e.g. docs" maxlength="40" />
          <select v-model="customKind" class="s-select" aria-label="How Dial reaches it"><option value="command">Runs a command</option><option value="url">Remote address</option></select>
        </div>
        <div class="inline">
          <input v-model="customTarget" class="s-input grow mono" :aria-label="customKind === 'url' ? 'Server address' : 'Command'" required spellcheck="false" :placeholder="customKind === 'url' ? 'https://example.com/mcp' : 'npx -y @scope/server --flag'" />
          <button class="btn btn-primary" :disabled="mcpLocked || !customName.trim() || !customTarget.trim()">{{ busy === "custom" ? "Adding…" : "Add connector" }}</button>
        </div>
        <label v-if="customKind === 'command'" class="opt">
          <input v-model="customSandbox" type="checkbox" />
          Restrict it: no access to SSH keys, AWS credentials or Dial’s saved keys
        </label>
      </form>
    </SGroup>
    <SGroup v-if="data.skills?.length" title="Skills" class="cap">
      <div v-for="x in data.skills" :key="x.id" class="s-row">
        <div class="s-row-text">
          <div class="s-label"><b>{{ x.title ?? x.id }}</b><span class="s-tag" :class="{ ok: x.state === 'enabled' }">{{ x.state }}</span></div>
          <p class="s-desc">{{ (x.details ?? []).join(' · ') || x.summary }}</p>
        </div>
      </div>
    </SGroup>
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
<style scoped>
.connector-actions { flex-wrap: wrap; min-width: 0; max-width: 100%; justify-content: flex-end; }
.opt { white-space: normal; }
.connector-row, .connector-row .s-label { flex-wrap: wrap; overflow-wrap: anywhere; }
.connector-row .s-row-text { flex-basis: 180px; }
.connector-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(270px, 100%), 1fr)); gap: var(--space-sm-md); }
.connector-card { display: flex; flex-direction: column; border: 1px solid var(--border); border-radius: var(--radius-md); min-width: 0; overflow-wrap: anywhere; gap: var(--space-sm); padding: var(--space-md); }
.connector-card .s-label, .connector-footer { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); flex-wrap: wrap; }
.connector-tags { display: flex; flex-wrap: wrap; gap: var(--space-xs); }
.connector-tags .s-tag { white-space: normal; }
.connector-footer { margin-top: auto; }
.connector-footer details { min-width: 0; }
.connector-footer details[open] { flex-basis: 100%; }
.connector-footer summary { cursor: pointer; color: var(--text-muted); }
.connector-footer button { margin-left: auto; }
</style>
