<script setup lang="ts">
import { computed } from "vue";
import { liveActivity, progressCounts, progressCountsLabel, progressFraction, routineGroups, runActivity, runFiles, runHeadline, runImages, runOutcomes, runSummary, structuredSummary, turnSummary, type RunItem, type ToolRun } from "../toolFolds";
import FileChips from "./FileChips.vue";
import { reviewGroups, type Review } from '../turnReview';
import { relativeTo } from '../paths';
import { reviewSelection, showDiff } from '../workspace';
import { runItemKey, toggle, ui } from "../ui";
import ReceivedRow from "./ReceivedRow.vue";
import FindText from "./FindText.vue";
import Icon from "./Icon.vue";
import ToolRow from "./ToolRow.vue";
import GeneratedImage from "./GeneratedImage.vue";
import type { TextMatch } from '../chatFind';
import ReasoningDisclosure from './ReasoningDisclosure.vue';

/** A burst of tool calls on one line, with the coordination messages and status lines that
 * arrived among them. A single call or message shows as its own row; several show a summary
 * that updates in place while they run, with the files they changed and the images they made
 * beneath it. Opening the line lists every row. */
const props = defineProps<{ run: ToolRun; review?: Review; root: string; open: boolean; session: string | null; keyPrefix?: string; match: number; occurrence?: TextMatch; stalled?: boolean; previewReasoning: boolean; reasoningOpen: (index: number) => boolean }>();
const rowKey = (item: RunItem) => runItemKey(props.session, item, props.keyPrefix);
const emit = defineEmits<{ toggle: [run: ToolRun, event: MouseEvent]; toggleThought: [index: number] }>();

const turn = computed(() => props.review?.tracking?.changeset?.checkpoint_turn ?? null);
function inspect(path: string) {
  const review = props.review;
  const relative = (file: string) => relativeTo(props.root, file);
  if (!review) return showDiff(relative(path));
  const paths = reviewGroups(review, turnSummary(review).files).flatMap(group => group.files.map(file => file.path));
  const target = paths.find(file => relative(file) === relative(path));
  // A reverted intermediate change can be absent from the settled review. Keep
  // its checkpoint, but don't displace the selected file in the review list.
  showDiff(target ?? relative(path), turn.value, target ? reviewSelection(review, paths) : null);
}
const raw = computed(() => runActivity(props.run));
/** The engine went away mid-call: the call will never report back, so stop the spinner. */
const interrupted = computed(() => !!props.stalled && raw.value.running);
const activity = computed(() => (interrupted.value ? { ...raw.value, running: false } : raw.value));
const drafts = computed(() => activity.value.running
  ? props.run.tools.filter(tool => tool.state === 'running' && tool.editPreview)
  : []);
const summary = computed(() => runSummary(props.run));
const outcomes = computed(() => runOutcomes(props.run));
const images = computed(() => runImages(props.run));
const files = computed(() => runFiles(props.run, props.root));
/** While calls run, the line names the phase ("Reading…", "Editing…"); once done, what was done, weightiest
 *  first and short enough for one line (the full list is in the tooltip and the open run). */
const headline = computed(() => {
  if (interrupted.value) return `Interrupted · ${runHeadline(props.run)}`;
  if (!activity.value.running) return runHeadline(props.run);
  return activity.value.current.editPreview ? 'Drafting changes…' : liveActivity(activity.value.current);
});
const progress = computed(() => {
  const line = activity.value.running && activity.value.current.progress;
  return line && !structuredSummary(line) ? line : null;
});
/** "8 of 12 tests passed" in the running call's progress line, as a fraction for a bar. */
const fraction = computed(() => progressFraction(progress.value));
/** Test results in that line, so the bar shows passed and failed apart from what is still to run. */
const counts = computed(() => (activity.value.running && activity.value.current.check ? progressCounts(progress.value) : null));
const pct = (n: number, total: number) => `${(n / total) * 100}%`;
const tone = computed(() => (interrupted.value ? "unknown" : activity.value.running ? "running" : outcomes.value.some(o => o.tone === "failed") ? "mixed" : activity.value.unknown || outcomes.value.some(o => o.tone === "neutral") ? "unknown" : "succeeded"));
const only = computed(() => (props.run.items.length === 1 ? props.run.items[0] : null));
const messages = computed(() => props.run.items.filter((item) => item.entry.kind === "received").length);
const reasoning = computed(() => props.run.items.filter(({ entry }) => entry.kind === "assistant" && entry.reasoning).length);
const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
const contents = computed(() =>
  [props.run.tools.length && count(props.run.tools.length, "tool call"), reasoning.value && "reasoning", messages.value && count(messages.value, "message")].filter(Boolean).join(", "),
);
const hit = (item: RunItem) => (props.occurrence?.entry === item.index ? props.occurrence : undefined);
// Activity is the full log. In chat, reveal a tucked-away call automatically
// when find or the turn's evidence link targets it.
const sections = computed(() => props.keyPrefix
  ? [{ start: 0, items: props.run.items, label: undefined }]
  : routineGroups(props.run));
