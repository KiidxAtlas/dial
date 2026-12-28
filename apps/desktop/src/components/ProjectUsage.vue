<script setup lang="ts">
import { computed, ref, watch } from "vue";
import ErrorNotice from "./ErrorNotice.vue";
import { trackReadableOverflow } from '../scrollFade';
import { formatTps } from "../turnProgress";
import { costLabel, count, engineCall, readable, usd } from "../engineTools";
import { providerName } from "../modelName";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SSegmented from "./settings/SSegmented.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { useProjectPage, type ProjectPageProps } from "./projectPage";

const props = defineProps<ProjectPageProps>();
const emit = defineEmits<{ providers: [] }>();
const range = ref("7d");
const limitsError = ref("");
const statsError = ref("");
function fetchOverview() {
  return [engineCall<{ providers: unknown[] }>("usage"), engineCall("get_session_stats")] as const;
}
// The range affects only history. Reuse the current refresh even if it is still in flight.
let overview: ReturnType<typeof fetchOverview>;
const { data, load, run, page, loading } = useProjectPage(props, latest => {
  overview = fetchOverview();
  return loadHistory(latest);
});
async function loadHistory(latest: () => boolean) {
  const [limits, session, stats] = await Promise.allSettled([...overview, engineCall("stats", { range: range.value })]);
  if (!latest()) return;
  const providerLimits = limits.status === "fulfilled" && Array.isArray(limits.value?.providers) ? limits.value : null;
  limitsError.value = limits.status === "rejected" ? readable(limits.reason)
    : providerLimits ? "" : "The engine did not return provider limits.";
  statsError.value = stats.status === "rejected" ? readable(stats.reason) : "";
  data.value = {
    limits: providerLimits,
    session: session.status === "fulfilled" ? session.value : null,
    stats: stats.status === "fulfilled" ? stats.value : null,
  };
}

const modelUsage = ref<HTMLElement | null>(null);
const toolUsage = ref<HTMLElement | null>(null);
for (const region of [modelUsage, toolUsage]) {
  watch(region, (el, _, cleanup) => {
    if (el) cleanup(trackReadableOverflow(el));
  }, { flush: 'post' });
}
interface Limit { id: string; label: string; amount: { used_fraction: number; remaining: number; unit: string }; window?: { resets_at_ms?: number | null; label?: string } }
const providers = computed<{ provider: string; plan?: string; error?: string | null; limits: Limit[] }[]>(() =>
  (data.value?.limits?.providers ?? []).map((p: any) => ({ provider: p.provider, plan: p.plan, error: p.error, limits: p.report?.limits ?? [] })),
);
function resets(ms?: number | null) {
  if (!ms) return "";
  const mins = Math.max(0, Math.round((ms - Date.now()) / 60000));
  return mins < 60 ? `resets in ${mins}m` : mins < 48 * 60 ? `resets in ${Math.round(mins / 60)}h` : `resets ${new Date(ms).toLocaleDateString()}`;
}
const session = computed(() => {
  const s = data.value?.session;
  if (!s) return null;
  const m = s.metrics ?? {};
  const cost = s.usage?.total?.all ? costLabel(s.usage.total.all) : { value: usd(s.observed_cost ?? s.cost), note: "" };
  return [
    ["Messages", count(s.messages)],
    ["Input", count(m.prompt_tokens)],
    ["Output", count(m.output_tokens)],
    ["Cached", count(m.cached_tokens)],
    ["Cost", cost.value, cost.note],
  ];
});
const report = computed(() => data.value?.stats?.report ?? null);
const overall = computed(() => {
  const r = report.value;
  if (!r) return [];
  const o = r.overall ?? {};
  const s = r.sessions ?? {};
  const cost = costLabel(o);
  return [
    ["Requests", count(o.requests)],
    ["Input tokens", count(o.input)],
    ["Output tokens", count(o.output)],
    ["Cache hit", o.cache_rate != null ? `${Math.round(o.cache_rate)}%` : "—"],
    ["Chats", count(s.sessions)],
    ["Tool calls", count(s.tool_calls)],
    ["Cost", cost.value, cost.note],
    ["Request errors", o.error_rate != null ? `${o.error_rate.toFixed(1)}%` : "—"],
  ];
});
/** Nothing recorded for the range: one sentence instead of a grid of dashes. */
const noUsage = computed(() => !report.value || (!report.value.overall?.requests && !report.value.sessions?.sessions));
const daily = computed<{ day: string; requests: number }[]>(() => report.value?.daily ?? []);
const dayMax = computed(() => Math.max(1, ...daily.value.map((d) => d.requests)));
const models = computed<any[]>(() => (report.value?.by_model ?? []).slice(0, 6));
const tools = computed<any[]>(() => (report.value?.by_tool ?? []).slice(0, 8));
const RANGES = [{ value: "1d", label: "1d" }, { value: "7d", label: "7d" }, { value: "30d", label: "30d" }, { value: "", label: "All" }];
function setRange(r: string) {
  if (r === range.value) return;
  range.value = r;
  void run(loadHistory);
}
</script>

