<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { openExternal, providerApi, settingsPage, type ProviderEvent, type SearchKey } from "../bridge";
import { ask } from "../confirmation";
import { canRemoveKey, removeSavedKey } from "../providerKeys";
import type { Snapshot } from "../types";
import { needsEngineInstall } from "../updates";
import { searchRoute } from "../webSearch";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";

const props = defineProps<{ snap: Snapshot }>();
const unavailable = computed(() => {
  const c = props.snap.connection;
  if (c.state === "preview") return "Search keys are unavailable in the design preview.";
  if (c.state === "failed" && needsEngineInstall(c.problem)) return "Install or choose a working Dial engine in Settings → Updates first.";
  return "";
});

/** `null` when the engine is too old to store search keys. */
const services = ref<SearchKey[] | null>(null), order = ref<string[]>([]);
const loaded = ref(false), loading = ref(false), error = ref(""), notice = ref("");
const ready = computed(() => services.value?.filter(s => s.key_saved || s.in_environment) ?? []);
const addable = computed(() => services.value?.filter(s => !s.key_saved && !s.in_environment) ?? []);
const choice = ref("");
const chosen = computed(() => addable.value.find(s => s.provider === choice.value) ?? addable.value[0]);
/** The project's effective choice; without a project only Automatic can be described. */
const setting = (key: string) => props.snap.workspace ? settingsPage.value?.settings.find(s => s.key === key)?.value : undefined;
const route = computed(() => searchRoute(setting("web.search_provider"), order.value, services.value ?? [],
  (setting("web") as { search_url?: unknown } | undefined)?.search_url));

const busy = ref(""), removing = ref(false), cancelling = ref(false), answer = ref("");
const busyName = computed(() => services.value?.find(s => s.provider === busy.value)?.name ?? "");
const prompt = ref<Extract<ProviderEvent, { event: "auth_prompt" }> | null>(null);
const input = ref<HTMLInputElement | null>(null);
let session: number | null = null, generation = 0;

function close() {
  generation++;
  if (session !== null) void providerApi.close(session).catch(() => {});
  session = null;
  answer.value = "";
}
onBeforeUnmount(close);
function event(e: ProviderEvent) {
  if (e.event === "failed") { error.value = e.message; loaded.value = false; return; }
  if (e.event !== "auth_prompt" || e.provider !== busy.value) return;
  prompt.value = e;
  answer.value = "";
  void nextTick(() => input.value?.focus());
}
async function list(id: number) {
  const reply = await providerApi.list(id);
  if (id !== session) return;
  services.value = reply.search_keys ?? null;
  order.value = reply.search_order ?? [];
  loaded.value = true;
}
async function load() {
  close();
  const run = generation;
  loaded.value = false;
  loading.value = true;
  error.value = "";
  try {
    const id = await providerApi.open(props.snap.workspace?.root ?? null, e => { if (run === generation) event(e); });
    if (run !== generation) { await providerApi.close(id); return; }
    session = id;
    await list(id);
  } catch (e) { if (run === generation && !error.value) error.value = String(e); }
  finally { if (run === generation) loading.value = false; }
}
onMounted(() => { if (!unavailable.value) void load(); });

async function save(service: SearchKey) {
  const id = session;
  if (id === null || busy.value) return;
  busy.value = service.provider;
  error.value = notice.value = "";
  try {
    await providerApi.login(id, service.provider);
    if (id !== session) return;
    await list(id);
    notice.value = `${service.name} key saved. Dial checks it the first time it searches.`;
  } catch (e) {
    if (id !== session) return;
    if (cancelling.value) notice.value = "No key was changed.";
    else error.value = String(e);
  } finally {
    if (id === session) {
      busy.value = answer.value = "";
      prompt.value = null;
      cancelling.value = false;
    }
  }
}
async function submit() {
  const id = session, p = prompt.value, code = answer.value.trim();
  if (id === null || !p || !code) return;
  answer.value = "";
  prompt.value = null;
  try { await providerApi.answer(id, p.prompt_id, code); }
  catch (e) { if (id === session && busy.value === p.provider && !prompt.value) { error.value = String(e); prompt.value = p; } }
}
async function cancel() {
  if (session === null || cancelling.value) return;
  cancelling.value = true;
  try { await providerApi.cancel(session, busy.value); }
  catch (e) { if (busy.value) error.value = String(e); cancelling.value = false; }
}
async function remove(service: SearchKey) {
  const id = session;
  if (id === null || busy.value) return;
  busy.value = service.provider;
  removing.value = true;
  error.value = notice.value = "";
  try {
    const removed = await removeSavedKey(service,
      () => ask(`Remove the saved ${service.name} key from Dial on this computer for every project? This does not cancel the key with ${service.name}.`,
        { title: "Remove search key?", kind: "warning", okLabel: "Remove key", cancelLabel: "Cancel" }),
      provider => providerApi.removeKey(id, provider),
      async () => { await list(id); return services.value ?? []; }, () => id === session);
    if (removed && id === session) notice.value = `${service.name} key removed from this computer.`;
  } catch (e) { if (id === session) error.value = String(e); }
  finally { if (id === session) { busy.value = ""; removing.value = false; } }
}
</script>