const groups = computed(() => sections.value.map(({ start, items, label }) => {
  const key = `${props.run.key}:section:${items[0].index}`;
  const matched = !!label && items.some(item => item.index === props.match);
  const open = !label || matched || ui.expanded.has(key) || items.some(item => ui.expanded.has(rowKey(item)));
  return { start, key, label, matched, open, items: open ? items : [] };
}));
function toggleGroup(group: typeof groups.value[number]) {
  if (!group.open) ui.expanded.add(group.key);
  else {
    ui.expanded.delete(group.key);
    for (const item of group.items) ui.expanded.delete(rowKey(item));
  }
}
/** Calls Dial requested together in one model response: each member but the last draws the
 *  line down to the next one's dot. Membership is independent of outcome. */
const batched = computed(() => {
  const items = props.run.items;
  const batchOf = (i: number) => { const e = items[i]?.entry; return e?.kind === "tool" ? e.batch : undefined; };
  const linked = new Set<number>();
  for (let i = 0; i + 1 < items.length; i++) {
    const b = batchOf(i);
    if (b !== undefined && b === batchOf(i + 1)) linked.add(i);
  }
  return linked;
});
const inBatch = (i: number) => batched.value.has(i) || batched.value.has(i - 1);
</script>

<template>
  <template v-if="only?.entry.kind === 'tool' && !activity.running && !interrupted">
    <ToolRow
      :tool="only.entry"
      :turn="turn"
      @inspect="inspect"
      @toggle="emit('toggle', run, $event)"
      :standalone="!keyPrefix"
      :open-key="rowKey(only)"
      :rerun="run.reruns.has(only.entry.key)"
      :occurrence="hit(only)"
      :data-entry="run.start"
      :class="{ 'current-match': match === run.start }"
    />
    <FileChips v-if="files.length" class="previews" :files="files" :turn="turn" :inspect="inspect" :root="root" />
  </template>
  <ReceivedRow
    v-else-if="only?.entry.kind === 'received'"
    :entry="only.entry"
    :open-key="rowKey(only)"
    :highlighted="match === run.start"
    :occurrence="hit(only)"
    :data-entry="run.start"
    :class="{ 'current-match': match === run.start }"
  />
  <div v-else class="run" :class="[tone, { open }]">
    <button
      class="line"
      :aria-expanded="open"
      :title="`${open ? 'Hide' : 'Show'} ${contents} (⌥-click: all)`"
      @click="emit('toggle', run, $event)"
    >
      <span class="status" aria-hidden="true">
        <span v-if="activity.running" class="spinner" />
        <Icon v-else-if="tone === 'succeeded'" name="check" :size="12" />
        <Icon v-else-if="tone === 'mixed'" name="cross" :size="12" />
        <span v-else class="dot" />
      </span>
      <span class="details">
        <span class="summary" aria-live="polite" :title="summary">{{ headline }}</span>
        <span v-if="activity.running && counts" class="meter results" aria-hidden="true">
          <span class="passed" :style="{ width: pct(counts.passed, counts.total) }" />
          <span v-if="counts.skipped" :style="{ width: pct(counts.skipped, counts.total) }" />
          <span class="failed" :style="{ width: pct(counts.failed, counts.total) }" />
        </span>
        <span v-else-if="activity.running && fraction !== null" class="meter" aria-hidden="true"><span :style="{ width: `${Math.round(fraction * 100)}%` }" /></span>
        <span v-if="activity.running && counts" class="current truncate" :class="{ failing: counts.failed > 0 }" :title="activity.current.progress ?? undefined">{{ progressCountsLabel(counts) }}</span>
        <span v-else-if="progress" class="current truncate">{{ progress }}</span>
        <span v-if="reasoning || activity.unknown || outcomes.length" class="outcomes">
          <span v-if="reasoning" class="badge">Reasoning</span>
          <span v-if="activity.unknown" class="badge">{{ activity.unknown }} unknown</span>
          <span v-for="outcome in outcomes" :key="outcome.kind" class="badge" :class="outcome.tone">{{ outcome.label }}</span>
        </span>
      </span>
      <Icon class="chevron" name="chevronRight" :size="12" />
    </button>

    <div v-if="drafts.length" class="drafts" role="region" aria-label="Draft changes, not applied" tabindex="0">
      <small>Draft · not applied</small>
      <pre v-for="tool in drafts" :key="tool.key" class="mono">{{ tool.editPreview }}</pre>
    </div>

    <div v-if="files.length || (!open && images.length)" class="previews">
      <FileChips v-if="files.length" :files="files" :turn="turn" :inspect="inspect" :root="root" />
      <div v-if="!open && images.length" class="thumbs">
        <GeneratedImage v-for="path in images" :key="path" :path="path" compact />
      </div>
    </div>

    <Transition name="expand">
      <div v-if="open" class="body">
        <div class="calls">
          <template v-for="group in groups" :key="group.key">
            <button v-if="group.label" class="routine" :aria-expanded="group.open" :disabled="group.matched" @click="toggleGroup(group)">
              <Icon name="chevronRight" :size="12" />{{ group.label }}
            </button>
            <div
              v-for="(item, i) in group.items"
              :key="item.entry.kind === 'tool' ? item.entry.key : item.index"
              class="call"
              :class="{ 'current-match': match === item.index, batched: inBatch(group.start + i), 'batch-link': i + 1 < group.items.length && batched.has(group.start + i) }"
              :data-entry="item.index"
            >
              <ToolRow v-if="item.entry.kind === 'tool'" :tool="item.entry" :turn="turn" @inspect="inspect" @toggle="toggle(rowKey(item))" :open-key="rowKey(item)" :stalled="interrupted" :rerun="run.reruns.has(item.entry.key)" :occurrence="hit(item)" />
              <ReceivedRow
                v-else-if="item.entry.kind === 'received'"
                :entry="item.entry"
                :open-key="rowKey(item)"
                :highlighted="match === item.index"
                :occurrence="hit(item)"
              />
              <div v-else-if="item.entry.kind === 'assistant'" class="work-note" :class="{ abandoned: item.entry.abandoned }">
                <ReasoningDisclosure v-if="item.entry.reasoning" :text="item.entry.reasoning"
                  :open="reasoningOpen(item.index)" :preview="previewReasoning"
                  :match="hit(item)?.field === 'reasoning' ? hit(item) : undefined" @toggle="emit('toggleThought', item.index)" />
              </div>
              <p v-else class="note"><FindText v-if="hit(item)" :text="item.entry.message" :match="hit(item)!" /><template v-else>{{ item.entry.message }}</template></p>
            </div>
          </template>
        </div>
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.run {
  --tone: var(--text-muted);
}
.run.mixed { --tone: var(--danger); }
.run.unknown { --tone: var(--text-faint); }
.run.running { --tone: var(--accent); }
.line {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: start;
  gap: var(--space-sm);
  max-width: 100%;
  margin-left: -8px;
  padding: var(--space-xs) var(--space-sm-md) var(--space-xs) var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
  text-align: left;
  transition: background var(--dur-base) var(--ease), color var(--dur-base) var(--ease);
}
.run.open > .line { background: color-mix(in srgb, var(--hover) 70%, transparent); }
.run.mixed > .line { background: color-mix(in srgb, var(--danger) 6%, transparent); }
.run > .line:hover { background: var(--hover); color: var(--text); }
.line:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 1px; }
.status {
  display: grid;
  margin-top: max(0px, (1lh - 16px) / 2);
  place-items: center;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  color: var(--tone);
  background: color-mix(in srgb, var(--tone) 14%, transparent);
  transition: background var(--dur-slow) var(--ease), color var(--dur-slow) var(--ease);
}
.status .spinner { width: 10px; height: 10px; }
.status .dot { width: 6px; height: 6px; border-radius: 50%; background: var(--tone); }
/* Only the labels wrap; status and disclosure stay beside the first line. */
.details {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-xs) var(--space-sm);
}
.summary {
  flex: 0 1 auto;
  min-width: 0;
  overflow-wrap: anywhere;
  color: var(--text);
  font-weight: 560;
}
/* Work that went through is the quiet line between answers; work still running, failed or
   interrupted keeps the weight. */
