<script lang="ts">
// Project tools the terminal reaches with /usage, /skills, /extensions, /checks, /dirs,
// /memory and /schedule, drawn as Settings pages.
export type ProjectTab = "usage" | "skills" | "extensions" | "checks" | "folders" | "memory" | "schedules" | "permissions";
export const PROJECT_TABS: { id: ProjectTab; label: string }[] = [
  { id: "usage", label: "Usage & stats" },
  { id: "memory", label: "Memory" },
  { id: "skills", label: "Skills" },
  { id: "extensions", label: "Extensions" },
  { id: "checks", label: "Checks" },
  { id: "folders", label: "Extra folders" },
  { id: "schedules", label: "Schedules" },
  { id: "permissions", label: "Permissions" },
];

// Settings pages unmount during navigation. Retain only active work, never form credentials.
function newOperation() {
  return { busy: ref(""), skillPhase: ref(""), installPhase: ref(""), skillError: ref(""), mcpError: ref(""),
    servicePhase: ref(""), serviceError: ref(""), revision: 0, mounted: false };
}
const pending = new Map<string, ReturnType<typeof newOperation>>();
</script>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { approvalActionFor } from "../approvalText";
import LoadingRows from "./LoadingRows.vue";
import ErrorNotice from "./ErrorNotice.vue";
import Icon from "./Icon.vue";
import { useDocumentVisible } from "../documentVisible";
import { trackReadableOverflow } from '../scrollFade';
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { formatTps } from "../turnProgress";
import { installPercent } from "../modelDownloadProgress";
import { ask } from "../confirmation";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import type { OpenSnapshot, PendingChange } from "../types";
import { openExternal, providerApi, showToast, snapshot, type ProviderEvent } from "../bridge";
import { mcpLoginRequest, openTaskTerminal, testCheck, words as commandWords, type ProjectCheck } from "../commandRunner";
import { saveSchedule, schedulerHeadline, type SchedulerService, type SchedulerStatus } from "../schedules";
import { applySaved, cancelSessionChange, changeSession, costLabel, count, engineCall, loadEngineCommands, readable, tryEngine, usd, type SessionScope } from "../engineTools";
import { installedPackages, listedSkills, type SkillPackage } from "../skills";
import { providerName } from "../modelName";
import { ui } from "../ui";
import { addToPrompt } from "../workspace";
import { connectorBlock, connectorCategory, connectorPrompt, matchesConnector, mentionable, oneClick, reviewConnectors, type ConnectorReview, type ConnectorRow } from "../connectors";
import SPage from "./settings/SPage.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SSwitch from "./settings/SSwitch.vue";
import SSegmented from "./settings/SSegmented.vue";
import ProjectUnderstanding from "./ProjectUnderstanding.vue";

/** `embedded`: drawn under another page (Extra folders under Permissions), so it has no page header. */
const props = defineProps<{ which: ProjectTab; snap: OpenSnapshot; embedded?: boolean }>();
const emit = defineEmits<{ providers: []; changed: [] }>();
const live = computed(() => props.snap.connection.state === "live");
const loading = ref(false);
const error = ref("");
const data = ref<any>(null);
const extra = ref<any>(null);
const range = ref("7d");
const limitsError = ref("");
const statsError = ref("");

const TITLES: Record<ProjectTab, [string, string]> = {
  usage: ["Usage & stats", "Plan limits for signed-in providers, this chat's tokens, and your recorded usage."],
  memory: ["Memory", "Manage remembered facts and inspect what Dial has learned about this codebase."],
  skills: ["Skills", "Browse and install reusable procedures, or choose which skills Dial can use."],
  extensions: ["Connectors", "Connect apps through MCP. Enabled means configured, not connected. Test a server to check access."],
  checks: ["Checks", "Commands Dial runs after it edits files, so mistakes surface right away."],
  folders: ["Extra folders", "Folders outside this project that Dial may read and write."],
  schedules: ["Schedules", "Prompts that run on a timer or when files change, for this project."],
  permissions: ["Permissions", "Rules for what Dial may do without asking and what it must never do. The first matching rule wins."],
};

/** Whether a load has finished, so a page without data can tell waiting from an empty reply. */
const settled = ref(false);
async function load() {
  if (props.which === "memory") return loadFactList();
  if (!live.value) return;
  loading.value = true;
  error.value = "";
  try {
    switch (props.which) {
      case "usage": {
        limitsError.value = statsError.value = "";
        const [limits, session, stats] = await Promise.allSettled([
          engineCall<{ providers: unknown[] }>("usage"),
          engineCall("get_session_stats"),
          engineCall("stats", { range: range.value }),
        ]);
        const providerLimits = limits.status === "fulfilled" && Array.isArray(limits.value?.providers) ? limits.value : null;
        if (limits.status === "rejected") limitsError.value = readable(limits.reason);
        else if (!providerLimits) limitsError.value = "The engine did not return provider limits.";
        if (stats.status === "rejected") statsError.value = readable(stats.reason);
        data.value = {
          limits: providerLimits,
          session: session.status === "fulfilled" ? session.value : null,
          stats: stats.status === "fulfilled" ? stats.value : null,
        };
        break;
      }
      case "skills":
        [data.value, extra.value] = await Promise.all([engineCall("list_skills"), engineCall("list_skills", { action: "installed" })]);
        break;
      case "extensions":
        await loadConnectors();
        break;
      case "checks":
        data.value = await engineCall("list_checks");
        break;
      case "folders":
        data.value = await engineCall("list_dirs");
        break;
      case "schedules":
        [data.value, extra.value] = await Promise.all([engineCall("list_schedules"), engineCall("schedule_status").catch(() => null)]);
        break;
      case "permissions":
        // Reviewed rows say which rules are saved, so a queued removal can name the exact rule.
        data.value = await engineCall("list_permission_rules", props.snap.sessionId ? { review_session: props.snap.sessionId } : {});
        break;
    }
  } catch (e) {
    error.value = readable(e);
  } finally {
    loading.value = false;
    settled.value = true;
  }
}
onMounted(() => { if (props.which !== "memory") void load(); });
// The engine can connect after the page opened (or reconnect); load what it has then.
watch(live, (now) => {
  if (now && props.which !== "memory" && props.which !== "extensions") void load();
});
/** Pages load themselves once the engine connects, so an empty page says what it waits for. */
const waitingFor = computed(() => {
  switch (props.snap.connection.state) {
    case "live": return settled.value ? "Dial’s engine returned nothing for this page." : "Loading…";
    case "starting": return "Starting Dial… This page loads when it is ready.";
    case "failed": return "Dial's engine could not start, so this page has nothing to show.";
    default: return "This page loads when this project's engine is running.";
  }
});
/** A change was saved, but the running session did not pick it up. */
function reloadFailed(e: unknown) {
  showToast(`Saved, but could not reload the running chat: ${readable(e)}. Restart the engine to use it.`);
}

// ── Usage ──
const modelUsage = ref<HTMLElement | null>(null);
const toolUsage = ref<HTMLElement | null>(null);
for (const region of [modelUsage, toolUsage]) {
  watch(region, (el, _, cleanup) => {
    if (el) cleanup(trackReadableOverflow(el));
  }, { flush: 'post' });
}
interface Limit { id: string; label: string; amount: { used_fraction: number; remaining: number; unit: string }; window?: { resets_at_ms?: number | null; label?: string } }
const providers = computed<{ provider: string; plan?: string; error?: string | null; limits: Limit[] }[]>(() =>
  (data.value?.limits?.providers ?? []).map((p: any) => ({ provider: p.provider, plan: p.plan, error: p.error, limits: p.report?.limits ?? [] })),
);
function resets(ms?: number | null) {
  if (!ms) return "";
  const mins = Math.max(0, Math.round((ms - Date.now()) / 60000));
  return mins < 60 ? `resets in ${mins}m` : mins < 48 * 60 ? `resets in ${Math.round(mins / 60)}h` : `resets ${new Date(ms).toLocaleDateString()}`;
}
const session = computed(() => {
  const s = data.value?.session;
  if (!s) return null;
  const m = s.metrics ?? {};
  const cost = s.usage?.total?.all ? costLabel(s.usage.total.all) : { value: usd(s.observed_cost ?? s.cost), note: "" };
  return [
    ["Messages", count(s.messages)],
    ["Input", count(m.prompt_tokens)],
    ["Output", count(m.output_tokens)],
    ["Cached", count(m.cached_tokens)],
    ["Cost", cost.value, cost.note],
  ];
});
const report = computed(() => data.value?.stats?.report ?? null);
const overall = computed(() => {
  const r = report.value;
  if (!r) return [];
  const o = r.overall ?? {};
  const s = r.sessions ?? {};
  const cost = costLabel(o);
  return [
    ["Requests", count(o.requests)],
    ["Input tokens", count(o.input)],
    ["Output tokens", count(o.output)],
    ["Cache hit", o.cache_rate != null ? `${Math.round(o.cache_rate)}%` : "—"],
    ["Chats", count(s.sessions)],
    ["Tool calls", count(s.tool_calls)],
    ["Cost", cost.value, cost.note],
    ["Request errors", o.error_rate != null ? `${o.error_rate.toFixed(1)}%` : "—"],
  ];
});
/** Nothing recorded for the range: one sentence instead of a grid of dashes. */
const noUsage = computed(() => !report.value || (!report.value.overall?.requests && !report.value.sessions?.sessions));
const daily = computed<{ day: string; requests: number }[]>(() => report.value?.daily ?? []);
const dayMax = computed(() => Math.max(1, ...daily.value.map((d) => d.requests)));
const models = computed<any[]>(() => (report.value?.by_model ?? []).slice(0, 6));
const tools = computed<any[]>(() => (report.value?.by_tool ?? []).slice(0, 8));
const RANGES = [{ value: "1d", label: "1d" }, { value: "7d", label: "7d" }, { value: "30d", label: "30d" }, { value: "", label: "All" }];
function setRange(r: string) {
  range.value = r;
  void load();
}

