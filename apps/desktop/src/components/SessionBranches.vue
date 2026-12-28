<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue';
import { snapshot } from '../bridge';
import { sameSessionWorker } from '../draftInput';
import { readable } from '../engineTools';
import { forkWorktree } from '../forkWorktree';
import { branchPageSize, compareBranch, filterBranches, navigateBranch, type BranchComparison, type BranchNode, type BranchView } from '../sessionBranches';

const props = defineProps<{ view: BranchView }>();
const emit = defineEmits<{ close: [] }>();
const kinds = { user: 'You', assistant: 'Answer', summary: 'Summary', other: 'Entry' };
const query = ref('');
const page = ref(Math.floor(props.view.start / branchPageSize));
const matches = computed(() => filterBranches(props.view.nodes, query.value));
const offset = computed(() => page.value * branchPageSize);
const visible = computed(() => matches.value.slice(offset.value, offset.value + branchPageSize));
const selected = ref<BranchNode>();
const detail = ref<BranchComparison>();
const busy = ref(false);
const error = ref('');
const list = ref<HTMLElement>();
const back = ref<HTMLButtonElement>();
let opener: HTMLButtonElement | null;
const ancestor = computed(() => props.view.nodes.find(n => n.id === detail.value?.common_ancestor_id));
const sides = computed(() => {
  const d = detail.value;
  if (!d) return [];
  const rows: { title: string; evidence: BranchComparison['active'] }[] = [{ title: 'Selected point', evidence: d }];
  if (!selected.value?.current) rows.push({ title: 'Current path', evidence: d.active });
  return rows;
});
watch(() => sameSessionWorker(snapshot.value, props.view.owner), here => { if (!here) emit('close'); }, { immediate: true });
watch(query, () => { page.value = 0; });
watch([page, query], () => { if (list.value) list.value.scrollTop = 0; });
onMounted(() => list.value?.querySelector('[data-start]')?.scrollIntoView({ block: 'nearest' }));

async function inspect(node: BranchNode, event: MouseEvent) {
  opener = event.currentTarget as HTMLButtonElement;
  selected.value = node;
  detail.value = undefined;
  error.value = '';
  busy.value = true;
  await nextTick();
  back.value?.focus();
  try { detail.value = await compareBranch(props.view.owner, node.id); }
  catch (e) { error.value = readable(e); }
  finally { busy.value = false; }
}

async function returnToList() {
  selected.value = undefined;
  error.value = '';
  await nextTick();
  opener?.focus({ preventScroll: true });
}

function explore() {
  const snap = snapshot.value;
  if (!sameSessionWorker(snap, props.view.owner)) return;
  emit('close');
  void forkWorktree(snap);
}

async function move(id: string, edit = false) {
  if (busy.value) return;
  busy.value = true;
  try {
    await navigateBranch(props.view.owner, id, edit);
    emit('close');
  } catch (e) { error.value = readable(e); }
  finally { busy.value = false; }
}
</script>

