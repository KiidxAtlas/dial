<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref, shallowRef, watch } from 'vue';
import LoadingRows from './LoadingRows.vue';
import { ask } from '../confirmation';
import { engineCall, listJobs, readable, type Job, type JobList, type SessionScope } from '../engineTools';
import { queuedRefresh } from '../queuedRefresh';
import { formatElapsed } from '../turnProgress';
import Icon from './Icon.vue';

// Inspector keys this panel by project, session and engine. Never transfer a disclosure
// or a stop request to the next process to reuse a name.
const props = defineProps<{ root: string; scope: SessionScope; turnRunning?: boolean }>();
const result = shallowRef<JobList>(), error = ref(''), loading = ref(false);
const expanded = ref(''), stopping = ref(''), stopError = ref('');
const key = (job: Job) => JSON.stringify([job.name, job.instance]);
const enqueue = queuedRefresh(), lifetime = new AbortController();
let timer: ReturnType<typeof setTimeout> | undefined;
let discover = true;
function refresh() {
  return enqueue(async () => {
    clearTimeout(timer);
    if (lifetime.signal.aborted || document.hidden) return;
    const persistent = discover;
    discover = false;
    loading.value = true;
    try {
      const next = await listJobs(props.root, props.scope, { persistent, output: !!expanded.value });
      result.value = persistent ? next : { ...result.value, jobs: next.jobs };
      if (!next.jobs.some(job => key(job) === expanded.value)) expanded.value = '';
      error.value = '';
    } catch (cause) {
      error.value = readable(cause);
      result.value = undefined;
      discover = true;
    } finally {
      loading.value = false;
      if (!lifetime.signal.aborted && !document.hidden && !error.value &&
        (props.turnRunning || result.value?.jobs.some(job => job.running))) timer = setTimeout(refresh, 5000);
    }
  });
}
function toggle(job: Job) {
  expanded.value = expanded.value === key(job) ? '' : key(job);
  if (expanded.value) void refresh();
}
async function stop(job: Job) {
  if (stopping.value || !job.instance) return;
  if (!await ask(job.command, { title: `Stop ${job.name}?`, kind: 'warning', okLabel: 'Stop job' }, lifetime.signal)) return;
  stopping.value = key(job);
  stopError.value = '';
  try { await engineCall('stop_job', { name: job.name, instance: job.instance }, props.root, props.scope); }
  catch (cause) { stopError.value = readable(cause); }
  finally { stopping.value = ''; }
  await refresh();
}
// Typed text belongs to one process. If that process goes away the text stays readable here, but
// it is never offered to the job that takes over the name.
const typed = reactive(new Map<string, { name: string; text: string }>());
const sending = ref(''), inputError = ref({ key: '', text: '' });
const acceptsInput = (job: Job) => job.running && (job.terminal || job.stdin) && !job.stop_requested && !!job.instance;
const unsent = computed(() => {
  const open = new Set(result.value?.jobs.filter(acceptsInput).map(key));
  return [...typed].filter(([id, draft]) => draft.text && !open.has(id));
});
function type(job: Job, event: Event) {
  typed.set(key(job), { name: job.name, text: (event.target as HTMLInputElement).value });
}
async function sendInput(job: Job) {
  if (sending.value) return;
  const id = key(job), text = typed.get(id)?.text ?? '';
  sending.value = id;
  inputError.value = { key: '', text: '' };
  try {
    await engineCall('send_job_input', { name: job.name, instance: job.instance, text, enter: true }, props.root, props.scope);
    if (typed.get(id)?.text === text) typed.delete(id);
  } catch (cause) {
    inputError.value = { key: id, text: `Could not send to ${job.name}: ${readable(cause)}` };
  } finally { sending.value = ''; }
  await refresh();
}
function reload() { discover = true; void refresh(); }
onMounted(() => { reload(); document.addEventListener('visibilitychange', reload); });
onUnmounted(() => { lifetime.abort(); clearTimeout(timer); document.removeEventListener('visibilitychange', reload); });
watch(() => props.turnRunning, refresh);
</script>
<template>
  <section aria-label="Background jobs">
    <div class="head">
      <span class="section-label">Background jobs</span>
      <button class="icon-btn" :disabled="loading" aria-label="Refresh background jobs" title="Refresh background jobs" @click="reload"><Icon name="refresh" :size="13" :class="{ spin: loading }" /></button>
    </div>
    <p v-if="stopError" role="alert" class="error">{{ stopError }}</p>
    <p v-if="error" role="alert" class="error">{{ error }}</p>
    <LoadingRows v-else-if="loading && !result" label="Loading background jobs" :rows="2" />
    <p v-if="inputError.text" role="alert" class="error">{{ inputError.text }}</p>
    <template v-if="result">
      <div v-for="[id, draft] in unsent" :key="'unsent:' + id" class="job row">
        <input class="s-input" readonly :value="draft.text" :aria-label="`Unsent text for ${draft.name}`" :title="`${draft.name} can no longer receive this text`" />
        <button class="s-link stop" :aria-label="`Dismiss unsent text for ${draft.name}`" @click="typed.delete(id)">Dismiss</button>
      </div>
      <div v-for="job in result.jobs" :key="key(job)" class="job">
        <div class="row">
          <button class="summary" :aria-expanded="expanded === key(job)" @click="toggle(job)">
            <Icon :name="expanded === key(job) ? 'chevronDown' : 'chevronRight'" :size="12" />
            <code class="name" :class="{ truncate: expanded !== key(job) }" :title="job.name">{{ job.name }}</code>
            <span class="meta" :class="{ on: job.running }">{{ job.stop_requested && job.running ? 'Stopping…' : job.status }}</span>
          </button>
          <button v-if="job.running && !job.stop_requested && job.instance" class="s-link danger stop" :aria-label="`Stop ${job.name}`" :disabled="!!stopping" @click="stop(job)">{{ stopping === key(job) ? 'Stopping…' : 'Stop' }}</button>
        </div>
        <div v-if="job.elapsed_secs != null || job.typical_secs != null" class="meta indent">
          <template v-if="job.elapsed_secs != null">{{ formatElapsed(job.elapsed_secs) }} elapsed</template>
          <template v-if="job.typical_secs != null">{{ job.elapsed_secs != null ? ' · ' : '' }}Typically {{ formatElapsed(job.typical_secs) }}</template>
        </div>
        <div v-if="job.activity" class="indent" :class="{ truncate: expanded !== key(job) }">{{ job.activity }}</div>
        <div v-if="expanded === key(job)" class="detail">
          <code>{{ job.command }}</code>
          <p v-if="job.running && !job.instance" class="note">This engine can’t identify the exact job to stop.</p>
          <pre v-if="job.output?.length" tabindex="0" aria-label="Recent output">{{ job.output.join('\n') }}</pre>
          <p v-else class="note">{{ loading ? 'Loading output…' : 'No recent output available.' }}</p>
          <p v-if="job.running && !job.stop_requested" class="note">No time limit. Runs until it exits, you stop it or this chat’s engine closes.</p>
          <form v-if="acceptsInput(job)" class="row input" @submit.prevent="sendInput(job)">
            <input class="s-input" :value="typed.get(key(job))?.text ?? ''" :aria-label="`Input for ${job.name}`" :placeholder="job.terminal ? 'Type into this terminal' : 'Send a line to this job'" autocomplete="off" autocapitalize="off" spellcheck="false" maxlength="4000" :readonly="sending === key(job)" @input="type(job, $event)" />
            <button type="submit" class="s-link stop" title="Send the text, then Enter" :aria-label="`Send input to ${job.name}`" :disabled="!!sending">{{ sending === key(job) ? 'Sending…' : 'Send' }}</button>
          </form>
        </div>
      </div>
      <div v-for="job in result.persistent_jobs" :key="'persistent:' + job.name" class="job" title="Persistent jobs are read only here">
        <code class="name">{{ job.name }}</code>
        <div class="meta">Persistent · {{ job.status }}<template v-if="job.lifetime_secs != null"> · {{ formatElapsed(job.lifetime_secs) }} lifetime</template></div>
      </div>
      <p v-if="!result.jobs.length && !result.persistent_jobs?.length" class="note">{{ result.persistent_jobs ? 'No background jobs running.' : 'No chat jobs running.' }}</p>
      <p v-if="!result.persistent_jobs" class="note">Persistent discovery unavailable{{ result.persistent_error ? ': ' + result.persistent_error : ' on this engine.' }}</p>
    </template>
  </section>
