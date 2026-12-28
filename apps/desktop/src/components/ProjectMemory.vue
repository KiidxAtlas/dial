<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import LoadingRows from "./LoadingRows.vue";
import ErrorNotice from "./ErrorNotice.vue";
import { ask } from "../confirmation";
import { showToast } from "../bridge";
import { engineCall, readable, type SessionScope } from "../engineTools";
import { ui } from "../ui";
import SGroup from "./settings/SGroup.vue";
import SSwitch from "./settings/SSwitch.vue";
import SSegmented from "./settings/SSegmented.vue";
import ProjectUnderstanding from "./ProjectUnderstanding.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { type ProjectPageProps } from "./projectPage";

const props = defineProps<ProjectPageProps>();

const live = computed(() => props.snap.connection.state === "live");
const loading = ref(false);
const error = ref("");
const data = ref<any>(null);
const extra = ref<any>(null);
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

async function load() {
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

watch(() => [props.snap.workspace.root, props.snap.engineId, props.snap.sessionId, live.value] as const, (now) => {
  ++memoryGeneration;
  data.value = extra.value = hits.value = null;
  error.value = newFact.value = editing.value = editText.value = memoryQuery.value = "";
  loading.value = newGlobal.value = false;
  if (now[3]) void load();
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
    await load();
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
</script>

<template>
  <ProjectToolPage :snap="snap" :embedded="embedded" which="memory" :loading="loading" :hide-refresh="memoryView !== 'facts'" @refresh="load">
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
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
<style scoped>
.memory-switcher { margin-bottom: var(--space-lg); }
</style>