.run.succeeded .summary {
  color: inherit;
  font-weight: 450;
}
.outcomes { display: flex; flex-wrap: wrap; gap: 3px 6px; min-width: 0; }
.badge {
  overflow-wrap: anywhere;
  padding: 0 var(--space-xs-sm);
  border-radius: 999px;
  font-size: var(--text-xs);
  line-height: 17px;
  color: var(--text-muted);
  background: var(--hover);
  font-variant-numeric: tabular-nums;
}
.badge.failed {
  color: var(--danger);
  background: color-mix(in srgb, var(--danger) 10%, transparent);
  font-weight: 600;
}
.badge.passed {
  color: var(--success);
  background: color-mix(in srgb, var(--success) 10%, transparent);
}
.current {
  flex: 0 1 auto;
  min-width: 0;
  font-size: var(--text-sm);
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
}
.current.failing { color: var(--danger); }
/* Show a bar only when the call reports measurable progress. */
.meter {
  flex: none;
  width: 48px;
  height: 3px;
  border-radius: 2px;
  overflow: hidden;
  background: var(--border);
}
.meter span {
  display: block;
  height: 100%;
  background: var(--text-muted);
  transition: width var(--dur-base) var(--ease);
}
.meter.results { display: flex; }
.meter.results span { flex: none; }
.meter .passed { background: var(--success); }
.meter .failed { background: var(--danger); }
.meter:not(.results) span { background: var(--accent); }
.chevron {
  margin-top: max(0px, (1lh - 12px) / 2);
  color: var(--text-faint);
  opacity: 0.45;
  transition: opacity var(--dur-base) var(--ease), transform var(--dur-slow) var(--ease);
}
.line:hover .chevron, .line:focus-visible .chevron, .run.open > .line .chevron { opacity: 1; }
.run.open > .line .chevron { transform: rotate(90deg); }

