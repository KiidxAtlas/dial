<script setup lang="ts">
import { computed, ref } from 'vue';
import { copyText } from '../../sessionActions';
import { sendInType, typeApi, type Full, type OriginalSummary, type PendingSave } from '../../savedTypes';
import { compareSource, parseTemplate, refreshRequest, shareTemplate, starters } from '../../typeWorkspace';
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
      if (!await sendInType(id.value, refreshRequest(url.value))) throw Error('Refresh not sent. Check the Type chat and try again.');
    } else throw Error('This Type changed. Close and reopen this dialog.');
    dialog.value?.close();
  });
}
</script>

<template>
  <div class="tools" role="group" aria-label="Type tools">
    <button v-if="blank" class="btn btn-secondary" :disabled="busy || pending" @click="open('Templates')">Templates</button>
    <button v-if="full.hasApp" class="btn btn-ghost" :disabled="busy || pending || !canSend" @click="open('Refresh')">Refresh…</button>
    <button class="btn btn-ghost" :disabled="pending" @click="open('Sources')">Sources</button>
    <TypeHistory :id="id" />
    <button v-if="full.def.layout" class="btn btn-ghost" :disabled="pending" @click="open('Share template')">Share template</button>
  </div>
  <Teleport to="body">
    <dialog ref="dialog" aria-labelledby="type-tools-title" @keydown.stop>
      <header>
        <h2 id="type-tools-title">{{ panel }}</h2>
        <button class="btn btn-secondary" @click="dialog?.close()">Close</button>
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
          <select v-model="template" aria-label="Template">
            <option v-for="name in Object.keys(starters)" :key="name">{{ name }}</option>
            <option>Paste JSON</option>
          </select>
          <textarea v-if="template === 'Paste JSON'" v-model="pasted" required rows="7" placeholder="Paste a shared template" aria-label="Shared template JSON"></textarea>
          <p v-if="templatePreview.error" role="alert">{{ templatePreview.error }}</p>
          <p v-if="templatePreview.layout" role="status">{{ templatePreview.layout.layout }} · {{ templatePreview.layout.fields.map(f => f.label).join(' · ') }}</p>
          <button class="btn btn-primary" :disabled="pending || busy || !blank || !templatePreview.layout">Use template</button>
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
.tools, header { display: flex; align-items: center; gap: var(--space-xs); }
.tools { margin: 0 var(--space-md) var(--space-xs); overflow-x: auto; flex: none; white-space: nowrap; }
.tools :deep(button) { flex: none; font-size: var(--text-sm); }
header { justify-content: space-between; margin-bottom: var(--space-md); }
h2 { font-size: var(--text-lg); margin: 0; }
dialog { width: min(480px, 92vw); max-height: 82vh; margin: auto; padding: var(--space-lg); border: 1px solid var(--border); border-radius: var(--radius-lg); background: var(--surface); color: var(--text); font-size: var(--text-base); overflow-wrap: anywhere; }
dialog::backdrop { background: var(--scrim); }
p, details { margin: var(--space-md) 0; color: var(--text-muted); line-height: 1.55; }
summary { cursor: pointer; }
select { display: block; width: 100%; margin: var(--space-sm) 0 var(--space-md); }
input, textarea, pre { display: block; width: 100%; background: var(--surface); border: 1px solid var(--border-strong); padding: 10px; color: inherit; font: inherit; border-radius: var(--radius-md); margin: var(--space-sm) 0 var(--space-md); }
pre, textarea { max-height: 36vh; white-space: pre-wrap; overflow: auto; user-select: text; font: var(--text-sm)/1.55 var(--font-mono); }
</style>