<template>
  <p v-if="unavailable" class="s-note">{{ unavailable }}</p>
  <template v-else>
    <SGroup title="Search services" description="Web search works without a key. Automatic prefers configured services before free engines.">
      <SRow v-if="!loaded" :label="loading ? 'Loading search services…' : 'Could not load search services'">
        <button v-if="!loading" class="btn btn-secondary" @click="load">Try again</button>
      </SRow>
      <SRow v-else-if="!services" label="Update Dial to add search keys here" description="This engine reads search keys only from environment variables. Update it in Settings → Updates." />
      <template v-else>
        <SRow label="Dial searches with" :description="route" />
        <SRow v-if="chosen?.service === 'exa' || ready.some(s => s.service === 'exa')" label="Research with Exa · Dial sponsor"
          description="Searches may charge your Exa account. Try “Use Exa to compare HTTP retry strategies and cite the relevant passages.”" />
        <SRow v-for="s in ready" :key="s.provider" :label="s.name"
          :description="s.in_environment ? `Uses ${s.variable} from your environment${s.key_saved ? ', not the saved key' : ''}.` : undefined"
          :status="{ text: s.in_environment ? 'From environment' : 'Key saved', kind: 'ok' }">
          <button v-if="!s.in_environment" class="btn btn-secondary" :disabled="!!busy" :aria-label="`Replace ${s.name} key`" @click="save(s)">Replace key</button>
          <button v-if="canRemoveKey(s)" class="btn btn-danger" :disabled="!!busy" :aria-label="`Remove ${s.name} key`" @click="remove(s)">Remove key</button>
        </SRow>
        <SRow v-if="chosen" stacked label="Add a search service" description="Keys are saved on this computer for every project.">
          <select class="s-select" aria-label="Search service" :value="chosen.provider" :disabled="!!busy" @change="choice = ($event.target as HTMLSelectElement).value">
            <option v-for="s in addable" :key="s.provider" :value="s.provider">{{ s.name }}</option>
          </select>
          <button class="btn btn-secondary" @click="openExternal(chosen.key_url)">Get a key</button>
          <button class="btn btn-primary" :disabled="!!busy" @click="save(chosen)">Add key</button>
        </SRow>
        <SRow v-if="busy && !removing" :label="`${busyName} API key`" stacked>
          <form @submit.prevent="submit">
            <input ref="input" v-model="answer" class="s-input" type="password" :aria-label="`${busyName} API key`" placeholder="Paste the key" autocomplete="off" spellcheck="false" :disabled="!prompt" />
            <button class="btn btn-primary" :disabled="!prompt || cancelling || !answer.trim()">Save key</button>
            <button type="button" class="btn btn-secondary" :disabled="cancelling" @click="cancel">Cancel</button>
          </form>
        </SRow>
      </template>
    </SGroup>
    <p v-if="error" role="alert" class="s-note bad">{{ error }}</p>
    <p v-if="notice" role="status" class="s-note">{{ notice }}</p>
  </template>
</template>

<style scoped>
form { display: flex; align-items: center; flex-wrap: wrap; gap: var(--space-sm); width: 100%; }
.s-select { min-width: 8em; }
form .s-input { flex: 1 1 200px; }
</style>
