<script setup lang="ts">
// Settings › Home: what is set up, and one button for each part that is not.
import { computed, onBeforeUnmount, ref, watch, type Ref } from "vue";
import { providerApi, settingsPage, type SearchKey } from "../bridge";
import type { ConnectorRow } from "../connectors";
import { readable } from "../engineTools";
import { pageLive, setupCall } from "./projectPage";
import { connectorsRow, modelRow, skillsRow, webSearchRow, type Check, type HomeRow } from "../setupHome";
import { friendlyModelName } from "../modelName";
import { needsModelSetup } from "../setupState";
import { listedSkills } from "../skills";
import type { Snapshot } from "../types";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";

const props = defineProps<{ snap: Snapshot }>();
const emit = defineEmits<{ go: [page: HomeRow["page"]] }>();

const connected = ref<Check<string[]>>(null);
const chosen = ref("");
const searchKeys = ref<Check<SearchKey[] | null>>(null);
const connectors = ref<Check<ConnectorRow[]>>(null);
const skills = ref<Check<{ on: boolean }[]>>(null);

const root = computed(() => props.snap.workspace?.root ?? null);
const state = computed(() => props.snap.connection.state);
let run = 0;
onBeforeUnmount(() => { run++; });

/** Sign-ins and saved keys need no project. The setup connection is only open for this read. */
async function readAccounts(workspace: string | null) {
  const id = await providerApi.open(workspace, () => {});
  try { return await providerApi.list(id); }
  finally { void providerApi.close(id).catch(() => {}); }
}
watch([root, state, () => props.snap.engineId, () => props.snap.historyLoading], () => {
  const mine = ++run, workspace = root.value;
  const settle = <T,>(target: Ref<Check<T>>, value: Check<T>) => { if (mine === run) target.value = value; };
  connected.value = searchKeys.value = connectors.value = skills.value = null;
  chosen.value = "";
  // Without a project no engine starts, and the app still reports "starting".
  if (workspace !== null && (state.value === "starting" || props.snap.historyLoading)) return;
  if (state.value === "preview") {
    const error = "Unavailable in the design preview.";
    connected.value = searchKeys.value = connectors.value = skills.value = { error };
    return;
  }
  readAccounts(workspace).then(reply => {
    settle(connected, { value: [
      ...reply.providers.filter(p => p.signed_in),
      ...(reply.key_providers ?? []).filter(p => p.key_saved),
      // A custom endpoint may need no key, so listing it is enough.
      ...(reply.endpoint_keys ?? []),
    ].map(p => p.name) });
    settle(searchKeys, { value: reply.search_keys ?? null });
  }).catch(e => {
    settle(connected, { error: readable(e) });
    settle(searchKeys, { error: readable(e) });
  });
  if (!pageLive(props.snap)) {
    connectors.value = skills.value = { error: "The Dial engine isn’t running." };
    return;
  }
  if (workspace === null) setupCall<{ value?: unknown } | null>(null, "get_settings", { key: "model" }).then(reply => {
    if (mine === run) chosen.value = typeof reply?.value === "string" && reply.value ? friendlyModelName(reply.value) : "";
  }).catch(() => {}); // The row then only says what is connected.
  // An empty reply is not an empty list: say it could not be read.
  setupCall<{ mcp?: ConnectorRow[] } | null>(workspace, "list_extensions").then(reply => {
    if (!reply?.mcp) throw new Error("The engine did not list connectors.");
    settle(connectors, { value: reply.mcp });
  }).catch(e => settle(connectors, { error: readable(e) }));
  setupCall<{ text?: string } | null>(workspace, "list_skills").then(reply => {
    if (typeof reply?.text !== "string") throw new Error("The engine did not list skills.");
    settle(skills, { value: listedSkills(reply.text) });
  }).catch(e => settle(skills, { error: readable(e) }));
}, { immediate: true });

const setting = (key: string) => root.value ? settingsPage.value?.settings.find(s => s.key === key)?.value : undefined;
const rows = computed<HomeRow[]>(() => {
  const { model, models, connection } = props.snap, project = !!root.value;
  const live = connection.state === "live";
  const name = project ? model?.label || (live ? connection.model : "") || "" : "";
  return [
    modelRow(name, needsModelSetup(live, model, models), connected.value, project, chosen.value),
    connectorsRow(connectors.value),
    skillsRow(skills.value),
    webSearchRow(searchKeys.value, setting("web.search_provider"), (setting("web") as { search_url?: unknown } | undefined)?.search_url),
  ];
});
</script>

<template>
  <SGroup title="Your setup">
    <SRow v-for="row in rows" :key="row.page" :label="row.label" :description="row.detail" :status="row.status">
      <button v-if="row.action" class="btn" :class="row.primary ? 'btn-primary' : 'btn-secondary'" :aria-label="`${row.action}: ${row.label}`" @click="emit('go', row.page)">{{ row.action }}</button>
    </SRow>
  </SGroup>
</template>
