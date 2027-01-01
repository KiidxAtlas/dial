import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { OpenSnapshot, PendingChange, Snapshot } from "../types";
import { showToast } from "../bridge";
import { cancelSessionChange, engineCall, readable, type SessionScope } from "../engineTools";
import { toolsCall } from "../setupTools";
import { needsEngineInstall } from "../updates";

export const TITLES = {
  usage: ["Usage & stats", "Plan limits for signed-in providers, this chat's tokens, and your recorded usage."],
  memory: ["Memory", "Manage remembered facts and inspect what Dial has learned about this codebase."],
  skills: ["Skills", "Ready-made instructions for bigger tasks. Add some, or choose which ones Dial can use."],
  extensions: ["Connectors", "Let Dial use other apps, such as GitHub, Slack or your calendar."],
  checks: ["Checks", "Commands Dial runs after it edits files, so mistakes surface right away."],
  folders: ["Extra folders", "Folders outside this project that Dial may read and write."],
  schedules: ["Schedules", "Prompts that run on a timer or when files change, for this project."],
  permissions: ["Permissions", "Rules for what Dial may do without asking and what it must never do. The first matching rule wins."],
} satisfies Record<string, [string, string]>;
export type ProjectTab = keyof typeof TITLES;
export function isProjectTab(id: string): id is ProjectTab {
  return Object.hasOwn(TITLES, id);
}

export interface ProjectPageProps { snap: OpenSnapshot; embedded?: boolean }
/** Connectors and Skills also work with no project open; changes are then for every project. */
export interface SetupPageProps { snap: Snapshot; embedded?: boolean }

/** With no project its engine is not running, so a separate setup process answers instead. */
export function pageLive(snap: Snapshot) {
  const { state } = snap.connection;
  if (snap.workspace) return state === "live";
  return state !== "preview" && !(snap.connection.state === "failed" && needsEngineInstall(snap.connection.problem));
}
export function setupCall<T = Record<string, unknown>>(root: string | null, method: string, params: Record<string, unknown> = {}, scope?: SessionScope): Promise<T> {
  return root === null ? toolsCall<T>(method, params) : engineCall<T>(method, params, root, scope);
}

type PageFetch = (latest: () => boolean) => Promise<void>;

export function useProjectPage(props: SetupPageProps, fetchData: string | PageFetch) {
  const live = computed(() => pageLive(props.snap));
  const pageRoot = () => props.snap.workspace?.root ?? null;
  const loading = ref(false);
  const error = ref("");
  const data = ref<any>(null);
  /** Whether a load has finished, so a page without data can tell waiting from an empty reply. */
  const settled = ref(false);
  let mounted = true;
  onBeforeUnmount(() => { mounted = false; });
  const current = (root?: string | null) => mounted && (root === undefined || root === pageRoot());
  // A later refresh owns the result, including its error and loading state.
  let revision = 0;
  function checkpoint() {
    const request = revision;
    return () => current() && live.value && revision === request;
  }
  const load = () => run(fetchData);
  async function run(fetch: string | PageFetch) {
    if (!mounted || !live.value) return;
    ++revision;
    const latest = checkpoint();
    loading.value = true;
    error.value = "";
    try {
      if (typeof fetch === "string") {
        const result = await engineCall(fetch);
        if (latest()) data.value = result;
      } else await fetch(latest);
    } catch (e) {
      if (latest()) error.value = readable(e);
    } finally {
      if (latest()) {
        loading.value = false;
        settled.value = true;
      }
    }
  }
  onMounted(load);
  watch([pageRoot, () => props.snap.sessionId, () => props.snap.engineId, live], () => {
    loading.value = false;
    data.value = null;
    settled.value = false;
    if (live.value) void load();
  });
  const page = computed(() => ({
    snap: props.snap, embedded: props.embedded, onRefresh: load,
    loading: loading.value, error: error.value, settled: settled.value, ready: !!data.value,
  }));
  return { data, live, loading, load, run, page, current, checkpoint };
}

export function usePendingChanges(props: SetupPageProps) {
  const waitingChanges = computed(() => props.snap.pendingChanges?.changes ?? []);
  const undoChange = (change: PendingChange) => { if (props.snap.workspace) void cancelSessionChange(props.snap as OpenSnapshot, change); };
  return { waitingChanges, undoChange };
}

/** A change was saved, but the running session did not pick it up. */
export function reloadFailed(e: unknown) {
  showToast(`Saved, but could not reload the running chat: ${readable(e)}. Restart the engine to use it.`);
}

// Settings pages unmount during navigation. Retain only active work, never form credentials.
function newOperation() {
  return { busy: ref(""), phase: ref(""), error: ref(""), revision: 0, mounted: false };
}
const pending = new Map<string, ReturnType<typeof newOperation>>();

export function useProjectOperation(tab: "skills" | "extensions" | "schedules", root: string | null, refresh: () => void) {
  const operationKey = `${tab}:${root ?? ""}`;
  const operation = pending.get(operationKey) ?? newOperation();
  const active = () => !!operation.busy.value || !!operation.phase.value;
  operation.mounted = true;
  pending.set(operationKey, operation);
  function releaseOperation() {
    if (!operation.mounted && !active() && pending.get(operationKey) === operation) {
      pending.delete(operationKey);
    }
  }
  if (active()) watch(active, () => refresh(), { once: true });
  onBeforeUnmount(() => {
    operation.mounted = false;
    releaseOperation();
  });
  return { operation, releaseOperation };
}
