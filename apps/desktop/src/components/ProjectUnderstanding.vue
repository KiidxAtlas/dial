<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, shallowRef, useId, watch } from "vue";
import { count, engineCall, readable } from "../engineTools";
import { citesPath, needsReview, reviewPaths, type ProjectUnderstandingReport, type UnderstandingSource } from "../projectUnderstanding";
import SGroup from "./settings/SGroup.vue";

/** `active`: the view is on screen, so it loads by itself. */
const props = defineProps<{ root: string; engineId?: number | null; active?: boolean }>();
const report = shallowRef<ProjectUnderstandingReport | null>(null);
const loading = ref(false);
const error = ref("");
const query = ref("");
const loadedAt = ref("");
const reviewOnly = ref(false);
const evidencePath = ref("");
const backButton = ref<HTMLButtonElement>();
const id = useId();
let opener = "";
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
  reviewOnly.value = false;
  evidencePath.value = loadedAt.value = "";
  opener = "";
  pages.value = firstPages();
}, { flush: "sync" });
onBeforeUnmount(() => { ++request; });
watch([query, reviewOnly], () => { pages.value = firstPages(); }, { flush: "sync" });

// Keep the original filters and pages intact while following an exact citation.
const evidencePages = ref(firstPages());
const activePages = computed(() => evidencePath.value ? evidencePages.value : pages.value);
async function inspect(path: string, event: Event) {
  opener = (event.currentTarget as HTMLButtonElement).id;
  evidencePages.value = firstPages();
  evidencePath.value = path;
  await nextTick();
  backButton.value?.focus();
}
async function goBack() {
  evidencePath.value = "";
  await nextTick();
  const button = document.getElementById(opener);
  const disclosure = button?.closest("details");
  if (disclosure) disclosure.open = true;
  button?.focus();
  opener = "";
}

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
    loadedAt.value = new Date().toLocaleString();
    evidencePath.value = "";
    opener = "";
    pages.value = firstPages();
  } catch (e) {
    if (mine === request) error.value = readable(e);
  } finally {
    if (mine === request) loading.value = false;
  }
}

watch(() => [props.active, props.root, props.engineId], () => {
  if (props.active && !report.value && !loading.value) void load();
}, { immediate: true });

interface Entry {
  key: string;
  title: string;
  path?: string;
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
    { key: "files", title: "Indexed files", entries: r.files.map(f => ({ key: f.path, title: f.path, path: f.path, outline: f.outline, status: f.status })) },
  ];
  if (r.synthesis.status !== "missing" && r.synthesis.unknowns?.length) {
    all.push({ key: "unknowns", title: "Open questions", entries: r.synthesis.unknowns.map((title, i) => ({ key: String(i), title })) });
  }
  return all;
});
const needle = computed(() => query.value.trim().toLowerCase());
const reviewCount = computed(() => groups.value.reduce((n, group) =>
  group.key === "unknowns" ? n : n + group.entries.filter(needsReview).length, 0));
