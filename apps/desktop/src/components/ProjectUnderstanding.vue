<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, watch } from "vue";
import { count, engineCall, readable } from "../engineTools";
import type { ProjectUnderstandingReport, UnderstandingSource } from "../projectUnderstanding";
import SGroup from "./settings/SGroup.vue";

const props = defineProps<{ root: string; engineId?: number | null }>();
const report = shallowRef<ProjectUnderstandingReport | null>(null);
const loading = ref(false);
const error = ref("");
const query = ref("");
const PAGE_SIZE = 5;
type Group = "synthesis" | "findings" | "files" | "unknowns";
const firstPages = () => ({ synthesis: 0, findings: 0, files: 0, unknowns: 0 });
const pages = ref<Record<Group, number>>(firstPages());

// Only the latest observation from the current project/connection can change this view.
let request = 0;
watch(() => [props.root, props.engineId], () => {
  ++request;
  report.value = null;
  loading.value = false;
  error.value = query.value = "";
  pages.value = firstPages();
}, { flush: "sync" });
onBeforeUnmount(() => { ++request; });
watch(query, () => { pages.value = firstPages(); }, { flush: "sync" });

async function load() {
  const mine = ++request;
  const root = props.root;
  loading.value = true;
  error.value = "";
  try {
    const result = await engineCall<ProjectUnderstandingReport>("project_understanding", {}, root);
    if (mine !== request) return;
    if (!result?.synthesis || !Array.isArray(result.findings) || !Array.isArray(result.files) || typeof result.coverage_partial !== "boolean") {
      throw new Error("The engine did not return a project understanding report.");
    }
    report.value = result;
    pages.value = firstPages();
  } catch (e) {
    if (mine === request) error.value = readable(e);
  } finally {
    if (mine === request) loading.value = false;
  }
}

interface Entry {
  key: string;
  title: string;
  kind?: string;
  text?: string;
  status?: string | null;
  sourceStatus?: string;
  sources?: UnderstandingSource[];
  missingSources?: number;
  invalidation?: string | null;
  outline?: string;
}
type EntryGroup = { key: Group; title: string; entries: Entry[] };
const groups = computed<EntryGroup[]>(() => {
  const r = report.value;
  if (!r) return [];
  const all: EntryGroup[] = [
    { key: "synthesis", title: "Architecture synthesis", entries: (r.synthesis.sections ?? []).map(s => ({
      key: s.id, title: s.title, kind: s.kind.replaceAll("_", " "), text: s.summary,
      status: s.status, sourceStatus: s.source_status, sources: s.sources, missingSources: s.missing_sources, invalidation: s.invalidation_reason,
    })) },
    { key: "findings", title: "Saved findings", entries: r.findings.map(f => ({
      key: f.topic, title: f.topic, text: f.summary, status: f.status, sourceStatus: f.source_status, sources: f.sources,
    })) },
    { key: "files", title: "Indexed files", entries: r.files.map(f => ({ key: f.path, title: f.path, outline: f.outline, status: f.status })) },
  ];
  if (r.synthesis.status !== "missing" && r.synthesis.unknowns?.length) {
    all.push({ key: "unknowns", title: "Open questions", entries: r.synthesis.unknowns.map((title, i) => ({ key: String(i), title })) });
  }
  return all;
});
const needle = computed(() => query.value.trim().toLowerCase());
const matches = computed(() => groups.value.map(g => ({ ...g, total: g.entries.length, entries: !needle.value ? g.entries : g.entries.filter(e =>
  [e.title, e.kind, e.text, e.outline, ...(e.sources?.map(s => s.path) ?? [])].some(text => text?.toLowerCase().includes(needle.value)),
) })));
const display = (entries: Entry[], page: number) => entries.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE);
const freshness = (status: string) => status.replaceAll("_", " ");
</script>