.drafts {
  margin: var(--space-xs) 0 var(--space-xs) var(--space-lg);
  padding: var(--space-xs) var(--space-sm);
  border-left: 2px solid var(--accent);
  background: var(--hover);
  font-size: var(--text-sm);
  max-height: 10lh;
  overflow: auto;
}
.drafts:focus-visible { outline: 1px solid var(--focus-border); }
.drafts small { color: var(--text-muted); }
.drafts pre { margin: var(--space-xs) 0; white-space: pre-wrap; overflow-wrap: anywhere; }

.previews {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-sm);
  margin: var(--space-xs-sm) 0 var(--space-xxs) var(--space-lg);
  animation: rise var(--dur-slow) var(--ease) both;
}
.thumbs { display: flex; flex-wrap: wrap; gap: var(--space-sm); }
.routine {
  color: var(--text-muted);
  font-size: var(--text-sm);
  display: inline-flex;
  align-self: flex-start;
  align-items: center;
  gap: var(--space-sm);
  padding: var(--space-xs) var(--space-sm);
  border-radius: var(--radius-sm);
}
.routine:hover { background: var(--hover); color: var(--text); }
.routine[aria-expanded="true"] :deep(svg) { transform: rotate(90deg); }

.body {
  display: grid;
  grid-template-rows: 1fr;
}
.calls {
  min-height: 0;
  overflow: hidden;
  display: flex;
  flex-direction: column;
  gap: var(--space-xs);
  margin: 4px 0 0 7px;
  padding: var(--space-xs) 0 var(--space-xxs) var(--space-md-lg);
  border-left: 1px solid var(--border-strong);
}
.run.running .calls { border-left-color: color-mix(in srgb, var(--accent) 40%, var(--border)); }
/* Batches join dots with a neutral line until the run succeeds. The dot sits
   8px in (head margin -8px, padding 8px, half the 16px status) and is centered in the head's
   first line (4px padding, then the taller of the status and one label line); the line runs
   from this dot to the next call's dot, past the 4px gap between calls. */
.call.batched { position: relative; }
.call.batched :deep(.head) { position: relative; z-index: 1; }
.call.batch-link::before {
  content: "";
  position: absolute;
  left: 7px;
  top: calc(4px + max(16px, 1lh) / 2);
  font-size: var(--text-ui);
  width: 2px;
  height: calc(100% + 4px);
  background: var(--border-strong);
  border-radius: 1px;
  pointer-events: none;
}
.run.succeeded .batch-link::before { background: var(--success); }
.note {
  margin: 0;
  padding: var(--space-xxs) 0;
  font-size: var(--text-sm);
  color: var(--text-faint);
  overflow-wrap: anywhere;
  user-select: text;
  -webkit-user-select: text;
}
/* Reasoning-only disclosure between calls. */
.work-note {
  padding: var(--space-xxs) 0 var(--space-xs);
  color: var(--text-muted);
  font-size: var(--text-sm);
  user-select: text;
  -webkit-user-select: text;
}
.work-note.abandoned { opacity: .6; }
.call.current-match,
.tool.current-match,
.received.current-match {
  border-radius: var(--radius-sm);
  box-shadow: inset 0 0 0 1px var(--accent);
  background: color-mix(in srgb, var(--accent) 7%, transparent);
}
.expand-enter-active, .expand-leave-active {
  transition: grid-template-rows var(--dur-slow) var(--ease-in-out), opacity var(--dur-base) var(--ease);
}
.expand-enter-from, .expand-leave-to { grid-template-rows: 0fr; opacity: 0; }
@media (prefers-reduced-motion: reduce) {
  .status .spinner { animation: none; }
  .previews { animation: none; }
  .expand-enter-active, .expand-leave-active { transition: none; }
}
</style>