const matches = computed(() => groups.value.filter(g => g.key !== "unknowns" || (!reviewOnly.value && !evidencePath.value)).map(g => ({
  ...g, total: g.entries.length, entries: g.entries.filter(e => {
    if (evidencePath.value) return citesPath(e, evidencePath.value);
    if (reviewOnly.value && !needsReview(e)) return false;
    return !needle.value || [e.title, e.kind, e.text, e.outline, e.status, e.sourceStatus, e.invalidation, ...(e.sources?.map(s => s.path) ?? [])]
      .some(text => text?.toLowerCase().includes(needle.value));
  }),
})));
const paths = computed(() => reviewPaths(matches.value.flatMap(group => group.entries)));
const suggestions = computed(() => paths.value.filter(item => item.review).slice(0, 3));
const impact = computed(() => {
  const path = evidencePath.value;
  const selected = paths.value.find(item => item.path === path);
  return {
    citations: selected?.citations ?? 0,
    review: selected?.review ?? 0,
    related: paths.value.filter(item => item.path !== path),
    declarations: report.value?.architecture?.relationships?.filter(item => item.path === path) ?? [],
  };
});
const display = (entries: Entry[], page: number) => entries.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE);
const exact = (n: number) => n.toLocaleString();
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
        <p class="s-desc">Loaded {{ loadedAt }} · {{ report.coverage_partial ? 'Partial index coverage' : 'Index scan complete' }}. Freshness reflects the last load, not verified behavior.</p>
        <p class="s-desc">Source map: {{ exact(report.indexed_files) }}<template v-if="report.source_files"> of {{ exact(report.source_files) }}</template> files. Matching outlines go with your messages when automatic project context is on.</p>
        <p v-if="report.symbol_index" class="s-desc">Symbol index: {{ exact(report.symbol_index.declarations) }} declarations in {{ exact(report.symbol_index.files) }} code files{{ report.symbol_index.complete ? '' : ', still being built' }}. Used by code search and change-impact hints.</p>
        <p v-if="report.synthesis.partial != null" class="s-desc">
          {{ report.synthesis.partial ? 'Partial synthesis coverage' : 'Full synthesis input coverage' }}<template v-if="report.synthesis.supplied_files != null && report.synthesis.indexed_files != null"> · {{ count(report.synthesis.supplied_files) }} of {{ count(report.synthesis.indexed_files) }} indexed files supplied at synthesis</template>.
        </p>
        <details v-if="report.architecture">
          <summary>Project map and gaps</summary>
          <p class="s-desc">{{ report.architecture.summary }}</p>
          <ul class="paths"><li v-for="gap in report.architecture.gaps" :key="gap">{{ gap }}</li></ul>
        </details>
      </div>
    </div>
    <div v-if="report && evidencePath" class="s-row overview">
      <button ref="backButton" type="button" class="btn btn-secondary" @click="goBack">Back to results</button>
      <div class="s-row-text entry">
        <div class="s-label">Change impact · <b class="path">{{ evidencePath }}</b></div>
        <p class="s-desc" role="status">{{ count(impact.citations) }} citing {{ impact.citations === 1 ? 'record' : 'records' }} · {{ count(impact.review) }} need review including the index.</p>
        <p class="s-desc">{{ impact.citations ? 'Recheck the claims below if this file changes. Shared citations do not establish dependencies.' : 'No saved citations. This does not mean the file is unused. Check callers, configuration and tests before removing it.' }}</p>
        <template v-if="impact.related.length">
          <div class="s-label">Also cited in the same records</div>
          <ul class="paths"><li v-for="item in impact.related.slice(0, PAGE_SIZE)" :key="item.path"><span class="path">{{ item.path }}</span> · {{ count(item.citations) }} shared</li></ul>
          <p v-if="impact.related.length > PAGE_SIZE" class="s-desc">See each record’s source paths for the full list.</p>
        </template>
        <details v-if="impact.declarations.length">
          <summary>Recorded declarations ({{ count(impact.declarations.length) }})</summary>
          <ul class="paths"><li v-for="entry in impact.declarations" :key="entry.line">Line {{ entry.line }} · {{ freshness(entry.status) }} · <code>{{ entry.declaration }}</code></li></ul>
        </details>
      </div>
    </div>
    <div v-else-if="report" class="s-row overview">
      <input v-model="query" type="search" class="s-input filter" aria-label="Filter project understanding" placeholder="Filter text, status or paths" />
      <label><input v-model="reviewOnly" type="checkbox" /> Needs review ({{ count(reviewCount) }})</label>
      <p v-if="reviewOnly" class="s-desc">Check stale or unchecked records against their sources before relying on them. To regenerate the architecture, run <code>/understanding build</code> in Dial (uses a model).</p>
      <div v-if="suggestions.length" class="s-row-text entry">
        <div class="s-label">Suggested checks</div>
        <p class="s-desc">Inspect these paths first. Counts include matching claims and index entries that need review.</p>
        <ul class="paths"><li v-for="(item, index) in suggestions" :key="item.path">
          <button :id="`${id}-suggestion-${index}`" type="button" class="path-link path" :aria-label="`Review impact for ${item.path}`" @click="inspect(item.path, $event)">{{ item.path }}</button> · {{ count(item.review) }} to review
        </li></ul>
      </div>
    </div>
    <div v-else-if="!error" class="s-empty" role="status">{{ loading ? 'Checking freshness against current sources…' : 'Load the saved synthesis, findings, and source index.' }}</div>
  </SGroup>

  <SGroup v-for="group in matches" :key="group.key" :title="group.title">
    <template #aside>
      <span class="s-muted result-count">{{ needle || reviewOnly || evidencePath ? `${count(group.entries.length)} of ${count(group.total)}` : count(group.total) }}</span>
    </template>
    <div v-if="evidencePath && !group.entries.length" class="s-empty">{{ group.key === 'files' ? 'No index entry for this path.' : 'No citations in this group.' }}</div>
    <div v-else-if="!group.total" class="s-empty">
      {{ group.key === 'synthesis' ? 'No architecture synthesis has been saved yet.' : group.key === 'findings' ? 'No findings have been saved yet.' : 'No indexed files yet.' }}
    </div>
    <div v-else-if="!group.entries.length" class="s-empty">Nothing matches.</div>
    <div v-for="(entry, row) in display(group.entries, activePages[group.key])" :key="entry.key" class="s-row">
      <div class="s-row-text entry">
        <div class="s-label entry-title" :class="{ path: group.key === 'files' }"><b>{{ entry.title }}</b></div>
        <div v-if="entry.kind || entry.status || entry.sourceStatus" class="entry-meta">
          <span v-if="entry.kind" class="s-tag">{{ entry.kind }}</span>
          <span v-if="entry.status" class="s-tag" :class="{ ok: entry.status === 'fresh' }">{{ freshness(entry.status) }}</span>
          <span v-if="entry.sourceStatus && entry.sourceStatus !== entry.status" class="s-muted">Sources: {{ freshness(entry.sourceStatus) }}</span>
          <button v-if="entry.path && !evidencePath" :id="`${id}-file-${row}`" type="button" class="path-link" :aria-label="`Find citations for ${entry.path}`" @click="inspect(entry.path, $event)">Find citations</button>
        </div>
        <p v-if="entry.text" class="s-desc description">{{ entry.text }}</p>
        <p v-if="entry.invalidation" class="s-desc">Invalidated: {{ entry.invalidation }}</p>
        <p v-if="entry.missingSources" class="s-desc">{{ count(entry.missingSources) }} cited sources no longer available.</p>
        <details v-if="entry.sources?.length">
          <summary>{{ count(entry.sources.length) }} source {{ entry.sources.length === 1 ? 'path' : 'paths' }}</summary>
          <ul class="paths"><li v-for="(source, index) in entry.sources" :key="source.path" class="path">
            <button v-if="!evidencePath" :id="`${id}-${group.key}-${row}-${index}`" type="button" class="path-link" :aria-label="`Inspect citations and index for ${source.path}`" @click="inspect(source.path, $event)">{{ source.path }}</button>
            <template v-else>{{ source.path }}</template>
          </li></ul>
        </details>
        <details v-if="entry.outline"><summary>Source outline</summary><pre class="outline">{{ entry.outline }}</pre></details>
      </div>
    </div>
    <div v-if="group.entries.length > PAGE_SIZE" class="s-row pagination">
      <span class="s-muted">{{ count(activePages[group.key] * PAGE_SIZE + 1) }}–{{ count(Math.min((activePages[group.key] + 1) * PAGE_SIZE, group.entries.length)) }} of {{ count(group.entries.length) }}</span>
      <button type="button" class="btn btn-secondary" :aria-label="`Previous ${group.title.toLowerCase()} page`" :disabled="!activePages[group.key]" @click="activePages[group.key]--">Previous</button>
      <button type="button" class="btn btn-secondary" :aria-label="`Next ${group.title.toLowerCase()} page`" :disabled="(activePages[group.key] + 1) * PAGE_SIZE >= group.entries.length" @click="activePages[group.key]++">Next</button>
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
.path-link { background: none; border: none; padding: 0; font: inherit; color: inherit; cursor: pointer; text-decoration: underline; overflow-wrap: anywhere; text-align: start; }
.paths { margin: var(--space-xs) 0; padding-inline-start: var(--space-lg-xl); }
.outline { white-space: pre-wrap; max-height: 180px; overflow: auto; margin: var(--space-xs) 0 0; }
details { margin-top: 5px; color: var(--text-muted); }
summary { cursor: pointer; }
.pagination { justify-content: end; }
.problem { color: var(--danger); overflow-wrap: anywhere; }
</style>