<template>
  <p class="hint">Switching paths keeps the old chat. It never restores files or sends a prompt.</p>
  <p v-if="error" role="alert">{{ error }}</p>
  <div v-show="!selected" class="browser">
    <div class="bar">
      <input v-model="query" type="search" class="s-input" aria-label="Search prompts and labels" placeholder="Search prompts and labels…" />
      <small role="status">{{ matches.length ? `${offset + 1}–${offset + visible.length} of ${matches.length}` : 'No matches' }}</small>
      <template v-if="matches.length > branchPageSize">
        <button class="btn btn-secondary" :disabled="!page" @click="page--">Previous</button>
        <button class="btn btn-secondary" :disabled="offset + visible.length >= matches.length" @click="page++">Next</button>
      </template>
    </div>
    <ul ref="list">
      <li v-for="n in visible" :key="n.id" :data-start="n.id === view.nodes[view.start]?.id || undefined" :style="{ paddingInlineStart: `${Math.min(n.depth, 6) * 10}px` }">
        <div class="caption">
          <small>{{ n.depth ? '↳ ' : '' }}{{ kinds[n.kind] }} · {{ n.current ? 'You are here' : n.on_active_branch ? 'Current path' : 'Other path' }}<template v-if="n.children > 1"> · {{ n.children }} branches</template><template v-if="n.ts"> · {{ new Date(n.ts).toLocaleString() }}</template></small>
          <strong v-if="n.label">{{ n.label }} · </strong>{{ n.text || '…' }}
        </div>
        <button class="btn btn-secondary" :disabled="busy" @click="inspect(n, $event)">{{ n.current ? 'Details' : 'Compare' }}</button>
        <button v-if="!n.current || n.kind === 'user'" class="btn btn-secondary" :disabled="busy" @click="move(n.id, n.kind === 'user')">{{ n.kind === 'user' ? 'Edit from here' : 'Continue here' }}</button>
      </li>
    </ul>
    <div class="bar" v-if="snapshot?.connection.state === 'live' && !snapshot.turnRunning && !snapshot.historyLoading">
      <button class="btn btn-secondary" :disabled="busy" @click="explore">Explore current path in a new worktree…</button>
      <small>Starts at Git HEAD, not a checkpoint.</small>
    </div>
  </div>
  <div v-if="selected" class="details">
    <div class="bar">
      <button ref="back" class="btn btn-secondary" :disabled="busy && !!detail" @click="returnToList">‹ All paths</button>
      <button v-if="detail?.answer && !selected.current" class="btn btn-secondary" :disabled="busy" @click="move(detail.answer.entry_id)">Continue after answer</button>
    </div>
    <p v-if="busy" role="status">{{ detail ? 'Switching paths…' : 'Reading branch history…' }}</p>
    <template v-if="detail">
      <p>{{ selected.text }}</p>
      <p v-if="!selected.current" class="hint">{{ ancestor ? `Shared through: ${ancestor.label || ancestor.text}` : 'No shared point in the visible tree.' }}</p>
      <div class="comparison">
        <section v-for="{ title, evidence } in sides" :key="title">
          <strong>{{ title }}</strong>
          <template v-if="evidence">
            <small v-if="evidence.turn != null">Turn {{ evidence.turn }} · {{ evidence.outcome || 'Outcome unknown' }}</small>
            <p>{{ evidence.answer?.text || 'No unambiguous answer at this point.' }}</p>
            <small v-if="evidence.answer?.truncated">Answer excerpt</small>
            <strong>Recorded files vs. workspace</strong>
            <p v-if="!evidence.files?.length">{{ evidence.files && !evidence.truncated ? 'No recorded changes.' : 'No file comparison available.' }}</p>
            <div v-for="file in evidence.files" :key="file.path"><code>{{ file.path }}</code> · {{ file.workspace }}</div>
            <strong>Historical checks · not rerun</strong>
            <p v-if="!evidence.checks?.length">No check evidence available.</p>
            <small v-else-if="evidence.checks_current === false">Already stale when this turn ended.</small>
            <div v-for="(check, i) in evidence.checks" :key="i">{{ check.name }} · {{ check.status }}{{ check.reused ? ' · reused earlier result' : '' }}</div>
            <small v-if="evidence.truncated">Partial history shown.</small>
          </template>
          <p v-else>Comparison unavailable.</p>
        </section>
      </div>
    </template>
  </div>
</template>

<style scoped>
.browser, .details { min-height: 0; display: flex; flex-direction: column; font-size: var(--text-base); }
.details, ul { overflow: auto; overflow-wrap: anywhere; }
.bar, li { display: flex; gap: var(--space-sm); align-items: center; flex-wrap: wrap; }
.bar { padding-block: var(--space-xs); }
input, .caption { min-width: 0; flex: 1 1 180px; }
input { border: 1px solid var(--border); padding: var(--space-sm); border-radius: var(--radius-sm); color: var(--text); background: var(--bg); }
ul { margin: 0; padding: 0; list-style: none; }
li { padding: var(--space-sm) var(--space-xs); border-bottom: 1px solid var(--border); }
li[data-start] { background: var(--surface); border-inline-start: 2px solid var(--accent); }
li[data-start] .caption { padding-inline-start: var(--space-xs); }
small, .hint { display: block; font-size: var(--text-xs); color: var(--text-muted); }
[role=alert] { color: var(--danger); }
p { margin: var(--space-xs) 0; }
.comparison { display: grid; grid-template-columns: repeat(auto-fit,minmax(min(250px,100%),1fr)); gap: var(--space-md); user-select: text; }
section { min-width: 0; line-height: 1.5; }
section strong { display: block; margin-top: var(--space-sm); }
</style>
