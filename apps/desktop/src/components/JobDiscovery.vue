<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { engineCall, listJobs, readable, type JobList, type SessionScope } from '../engineTools';
import Icon from './Icon.vue';

const props = defineProps<{ root: string; scope: SessionScope }>();
const result = ref<JobList>(), error = ref(''), loading = ref(false);
async function refresh() {
  loading.value = true;
  error.value = '';
  try { result.value = await listJobs(props.root, props.scope); }
  catch (cause) { result.value = undefined; error.value = readable(cause); }
  finally { loading.value = false; }
}
const stopping = ref('');
const ended = (status: string) => /exit|done|stop|finish|fail|kill|complete/i.test(status);
async function stop(name: string) {
  if (stopping.value) return;
  stopping.value = name;
  error.value = '';
  try { await engineCall('stop_job', { name }, props.root, props.scope); }
  catch (cause) { error.value = readable(cause); }
  finally { stopping.value = ''; }
  if (!error.value) await refresh();
}
onMounted(refresh);
</script>
<template>
  <section aria-label="Background jobs">
    <div class="head">
      <span class="section-label">Background jobs</span>
      <button class="icon-btn" :disabled="loading" aria-label="Refresh background jobs" title="Refresh background jobs" @click="refresh"><Icon name="refresh" :size="13" :class="{ spin: loading }" /></button>
    </div>
    <p v-if="error" role="alert" class="error">{{ error }}</p>
    <p v-else-if="loading && !result" class="note">Loading…</p>
    <template v-if="result">
      <div v-for="job in result.jobs" :key="'session:' + job.name" class="job">
        <span class="dot" :class="{ on: job.running }" />
        <code class="name truncate" :title="job.command">{{ job.name }}</code>
        <span class="meta">{{ job.status }}</span>
        <button v-if="job.running && !job.stop_requested" class="s-link danger stop" :disabled="!!stopping" @click="stop(job.name)">{{ stopping === job.name ? 'Stopping…' : 'Stop' }}</button>
      </div>
      <div v-for="job in result.persistent_jobs" :key="'persistent:' + job.name" class="job" title="Persistent jobs are read only here">
        <span class="dot" :class="{ on: !ended(job.status) }" />
        <code class="name truncate">{{ job.name }}</code>
        <span class="meta">Persistent · {{ job.status }}<template v-if="job.lifetime_secs != null"> · {{ job.lifetime_secs }} s</template></span>
      </div>
      <p v-if="!result.jobs.length && !result.persistent_jobs?.length" class="note">{{ result.persistent_jobs ? 'No background jobs running.' : 'No session jobs running.' }}</p>
      <p v-if="!result.persistent_jobs" class="note">Persistent discovery unavailable{{ result.persistent_error ? ': ' + result.persistent_error : ' on this engine.' }}</p>
    </template>
  </section>
</template>
<style scoped>
section { padding-bottom: var(--space-md); margin-bottom: var(--space-xs); border-bottom: 1px solid var(--border); font-size: var(--text-sm); overflow-wrap: anywhere; }
.head { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); margin-bottom: var(--space-xs); }
.head .icon-btn { width: 24px; height: 24px; }
.job { display: flex; align-items: center; gap: var(--space-sm); min-height: 28px; }
.name { flex: 0 1 auto; font-family: var(--font-mono); font-size: var(--text-mono, 12px); color: var(--text); }
.meta { flex: 1; min-width: 0; color: var(--text-faint); font-size: var(--text-xs); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.dot { width: 7px; height: 7px; border-radius: 50%; flex: none; background: var(--text-faint); }
.dot.on { background: var(--success); }
.stop { flex: none; font-size: var(--text-xs); }
.note { margin: var(--space-xs) 0; color: var(--text-faint); }
.error { margin: var(--space-xs) 0; color: var(--danger); }
.spin { animation: spin 0.9s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .spin { animation: none; } }
</style>