<template>
  <ProjectToolPage which="usage" v-bind="page">
    <SGroup v-if="limitsError" title="Provider plan limits">
      <ErrorNotice title="Could not load provider limits" :error="limitsError" :busy="loading" @retry="load" />
    </SGroup>
    <SGroup v-else-if="!providers.length" title="Provider plan limits">
      <SRow label="No provider limits to show" :description="snap.model?.provider === 'antigravity-cli' ? 'Antigravity CLI sign-in doesn’t share plan limits with Dial.' : undefined">
        <button class="btn btn-secondary" @click="emit('providers')">Open Providers</button>
      </SRow>
    </SGroup>
    <SGroup v-for="p in providers" :key="p.provider" :class="{ cap: providerName(p.provider) === p.provider }" :title="providerName(p.provider)" :description="p.plan">
      <div v-if="p.error" class="s-card-pad bad small">{{ p.error }}</div>
      <div v-else-if="!p.limits.length" class="s-empty">No limits reported.</div>
      <SRow v-for="l in p.limits" :key="l.id" :label="l.label">
        <template #below-text>
          <div class="meter"><i :style="{ width: `${Math.min(100, (l.amount.used_fraction ?? 0) * 100)}%` }" :class="{ hot: l.amount.used_fraction > 0.8 }" /></div>
        </template>
        <span class="s-muted small">{{ Math.round((l.amount.used_fraction ?? 0) * 100) }}% used <template v-if="resets(l.window?.resets_at_ms)">· {{ resets(l.window?.resets_at_ms) }}</template></span>
      </SRow>
    </SGroup>
    <SGroup v-if="session" title="This chat" plain>
      <div class="cards">
        <div v-for="[k, v, note] in session" :key="k" class="card"><span class="s-muted">{{ k }}</span><b>{{ v }}</b><span v-if="note" class="s-muted small">{{ note }}</span></div>
      </div>
    </SGroup>
    <SGroup title="All projects" plain>
      <template #aside><SSegmented :model-value="range" :options="RANGES" label="Usage range" @update:model-value="setRange" /></template>
      <ErrorNotice v-if="statsError" title="Could not load usage history" :error="statsError" :busy="loading" @retry="load" />
      <p v-else-if="noUsage" class="s-empty">No requests recorded in this period. <button v-if="range" type="button" class="s-link" @click="setRange('')">Show all time</button></p>
      <div v-else class="cards">
        <div v-for="[k, v, note] in overall" :key="k" class="card"><span class="s-muted">{{ k }}</span><b>{{ v }}</b><span v-if="note" class="s-muted small">{{ note }}</span></div>
      </div>
      <div v-if="daily.length > 1" class="chart" :title="'Requests per day'">
        <div v-for="d in daily" :key="d.day" class="bar" :style="{ height: `${(d.requests / dayMax) * 100}%` }" :title="`${d.day}: ${d.requests} requests`" />
      </div>
      <div v-if="models.length" ref="modelUsage" class="scroll-x usage-table" role="region" aria-label="Model usage">
      <table class="table">
        <thead><tr><th>Model</th><th>Requests</th><th>Input</th><th>Output</th><th>End-to-end speed</th></tr></thead>
        <tbody>
          <tr v-for="m in models" :key="m.key"><td class="mono">{{ m.label }}</td><td>{{ count(m.requests) }}</td><td>{{ count(m.input) }}</td><td>{{ count(m.output) }}</td><td>{{ formatTps(m.tokens_per_second) || '—' }}</td></tr>
        </tbody>
      </table>
      </div>
      <div v-if="tools.length" ref="toolUsage" class="scroll-x usage-table" role="region" aria-label="Tool usage">
      <table class="table">
        <thead><tr><th>Tool</th><th>Calls</th><th title="Commands that exited nonzero or checks that reported a failure">Command/check findings</th><th>Execution failures</th><th>Unclassified errors</th><th title="Calls refused before running: arguments that did not fit, or an unknown tool">Bad arguments</th><th title="Calls Dial repaired (renamed fields, fixed types) before running them">Repaired</th><th>Avg time</th></tr></thead>
        <tbody>
          <tr v-for="t in tools" :key="t.tool"><td class="mono">{{ t.tool }}</td><td>{{ count(t.calls) }}</td><td>{{ count(t.error_breakdown?.command_or_check) }}</td><td>{{ count(t.error_breakdown?.execution_failure) }}</td><td>{{ count(t.error_breakdown?.unclassified) }}</td><td>{{ count(t.error_breakdown?.bad_args) }}</td><td>{{ count(t.repaired) }}</td><td>{{ ((t.avg_ms ?? 0) / 1000).toFixed(1) }}s</td></tr>
        </tbody>
      </table>
      </div>
    </SGroup>
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
<style scoped>
.meter { height: 6px; margin-top: var(--space-xs-sm); border-radius: 999px; background: var(--hover); overflow: hidden; }
.meter i { display: block; height: 100%; background: var(--accent); border-radius: inherit; }
.meter i.hot { background: var(--warning); }
.cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(120px, 1fr)); gap: var(--space-sm); margin-bottom: var(--space-md-lg); }
.card { display: flex; flex-direction: column; gap: var(--space-xxs); padding: var(--space-sm-md) var(--space-md); border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--surface); font-size: var(--text-sm); }
.card b { font-size: var(--text-lg); font-weight: 600; }
.chart { display: flex; align-items: flex-end; gap: var(--space-xxs); height: 64px; margin-bottom: var(--space-md-lg); }
.chart .bar { flex: 1; min-height: 2px; background: color-mix(in srgb, var(--accent) 70%, transparent); border-radius: 2px 2px 0 0; }
.usage-table { min-width: 0; overflow-x: auto; }
.table { width: 100%; border-collapse: collapse; margin-bottom: var(--space-md-lg); font-size: var(--text-sm); }
.table th { text-align: left; font-weight: 500; color: var(--text-faint); padding: var(--space-xs) var(--space-sm) var(--space-xs-sm) 0; border-bottom: 1px solid var(--border); }
.table td { padding: 5px 8px 5px 0; border-bottom: 1px solid var(--border); }
</style>
