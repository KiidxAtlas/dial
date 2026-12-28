<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue';
import LoadingRows from './LoadingRows.vue';
import { activityWatchApi, showToast } from '../bridge';
import { canAddress, checkPeerReceipt, checkWorkerReceipt, MESSAGE_LIMIT, messageTooLong, resolveRecipient, workerActivity, workerFilters, workerIsolation, workerQueued, workerRoster, type WatchPeer, type WatchTarget, type WatchWorker, type WorkerFilter, statusText, statusTone } from '../activityWatch';
import { usd } from '../engineTools';
import { formatElapsed } from '../turnProgress';
import { paneError } from '../paneErrors';
import { displayModelName } from '../modelName';
import { openTaskTerminal } from '../commandRunner';
import Icon from './Icon.vue';

// Inspector mounts a fresh roster for each visible panel, project and live session.
const props = defineProps<{ kind: WatchTarget['kind']; root: string; sessionId: string; approvals: number }>();
const group = computed(() => props.kind === 'worker' ? 'workers' : 'peers');
const heading = computed(() => props.kind === 'worker' ? 'Chat workers' : 'Project peers');
const workers = shallowRef<WatchWorker[]>([]), peers = shallowRef<WatchPeer[]>([]);
const count = computed(() => props.kind === 'worker' ? workers.value.length : peers.value.length);
const rosterError = ref('');
const selected = shallowRef<WatchTarget | null>(null), gone = ref(false);
const current = computed(() => selected.value && !gone.value ? resolveRecipient(selected.value, workers.value, peers.value) : null);
const detail = computed(() => current.value ?? selected.value);
const activity = computed(() => {
  if (detail.value?.kind !== 'worker') return null;
  const row = detail.value.row;
  return workerActivity(current.value && !rosterError.value && props.approvals ? row : withoutPrompt(row));
});
const filter = ref<WorkerFilter>('All'), query = ref('');
const pageSize = 30, limit = ref(pageSize);
const roster = computed(() => workerRoster(workers.value, filter.value, query.value));
const search = ref<HTMLInputElement>(), message = ref<HTMLTextAreaElement>();
function metrics(row: WatchWorker) {
  return [
    row.steps != null && `${row.steps} step${row.steps === 1 ? '' : 's'}`,
    row.tools != null && `${row.tools} tool call${row.tools === 1 ? '' : 's'}`,
    row.elapsed_ms != null && formatElapsed(row.elapsed_ms / 1000),
  ].filter(Boolean).join(' · ');
}
const workerWorking = (status: string) => status === 'running' && !rosterError.value;
const draft = ref(''), sending = ref(false), queued = ref(false), sendError = ref('');
const loading = ref(true), firstLoad = ref(true), backButton = ref<HTMLButtonElement>();
const tooLong = computed(() => messageTooLong(draft.value));
const canSend = computed(() => !!current.value && canAddress(current.value) && !rosterError.value && !sending.value && !!draft.value.trim() && !tooLong.value);
let alive = true, refreshing = false, timer: ReturnType<typeof setTimeout> | undefined;
let opener: HTMLButtonElement | null = null;
const unsupported = (reason: string) => reason.startsWith('This Dial engine does not support');
const label = (target: WatchTarget) => target.kind === 'worker'
  ? target.row.name?.trim() || 'Worker'
  : target.row.summary || 'Peer chat';

async function refresh() {
  if (!alive || refreshing || document.hidden) return;
  clearTimeout(timer);
  refreshing = true;
  loading.value = true;
  try {
    if (props.kind === 'worker') {
      const rows = await activityWatchApi.workers(props.root, props.sessionId);
      if (!alive) return;
      workers.value = props.approvals ? rows : rows.map(withoutPrompt);
    } else {
      const board = await activityWatchApi.peers(props.root, props.sessionId);
      if (!alive) return;
      if (board.session_id !== props.sessionId) throw new Error('The chat changed. Refresh the peer list.');
      peers.value = board.rows.filter(p => p.id !== props.sessionId);
    }
    rosterError.value = '';
    // Once removed, require a new manual selection even if the id reappears.
    if (selected.value && !current.value) gone.value = true;
  } catch (cause) {
    if (!alive) return;
    rosterError.value = paneError(cause).detail;
  } finally {
    refreshing = false;
    if (alive) {
      firstLoad.value = false;
      loading.value = false;
      if (!document.hidden && !unsupported(rosterError.value))
        timer = setTimeout(refresh, rosterError.value ? 15000 : 5000);
    }
  }
}
function withoutPrompt(row: WatchWorker): WatchWorker {
  return row.pending_approval_call ? { ...row, pending_approval_call: undefined } : row;
}
watch(() => props.approvals, count => {
  if (props.kind !== 'worker') return;
  if (!count) workers.value = workers.value.map(withoutPrompt);
  void refresh();
});
function visibility() {
  clearTimeout(timer);
  if (!document.hidden && !unsupported(rosterError.value)) void refresh();
}
onMounted(() => { void refresh(); document.addEventListener('visibilitychange', visibility); });
onUnmounted(() => { alive = false; clearTimeout(timer); document.removeEventListener('visibilitychange', visibility); });