</template>
<style scoped>
section { padding-bottom: var(--space-md); margin-bottom: var(--space-xs); border-bottom: 1px solid var(--border); font-size: var(--text-sm); overflow-wrap: anywhere; }
.head, .row, .summary { display: flex; align-items: center; gap: var(--space-sm); }
.head { justify-content: space-between; margin-bottom: var(--space-xs); }
.head .icon-btn { width: 24px; height: 24px; }
.job + .job { margin-top: var(--space-sm); }
.summary { flex: 1; min-width: 0; min-height: 28px; text-align: left; }
.summary:hover .name { text-decoration: underline; }
code, pre { font-family: var(--font-mono); font-size: var(--text-mono, 12px); }
.name { min-width: 0; color: var(--text); }
.meta { color: var(--text-faint); font-size: var(--text-xs); }
.summary .meta { flex: none; max-width: 50%; margin-left: auto; }
.on { color: var(--success); }
.indent { margin-left: calc(12px + var(--space-sm)); }
.detail { margin-top: var(--space-xs); padding: var(--space-sm); border: 1px solid var(--border); border-radius: var(--radius-sm); }
pre { margin: var(--space-xs) 0 0; max-height: 12em; overflow: auto; white-space: pre-wrap; }
.stop { flex: none; font-size: var(--text-xs); }
.row .s-input { flex: 1; min-width: 0; }
.input { margin-top: var(--space-sm); }
.note { margin: var(--space-xs) 0; color: var(--text-faint); }
.error { margin: var(--space-xs) 0; color: var(--danger); }
.spin { animation: spin 0.9s linear infinite; }
@media (prefers-reduced-motion: reduce) { .spin { animation: none; } }
</style>
