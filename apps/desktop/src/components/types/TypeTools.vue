<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue';
import { copyText } from '../../sessionActions';
import { sendInType, typeApi, type Full, type OriginalSummary, type PendingSave } from '../../savedTypes';
import { snapshot } from '../../bridge';
import { followModes, proposeWebRoutine, type FollowMode } from '../../routines';
import { appendWebRows } from '../../webCollection';
import { changedManifest, compareSource, decisions, parseTemplate, refreshRequest, reviewHints, shareTemplate, starters,
  webBaseline, webChanges, webFollowUp, webReceipt, webRequest, webReview } from '../../typeWorkspace';
import Icon from '../Icon.vue';
import TypeHistory from './TypeHistory.vue';

const props = defineProps<{ full: Full; root: string; busy: boolean; canSend: boolean }>();
const id = computed(() => props.full.def.id);
const blank = computed(() => !props.full.hasApp && !props.full.items.length && !props.full.def.fields.length);
const dialog = ref<HTMLDialogElement>();
const panel = ref<'Sources' | 'Refresh' | 'Templates' | 'Share template'>('Sources');
const pending = ref(false);
const error = ref('');
const template = ref('Growth plan');
const pasted = ref('');
const templatePreview = computed(() => {
  if (template.value !== 'Paste JSON') return { layout: starters[template.value] };
  if (!pasted.value.trim()) return {};
  try { return { layout: parseTemplate(pasted.value) }; }
  catch (failure) { return { error: String(failure) }; }
});
const url = ref('');
const sources = ref<OriginalSummary[]>([]);
const selected = ref('');
const answer = ref<PendingSave>();
const comparison = computed(() => answer.value && compareSource(answer.value.text, props.full.items));
const summary = computed(() => sources.value.find(item => item.id === selected.value));
const shared = computed(() => props.full.def.layout ? shareTemplate(props.full.def) : '');

const selectedQuery = ref('');
const baseline = computed(() => webBaseline(props.full, props.root, selectedQuery.value));
const session = computed(() => props.full.def.sessions[props.root]);
const query = computed(() => baseline.value?.query ?? '');
const receipt = computed(() => {
  const snap = snapshot.value;
  if (!baseline.value || !session.value || session.value !== snap?.sessionId || snap.workspace?.root !== props.root || snap.turnRunning) return;
  return webReceipt(snap.entries, query.value);
});
const changes = computed(() => baseline.value && receipt.value ? webChanges(baseline.value.originals, receipt.value.results) : []);
const lifetime = new AbortController();
onUnmounted(() => lifetime.abort());
const mode = ref<FollowMode>(followModes[0]);
const selectedItem = ref('');
const targetVersion = ref('');
const question = ref('');
const today = ref(Date.now());
const manifest = computed(() => {
  const snap = snapshot.value;
  if (snap?.workspace?.root === props.root) return snap.changes.find(change => changedManifest(change.path))?.path;
});
const reviewed = computed(() => baseline.value?.sources.map(({ item, row }) => ({
  item, row, review: webReview(item), hints: reviewHints(item, targetVersion.value, today.value, row.locked),
})) ?? []);
const active = computed(() => reviewed.value.find(source => source.item.id === selectedItem.value) ?? reviewed.value[0]);
const draft = ref<ReturnType<typeof webReview>>();
const dirtyReview = computed(() => draft.value && JSON.stringify(draft.value) !== JSON.stringify(active.value?.review));
watch(() => active.value?.item, item => {
  selectedItem.value = item?.id ?? '';
  draft.value = item ? webReview(item) : undefined;
  question.value = '';
}, { immediate: true });

function saveReview() {
  void attempt(async () => {
    const source = active.value, edit = draft.value;
    if (!source || !edit || !dirtyReview.value || !baseline.value?.editable || props.busy) return;
    const fields = Object.fromEntries(Object.entries(edit).filter(([key, value]) => value !== source.review[key as keyof typeof edit])
      .map(([key, value]) => [key, value.trim() || null]));
    const latest = await typeApi.get(id.value);
    if (lifetime.signal.aborted || snapshot.value?.workspace?.root !== props.root || source.item !== active.value?.item ||
        latest.dataVersion !== props.full.dataVersion || latest.appVersion !== props.full.appVersion) {
      throw Error('The collection changed. Review this source again.');
    }
    await typeApi.updateItem(id.value, source.item.id, { fields }, false);
    dialog.value?.close();
  });
}