// ── Memory ──
interface Fact {
  ref: string; content: string; revision: number; source?: string; scope?: string;
  automaticRecall?: { rank: number; terms: string[] };
}
interface Bank { scope: string; facts: Fact[]; total: number; truncated?: boolean }
const editableFacts = computed(() => data.value?.backend === 'semantic');
const banks = computed<Bank[]>(() => data.value?.view?.banks ?? []);
const memoryView = ref("facts");
// A command can ask for a view, even while this page is open. The request is consumed.
watch(() => ui.memoryView, view => {
  if (!view) return;
  memoryView.value = view;
  ui.memoryView = "";
}, { immediate: true });
const MEMORY_VIEWS = [{ value: "facts", label: "Facts" }, { value: "understanding", label: "Project understanding" }];
const newFact = ref("");
const factInput = ref<HTMLInputElement | null>(null);
/** From an empty list: aim the form above at that list and start typing. */
function startFact(everywhere: boolean) {
  newGlobal.value = everywhere;
  factInput.value?.focus();
}
const newGlobal = ref(false);
const editing = ref("");
const editText = ref("");
const memoryQuery = ref("");
interface FactSearch { items?: Fact[]; entries?: (Omit<Fact, 'ref'> & { id: number })[]; mode?: string; truncated?: boolean }
const hits = ref<Fact[] | null>(null);
const matchInfo = ref('');
const factGroups = computed(() => hits.value === null ? banks.value : [
  { scope: 'matches', facts: hits.value, total: hits.value.length, truncated: false },
]);
let memoryGeneration = 0, factRequest = 0, searchRequest = 0;

function factContext() {
  const generation = memoryGeneration;
  const root = props.snap.workspace.root;
  const scope: SessionScope = { sessionId: props.snap.sessionId, engineId: props.snap.engineId };
  return { root, scope, current: () => generation === memoryGeneration };
}

async function loadFactList() {
  if (!live.value) return;
  const { root, scope, current } = factContext();
  const request = ++factRequest;
  const latest = () => current() && request === factRequest;
  loading.value = true;
  error.value = "";
  try {
    const listed = await engineCall<{ view?: { banks: Bank[] } }>("memory", { command: "view" }, root, scope);
    if (!latest()) return;
    if (!Array.isArray(listed?.view?.banks)) throw new Error("The selected memory backend did not return a fact list.");
    data.value = listed;
    const status = await engineCall("memory", { command: "status" }, root, scope).catch(() => null);
    if (latest()) extra.value = status;
  } catch (e) {
    if (latest()) error.value = readable(e);
  } finally {
    if (latest()) loading.value = false;
  }
}

watch(() => [props.snap.workspace.root, props.snap.engineId, props.snap.sessionId, live.value, props.which] as const, (now, before) => {
  if (now[4] !== "memory" && before?.[4] !== "memory") return;
  ++memoryGeneration;
  data.value = extra.value = hits.value = null;
  error.value = newFact.value = editing.value = editText.value = memoryQuery.value = "";
  loading.value = newGlobal.value = false;
  if (now[4] === "memory" && now[3]) void loadFactList();
}, { immediate: true, flush: "sync" });
onBeforeUnmount(() => { ++memoryGeneration; });
watch(memoryQuery, () => { ++searchRequest; hits.value = null; }, { flush: "sync" });

async function memory(command: string, what: string, { root, scope, current } = factContext()) {
  if (!current() || !live.value || !editableFacts.value) return false;
  try {
    const result = await engineCall<{ backend?: string; scope?: string }>('memory', { command }, root, scope);
    if (!current()) return false;
    if (result.backend !== 'semantic' || !result.scope) throw new Error('Change not confirmed. Refresh the fact list.');
    ++searchRequest;
    hits.value = null;
    await loadFactList();
    return current();
  } catch (e) {
    if (current()) showToast(`${what}: ${readable(e)}`);
    return false;
  }
}
async function saveFact() {
  const draft = newFact.value;
  const text = draft.trim().replace(/\s+/g, " ");
  if (!text) return;
  if (await memory(`${newGlobal.value ? 'save-global' : 'save'} ${text}`, 'Could not save') && newFact.value === draft) newFact.value = '';
}
async function updateFact(f: Fact) {
  const text = editText.value.trim().replace(/\s+/g, " ");
  if (!text) return;
  if (text !== f.content && !await memory(`update ${f.ref} ${f.revision} ${text}`, 'Could not update')) return;
  if (editing.value === f.ref && editText.value.trim().replace(/\s+/g, ' ') === text) editing.value = '';
}
async function forgetFact(f: Fact) {
  const context = factContext();
  if (await ask(`Forget “${f.content.slice(0, 80)}”?`, { title: "Forget fact", kind: "warning", okLabel: "Forget" }))
    await memory(`forget ${f.ref} ${f.revision}`, "Could not forget", context);
}
async function searchMemory() {
  const q = memoryQuery.value.trim();
  if (!q) return;
  const request = ++searchRequest;
  const { root, scope, current } = factContext();
  const latest = () => current() && request === searchRequest;
  try {
    const r = await engineCall<FactSearch>('memory', { command: `search ${q}` }, root, scope);
    if (!latest()) return;
    hits.value = r.entries?.map(f => ({ ...f, ref: String(f.id) })) ?? r.items ?? [];
    matchInfo.value = [r.entries ? 'Keyword search' : r.mode, r.truncated ? 'Partial results' : ''].filter(Boolean).join(' · ');
  } catch (e) {
    if (latest()) showToast(`Search failed: ${readable(e)}`);
  }
}

// ── Skills ──
const skills = computed(() => listedSkills(data.value?.text ?? ""));
const packages = computed(() => installedPackages(extra.value?.text ?? ""));
const skillFilter = ref("");
const shownSkills = computed(() => {
  const q = skillFilter.value.trim().toLowerCase();
  return q ? skills.value.filter((s) => `${s.name} ${s.description}`.toLowerCase().includes(q)) : skills.value;
});
const operationKey = `${props.which}:${props.snap.workspace.root}`;
const operation = pending.get(operationKey) ?? newOperation();
const { busy, skillPhase, installPhase, skillError, mcpError, servicePhase, serviceError } = operation;
operation.mounted = true;
// Schedules sit under Routines, but installing their service still outlives the page.
if (!props.embedded || props.which === "schedules") pending.set(operationKey, operation);
function releaseOperation() {
  if (!operation.mounted && !busy.value && !servicePhase.value && pending.get(operationKey) === operation) {
    pending.delete(operationKey);
  }
}
if (busy.value || servicePhase.value) {
  watch(() => !!busy.value || !!servicePhase.value, active => {
    if (!active) void (props.which === "schedules" ? refreshRunner(true) : load());
  }, { once: true });
}
const installSpec = ref("");
interface SkillCatalogRow { id: string; title: string; summary: string; tags: string[] }
interface SkillCatalog { rows: SkillCatalogRow[]; message?: string; error?: string | null }
const skillCatalogOpen = ref(false);
const skillCatalog = ref<SkillCatalog | null>(null);
const skillCatalogLoading = ref(false);
const skillCatalogError = ref("");
const skillCatalogFilter = ref("");
const shownCatalogSkills = computed(() => {
  const q = skillCatalogFilter.value.trim().toLowerCase();
  return (skillCatalog.value?.rows ?? []).filter(row =>
    [row.title, row.summary, ...row.tags].some(text => text.toLowerCase().includes(q)));
});
let skillCatalogRequest = 0;
watch(() => props.snap.workspace.root, () => {
  ++skillCatalogRequest;
  savedListings.value.clear();
  form.value = null;
  formValues.value = {};
  catalog.value = null;
  mcpError.value = skillError.value = "";
  skillCatalogOpen.value = skillCatalogLoading.value = false;
  skillCatalog.value = null;
  skillCatalogError.value = skillCatalogFilter.value = "";
});
async function browseSkills() {
  skillCatalogOpen.value = true;
  skillCatalogLoading.value = true;
  skillCatalogError.value = "";
  const root = props.snap.workspace.root;
  const request = ++skillCatalogRequest;
  const current = () => request === skillCatalogRequest && root === props.snap.workspace.root;
  try {
    const { catalog } = await engineCall<{ catalog?: SkillCatalog }>("extension_action", {
      intent: { op: "catalog_browse", tab: "Skills", query: "", page: 1 },
    }, root);
    if (!catalog || catalog.error) throw new Error(catalog?.error || "The engine did not return a skill catalog.");
    if (current()) skillCatalog.value = catalog;
  } catch (e) {
    if (current()) skillCatalogError.value = readable(e);
  } finally {
    if (current()) skillCatalogLoading.value = false;
  }
}
type SkillAction = "install" | "import" | "update" | "remove" | "enable" | "disable";
async function changeSkill(action: SkillAction, target = "", pkg?: SkillPackage, listing?: SkillCatalogRow) {
  if (busy.value || loading.value) return;
  const root = props.snap.workspace.root;
  busy.value = listing ? `skill:${listing.id}` : pkg ? `${action}:${pkg.name}` : action;
  skillError.value = "";
  try {
    if (action === "import") {
      const path = await openDialog({ directory: true, multiple: false, title: "Choose a folder of skills to import" });
      if (typeof path !== "string") return;
      target = path;
    }
    if (!target) return;
    const label = action[0].toUpperCase() + action.slice(1);
    const summary = action === "import" ? `Import skills from ${target} into ${root}?`
      : action === "install" ? listing
        ? `Install “${listing.title}” from ${listing.tags[0]} for this project?\n\nSource: ${target}\nProject: ${root}\n\nInstall scripts are not run.`
        : `Install the skill package ${target} in ${root}?`
      : action === "remove" ? `Remove the ${pkg?.scopes.has("project") ? "project" : "user"}-scope package “${target}”? Its bundled skills will no longer be loaded from this copy.`
      : action === "update" ? `Download updates for “${target}” in ${[...(pkg?.scopes ?? [])].join(" and ")} scope?`
      : "";
    if (summary && !(await ask(summary, { title: `${label} skills`, kind: "warning", okLabel: label }))) return;
    if (unmounted || props.snap.workspace.root !== root) return;
    const params = action === "import" ? { path: target, scope: "project" } : action === "install" ? { spec: target, scope: "project" } : { name: target };
    skillPhase.value = action === "install" ? "Installing skill package…" : action === "import" ? "Importing skills…"
      : action === "update" ? `Updating ${target}…` : "Saving skill changes…";
    const done = await engineCall<{ text: string }>("skill_action", { ...params, action, confirm: true }, root);
    if (action === "install" && !listing) installSpec.value = "";
    skillPhase.value = "Refreshing installed skills…";
    showToast(done.text);
    if (!unmounted && props.snap.workspace.root === root) {
      await applySaved(root).catch(e => showToast(`Skill change saved, but could not reload the running chat: ${readable(e)}`));
      if (unmounted || props.snap.workspace.root !== root) return;
      await Promise.all([load(), loadEngineCommands(true)]);
      if (!unmounted && skillCatalogOpen.value && props.snap.workspace.root === root && ["install", "import", "remove"].includes(action)) await browseSkills();
    }
  } catch (e) {
    skillError.value = `Could not ${action} skills: ${readable(e)}`;
    showToast(skillError.value);
  }
  finally { busy.value = skillPhase.value = ""; releaseOperation(); }
}