<template>
  <SGroup class="report-overview" title="Project understanding" description="Inspect what Dial has recorded about this codebase. Loading never runs a model or rebuilds the index.">
    <template #aside>
      <button type="button" class="btn btn-secondary" :disabled="loading" @click="load">
        {{ loading ? 'Checking…' : report ? 'Refresh understanding' : 'Load understanding' }}
      </button>
    </template>
    <div v-if="loading && report" class="s-row s-muted" role="status">Checking current sources… Showing the last loaded report until refreshed.</div>
    <div v-if="error" class="s-row problem" role="status">{{ error }}<template v-if="report"> · Showing the last loaded report.</template></div>
    <div v-if="report" class="s-row overview">
      <div class="s-row-text">
        <div class="s-label">{{ count(report.indexed_files) }} indexed {{ report.indexed_files === 1 ? 'file' : 'files' }} · {{ count(report.saved_findings) }} saved {{ report.saved_findings === 1 ? 'finding' : 'findings' }}</div>
        <p class="s-desc">{{ report.coverage_partial ? 'Partial index coverage' : 'Index scan complete' }}. Freshness reflects the last load, not verified behavior.</p>
        <p v-if="report.synthesis.partial != null" class="s-desc">
          {{ report.synthesis.partial ? 'Partial synthesis coverage' : 'Full synthesis input coverage' }}<template v-if="report.synthesis.supplied_files != null && report.synthesis.indexed_files != null"> · {{ count(report.synthesis.supplied_files) }} of {{ count(report.synthesis.indexed_files) }} indexed files supplied at synthesis</template>.
        </p>
      </div>
      <input v-model="query" type="search" class="s-input filter" aria-label="Filter project understanding" placeholder="Filter titles, text or paths" />
    </div>
    <div v-else-if="!error" class="s-empty" role="status">{{ loading ? 'Checking freshness against current sources…' : 'Load the saved synthesis, findings, and source index.' }}</div>
  </SGroup>

  <SGroup v-for="group in matches" :key="group.key" :title="group.title">
    <template #aside>
      <span class="s-muted result-count">{{ needle ? `${count(group.entries.length)} of ${count(group.total)}` : count(group.total) }}</span>
    </template>
    <div v-if="!group.total" class="s-empty">
      {{ group.key === 'synthesis' ? 'No architecture synthesis has been saved yet.' : group.key === 'findings' ? 'No findings have been saved yet.' : 'No indexed files yet.' }}
    </div>
    <div v-else-if="!group.entries.length" class="s-empty">Nothing matches.</div>
    <div v-for="entry in display(group.entries, pages[group.key])" :key="entry.key" class="s-row">
      <div class="s-row-text entry">
        <div class="s-label entry-title" :class="{ path: group.key === 'files' }"><b>{{ entry.title }}</b></div>
        <div v-if="entry.kind || entry.status || entry.sourceStatus" class="entry-meta">
          <span v-if="entry.kind" class="s-tag">{{ entry.kind }}</span>
          <span v-if="entry.status" class="s-tag" :class="{ ok: entry.status === 'fresh' }">{{ freshness(entry.status) }}</span>
          <span v-if="entry.sourceStatus && entry.sourceStatus !== entry.status" class="s-muted">Sources: {{ freshness(entry.sourceStatus) }}</span>
        </div>
        <p v-if="entry.text" class="s-desc description">{{ entry.text }}</p>
        <p v-if="entry.invalidation" class="s-desc">Invalidated: {{ entry.invalidation }}</p>
        <p v-if="entry.missingSources" class="s-desc">{{ count(entry.missingSources) }} cited sources no longer available.</p>
        <details v-if="entry.sources?.length">
          <summary>{{ count(entry.sources.length) }} source {{ entry.sources.length === 1 ? 'path' : 'paths' }}</summary>
          <ul class="paths"><li v-for="source in entry.sources" :key="source.path" class="path">{{ source.path }}</li></ul>
        </details>
        <details v-if="entry.outline"><summary>Source outline</summary><pre class="outline">{{ entry.outline }}</pre></details>
      </div>
    </div>
    <div v-if="group.entries.length > PAGE_SIZE" class="s-row pagination">
      <span class="s-muted">{{ count(pages[group.key] * PAGE_SIZE + 1) }}–{{ count(Math.min((pages[group.key] + 1) * PAGE_SIZE, group.entries.length)) }} of {{ count(group.entries.length) }}</span>
      <button type="button" class="btn btn-secondary" :aria-label="`Previous ${group.title.toLowerCase()} page`" :disabled="!pages[group.key]" @click="pages[group.key]--">Previous</button>
      <button type="button" class="btn btn-secondary" :aria-label="`Next ${group.title.toLowerCase()} page`" :disabled="(pages[group.key] + 1) * PAGE_SIZE >= group.entries.length" @click="pages[group.key]++">Next</button>
    </div>
  </SGroup>
</template>

<style scoped>
.report-overview :deep(.s-group-head) { flex-wrap: wrap; }
.overview, .pagination, .entry-meta { flex-wrap: wrap; }
.overview .s-row-text { flex-basis: 16rem; }
.filter { flex: 0 1 220px; max-width: 100%; }
.entry { min-width: 0; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; }
.entry-title { display: block; }
.entry-meta { display: flex; align-items: center; gap: var(--space-xs-sm); margin-block: 3px; }
.entry-meta, .pagination, .result-count, details { font-size: var(--text-sm); }
.description { white-space: pre-wrap; }
.path, .outline { font-family: var(--font-mono); }
.paths { margin: var(--space-xs) 0; padding-inline-start: var(--space-lg-xl); }
.outline { white-space: pre-wrap; max-height: 180px; overflow: auto; margin: var(--space-xs) 0 0; }
details { margin-top: 5px; color: var(--text-muted); }
summary { cursor: pointer; }
.pagination { justify-content: end; }
.problem { color: var(--danger); overflow-wrap: anywhere; }
</style>