function askSource() {
  void attempt(async () => {
    if (!props.canSend || props.busy || !question.value.trim() || !active.value) return;
    const sent = await sendInType(id.value, webFollowUp(question.value, active.value.row), [], { session: session.value, signal: lifetime.signal });
    if (!sent) throw Error('Question not sent. Check the Type chat and try again.');
    dialog.value?.close();
  });
}

function follow() {
  const rows = reviewed.value.filter(s => s.review.decision !== 'Reject').map(s => s.row);
  if (!baseline.value || !proposeWebRoutine([query.value], props.root, rows, id.value, mode.value)) {
    error.value = 'Close Settings before drafting another routine.';
    return;
  }
  dialog.value?.close();
}

function keepChanges() {
  void attempt(async () => {
    const snap = snapshot.value, version = receipt.value, base = baseline.value;
    const rows = changes.value.map(change => change.row);
    if (!snap?.workspace || !base || !version || !rows.length || props.busy) return;
    const latest = await typeApi.get(id.value);
    if (lifetime.signal.aborted || latest.dataVersion !== props.full.dataVersion || version.key !== receipt.value?.key || JSON.stringify(version.results) !== JSON.stringify(receipt.value.results) ||
        latest.def.sessions[props.root] !== snap.sessionId || latest.appVersion !== props.full.appVersion) {
      throw Error('The search or collection changed. Review changes again.');
    }
    await appendWebRows(id.value, { ...snap, workspace: snap.workspace }, query.value, rows, base.claims);
    dialog.value?.close();
  });
}

async function attempt(action: () => Promise<void>) {
  if (pending.value) return;
  pending.value = true;
  error.value = '';
  try { await action(); }
  catch (failure) { error.value = String(failure); }
  finally { pending.value = false; }
}
async function readSource() {
  answer.value = undefined;
  if (selected.value) answer.value = await typeApi.original(id.value, props.root, selected.value);
}
function open(mode: typeof panel.value) {
  today.value = Date.now();
  panel.value = mode;
  error.value = '';
  dialog.value?.showModal();
  if (mode === 'Sources') void attempt(async () => {
    sources.value = [];
    answer.value = undefined;
    sources.value = await typeApi.originals(id.value, props.root);
    selected.value = sources.value[0]?.id ?? '';
    await readSource();
  });
}
function apply() {
  void attempt(async () => {
    if (panel.value === 'Templates' && blank.value && !props.busy) {
      const layout = templatePreview.value.layout;
      if (!layout) return;
      await typeApi.update(id.value, { ...layout, requireBlank: true });
    } else if (panel.value === 'Refresh' && props.canSend && !props.busy) {
      const sent = baseline.value
        ? await sendInType(id.value, webRequest(query.value), [], { session: session.value, signal: lifetime.signal })
        : await sendInType(id.value, refreshRequest(url.value));
      if (!sent) throw Error('Refresh not sent. Check the Type chat and try again.');
    } else throw Error('This Type changed. Close and reopen this dialog.');
    dialog.value?.close();
  });
}
</script>