// ── Extensions ──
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
let connectorGeneration = 0;
watch([() => props.snap.workspace.root, () => props.snap.sessionId, () => props.snap.engineId, live], () => {
  connectorTests.value.clear();
  ++connectorGeneration;
  connectorReview.value = null;
  if (props.which === "extensions" && live.value) void load();
});
async function loadConnectors() {
  const generation = ++connectorGeneration;
  connectorTests.value.clear();
  const root = props.snap.workspace.root;
  const scope = { sessionId: props.snap.sessionId, engineId: props.snap.engineId };
  connectorReview.value = null;
  reviewError.value = "";
  const result = await engineCall<{ mcp?: ConnectorRow[] }>("list_extensions", {}, root, scope);
  if (generation !== connectorGeneration || unmounted) return;
  data.value = result;
  if (!result.mcp?.some(row => row.deny_selector)) return;
  try {
    const review = await reviewConnectors(root, scope);
    if (generation === connectorGeneration) connectorReview.value = review;
  } catch (e) {
    if (generation === connectorGeneration) reviewError.value = readable(e);
  }
}
const waitingChanges = computed(() => props.snap.pendingChanges?.changes ?? []);
const undoChange = (change: PendingChange) => void cancelSessionChange(props.snap, change);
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
  const snap = { ...props.snap, sessionId: review.session_id };
  const rule = blockFor(row);
  if (rule && (rule.saved !== false || rule.tool !== selector)) return;
  const verb = rule ? "Unblock" : "Block";
  const affected = connectorRows.value.filter(other => other.deny_selector?.startsWith(selector.slice(0, -1)));
  const names = affected.map(other => other.id).join(", ");
  if (!await ask(`${verb} tool calls for ${names} in this chat?\n\nThis affects every tool matching ${selector}, including future tools sharing this prefix. It does not disconnect servers or stop running calls. Other permission rules still apply.`,
    { title: `${verb} connector calls`, kind: "warning", okLabel: verb })) return;
  if (unmounted || review !== connectorReview.value || mcpLocked.value) return;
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
    if (!unmounted && review === connectorReview.value) await load();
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
const percent = computed(() => installPercent(skillPhase.value || installPhase.value));
// The snapshot retains the last phase. Only follow new events during this install.
watch(() => props.snap.extensionProgress?.revision, () => {
  const progress = props.snap.extensionProgress;
  if (progress && progress.revision !== operation.revision && (busy.value.startsWith("install:") || busy.value === "form")) {
    operation.revision = progress.revision;
    installPhase.value = progress.phase;
  }
}, { immediate: true });
async function act(intent: Record<string, unknown>, what: string, key: string, quiet = false): Promise<{ sign_in?: string | null } | null> {
  const root = props.snap.workspace.root;
  operation.revision = props.snap.extensionProgress?.revision ?? 0;
  busy.value = key;
  mcpError.value = "";
  installPhase.value = intent.op === "smithery_key" ? "Checking API key…" : "Installing MCP server…";
  try {
    const reply = await engineCall<{ ok: boolean; message?: string; apply_settings?: boolean; form?: Form | null; sign_in?: string | null }>(
      "extension_action", { intent, confirm: true }, root,
    );
    if (reply.form) {
      if (unmounted || root !== props.snap.workspace.root) {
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
    installPhase.value = "Refreshing servers…";
    if (reply.message && !(quiet && reply.sign_in)) showToast(reply.message);
    form.value = null;
    formValues.value = {};
    if (reply.apply_settings) {
      if (root === props.snap.workspace.root) {
        if (intent.op === "remove_mcp") savedListings.value.clear();
        else if (key.startsWith("install:") || key === "form") savedListings.value.add(String(intent.id ?? intent.name));
      }
      await applySaved(root).catch(reloadFailed);
    }
    if (!unmounted && root === props.snap.workspace.root) await load();
    return reply;
  } catch (error) {
    mcpError.value = `${what} failed: ${readable(error)}`;
    showToast(mcpError.value);
    return null;
  } finally { busy.value = installPhase.value = ""; releaseOperation(); }
}

// A test is a point-in-time receipt, not a live session connection or a settings change.
async function testConnector(id: string) {
  if (mcpLocked.value) return;
  const generation = connectorGeneration;
  busy.value = `test:${id}`;
  connectorTests.value.delete(id);
  try {
    const result = await engineCall<{ ok: boolean; message: string }>("extension_action", { intent: { op: "test_mcp", id }, confirm: true }, props.snap.workspace.root);
    if (!unmounted && generation === connectorGeneration) connectorTests.value.set(id, result);
  } catch (e) {
    if (!unmounted && generation === connectorGeneration) connectorTests.value.set(id, { ok: false, message: readable(e) });
  } finally {
    busy.value = "";
    releaseOperation();
  }
}
async function extension(x: any, intent: Record<string, unknown>, verb?: string) {
  if (mcpLocked.value) return;
  if (intent.op === "toggle_mcp" && intent.enable === false &&
      !await ask(`Turn off the MCP server ${x.title ?? x.id}?`, { title: "Disable MCP server", kind: "warning", okLabel: "Disable" })) return;
  if (verb === "Remove" && !(await ask(`Remove the MCP server ${x.title ?? x.id}?`, { title: "Remove server", kind: "warning", okLabel: "Remove" }))) return;
  if (!unmounted && !mcpLocked.value) await act(intent, verb ?? "Change", `change:${x.id}`);
}
async function browseCatalog(append = false) {
  if (mcpLocked.value) return;
  busy.value = "catalog";
  mcpError.value = "";
  const query = catalogQuery.value;
  const previous = append ? catalog.value : null;
  const page = previous ? previous.page + 1 : 1;
  const reply = await tryEngine<{ catalog: ConnectorCatalog }>("extension_action", { intent: { op: "catalog_browse", tab: "Mcp", query: query.trim(), page } }, "Search failed");
  busy.value = "";
  releaseOperation();
  const next = reply?.catalog;
  if (unmounted || catalogQuery.value !== query || !next || (previous && previous !== catalog.value)) return;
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
async function installCatalog(row: ConnectorRow) {
  if (mcpLocked.value || installedMcp.value.has(row.id)) return;
  const root = props.snap.workspace.root;
  const connect = oneClick(row);
  if (connect) {
    const target = (row.details ?? []).find(d => d.startsWith("connects to:")) ?? "";
    if (!(await ask([`Connect ${row.title ?? row.id}?`, "Dial saves this hosted server and opens your browser to sign in. No API key is needed; you choose what to allow on the provider's page.", target].filter(Boolean).join("\n\n"),
      { title: "Connect app", okLabel: "Connect" }))) return;
  } else {
    const command = (row.details ?? []).find((d: string) => d.startsWith("install:") || d.startsWith("runs:")) ?? "";
    const requirements = (row.tags ?? []).join(" · ");
    if (!(await ask([`Install ${row.title ?? row.id}?`, requirements, command].filter(Boolean).join("\n\n"), { title: "Install MCP server", okLabel: "Install" }))) return;
  }
  if (unmounted || root !== props.snap.workspace.root || mcpLocked.value) return;
  const intent = row.origin === "curated" ? { op: "install_curated_mcp", id: row.id }
    : row.tags?.[0] === "smithery" ? { op: "smithery_install", name: row.id }
    : { op: "install_mcp", id: row.id };
  const reply = await act(intent, connect ? "Connect" : "Install", `install:${row.id}`, connect);
  // The engine saved the server and reported that it is waiting for authorization.
  if (connect && reply?.sign_in && !unmounted && root === props.snap.workspace.root) await signIn(reply.sign_in);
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
  const root = props.snap.workspace.root;
  const scope = { sessionId: props.snap.sessionId, engineId: props.snap.engineId };
  if (mcpLocked.value || !await ask(`Remove the saved OAuth grant for ${server}? This does not revoke access at the provider or remove the server. Other chats may need to reconnect.`,
    { title: "Sign out of connector", kind: "warning", okLabel: "Sign out" })) return;
  if (unmounted || mcpLocked.value || props.snap.workspace.root !== root) return;
  busy.value = `change:${server}`;
  mcpError.value = "";
  try {
    const result = await engineCall<{ removed: boolean }>("mcp_logout", { server }, root, scope);
    showToast(result.removed ? `Removed the saved grant for ${server}` : `No saved grant for ${server}`);
    await engineCall("apply_settings", { reconnect: true }, root, scope).catch(reloadFailed);
    if (!unmounted && props.snap.workspace.root === root) await load();
  } catch (e) {
    mcpError.value = `Sign-out failed: ${readable(e)}`;
    showToast(mcpError.value);
  } finally { busy.value = ""; releaseOperation(); }
}
/** Remote servers are the ones that can need a browser sign-in (`/mcp login`). */
const remote = (x: any) => (x.details ?? []).some((d: string) => d.includes("remote MCP endpoint"));
// Sign-in runs the engine's `mcp_login` on the separate connection provider sign-in uses, so its
// prompts show here and never enter the conversation.
interface SignIn { server: string; progress: string; url: string; prompt: Extract<ProviderEvent, { event: "auth_prompt" }> | null; answer: string; cancelling: boolean }
const signing = ref<SignIn | null>(null);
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
    const id = await providerApi.open(props.snap.workspace.root, (e) => {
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
    await engineCall("apply_settings", { reconnect: true }).catch(reloadFailed);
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
watch([mcpLoginRequest, () => props.which, live], ([server, which, connected]) => {
  if (!server || which !== "extensions" || !connected) return;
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
  if (!/^[A-Za-z][\w-]*$/.test(name)) return showToast("Name the server with letters, digits, - or _, starting with a letter");
  let value: Record<string, unknown>;
  if (customKind.value === "url") {
    if (!/^https?:\/\/\S+$/i.test(target)) return showToast("Enter the server's address, starting with https://");
    value = { url: target };
  } else {
    const [program, ...args] = commandWords(target);
    if (!program) return showToast("Enter the command that starts the server");
    value = customSandbox.value ? { program, args, sandbox: true } : { program, args };
  }
  const exists = (data.value?.mcp ?? []).some((x: any) => x.id === name);
  const what = customKind.value === "url"
    ? "connects to this address"
    : customSandbox.value
      ? "runs this command inside Dial's OS sandbox"
      : "runs this command on your computer";
  if (!(await ask(`${exists ? "Replace" : "Add"} the MCP server ${name}?\n\n${target}\n\nDial ${what} whenever a chat starts, in every project.`, { title: `${exists ? "Replace" : "Add"} MCP server`, kind: "warning", okLabel: exists ? "Replace" : "Add" }))) return;
  if (unmounted || mcpLocked.value) return;
  busy.value = "custom";
  mcpError.value = "";
  installPhase.value = "Adding MCP server…";
  try {
    await engineCall("set_setting", { key: `mcp.${name}`, value, scope: "global" });
    await applySaved().catch(reloadFailed);
    customName.value = customTarget.value = "";
    customSandbox.value = false;
    showToast(`Added ${name}`);
    await load();
  } catch (e) {
    mcpError.value = `Could not add the server: ${readable(e)}`;
    showToast(mcpError.value);
  } finally {
    busy.value = installPhase.value = "";
    releaseOperation();
  }
}

// ── Checks ──
const checkName = ref("");
const checkCommand = ref("");
const checkExt = ref("");
/** The saved check the form is changing; empty while it adds a new one. */
const editingCheck = ref("");
const checkCommandInput = ref<HTMLInputElement | null>(null);
function clearCheckForm() {
  editingCheck.value = checkName.value = checkCommand.value = checkExt.value = "";
}
async function editCheck(check: ProjectCheck) {
  editingCheck.value = checkName.value = check.name;
  checkCommand.value = check.command;
  checkExt.value = (check.file_extensions ?? []).join(", ");
  await nextTick();
  checkCommandInput.value?.focus();
}
async function saveCheck() {
  const name = checkName.value.trim();
  const command = checkCommand.value.trim();
  if (!name || !command) return;
  const file_extensions = checkExt.value.split(/[\s,]+/).map((x) => x.replace(/^\./, "")).filter(Boolean);
  if (await writeCheck({ name, command, file_extensions }, !!editingCheck.value)) clearCheckForm();
}
async function writeCheck(check: ProjectCheck, edit = false): Promise<boolean> {
  const when = check.file_extensions?.length ? `after edits to ${check.file_extensions.join(", ")} files` : "after every edit";
  if (!(await ask(`Dial will run this ${when}:\n\n${check.command}`, { title: `${edit ? "Save" : "Add"} check “${check.name}”`, okLabel: edit ? "Save" : "Add check" }))) return false;
  const saved = await tryEngine(edit ? "edit_check" : "add_check",
    { name: check.name, command: check.command, file_extensions: check.file_extensions ?? [], confirm: true },
    `Could not ${edit ? "save" : "add"} the check`);
  if (saved === null) return false;
  await applySaved().catch(reloadFailed);
  await load();
  return true;
}
async function removeCheck(check: ProjectCheck) {
  const { name } = check;
  const root = props.snap.workspace.root;
  if ((await tryEngine("remove_check", { name, confirm: true }, "Could not remove the check")) === null) return;
  showToast(`Removed the check “${name}”`, { action: { label: "Undo", run: () => void restoreCheck(check, root) } });
  if (editingCheck.value === name) clearCheckForm();
  await applySaved().catch(reloadFailed);
  await load();
}
/** Put a removed check back with everything it had. The engine refuses a name that is in use again. */
async function restoreCheck({ name, command, file_extensions = [], timeout_secs }: ProjectCheck, root: string) {
  if (snapshot.value?.workspace?.root !== root) return showToast("Another project is open, so the check was not put back.");
  const saved = await tryEngine("add_check", { name, command, file_extensions, ...(timeout_secs ? { timeout_secs } : {}), confirm: true }, "Could not restore the check");
  if (saved === null) return;
  await applySaved().catch(reloadFailed);
  if (!unmounted) await load();
}

// ── Folders ──
async function addFolder() {
  const path = await openDialog({ directory: true, multiple: false, title: "Let Dial use another folder" });
  if (typeof path !== "string") return;
  if (await changeSession(props.snap, "add_dir", { path }, "Could not add the folder") && !unmounted) await load();
}
async function removeFolder(path: string) {
  const snap = props.snap;
  if (!await changeSession(snap, "remove_dir", { path }, "Could not remove the folder")) return;
  showToast(`Dial can no longer use ${path}`, { action: { label: "Undo", run: () => void restoreFolder(snap, path) } });
  if (!unmounted) await load();
}
/** Give the folder back to the chat it was removed from, even if another chat is open now. */
async function restoreFolder(snap: typeof props.snap, path: string) {
  if (await changeSession(snap, "add_dir", { path }, "Could not add the folder back") && !unmounted) await load();
}
/** Granted at launch with --read-only-dir; the engine cannot remove these while it runs. */
const readOnlyDirs = computed<string[]>(() => data.value?.read_only_dirs ?? []);
const dirs = computed<string[]>(() => (data.value?.dirs ?? []).map((d: any) => (typeof d === "string" ? d : d.path ?? JSON.stringify(d))));

const removingDir = (path: string) => waitingChanges.value.find(c => c.method === "remove_dir" && c.params.path === path);
const addingDirs = computed(() => waitingChanges.value.filter(c => c.method === "add_dir" && !dirs.value.includes(c.params.path)));

// ── Permission rules ──
interface Rule { saved?: boolean; index: number; effect: string; tool: string; command_prefix?: string[]; paths?: string[]; scope?: string }
const rules = computed<Rule[]>(() => data.value?.rules ?? []);
const EFFECTS = [{ value: "allow", label: "Always allow" }, { value: "deny", label: "Never allow" }];
const ruleEffect = ref("allow");
const ruleTool = ref("bash");
const rulePrefix = ref("");
const rulePaths = ref("");
const rulePersist = ref(true);
const ruleBusy = ref(false);
const words = (text: string) => text.split(/\s+/).filter(Boolean);
const commandRule = computed(() => ruleTool.value.trim() === "bash");
const canAddRule = computed(() => !ruleBusy.value && !!ruleTool.value.trim() && (!commandRule.value || !!rulePrefix.value.trim()));
async function addRule() {
  const tool = ruleTool.value.trim();
  if (!canAddRule.value) return;
  ruleBusy.value = true;
  try {
    const params = {
      effect: ruleEffect.value,
      tool,
      command_prefix: commandRule.value ? words(rulePrefix.value) : [],
      paths: rulePaths.value.split(",").map((p) => p.trim()).filter(Boolean),
      persist: rulePersist.value,
    };
    const adding = changeSession(props.snap, "add_permission_rule", params, "Could not add the rule");
    if (props.snap.turnRunning) {
      // It is listed as waiting; the form is free for the next rule.
      rulePrefix.value = rulePaths.value = "";
      void adding.then(added => { if (added && !unmounted) void load(); });
    } else if (await adding) {
      rulePrefix.value = rulePaths.value = "";
      if (!unmounted) await load();
    }
  } finally {
    ruleBusy.value = false;
  }
}
async function removeRule(rule: Rule) {
  const { workspace: { root }, sessionId, engineId } = props.snap;
  const reach = rule.saved === false ? "It applies only to this chat." : rule.saved ? "It is also removed from this project's saved rules." : "This may also remove a saved project rule.";
  if (!(await ask(`Remove the ${rule.effect} rule “${ruleLabel(rule)}”? ${reach}`, { title: "Remove rule", kind: "warning", okLabel: "Remove" }))) return;
  if (unmounted || !live.value || props.snap.workspace.root !== root || props.snap.sessionId !== sessionId
      || props.snap.engineId !== engineId || !rules.value.includes(rule)) return;
  const { index, saved, effect, tool, command_prefix, paths } = rule;
  const params = saved === undefined ? { index, persist: true }
    : { index, persist: saved, expected: { session_id: props.snap.sessionId, saved, rule: { effect, tool, command_prefix, paths } } };
  await changeSession(props.snap, "remove_permission_rule", params, "Could not remove the rule");
  if (!unmounted) await load();
}
const sameRule = (a: Partial<Rule>, b: Partial<Rule>) => a.effect === b.effect && a.tool === b.tool && ruleText(a as Rule) === ruleText(b as Rule);
const removingRule = (rule: Rule) => waitingChanges.value.find(({ method, params }) => method === "remove_permission_rule" &&
  params.index === rule.index && (!params.expected || (params.expected.saved === rule.saved && sameRule(params.expected.rule, rule))));
const addingRules = computed(() => waitingChanges.value.filter(c => c.method === "add_permission_rule"));
function ruleText(rule: Rule) {
  const prefix = (rule.command_prefix ?? []).join(" ");
  const paths = (rule.paths ?? []).join(", ");
  if (!rule.tool) return rule.scope ?? "";
  return [rule.tool, prefix, paths && `on ${paths}`].filter(Boolean).join(" ") + (!prefix && !paths ? " (every call)" : "");
}
function ruleLabel(rule: Rule) {
  const action = rule.tool && approvalActionFor(rule.tool);
  return action ? `${action} · ${ruleText(rule)}` : ruleText(rule);
}

// ── Schedules ──
const schedules = computed<any[]>(() => data.value?.schedules ?? []);
const schedulePrompt = ref("");
const trigger = ref<"every" | "watch">("every");
const interval = ref("1h");
const pattern = ref("");
const saving = ref(false);
async function createSchedule() {
  if (saving.value) return;
  const root = props.snap.workspace.root;
  saving.value = true;
  try {
    const draft = { prompt: schedulePrompt.value.trim(), ...(trigger.value === "every" ? { every: interval.value.trim() } : { watch: [pattern.value.trim()] }) };
    if (await saveSchedule(draft, root, summary => ask(summary, { title: "Save schedule", kind: "warning", okLabel: "Save" }), request => engineCall("add_schedule", request, root))) {
      schedulePrompt.value = "";
      showToast("Schedule saved");
      await load();
      emit("changed");
      await offerBackground(root);
      emit("changed");
    }
  } catch (e) { showToast(readable(e)); }
  finally { saving.value = false; }
}
/** The old way: a scheduler in a Terminal tab, which ends with the tab. */
async function startRunner() {
  const root = props.snap.workspace.root;
  if (await ask(`Run this project's saved schedules in ${root}? Due tasks may start immediately, with each schedule's saved tool approvals. The runner stays open in the Terminal panel until ended or the project closes.`, { title: "Start scheduler", kind: "warning", okLabel: "Start" })) {
    openTaskTerminal({ kind: "scheduler" }, root);
  }
}
/** Run whatever is due right now, once, in the Terminal panel; nothing keeps running afterwards. */
async function runDueNow() {
  const root = props.snap.workspace.root;
  if (await ask(`Run this project's due schedules once, now, in ${root}? Each runs with its saved tool approvals, then the runner exits.`, { title: "Run due schedules", kind: "warning", okLabel: "Run now" })) {
    openTaskTerminal({ kind: "scheduler", once: true }, root);
  }
}

// The app-owned background scheduler: live through the `scheduler` event plus light polling.
const runner = ref<SchedulerStatus | null>(null);
const runnerBusy = ref(false);
const showLog = ref(false);
const now = ref(Date.now());
const runnerActive = computed(() => runner.value?.phase === "running" || runner.value?.phase === "restarting");
const headline = computed(() => (void now.value, schedulerHeadline(runner.value, extra.value?.running)));
const canStartRunner = computed(() => !runnerActive.value && extra.value?.running === false && schedules.value.length > 0);
const runnerExit = computed(() => {
  const exit = runner.value?.lastExit;
  if (!exit || runner.value?.phase === "running") return "";
  return `Last exit ${exit.code == null ? "without a code" : `code ${exit.code}`} at ${new Date(exit.atMs).toLocaleTimeString()}${runner.value?.restarts ? ` · ${runner.value.restarts} restarts` : ""}`;
});
async function refreshRunner(withEngine = false) {
  const root = props.snap.workspace.root;
  try {
    const status = await invoke<SchedulerStatus>("scheduler_status", { workspaceRoot: root });
    if (props.snap.workspace.root === root) runner.value = status;
  } catch { /* an older app build: the card shows the engine's view only */ }
  try {
    const svc = await invoke<SchedulerService>("scheduler_service_status", { workspaceRoot: root });
    if (props.snap.workspace.root === root) service.value = svc;
  } catch { service.value = null; }
  // The engine's lease probe also sees schedulers this app does not own (a Terminal tab).
  if (withEngine && live.value && props.which === "schedules") {
    const [status, list] = await Promise.all([engineCall("schedule_status", {}, root).catch(() => undefined), engineCall("list_schedules", {}, root).catch(() => undefined)]);
    if (props.snap.workspace.root !== root || props.which !== "schedules") return;
    extra.value = status ?? null;
    if (list !== undefined && data.value) data.value = list;
  }
}
async function callRunner(action: "scheduler_start" | "scheduler_stop", background?: boolean) {
  const root = props.snap.workspace.root;
  runnerBusy.value = true;
  try {
    runner.value = await invoke<SchedulerStatus>(action, { workspaceRoot: root, background: background ?? null });
    await refreshRunner(true);
  } catch (e) { showToast(readable(e)); }
  finally { runnerBusy.value = false; }
}
function consent(root: string, title: string) {
  return ask(`Run this project's saved schedules in the background while ${root} is open? Due tasks may start immediately, with each schedule's saved tool approvals. No terminal is needed; Dial stops them when the project closes or the app quits.`, { title, kind: "warning", okLabel: "Run in background", cancelLabel: "Not now" });
}
/** The first saved schedule asks once whether to keep schedules running with the project. */
async function offerBackground(root: string) {
  await refreshRunner(true);
  if (props.snap.workspace.root !== root || runner.value?.background != null || runnerActive.value || extra.value?.running !== false) return;
  const yes = await consent(root, "Run schedules in the background");
  if (props.snap.workspace.root === root) await callRunner(yes ? "scheduler_start" : "scheduler_stop", yes);
}
// A scheduler registered with launchd / systemd keeps running after the app quits.
const service = ref<SchedulerService | null>(null);
watch(() => props.snap.workspace.root, () => { serviceError.value = servicePhase.value = ""; });
async function setService(on: boolean) {
  if (runnerBusy.value || servicePhase.value) return;
  const root = props.snap.workspace.root;
  if (on && !(await ask(`Keep running ${root}'s saved schedules after Dial quits? Dial registers a background service that starts at login and runs due tasks with each schedule's saved tool approvals. A sleeping computer runs nothing; due tasks run when it wakes. Turn this off here to remove the service.`, { title: "Keep running after Dial quits", kind: "warning", okLabel: "Keep running", cancelLabel: "Not now" }))) return;
  if (runnerBusy.value || servicePhase.value || unmounted || props.snap.workspace.root !== root) return;
  serviceError.value = "";
  servicePhase.value = on ? "Installing the scheduler service…" : "Removing the scheduler service…";
  runnerBusy.value = true;
  try {
    const result = await invoke<SchedulerService>("scheduler_service_set", { workspaceRoot: root, on });
    if (unmounted || props.snap.workspace.root !== root) return;
    service.value = result;
    servicePhase.value = "Checking scheduler status…";
    await refreshRunner(true);
  } catch (e) {
    if (props.snap.workspace.root === root) serviceError.value = `Could not ${on ? 'install' : 'remove'} the scheduler service: ${readable(e)}`;
  } finally {
    servicePhase.value = "";
    runnerBusy.value = false;
    releaseOperation();
  }
}
let timer: ReturnType<typeof setInterval> | undefined;
const visible = useDocumentVisible();
let ticks = 0;
function follow(on: boolean, resumed = false) {
  clearInterval(timer);
  timer = undefined;
  if (!on) return;
  now.value = Date.now();
  void refreshRunner(resumed);
  timer = setInterval(() => {
    now.value = Date.now();
    // Local status every 5s; the engine's lease and last runs every 15s.
    void refreshRunner(++ticks % 3 === 0);
  }, 5000);
}
let unlisten: UnlistenFn | null = null;
let unmounted = false;
void listen<SchedulerStatus>("scheduler", (e) => {
  if (e.payload.root !== props.snap.workspace.root) return;
  runner.value = e.payload;
  if (visible.value && props.which === "schedules") void refreshRunner(true);
}).then((stop) => (unmounted ? stop() : (unlisten = stop)), () => {});
watch([visible, () => props.which === "schedules"], ([shown, schedules], [wasShown]) => {
  follow(shown && schedules, wasShown === false);
}, { immediate: true });
onBeforeUnmount(() => {
  unmounted = true;
  operation.mounted = false;
  releaseOperation();
  follow(false);
  unlisten?.();
  closeSignIn();
});
</script>

<template>
  <SPage :title="embedded ? '' : TITLES[which][0]" :description="embedded ? undefined : TITLES[which][1]">
    <template v-if="live && !embedded && (which !== 'memory' || memoryView === 'facts')" #actions>
      <button class="btn btn-secondary" :disabled="loading || !!busy" @click="load"><Icon name="refresh" :size="14" /> Refresh</button>
    </template>

    <div v-if="skillPhase || busy.startsWith('install:') || busy === 'form' || busy === 'custom'" class="install-status s-card s-row" role="status">
      <progress v-if="percent != null" :value="percent" max="100" aria-label="Runtime download" />
      <span v-else class="spinner" aria-hidden="true" />
      {{ skillPhase || installPhase }}
    </div>
    <SGroup v-if="!live"><div class="s-empty">{{ snap.connection.state === "preview" ? "The design preview has no engine." : "This page loads once the Dial engine is connected." }}</div></SGroup>
    <template v-else-if="which === 'memory'">
      <SSegmented v-model="memoryView" :options="MEMORY_VIEWS" class="memory-switcher" label="Saved memory view" />
      <div v-show="memoryView === 'understanding'">
        <ProjectUnderstanding :root="snap.workspace.root" :engine-id="snap.engineId" :active="memoryView === 'understanding'" />
      </div>
      <template v-if="memoryView === 'facts'">
        <SGroup v-if="error" title="Remembered facts"><ErrorNotice title="Could not load facts" :error="error" safe="Saved facts are unchanged." :busy="loading" @retry="load" /></SGroup>
        <SGroup v-else-if="!data" title="Remembered facts"><LoadingRows label="Loading facts" /></SGroup>
        <template v-else>
          <SGroup :title="editableFacts ? 'Remember something' : 'Remembered facts'">
            <p v-if="!editableFacts" class="s-note">To correct a saved project fact, ask Dial in chat and include its reference and revision.</p>
            <form v-else class="s-row" @submit.prevent="saveFact">
              <input ref="factInput" v-model="newFact" class="s-input grow" aria-label="Fact to remember" placeholder="e.g. Use pnpm, not npm, in this repo" />
              <label class="opt"><SSwitch v-model="newGlobal" label="Remember everywhere" /> Everywhere</label>
              <button class="btn btn-primary" :disabled="!newFact.trim()">Save</button>
            </form>
            <form class="s-row" @submit.prevent="searchMemory">
              <input v-model="memoryQuery" class="s-input grow" aria-label="Search memory" placeholder="Search what Dial remembers" />
              <button class="btn btn-secondary">Search</button>
            </form>
            <template v-if="extra?.facts != null" #after>
              <p class="s-note">{{ extra.facts }} project facts · {{ extra.userFacts ?? 0 }} everywhere · auto-remember {{ extra.autoRetain }}</p>
            </template>
          </SGroup>
          <SGroup v-for="b in factGroups" :key="b.scope" :title="b.scope === 'matches' ? 'Matches' : b.scope === 'global' ? 'Everywhere' : 'This project'">
            <template #aside><span class="s-muted small">{{ b.total }}{{ b.truncated ? ' · Partial list' : '' }}</span></template>
            <p v-if="b.scope === 'matches' && matchInfo" class="s-note">{{ matchInfo }}</p>
            <div v-if="!b.facts.length && b.scope === 'matches'" class="s-empty">Nothing matches.</div>
            <div v-else-if="!b.facts.length" class="s-empty">{{ b.scope === 'global' ? 'No facts apply everywhere yet.' : 'No facts saved for this project yet.' }} <button v-if="editableFacts" type="button" class="s-link" @click="startFact(b.scope === 'global')">Add a fact</button></div>
            <div v-for="f in b.facts" :key="f.ref" class="s-row">
              <template v-if="editing === f.ref">
                <input v-model="editText" class="s-input grow" aria-label="Edit fact" @keydown.enter="updateFact(f)" @keydown.esc.stop="editing = ''" />
                <button class="btn btn-primary" @click="updateFact(f)">Save</button>
              </template>
              <template v-else>
                <span class="grow text" @dblclick="if (editableFacts) { editing = f.ref; editText = f.content }">{{ f.content }}<br />
                  <small class="s-muted">{{ f.scope === 'global' ? 'Everywhere · ' : f.scope === 'project' ? 'This project · ' : '' }}{{ f.ref }} · revision {{ f.revision }}{{ f.source ? ` · ${f.source}` : '' }}</small>
                  <template v-if="f.automaticRecall"><br />
                    <small>Recalled in this chat · result #{{ f.automaticRecall.rank }} · matched {{ f.automaticRecall.terms.join(', ') }}</small>
                  </template>
                </span>
                <button v-if="editableFacts" class="s-link" @click="editing = f.ref; editText = f.content">Edit</button>
                <button v-if="editableFacts" class="s-link danger" @click="forgetFact(f)">Forget</button>
              </template>
            </div>
          </SGroup>
        </template>
      </template>
    </template>
    <!-- Embedded under another page, the status card names what it is waiting for. -->
    <SGroup v-else-if="error" :title="embedded ? TITLES[which][0] : undefined"><ErrorNotice :title="`Could not load ${TITLES[which][0].toLowerCase()}`" :error="error" :busy="loading" @retry="load" /></SGroup>
    <SGroup v-else-if="loading && !data" :title="embedded ? TITLES[which][0] : undefined"><LoadingRows :label="`Loading ${TITLES[which][0].toLowerCase()}`" /></SGroup>
    <SGroup v-else-if="!data" :title="embedded ? TITLES[which][0] : undefined"><div class="s-empty" role="status">{{ waitingFor }} <button v-if="live && settled" type="button" class="s-link" @click="load">Try again</button></div></SGroup>

    <template v-else-if="data">
      <!-- Usage -->
      <template v-if="which === 'usage'">
        <SGroup v-if="limitsError" title="Provider plan limits">
          <ErrorNotice title="Could not load provider limits" :error="limitsError" :busy="loading" @retry="load" />
        </SGroup>
        <SGroup v-else-if="!providers.length" title="Provider plan limits">
          <SRow label="No provider limits to show" :description="snap.model?.provider === 'antigravity-cli' ? 'Antigravity CLI sign-in doesn’t share plan limits with Dial.' : undefined">
            <button class="btn btn-secondary" @click="emit('providers')">Open Providers</button>
          </SRow>
        </SGroup>
        <SGroup v-for="p in providers" :key="p.provider" :class="{ cap: providerName(p.provider) === p.provider }" :title="providerName(p.provider)" :description="p.plan">
          <div v-if="p.error" class="s-card-pad bad small">{{ p.error }}</div>
          <div v-else-if="!p.limits.length" class="s-empty">No limits reported.</div>
          <SRow v-for="l in p.limits" :key="l.id" :label="l.label">
            <template #below-text>
              <div class="meter"><i :style="{ width: `${Math.min(100, (l.amount.used_fraction ?? 0) * 100)}%` }" :class="{ hot: l.amount.used_fraction > 0.8 }" /></div>
            </template>
            <span class="s-muted small">{{ Math.round((l.amount.used_fraction ?? 0) * 100) }}% used <template v-if="resets(l.window?.resets_at_ms)">· {{ resets(l.window?.resets_at_ms) }}</template></span>
          </SRow>
        </SGroup>
        <SGroup v-if="session" title="This chat" plain>
          <div class="cards">
            <div v-for="[k, v, note] in session" :key="k" class="card"><span class="s-muted">{{ k }}</span><b>{{ v }}</b><span v-if="note" class="s-muted small">{{ note }}</span></div>
          </div>
        </SGroup>
        <SGroup title="All projects" plain>
          <template #aside><SSegmented :model-value="range" :options="RANGES" label="Usage range" @update:model-value="setRange" /></template>
          <ErrorNotice v-if="statsError" title="Could not load usage history" :error="statsError" :busy="loading" @retry="load" />
          <p v-else-if="noUsage" class="s-empty">No requests recorded in this period. <button v-if="range" type="button" class="s-link" @click="setRange('')">Show all time</button></p>
          <div v-else class="cards">
            <div v-for="[k, v, note] in overall" :key="k" class="card"><span class="s-muted">{{ k }}</span><b>{{ v }}</b><span v-if="note" class="s-muted small">{{ note }}</span></div>
          </div>
          <div v-if="daily.length > 1" class="chart" :title="'Requests per day'">
            <div v-for="d in daily" :key="d.day" class="bar" :style="{ height: `${(d.requests / dayMax) * 100}%` }" :title="`${d.day}: ${d.requests} requests`" />
          </div>
          <div v-if="models.length" ref="modelUsage" class="scroll-x usage-table" role="region" aria-label="Model usage">
          <table class="table">
            <thead><tr><th>Model</th><th>Requests</th><th>Input</th><th>Output</th><th>End-to-end speed</th></tr></thead>
            <tbody>
              <tr v-for="m in models" :key="m.key"><td class="mono">{{ m.label }}</td><td>{{ count(m.requests) }}</td><td>{{ count(m.input) }}</td><td>{{ count(m.output) }}</td><td>{{ formatTps(m.tokens_per_second) || '—' }}</td></tr>
            </tbody>
          </table>
          </div>
          <div v-if="tools.length" ref="toolUsage" class="scroll-x usage-table" role="region" aria-label="Tool usage">
          <table class="table">
            <thead><tr><th>Tool</th><th>Calls</th><th title="Commands that exited nonzero or checks that reported a failure">Command/check findings</th><th>Execution failures</th><th>Unclassified errors</th><th title="Calls refused before running: arguments that did not fit, or an unknown tool">Bad arguments</th><th title="Calls Dial repaired (renamed fields, fixed types) before running them">Repaired</th><th>Avg time</th></tr></thead>
            <tbody>
              <tr v-for="t in tools" :key="t.tool"><td class="mono">{{ t.tool }}</td><td>{{ count(t.calls) }}</td><td>{{ count(t.error_breakdown?.command_or_check) }}</td><td>{{ count(t.error_breakdown?.execution_failure) }}</td><td>{{ count(t.error_breakdown?.unclassified) }}</td><td>{{ count(t.error_breakdown?.bad_args) }}</td><td>{{ count(t.repaired) }}</td><td>{{ ((t.avg_ms ?? 0) / 1000).toFixed(1) }}s</td></tr>
            </tbody>
          </table>
          </div>
        </SGroup>
      </template>

      <!-- Skills -->
      <template v-else-if="which === 'skills'">
        <p v-if="skillError" class="bad small" role="alert">{{ skillError }}</p>
        <SGroup title="Browse skills">
          <div v-if="!skillCatalogOpen" class="s-row">
            <p class="s-desc grow">Find skills from Anthropic, OpenAI, Vercel, and your configured registries.</p>
            <button class="btn btn-secondary" :disabled="!!busy" @click="browseSkills">Browse catalog</button>
          </div>
          <template v-else>
            <div class="s-row">
              <input v-model="skillCatalogFilter" class="s-input grow" aria-label="Search the skill catalog" placeholder="Search by skill, publisher, or task" />
              <button v-if="!skillCatalogError" class="btn btn-secondary" :disabled="skillCatalogLoading || !!busy" @click="browseSkills">Refresh catalog</button>
            </div>
            <LoadingRows v-if="skillCatalogLoading && !shownCatalogSkills.length" label="Loading skill catalog" />
            <ErrorNotice v-if="skillCatalogError" title="Could not load the skill catalog" :error="skillCatalogError" safe="Installed skills are unchanged." :busy="skillCatalogLoading || !!busy" @retry="browseSkills" />
            <p v-if="skillCatalog?.message" class="s-card-pad s-desc">{{ skillCatalog.message }}</p>
            <p v-if="skillCatalog && !shownCatalogSkills.length && !skillCatalogLoading && !skillCatalogError" class="s-empty"><span>No matching skills.</span> <button v-if="skillCatalogFilter" type="button" class="s-link" @click="skillCatalogFilter = ''">Clear search</button></p>
            <div v-for="row in shownCatalogSkills" :key="row.id + ':' + row.title" class="s-row">
              <div class="s-row-text">
                <div class="s-label"><b>{{ row.title }}</b><span class="s-tag">{{ row.tags[0] }}</span></div>
                <p class="s-desc">{{ row.summary }}</p>
              </div>
              <button class="btn btn-secondary" :aria-label="`Install ${row.title}`" :disabled="!!busy || loading || skillCatalogLoading || !!skillCatalogError" @click="changeSkill('install', row.id, undefined, row)">{{ busy === `skill:${row.id}` ? 'Installing…' : 'Install' }}</button>
            </div>
          </template>
        </SGroup>
        <SGroup title="Add skills">
          <form class="s-row" @submit.prevent="changeSkill('install', installSpec.trim())">
            <input v-model="installSpec" class="s-input grow" :disabled="!!busy" aria-label="Skill package to install" placeholder="Install from a git URL or registry/skill" />
            <button class="btn btn-secondary" :disabled="!installSpec.trim() || !!busy || loading">{{ busy === "install" ? "Installing…" : "Install" }}</button>
            <button type="button" class="btn btn-secondary" :disabled="!!busy || loading" @click="changeSkill('import')">{{ busy === "import" ? "Importing…" : "Import folder…" }}</button>
          </form>
        </SGroup>
        <SGroup title="Installed packages" description="Update affects the whole package. Turn individual skills on or off below.">
          <div v-if="!packages.length" class="s-empty">No skill packages installed. Browse the catalog or add one above.</div>
          <div v-for="pkg in packages" :key="pkg.name" class="s-row">
            <div class="s-row-text">
              <div class="s-label"><b class="mono">{{ pkg.name }}</b><span v-for="scope in pkg.scopes" :key="scope" class="s-tag">{{ scope }}</span></div>
              <p class="s-desc">{{ [...pkg.skills].join(', ') }}</p>
            </div>
            <div class="s-control">
              <button class="s-link" :disabled="!!busy || loading" @click="changeSkill('update', pkg.name, pkg)">{{ busy === `update:${pkg.name}` ? "Updating…" : "Update" }}</button>
              <button class="s-link danger" :disabled="!!busy || loading" @click="changeSkill('remove', pkg.name, pkg)">{{ busy === `remove:${pkg.name}` ? "Removing…" : "Remove" }}</button>
            </div>
          </div>
        </SGroup>
        <SGroup title="Skills in this project" description="Start a chat message with /skill:name followed by your task to request an enabled skill.">
          <template #aside><input v-model="skillFilter" class="s-input filter" aria-label="Filter skills" placeholder="Filter skills" /></template>
          <div v-if="!shownSkills.length" class="s-empty"><template v-if="skillFilter">No skill matches “{{ skillFilter }}”. <button type="button" class="s-link" @click="skillFilter = ''">Clear filter</button></template><template v-else>No skills in this project yet. Install one from the catalog or a git URL above.</template></div>
          <div v-for="s in shownSkills" :key="s.name" class="s-row">
            <div class="s-row-text">
              <div class="s-label"><b class="mono">{{ s.on ? `/skill:${s.name}` : s.name }}</b><span v-if="s.origin" class="s-tag">{{ s.origin }}</span><span v-if="!s.on" class="s-tag">Off</span></div>
              <p class="s-desc">{{ s.description }}</p>
            </div>
            <SSwitch :model-value="s.on" :label="s.name" :disabled="!!busy || loading" :title="s.on ? 'Turn off' : 'Turn on'" @update:model-value="changeSkill(s.on ? 'disable' : 'enable', s.name)" />
          </div>
        </SGroup>
      </template>

      <!-- Extensions -->
      <template v-else-if="which === 'extensions'">
        <SGroup title="Find a connector" description="Typing filters locally. Search sends your query to the MCP catalog. Only install servers you trust.">
          <form class="s-row" @submit.prevent="browseCatalog()">
            <input v-model="catalogQuery" class="s-input grow" type="search" aria-label="Filter connectors" placeholder="Name, description or tag" />
            <button class="btn btn-secondary" :disabled="mcpLocked">{{ busy === 'catalog' ? 'Searching…' : 'Search' }}</button>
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
        <SGroup v-if="installedRows.length" title="Installed" description="Type @ to mention a connector in chat. Mentions do not grant access. Retrieved content may be sent to your model provider.">
          <p v-if="reviewError" class="s-card-pad bad small" role="alert">Chat permissions unavailable: {{ reviewError }}</p>
          <template v-for="x in installedRows" :key="x.id">
              <div class="s-row connector-row" :class="{ dim: busy === `change:${x.id}` }">
                <div class="s-row-text">
                  <div class="s-label"><b>{{ x.title ?? x.id }}</b><span class="s-tag" :class="{ ok: x.state === 'enabled' }">{{ x.state }}</span></div>
                  <p class="s-desc">{{ x.summary || (x.details ?? []).join(' · ') }}</p>
                  <p v-if="blockFor(x)" class="s-desc">{{ blockFor(x)?.saved ? 'Blocked by project rule' : 'Blocked in this chat' }} · {{ blockFor(x)?.tool }}</p>
                  <p v-if="connectorTests.has(x.id)" class="s-desc" :class="{ bad: !connectorTests.get(x.id)?.ok }" :role="connectorTests.get(x.id)?.ok ? 'status' : 'alert'">Last test: {{ connectorTests.get(x.id)?.message }}</p>
                </div>
                <div class="s-control connector-actions">
                  <button v-if="mentionable(x) && !blockFor(x) && (!x.deny_selector || connectorReview)" class="s-link" :disabled="mcpLocked" @click="useConnector(x.id)">Use in chat</button>
                  <button v-if="blockChange(x)" class="s-link" title="Applies when this turn ends" @click="undoChange(blockChange(x)!)">{{ blockChange(x)!.method === 'add_permission_rule' ? 'Blocks after this turn · Undo' : 'Unblocks after this turn · Undo' }}</button>
                  <button v-else-if="x.deny_selector && connectorReview && (!blockFor(x) || (blockFor(x)?.saved === false && blockFor(x)?.tool === x.deny_selector))" class="s-link" :disabled="mcpLocked" @click="changeBlock(x)">{{ blockFor(x) ? 'Unblock in chat' : 'Block in chat' }}</button>
                  <button v-if="remote(x)" class="s-link" :disabled="mcpLocked" @click="signOut(x.id)">Sign out</button>
                  <button v-if="remote(x)" class="s-link" :disabled="mcpLocked || !!signing" title="Sign in to this server in your browser" @click="signIn(String(x.id))">{{ signing?.server === x.id ? "Signing in…" : "Sign in" }}</button>
                  <button class="s-link" :disabled="mcpLocked" @click="testConnector(x.id)">{{ busy === `test:${x.id}` ? 'Testing…' : 'Test' }}</button>
                  <button class="s-link danger" :disabled="mcpLocked" @click="extension(x, { op: 'remove_mcp', id: x.id }, 'Remove')">Remove</button>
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
        <SGroup :title="catalog ? 'Catalog results' : 'Curated connectors'" plain>
          <template #aside>
            <button v-if="catalog" class="s-link" @click="catalog = null">Back to curated</button>
            <select v-else v-model="category" class="s-select" aria-label="Connector category">
              <option value="">All categories</option>
              <option v-for="name in categories" :key="name">{{ name }}</option>
            </select>
          </template>
          <p v-if="catalog?.message" class="s-desc" role="status">{{ catalog.message.replace(' · n loads more', '') }}</p>
          <p v-if="catalog?.error" class="bad small" role="alert">{{ catalog.error }}</p>
          <div v-if="!listings.length" class="s-empty">No matching listings.</div>
          <div class="connector-grid">
            <article v-for="row in listings" :key="`${row.origin}:${row.id}`" class="card connector-card">
              <div class="s-label"><strong>{{ row.title || row.id }}</strong>
                <span class="s-muted small">{{ connectorCategory(row) || row.origin }}</span>
              </div>
              <p class="s-desc">{{ row.summary }}</p>
              <div class="connector-tags">
                <span v-for="(tag, i) in row.tags" :key="i" class="s-tag" :class="{ warn: /required|unknown|manual setup/i.test(tag) }">{{ tag }}</span>
              </div>
              <div class="connector-footer">
                <details v-if="row.details?.length">
                  <summary>Setup details</summary>
                  <p v-for="(detail, i) in row.details" :key="i" class="s-desc">{{ detail }}</p>
                </details>
                <button class="btn" :class="oneClick(row) ? 'btn-primary' : 'btn-secondary'" :disabled="mcpLocked || !row.id || installedMcp.has(row.id) || row.tags?.includes('manual setup')" @click="installCatalog(row)">{{ installedMcp.has(row.id) ? 'Installed' : row.tags?.includes('manual setup') ? 'Manual setup' : busy === `install:${row.id}` ? (oneClick(row) ? 'Connecting…' : 'Installing…') : oneClick(row) ? 'Connect' : 'Install' }}</button>
              </div>
            </article>
          </div>
          <button v-if="catalog?.more" class="btn btn-secondary" :disabled="mcpLocked" @click="browseCatalog(true)">Load more connectors</button>
        </SGroup>
        <SGroup title="Add your own server">
          <form class="s-row stacked" @submit.prevent="addCustomServer">
            <p class="s-desc">For a server that is not in the catalog. It is saved for every project.</p>
            <div class="inline">
              <input v-model="customName" class="s-input" aria-label="Server name" required placeholder="Name, e.g. docs" maxlength="40" />
              <select v-model="customKind" class="s-select" aria-label="How Dial reaches it"><option value="command">Runs a command</option><option value="url">Remote address</option></select>
            </div>
            <div class="inline">
              <input v-model="customTarget" class="s-input grow mono" :aria-label="customKind === 'url' ? 'Server address' : 'Command'" required spellcheck="false" :placeholder="customKind === 'url' ? 'https://example.com/mcp' : 'npx -y @scope/server --flag'" />
              <button class="btn btn-primary" :disabled="mcpLocked || !customName.trim() || !customTarget.trim()">{{ busy === "custom" ? "Adding…" : "Add server" }}</button>
            </div>
            <label v-if="customKind === 'command'" class="opt">
              <input v-model="customSandbox" type="checkbox" />
              Run inside OS sandbox (blocks ~/.ssh, ~/.aws, and Dial credentials)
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
      </template>

      <!-- Checks -->
      <template v-else-if="which === 'checks'">
        <SGroup title="Your checks">
          <div v-if="!(data.configured ?? []).length" class="s-empty">None yet. Add one, such as your test or lint command.</div>
          <div v-for="c in data.configured ?? []" :key="c.name" class="s-row">
            <div class="s-row-text">
              <div class="s-label"><b>{{ c.name }}</b></div>
              <p class="s-desc mono">{{ c.command }}</p>
              <p v-if="c.file_extensions?.length" class="s-desc">Only after edits to {{ c.file_extensions.join(", ") }} files</p>
            </div>
            <button class="s-link" :aria-label="`Test ${c.name}`" title="Run it once now in this chat" @click="testCheck(snap, c)">Test</button>
            <button class="s-link" :aria-label="`Edit ${c.name}`" @click="editCheck(c)">Edit</button>
            <button class="s-link danger" :aria-label="`Remove ${c.name}`" @click="removeCheck(c)">Remove</button>
          </div>
          <form class="s-row stacked" @submit.prevent="saveCheck">
            <div class="inline">
              <input v-model="checkName" class="s-input narrow" aria-label="Check name" placeholder="Name, e.g. tests" :disabled="!!editingCheck" />
              <input ref="checkCommandInput" v-model="checkCommand" class="s-input grow mono" aria-label="Check command" placeholder="Command, e.g. npm test" />
            </div>
            <div class="inline">
              <input v-model="checkExt" class="s-input grow" aria-label="Only for file types (optional)" placeholder="Only for file types (optional): ts, vue" />
              <button v-if="editingCheck" type="button" class="btn btn-secondary" @click="clearCheckForm">Cancel</button>
              <button class="btn btn-primary" :disabled="!checkName.trim() || !checkCommand.trim()">{{ editingCheck ? "Save check" : "Add check" }}</button>
            </div>
          </form>
        </SGroup>
        <SGroup v-if="(data.suggested ?? []).length" title="Suggested" description="Found in this project. They do not run until you add them.">
          <div v-for="c in data.suggested" :key="c.name" class="s-row">
            <div class="s-row-text">
              <div class="s-label"><b>{{ c.name }}</b></div>
              <p class="s-desc mono">{{ c.command }}</p>
            </div>
            <button class="s-link" :aria-label="`Test ${c.name}`" title="Run it once now in this chat" @click="testCheck(snap, c)">Test</button>
            <button class="s-link" :aria-label="`Add ${c.name}`" @click="writeCheck(c)">Add</button>
          </div>
        </SGroup>
        <SGroup v-if="(data.automatic ?? []).length" title="Automatic" description="For files changed now">
          <div v-for="c in data.automatic" :key="c.name" class="s-row"><span class="grow text">{{ c.name }}</span></div>
        </SGroup>
      </template>

      <!-- Folders -->
      <template v-else-if="which === 'folders'">
        <SGroup :title="embedded ? 'Extra folders' : 'Folders'" :description="embedded ? TITLES.folders[1] : undefined">
          <template #aside><button class="btn btn-secondary" @click="addFolder">Add folder…</button></template>
          <div class="s-row"><span class="grow text mono">{{ data.root }}</span><span class="s-tag">Project</span></div>
          <div v-if="!dirs.length && !readOnlyDirs.length && !addingDirs.length" class="s-empty">No extra folders. Dial works only inside this project.</div>
          <div v-for="d in dirs" :key="d" class="s-row">
            <span class="grow text mono">{{ d }}</span>
            <span class="s-tag" title="Saved with this chat; other chats do not get it">Read and write · this chat</span>
            <button v-if="removingDir(d)" class="s-link" @click="undoChange(removingDir(d)!)">Removes after this turn · Undo</button>
            <button v-else class="s-link danger" @click="removeFolder(d)">Remove</button>
          </div>
          <div v-for="d in readOnlyDirs" :key="`ro:${d}`" class="s-row">
            <span class="grow text mono">{{ d }}</span>
            <span class="s-tag" title="Granted when Dial started; not saved">Read-only · until Dial restarts</span>
          </div>
          <div v-for="c in addingDirs" :key="`add:${c.params.path}`" class="s-row">
            <span class="grow text mono">{{ c.params.path }}</span>
            <button class="s-link" @click="undoChange(c)">Adds after this turn · Undo</button>
          </div>
        </SGroup>
      </template>

      <!-- Permission rules -->
      <template v-else-if="which === 'permissions'">
        <SGroup title="Rules">
          <div v-if="!rules.length && !addingRules.length" class="s-empty">No rules. Dial asks according to the approval mode in the composer.</div>
          <div v-for="r in rules" :key="r.index" class="s-row">
            <span class="s-tag" :class="r.effect === 'deny' ? 'bad' : 'ok'">{{ r.effect === "deny" ? "Never" : "Always" }}</span>
            <span class="grow text mono">{{ ruleLabel(r) }}</span>
            <span class="s-tag">{{ r.saved === undefined ? 'Scope unknown' : r.saved ? 'Saved in this project' : 'This chat only' }}</span>
            <button v-if="removingRule(r)" class="s-link" @click="undoChange(removingRule(r)!)">Removes after this turn · Undo</button>
            <button v-else class="s-link danger" :aria-label="`Remove ${r.effect} rule for ${ruleLabel(r)}`" @click="removeRule(r)">Remove</button>
          </div>
          <div v-for="(c, i) in addingRules" :key="`add:${i}`" class="s-row">
            <span class="s-tag" :class="c.params.effect === 'deny' ? 'bad' : 'ok'">{{ c.params.effect === "deny" ? "Never" : "Always" }}</span>
            <span class="grow text mono">{{ ruleLabel(c.params as Rule) }}</span>
            <button class="s-link" @click="undoChange(c)">Adds after this turn · Undo</button>
          </div>
        </SGroup>
        <SGroup title="Add a rule" description="Use the exact engine permission ID, not a model tool name or action selector. For Shell commands use bash and enter a command prefix. Supported path rules accept comma-separated globs.">
          <form class="s-row stacked" @submit.prevent="addRule">
            <div class="inline">
              <SSegmented v-model="ruleEffect" :options="EFFECTS" label="Rule effect" />
              <input v-model="ruleTool" class="s-input narrow mono" aria-label="Engine permission ID" placeholder="Permission ID, e.g. bash" />
              <input v-if="commandRule" v-model="rulePrefix" class="s-input grow mono" aria-label="Command starts with" placeholder="Command starts with, e.g. npm test" required />
            </div>
            <div class="inline">
              <input v-model="rulePaths" class="s-input grow mono" aria-label="Paths (optional)" placeholder="Paths (optional): src/**, docs/*.md" />
              <label class="opt"><SSwitch v-model="rulePersist" label="Save with this project" /> Save with project</label>
              <button class="btn btn-primary" :disabled="!canAddRule">Add rule</button>
            </div>
          </form>
        </SGroup>
      </template>

      <!-- Schedules -->
      <template v-else-if="which === 'schedules'">
        <SGroup title="Run on a timer or when files change" description="Read-only: it can look things up, but not change anything. For set times, use New routine.">
          <form class="s-row stacked" @submit.prevent="createSchedule">
            <label class="form-field">Prompt <textarea v-model="schedulePrompt" class="s-input prompt" rows="3" required placeholder="Summarize recent changes" /></label>
            <div class="inline">
              <select v-model="trigger" class="s-select" aria-label="Trigger"><option value="every">Repeat every</option><option value="watch">When files change</option></select>
              <input v-if="trigger === 'every'" v-model="interval" class="s-input grow" aria-label="Interval" required placeholder="30s, 5m, 2h or 1d" />
              <input v-else v-model="pattern" class="s-input grow" aria-label="File pattern" required placeholder="src/**/*.ts" />
              <button class="btn btn-primary" :disabled="saving || !schedulePrompt.trim() || !(trigger === 'every' ? interval : pattern).trim()">Save schedule</button>
            </div>
          </form>
        </SGroup>
        <SGroup title="Running in the background" description="All schedules appear under Routines. Keep the project open in Dial unless a separate scheduler or background service is running.">
          <div v-if="runnerExit || runner?.phase === 'restarting' || runner?.phase === 'failed'" class="s-row">
            <div class="s-row-text">
              <div class="s-label"><span class="dot warn" /><b>{{ headline.title }}</b></div>
              <p class="s-desc">{{ headline.detail }}</p>
              <p v-if="runnerExit" class="s-desc">{{ runnerExit }}</p>
            </div>
          </div>
          <SRow v-if="service" label="Keep running after Dial quits" :description="[service.detail, service.installed && service.log && `Log: ${service.log}`].filter(Boolean).join(' ')">
            <SSwitch :model-value="service.installed" label="Keep running after Dial quits" :disabled="runnerBusy || !!servicePhase || !service.supported || (!service.installed && !schedules.length)" @update:model-value="setService" />
          </SRow>
          <div v-if="servicePhase" class="s-row" role="status"><span class="spinner" aria-hidden="true" /> {{ servicePhase }}</div>
          <div v-if="serviceError" class="s-row s-error" role="alert">{{ serviceError }}</div>
          <div class="s-row stacked">
            <div class="inline">
              <button class="s-link" :disabled="!runner?.log.length" @click="showLog = !showLog">{{ showLog ? "Hide log" : "Show log" }}</button>
              <button class="s-link" :disabled="!canStartRunner" title="A scheduler in a Terminal tab; it ends when the tab closes" @click="startRunner">Open in Terminal instead</button>
              <button class="s-link" :disabled="!canStartRunner" title="Run the schedules that are due right now, once, then stop" @click="runDueNow">Run due now</button>
            </div>
            <pre v-if="showLog" class="log">{{ runner?.log.join("\n") || "No output yet." }}</pre>
          </div>
        </SGroup>
      </template>
    </template>
  </SPage>
</template>

<style scoped>
.install-status { position: sticky; top: 0; z-index: 1; overflow-wrap: anywhere; margin-bottom: var(--space-md); }
.install-status progress { width: 6em; accent-color: var(--accent); }
/* Layout inside the shared s-* cards and rows (settings.css); controls come from there too. */
.memory-switcher { margin-bottom: var(--space-lg); }
.cap :deep(.s-group-head h3) { text-transform: capitalize; }
.small { font-size: var(--text-sm); }
.bad { color: var(--danger); }
.grow { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.text { font-size: var(--text-ui); color: var(--text); user-select: text; -webkit-user-select: text; }
.mono { font-family: var(--font-mono); }
.dim { opacity: 0.55; }
.inline { display: flex; align-items: center; gap: var(--space-sm); }
.connector-actions { flex-wrap: wrap; min-width: 0; justify-content: flex-end; }
.connector-row, .connector-row .s-label { flex-wrap: wrap; overflow-wrap: anywhere; }
.connector-row .s-row-text { flex-basis: 180px; }
.connector-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(270px, 100%), 1fr)); gap: var(--space-sm-md); }
.connector-card { min-width: 0; overflow-wrap: anywhere; gap: var(--space-sm); padding: var(--space-md); }
.connector-card .s-label, .connector-footer { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); flex-wrap: wrap; }
.connector-tags { display: flex; flex-wrap: wrap; gap: var(--space-xs); }
.connector-tags .s-tag { white-space: normal; }
.connector-footer { margin-top: auto; }
.connector-footer details { min-width: 0; }
.connector-footer details[open] { flex-basis: 100%; }
.connector-footer summary { cursor: pointer; color: var(--text-muted); }
.connector-footer button { margin-left: auto; }
.narrow { flex: 0 1 180px; }
.filter { width: 200px; }
.opt { display: inline-flex; flex: none; align-items: center; gap: 7px; font-size: var(--text-sm); color: var(--text-muted); white-space: nowrap; cursor: pointer; }
.form-field { display: flex; flex-direction: column; gap: var(--space-xs); font-size: var(--text-sm); color: var(--text-muted); }
.prompt { height: auto; padding-block: 7px; resize: vertical; }
.meter { height: 6px; margin-top: var(--space-xs-sm); border-radius: 999px; background: var(--hover); overflow: hidden; }
.meter i { display: block; height: 100%; background: var(--accent); border-radius: inherit; }
.meter i.hot { background: var(--warning); }
.cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(120px, 1fr)); gap: var(--space-sm); margin-bottom: var(--space-md-lg); }
.card { display: flex; flex-direction: column; gap: var(--space-xxs); padding: var(--space-sm-md) var(--space-md); border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--surface); font-size: var(--text-sm); }
.card b { font-size: var(--text-lg); font-weight: 600; }
.chart { display: flex; align-items: flex-end; gap: var(--space-xxs); height: 64px; margin-bottom: var(--space-md-lg); }
.chart .bar { flex: 1; min-height: 2px; background: color-mix(in srgb, var(--accent) 70%, transparent); border-radius: 2px 2px 0 0; }
.usage-table { min-width: 0; overflow-x: auto; }
.table { width: 100%; border-collapse: collapse; margin-bottom: var(--space-md-lg); font-size: var(--text-sm); }
.table th { text-align: left; font-weight: 500; color: var(--text-faint); padding: var(--space-xs) var(--space-sm) var(--space-xs-sm) 0; border-bottom: 1px solid var(--border); }
.table td { padding: 5px 8px 5px 0; border-bottom: 1px solid var(--border); }
.dot { flex: none; display: inline-block; width: 7px; height: 7px; border-radius: 50%; background: var(--text-faint); }
.dot.on { background: var(--success); }
.dot.warn { background: var(--warning); }
.log { max-height: 220px; overflow: auto; margin: 0; padding: var(--space-sm) var(--space-sm-md); border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg); font-family: var(--font-mono); font-size: var(--text-xs); white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