function resetCompose() { draft.value = ''; sendError.value = ''; queued.value = false; }
async function inspect(target: WatchTarget, event: MouseEvent) {
  opener = event.currentTarget as HTMLButtonElement;
  selected.value = target; gone.value = false; resetCompose();
  await nextTick(); backButton.value?.focus();
}
async function back() {
  if (sending.value) return;
  selected.value = null; resetCompose();
  await nextTick();
  if (opener?.isConnected && !opener.disabled) opener.focus();
  else search.value?.focus();
  opener = null;
}
function checkIn() {
  if (draft.value || sending.value) return;
  draft.value = 'What progress have you made, and is anything blocking you?';
  queued.value = false;
  message.value?.focus();
}
async function send() {
  const target = current.value;
  if (!target || !canSend.value) return;
  const { root, sessionId } = props, id = target.row.id, text = draft.value;
  sending.value = true; queued.value = false; sendError.value = '';
  try {
    if (target.kind === 'worker') checkWorkerReceipt(id, await activityWatchApi.message(root, sessionId, id, text, target.row.watchToken));
    else checkPeerReceipt(sessionId, id, await activityWatchApi.peerMessage(root, sessionId, id, text));
    if (!alive) { showToast(`Message queued for ${id}.`); return; }
    draft.value = ''; queued.value = true;
    if (target.kind === 'peer') void refresh(); // Re-read the thread; don't fabricate an outgoing message.
  } catch (cause) {
    const why = paneError(cause).detail;
    if (alive) sendError.value = why;
    else showToast(`Message to ${id}: ${why}`);
  } finally { sending.value = false; }
}
</script>
<template>
  <section class="watch" :aria-label="heading">
    <header>
      <h2 class="section-label"><template v-if="count">{{ count }} {{ kind === 'worker' ? 'worker' : 'other chat' }}{{ count === 1 ? '' : 's' }}</template></h2>
      <button class="icon-btn" :aria-label="`Refresh ${group}`" :title="`Refresh ${group}`" :disabled="loading" @click="refresh"><Icon name="refresh" :size="13" /></button>
    </header>
    <p v-if="kind === 'worker' && approvals" class="pending" role="status">{{ approvals }} pending {{ approvals === 1 ? 'approval' : 'approvals' }} in this chat. Review in the conversation.</p>
    <div v-show="!detail" class="scroll">
      <p v-if="rosterError" role="status">{{ rosterError }}</p>
      <template v-if="kind === 'worker'">
        <LoadingRows v-if="!rosterError && !workers.length && firstLoad" label="Loading workers" />
        <p v-else-if="!rosterError && !workers.length">No workers in this chat. Dial starts them when parts of a task can run side by side.</p>
        <template v-if="workers.length">
          <input ref="search" v-model="query" type="search" aria-label="Search workers" placeholder="Find a worker, task or result…" @input="limit = pageSize" />
          <div class="filters" role="group" aria-label="Worker status">
            <template v-for="option in workerFilters" :key="option">
              <button v-if="option === 'All' || roster.counts[option] || option === filter" :aria-pressed="option === filter" @click="filter = option; limit = pageSize">{{ option }} {{ roster.counts[option] }}</button>
            </template>
          </div>
          <p v-if="!roster.rows.length" role="status">No matching workers.</p>
        </template>
        <button v-for="{ row: w, label: state, title, subtitle } in roster.rows.slice(0, limit)" :key="w.id" class="row worker" :aria-description="w.id" :disabled="!!rosterError" @click="inspect({ kind: 'worker', row: w }, $event)">
          <span class="row-label">
            <b>{{ title }}</b>
            <small v-if="subtitle">{{ subtitle }}</small>
          </span>
          <span class="pill" :data-tone="statusTone(state)" :class="{ 'working-label': workerWorking(state) }">{{ statusText(state) }}</span><Icon name="chevronRight" :size="12" />
        </button>
        <button v-if="roster.rows.length > limit" class="btn btn-secondary" @click="limit += pageSize">Show more workers</button>
      </template>
      <template v-else>
        <template v-if="unsupported(rosterError)">
          <button class="btn btn-secondary cli-peers" @click="openTaskTerminal({ kind: 'slash', command: '/peers' }, root)"><Icon name="terminal" :size="13" /> Open CLI peers</button>
          <p><small>This opens a separate Terminal session. Messages sent there come from that session.</small></p>
        </template>
        <LoadingRows v-if="!rosterError && !peers.length && firstLoad" label="Looking for peer chats" />
        <p v-else-if="!rosterError && !peers.length">No other chats on this project’s peer board.</p>
        <p v-if="peers.length && !rosterError"><small>Claims show where a chat plans to work. They don’t lock files. Message the other chat before editing overlapping paths.</small></p>
        <button v-for="p in peers" :key="p.id" class="row" :disabled="!!rosterError" @click="inspect({ kind: 'peer', row: p }, $event)">
          <span class="row-label"><b>{{ p.summary || 'Peer chat' }}</b><small class="mono">{{ p.id }}</small><small v-if="p.overlapping.length">Overlap: {{ p.overlapping.join(', ') }}</small></span>
          <span v-if="p.phase" class="pill">{{ statusText(p.phase) }}</span><Icon name="chevronRight" :size="12" />
        </button>
      </template>
    </div>
    <div v-if="detail" class="detail scroll">
      <button ref="backButton" class="back" :disabled="sending" @click="back"><Icon name="chevronLeft" :size="12" /> All {{ group }}</button>
      <b>{{ label(detail) }}</b><small class="mono">{{ detail.row.id }}</small>
      <template v-if="detail.kind === 'worker' && activity">
        <p role="status">
          <span :data-tone="statusTone(activity.label)" :class="{ 'working-label': current && workerWorking(activity.label) }">{{ statusText(activity.label) }}</span>
          <template v-if="activity.hint"> · {{ activity.hint }}</template>
        </p>
        <details v-if="detail.row.result?.trim()" open><summary>Worker result</summary><p class="block">{{ detail.row.result }}</p></details>
        <p v-else-if="detail.row.status !== 'running' && !workerQueued(detail.row)">No result reported.</p>
        <p v-if="detail.row.role || detail.row.agent">{{ detail.row.role ? 'Role' : 'Agent' }}: {{ detail.row.role || detail.row.agent }}</p>
        <p>Role access: {{ detail.row.role_mutates == null ? 'Not reported' : detail.row.role_mutates ? 'Can request changes under chat policy' : 'Read-only' }}</p>
        <p v-if="detail.row.model">Model: {{ displayModelName(detail.row.model) }}</p>
        <p v-if="metrics(detail.row)" class="metrics">{{ metrics(detail.row) }}</p>
        <p>Isolation: {{ workerIsolation(detail.row) }}</p>
        <p>Recorded cost: {{ detail.row.cost_usd ? usd(detail.row.cost_usd) : 'Not reported' }}</p>
        <small v-if="detail.row.updated_ms">Last update: {{ new Date(detail.row.updated_ms).toLocaleString() }}</small>
        <div v-if="detail.row.task && detail.row.task.trim() !== label(detail)"><h3>Assignment</h3><p class="block">{{ detail.row.task }}</p></div>
      </template>
      <template v-else-if="detail.kind === 'peer'">
        <p>{{ [detail.row.phase, detail.row.model && displayModelName(detail.row.model)].filter(Boolean).join(' · ') }}</p>
        <p>Claims: {{ detail.row.scopes.join(', ') || 'None reported' }}</p>
        <p v-if="detail.row.overlapping.length">Overlapping paths: {{ detail.row.overlapping.join(', ') }}</p>
      </template>
      <p v-if="rosterError" role="status">{{ rosterError }} Refresh before sending.</p>
      <p v-else-if="!current" role="status">{{ detail.kind === 'peer' ? 'This chat left the peer board or disconnected. Its claims may be outdated.' : 'This worker is no longer available.' }} Go back to select a recipient.</p>
      <p v-else-if="current.kind === 'worker' && workerQueued(current.row)">This worker cannot receive messages until it starts.</p>
      <p v-else-if="!canAddress(current)">{{ detail.kind === 'worker' ? 'Messaging unavailable for this worker.' : 'This peer chat is read only.' }}</p>
      <form v-if="(current && canAddress(current)) || draft" @submit.prevent="send">
        <label for="watch-draft">Message {{ detail.kind === 'worker' ? 'worker' : 'peer chat' }}</label>
        <button v-if="current?.kind === 'worker' && canAddress(current) && !draft && !queued && !rosterError" type="button" class="back" @click="checkIn">Draft a check-in</button>
        <textarea id="watch-draft" ref="message" v-model="draft" rows="2" placeholder="Write a message…" :disabled="sending" @input="queued = false; sendError = ''" />
        <p v-if="tooLong" class="error">Keep the message to {{ MESSAGE_LIMIT }} UTF-8 bytes or fewer.</p>
        <button class="btn btn-secondary" :disabled="!canSend"><Icon name="send" :size="13" />{{ sending ? 'Sending…' : 'Send message' }}</button>
      </form>
      <p v-if="sendError" class="error" role="alert">{{ sendError }}</p>
      <p v-if="queued" role="status">Message queued.</p>
      <template v-if="detail.kind === 'peer'">
        <h3>Recent messages</h3>
        <p v-if="!detail.row.messages.length">No messages with this chat yet.</p>
        <div v-else class="thread">
          <div v-for="(m, i) in detail.row.messages.slice().reverse()" :key="i" class="letter">
            <small>{{ m.outgoing ? 'To peer' : 'From peer' }}<template v-if="m.receipt_available && m.unread"> · Queued</template></small>
            <p class="block">{{ m.text }}</p>
          </div>
        </div>
      </template>
    </div>
  </section>