<template>
  <div class="tools" role="group" aria-label="Type tools">
    <button v-if="blank" class="btn btn-secondary" :disabled="busy || pending" @click="open('Templates')">Templates</button>
    <button v-if="full.hasApp" class="btn btn-ghost" :disabled="pending || (!baseline && (busy || !canSend))" @click="open('Refresh')">{{ changes.length ? `Review (${changes.length})` : 'Refresh…' }}</button>
    <button class="btn btn-ghost" :disabled="pending" @click="open('Sources')">Sources</button>
    <TypeHistory :id="id" />
    <button v-if="full.def.layout" class="btn btn-ghost" :disabled="pending" @click="open('Share template')">Share template</button>
  </div>
  <Teleport to="body">
    <dialog ref="dialog" aria-labelledby="type-tools-title" @keydown.stop>
      <header class="dialog-head">
        <h2 id="type-tools-title">{{ panel }}</h2>
        <button class="icon-btn" aria-label="Close" title="Close" @click="dialog?.close()"><Icon name="cross" :size="14" /></button>
      </header>
      <template v-if="panel === 'Sources'">
        <p v-if="!pending && !sources.length && !error">No original answers saved in this project yet. Use Save under a reply to preserve it here before extraction.</p>
        <select v-if="sources.length" v-model="selected" aria-label="Saved answer" :disabled="pending" @change="attempt(readSource)">
          <option v-for="(s, i) in sources" :key="s.id" :value="s.id">{{ i + 1 }} · {{ new Date(s.created * 1000).toLocaleString() }} · {{ s.bytes.toLocaleString() }} bytes</option>
        </select>
        <template v-if="answer && summary && comparison">
          <p>{{ comparison.verbatim ? 'Full text found in a field.' : 'Original preserved separately, not verbatim in a field.' }} Compared {{ comparison.total }} headings and links across current items. This doesn’t check paraphrases or figures.</p>
          <details v-if="comparison.missing.length"><summary>{{ comparison.missing.length }} not found literally</summary><pre>{{ comparison.missing.join('\n') }}</pre></details>
          <details><summary>Source details · {{ summary.imageCount }} image references</summary><pre>{{ [`Chat: ${summary.sessionId ?? 'Unknown'}`, `SHA-256: ${summary.digest}`, ...answer.images].join('\n') }}</pre></details>
          <pre tabindex="0">{{ answer.text }}</pre>
          <button class="btn btn-secondary" @click="copyText(answer.text, 'Original copied')">Copy original</button>
        </template>
      </template>
      <template v-else-if="panel === 'Share template'">
        <p>Review the field names and labels before sharing. No items, sources, chat details, state or code are included. Paste into Templates on a blank Type.</p>
        <textarea readonly aria-label="Template JSON" :value="shared" rows="10"></textarea>
        <button class="btn btn-primary" :disabled="!shared" @click="copyText(shared, 'Template copied')">Copy template</button>
      </template>
      <form v-else @submit.prevent="apply">
        <template v-if="panel === 'Templates'">
          <p>Start {{ full.def.name }} with a built-in layout. No data will be imported.</p>
          <select v-model="template" class="s-select" aria-label="Template">
            <option v-for="name in Object.keys(starters)" :key="name">{{ name }}</option>
            <option>Paste JSON</option>
          </select>
          <textarea v-if="template === 'Paste JSON'" v-model="pasted" required rows="7" placeholder="Paste a shared template" aria-label="Shared template JSON"></textarea>
          <p v-if="templatePreview.error" role="alert">{{ templatePreview.error }}</p>
          <p v-if="templatePreview.layout" role="status">{{ templatePreview.layout.layout }} · {{ templatePreview.layout.fields.map(f => f.label).join(' · ') }}</p>
          <button class="btn btn-primary" :disabled="pending || busy || !blank || !templatePreview.layout">Use template</button>
        </template>
        <template v-else-if="baseline">
          <select v-if="baseline.queries.length > 1" aria-label="Search to refresh" :value="query" :disabled="pending || dirtyReview" @change="selectedQuery = ($event.target as HTMLSelectElement).value">
            <option v-for="term of baseline.queries" :key="term">{{ term }}</option>
          </select>
          <strong v-else>{{ query }}</strong>
          <p v-if="manifest" role="status">{{ manifest }} appears in this chat’s changes. Check that saved guidance still applies.</p>
          <details v-if="active && draft">
            <summary>Saved evidence · {{ reviewed.length }} {{ reviewed.length === 1 ? 'source' : 'sources' }} · {{ reviewed.filter(s => s.hints.length).length }} for review</summary>
            <label>Current version to compare<input v-model="targetVersion" placeholder="Optional, e.g. 2.1.0" @keydown.enter.prevent /></label>
            <select v-if="reviewed.length > 1" class="s-select" v-model="selectedItem" :disabled="pending || dirtyReview" aria-label="Saved evidence">
              <option v-for="s in reviewed" :key="s.item.id" :value="s.item.id">{{ s.review.decision }} · {{ s.row.title || s.row.url }} {{ s.hints.join(' · ') }}</option>
            </select>
            <article>
              <small>Saved {{ new Date(active.item.created * 1000).toLocaleDateString() }} · {{ active.row.provider || 'Search' }}{{ active.row.cached ? ' · cached' : '' }} {{ active.row.intent }}</small>
              <strong>{{ active.row.title }}</strong>{{ active.row.url }}
              <p>{{ active.row.snippet }}</p>
              <div v-if="active.row.locked">Locked at search: {{ active.row.locked }}</div>
              <details v-if="active.row.claims?.length"><summary>Citing claims · unverified</summary><p v-for="(claim, i) in active.row.claims" :key="i">{{ claim }}</p></details>
              <p v-if="active.hints.length" role="status">{{ active.hints.join(' · ') }}</p>
            </article>
            <template v-if="baseline.editable">
              <label>Decision<select class="s-select" v-model="draft.decision"><option v-for="d of decisions" :key="d">{{ d }}</option></select></label>
              <label>Reason or notes<textarea v-model="draft.notes" rows="2"></textarea></label>
              <label>Applies to version<input v-model="draft.applies" @keydown.enter.prevent /></label>
              <label>Last verified by you<input v-model="draft.verified" type="date" :max="new Date(today).toISOString().slice(0, 10)" @keydown.enter.prevent /></label>
              <button type="button" class="btn btn-secondary" :disabled="pending || busy || !dirtyReview || !!draft.verified && Date.parse(draft.verified) > today" @click="saveReview">Save review</button>
              <button v-if="dirtyReview" type="button" class="btn btn-ghost" :disabled="pending" @click="draft = webReview(active.item)">Discard edits</button>
            </template>
            <p v-else>Older layout. Keep a new collection for decision and verification fields.</p>
            <label>Ask this Type’s model about the saved excerpt and link<textarea v-model="question" rows="2"></textarea></label>
            <button type="button" class="btn btn-secondary" :disabled="pending || busy || !canSend || !question.trim()" @click="askSource">Ask about excerpt</button>
          </details>
          <template v-if="receipt">
            <p role="status">{{ receipt.results[0]?.provider || 'Search' }}{{ receipt.results[0]?.cached ? ' · cached' : '' }} · {{ changes.length ? 'Keep changes as new entries. Your originals and notes stay intact.' : 'No new links or changed excerpts.' }}</p>
            <article v-for="{ row, before } in changes" :key="row.url">
              <small>{{ before ? 'Text changed' : 'New link' }} · {{ row.url }}</small>
              <strong>{{ row.title }}</strong>
              <div>{{ row.snippet }}</div>
              <details v-if="before"><summary>Previously saved</summary>{{ before.title }} · {{ before.snippet }}</details>
            </article>
            <button v-if="changes.length" type="button" class="btn btn-primary" :disabled="pending || busy" @click="keepChanges">Keep {{ changes.length }} {{ changes.length === 1 ? 'entry' : 'entries' }}</button>
          </template>
          <p v-else-if="receipt === null" role="status">No matching search results. Check the Type chat before retrying.</p>
          <p>Ask this Type’s model to search once. Review new links and changed excerpts here before keeping them.</p>
          <button class="btn" :class="changes.length ? 'btn-secondary' : 'btn-primary'" :disabled="pending || busy || !canSend">Search again</button>
          <label>Follow focus<select class="s-select" v-model="mode"><option v-for="m of followModes" :key="m">{{ m }}</option></select></label>
          <button type="button" class="btn btn-ghost" :disabled="pending || busy || !canSend || dirtyReview" @click="follow">Follow…</button>
          <p>Review the schedule and prompt before saving. Follow compares up to five saved excerpts, excluding rejected entries. No notes or collection edits.</p>
        </template>
        <template v-else>
          <p>Send a public HTTPS address to this Type’s model to fetch the page once and update matching records in {{ full.def.name }}. Normal web and write approvals apply. Check the Type chat for changes or failures.</p>
          <label>Public page<input v-model="url" required type="url" placeholder="https://example.org/data" /></label>
          <button class="btn btn-primary" :disabled="pending || busy || !canSend">Request one refresh</button>
        </template>
      </form>
      <p v-if="pending" role="status">Working…</p>
      <p v-if="error" role="alert">{{ error }}</p>
    </dialog>
  </Teleport>
