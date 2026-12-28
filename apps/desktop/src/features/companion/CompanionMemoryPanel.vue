<script setup lang="ts">
import { computed, nextTick, ref } from 'vue';
import type { CompanionBoardAction } from '../../bridge';
import type { CollabMind, CollabNote } from '../../types';
import { boardTime, isoTime, shortTime } from './boardPresentation';

const props = defineProps<{
  mind: CollabMind;
  busy: boolean;
  canResolve: boolean;
  manage: (action: CompanionBoardAction) => Promise<boolean>;
  removeNote: (id: number) => Promise<boolean>;
}>();
const categories = ['preference', 'decision', 'person', 'project'] as const;
const query = ref('');
const filter = ref('');
const editor = ref<number | 'new' | null>(null);
const category = ref<string>('project');
const text = ref('');
const deleting = ref<number | null>(null);
let editorBox: HTMLTextAreaElement | undefined;
function setEditorBox(element: unknown) {
  editorBox = element instanceof HTMLTextAreaElement ? element : undefined;
}
const matches = (...values: (string | null)[]) => values.some(value => value?.toLowerCase().includes(query.value.trim().toLowerCase()));
const kindLabel = (kind: string) => kind.charAt(0).toUpperCase() + kind.slice(1);
// Known kinds first, then any the engine adds; newest edit first within a kind.
const notes = computed(() => {
  const order = [...new Set([...categories, ...props.mind.notes.map(note => note.kind)])];
  return props.mind.notes
    .filter(note => (!filter.value || note.kind === filter.value) && matches(note.text, note.kind))
    .sort((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind) || (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
});
const episodes = computed(() => [...(props.mind.episodes ?? [])].reverse().filter(([, text]) => matches(text)));
const leads = computed(() => props.mind.leads.filter(lead => matches(lead.title, lead.why, lead.source)));
const proposals = computed(() => props.mind.proposals.filter(item => matches(item.title, item.kind, item.detail)));
const searching = computed(() => !!query.value.trim());

function openEditor(note?: CollabNote) {
  deleting.value = null;
  editor.value = note?.id ?? 'new';
  text.value = note?.text ?? '';
  category.value = note?.kind ?? (filter.value || 'project');
  void nextTick(() => editorBox?.focus());
}
async function save() {
  const id = editor.value;
  if (id === null || !text.value.trim()) return;
  if (await props.manage(id === 'new'
    ? { kind: 'addNote', category: category.value, text: text.value }
    : { kind: 'editNote', id, text: text.value })) editor.value = null;
}
async function remove(id: number) {
  if (await props.removeNote(id)) deleting.value = null;
}
</script>

<template>
  <div>
    <div class="companion-panel-head">
      <h2>Project memory</h2>
      <button type="button" class="btn btn-secondary companion-push" :disabled="busy || editor === 'new'" @click="openEditor()">Add note</button>
    </div>
    <p class="companion-hint">Companion saves notes, open leads and recent history for this project across restarts. Forget outdated notes here.</p>
    <div class="companion-toolbar">
      <input v-model="query" type="search" placeholder="Search memory…" aria-label="Search memory" />
      <select v-model="filter" aria-label="Filter note kind">
        <option value="">All kinds</option>
        <option v-for="kind in categories" :key="kind" :value="kind">{{ kindLabel(kind) }}</option>
      </select>
    </div>
    <form v-if="editor === 'new'" class="companion-editor" @submit.prevent="save">
      <textarea :ref="setEditorBox" v-model="text" aria-label="Note text" rows="2" required placeholder="What should Companion remember?" />
      <div class="companion-actions">
        <select v-model="category" aria-label="Note kind"><option v-for="kind in categories" :key="kind" :value="kind">{{ kindLabel(kind) }}</option></select>
        <button class="btn btn-primary" :disabled="busy || !text.trim()">Save note</button>
        <button type="button" class="btn btn-quiet" :disabled="busy" @click="editor = null">Cancel</button>
      </div>
    </form>

    <section v-if="proposals.length || mind.proposals.length" class="companion-section" aria-labelledby="companion-memory-proposals">
      <div class="companion-section-head"><h3 id="companion-memory-proposals">Waiting for you</h3><span class="companion-tally">{{ proposals.length }}</span></div>
      <p v-if="!proposals.length" class="companion-empty">No matching proposals.</p>
      <p v-else-if="!canResolve" class="companion-empty">Wait for the Companion chat to be ready to respond.</p>
      <ul v-if="proposals.length" class="companion-list">
        <li v-for="proposal in proposals" :key="proposal.id" class="companion-row needs-you">
          <div class="companion-row-head">
            <span :id="`companion-proposal-${proposal.id}`" class="companion-title wrap" :title="proposal.title">{{ proposal.title }}</span>
            <span class="companion-meta"><span class="companion-chip" data-tone="attention">{{ kindLabel(proposal.kind) }}</span><time :datetime="isoTime(proposal.createdAt)" :title="boardTime(proposal.createdAt)">{{ shortTime(proposal.createdAt) }}</time></span>
          </div>
          <p class="companion-detail full">{{ proposal.detail }}</p>
          <div class="companion-actions">
            <button type="button" class="btn btn-secondary" :aria-describedby="`companion-proposal-${proposal.id}`" :disabled="busy || !canResolve" @click="manage({ kind: 'resolveProposal', id: proposal.id, accepted: true })">Accept</button>
            <button type="button" class="btn btn-quiet" :aria-describedby="`companion-proposal-${proposal.id}`" :disabled="busy || !canResolve" @click="manage({ kind: 'resolveProposal', id: proposal.id, accepted: false })">Decline</button>
          </div>
        </li>
      </ul>
    </section>

    <section class="companion-section" aria-labelledby="companion-memory-notes">
      <div class="companion-section-head"><h3 id="companion-memory-notes">Notes</h3><span class="companion-tally">{{ notes.length }}</span></div>
      <p v-if="!notes.length" class="companion-empty">{{ searching || filter ? 'No matching notes.' : 'No notes yet. Companion saves preferences and decisions as you talk, or add one yourself.' }}</p>
      <ul v-else class="companion-list">
        <li v-for="note in notes" :key="note.id" class="companion-row">
          <form v-if="editor === note.id" class="companion-editor" @submit.prevent="save">
            <textarea :ref="setEditorBox" v-model="text" aria-label="Edit note text" rows="3" required />
            <div class="companion-actions"><button class="btn btn-primary" :disabled="busy || !text.trim()">Save changes</button><button type="button" class="btn btn-quiet" :disabled="busy" @click="editor = null">Cancel</button></div>
          </form>
          <template v-else>
            <div class="companion-row-head">
              <p :id="`companion-note-${note.id}`" class="companion-title wrap" :title="note.text">{{ note.text }}</p>
              <span class="companion-meta"><span class="companion-chip">{{ kindLabel(note.kind) }}</span><time :datetime="isoTime(note.updatedAt)" :title="`Created ${boardTime(note.createdAt)} · Updated ${boardTime(note.updatedAt)}`">{{ shortTime(note.updatedAt) }}</time></span>
            </div>
            <div v-if="deleting === note.id" class="companion-actions" role="group" aria-label="Confirm forgetting this note">
              <span class="companion-confirm">Forget this note?</span>
              <button type="button" class="btn btn-danger" :disabled="busy" @click="remove(note.id)">Forget note</button>
              <button type="button" class="btn btn-quiet" :disabled="busy" @click="deleting = null">Keep note</button>
            </div>
            <div v-else class="companion-actions">
              <button type="button" class="btn btn-quiet" :aria-describedby="`companion-note-${note.id}`" :disabled="busy" @click="openEditor(note)">Edit</button>
              <button type="button" class="btn btn-quiet" :aria-describedby="`companion-note-${note.id}`" :disabled="busy" @click="deleting = note.id">Forget…</button>
            </div>
          </template>
        </li>
      </ul>
    </section>

    <section class="companion-section" aria-labelledby="companion-memory-leads">
      <div class="companion-section-head"><h3 id="companion-memory-leads">Open leads</h3><span class="companion-tally">{{ leads.length }}</span></div>
      <p v-if="!leads.length" class="companion-empty">{{ searching ? 'No matching leads.' : 'No open leads.' }}</p>
      <ul v-else class="companion-list">
        <li v-for="lead in leads" :key="lead.id" class="companion-row">
          <div class="companion-row-head">
            <span :id="`companion-lead-${lead.id}`" class="companion-title" :title="lead.title">{{ lead.title }}</span>
            <span class="companion-meta"><time :datetime="isoTime(lead.createdAt)" :title="boardTime(lead.createdAt)">{{ shortTime(lead.createdAt) }}</time></span>
          </div>
          <p class="companion-detail" :title="lead.source ? `${lead.why}\nSource: ${lead.source}` : lead.why">{{ lead.why }}<template v-if="lead.source"> · {{ lead.source }}</template></p>
          <div class="companion-actions">
            <button type="button" class="btn btn-secondary" :aria-describedby="`companion-lead-${lead.id}`" :disabled="busy" @click="manage({ kind: 'researchLead', id: lead.id })">Research lead</button>
            <button type="button" class="btn btn-quiet" :aria-describedby="`companion-lead-${lead.id}`" :disabled="busy" @click="manage({ kind: 'dismissLead', id: lead.id })">Dismiss lead</button>
          </div>
        </li>
      </ul>
    </section>

    <section class="companion-section" aria-labelledby="companion-memory-episodes">
      <div class="companion-section-head"><h3 id="companion-memory-episodes">Recent history</h3><span class="companion-tally">{{ episodes.length }}</span></div>
      <p v-if="!episodes.length" class="companion-empty">{{ searching ? 'No matching episodes.' : 'No recent episodes.' }}</p>
      <ul v-else class="companion-list">
        <li v-for="([at, text], index) in episodes" :key="`${at}-${index}`" class="companion-row">
          <div class="companion-row-head">
            <p class="companion-title wrap" :title="text">{{ text }}</p>
            <span class="companion-meta"><time :datetime="isoTime(at)" :title="boardTime(at)">{{ shortTime(at) }}</time></span>
          </div>
        </li>
      </ul>
    </section>
  </div>
</template>