</template>
<style scoped>
.watch { display: flex; flex-direction: column; min-height: 0; flex: 1; font-size: var(--text-sm); overflow-wrap: anywhere; }
.scroll { overflow-y: auto; padding: var(--space-xs) 8px; margin: 0 -8px; }
header, .row, .back { display: flex; align-items: center; gap: var(--space-xs-sm); }
header { padding-top: var(--space-sm); margin-bottom: var(--space-xs); }
header h2 { margin: 0 auto 0 0; }
header .icon-btn { width: 24px; height: 24px; }
h3, label, small { color: var(--text-faint); font-size: var(--text-xs); font-weight: 500; }
h3 { margin: 9px 0 3px; }
p { margin: var(--space-xs) 0; color: var(--text-muted); }
.pending { color: var(--warning); }
.row { width: calc(100% + 16px); margin: 0 -8px; padding: var(--space-xs-sm) var(--space-sm); border-radius: var(--radius-sm); text-align: left; color: var(--text-muted); transition: background var(--dur-fast) var(--ease); }
.row:hover:not(:disabled), .back:hover:not(:disabled) { background: var(--hover); color: var(--text); }
.row-label { flex: 1; min-width: 0; } .row-label b, .row-label small { display: block; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.row-label b, .detail > b { color: var(--text); font-weight: 500; } .pill { max-width: 40%; overflow: hidden; text-overflow: ellipsis; }
.filters { display: flex; flex-wrap: wrap; gap: var(--space-xs); margin: var(--space-xs-sm) 0; }
.filters button { padding: var(--space-xs) var(--space-xs-sm); color: var(--text-muted); font-size: var(--text-xs); border-radius: var(--radius-sm); }
.filters button:hover { background: var(--hover); }
.filters button[aria-pressed=true] { color: var(--text); background: var(--active); }
.worker { border-bottom: 1px solid var(--border); }
.worker .row-label small { color: var(--text-muted); margin-top: var(--space-xxs); }
.metrics { font-variant-numeric: tabular-nums; color: var(--text); }
[data-tone=running] { color: var(--accent); }
[data-tone=done] { color: var(--success); }
[data-tone=failed] { color: var(--danger); }
[data-tone=attention] { color: var(--warning); }
@media (prefers-reduced-motion: no-preference) {
  .working-label { animation: working-pulse 1.6s ease-in-out infinite; }
}
@keyframes working-pulse {
  50% { opacity: .65; }
}
.back { color: var(--text-muted); font-size: var(--text-xs); border-radius: var(--radius-sm); padding: var(--space-xs); margin-bottom: var(--space-xs-sm); }
.detail > b, .detail > small { display: block; } .detail form { display: grid; gap: 5px; margin: var(--space-sm-md) 0; }
textarea, input { width: 100%; min-width: 0; border: 1px solid var(--border-strong); border-radius: var(--radius-sm); background: var(--bg); color: var(--text); padding: var(--space-xs-sm) var(--space-sm); font: inherit; }
textarea { resize: vertical; min-height: 44px; max-height: 220px; }
form .btn { justify-self: start; } form .btn, .cli-peers { font-size: var(--text-sm); } .error { color: var(--danger); }
.block { white-space: pre-wrap; } details { margin: 5px 0; } summary { cursor: pointer; color: var(--text-muted); }
.detail > div > .block, details .block { max-height: 10rem; overflow: auto; }
.thread { max-height: 240px; overflow-y: auto; } .letter { padding: var(--space-xs) 0; border-top: 1px solid var(--border); }
</style>