</template>

<style scoped>
.tools { display: flex; align-items: center; gap: var(--space-xs); }
.tools { margin: 0 var(--space-md) var(--space-xs); flex-wrap: wrap; flex: none; white-space: nowrap; }
.tools :deep(button) { flex: none; font-size: var(--text-sm); }
header { margin-bottom: var(--space-md); }
dialog { width: min(480px, 92vw); max-height: 82vh; margin: auto; padding: var(--space-lg); border: 1px solid var(--border); border-radius: var(--radius-lg); background: var(--surface); color: var(--text); font-size: var(--text-base); overflow-wrap: anywhere; }
dialog::backdrop { background: var(--scrim); }
p, details { margin: var(--space-md) 0; color: var(--text-muted); line-height: 1.55; }
article { border-top: 1px solid var(--border); padding-block: var(--space-sm-md); line-height: 1.5; }
article small, article strong { display: block; }
article small { color: var(--text-muted); }
article details { margin: var(--space-xs) 0 0; }
summary { cursor: pointer; }
select { display: block; width: 100%; margin: var(--space-sm) 0 var(--space-md); }
input, textarea, pre { display: block; width: 100%; background: var(--surface); border: 1px solid var(--border-strong); padding: 10px; color: inherit; font: inherit; border-radius: var(--radius-md); margin: var(--space-sm) 0 var(--space-md); }
pre, textarea { max-height: 36vh; white-space: pre-wrap; overflow: auto; user-select: text; font: var(--text-sm)/1.55 var(--font-mono); }
</style>
