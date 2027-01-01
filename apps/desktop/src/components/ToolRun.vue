<script lang="ts">
/** When each running step was first seen, kept across remounts so its time does not restart. */
const stepSeen = new Map<string, number>();
</script>
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { showToast } from "../bridge";
import { engineCall } from "../engineTools";
import { liveHeadline, progressCounts, progressCountsLabel, plainSections, planUpdate, progressFraction, routineGroups, runActivity, runFiles, runHeadline, runImages, runOutcomes, runSummary, structuredSummary, toolTarget, turnSummary, waitsForJob, type RunItem, type ToolRun } from "../toolFolds";
import FileChips from "./FileChips.vue";
import { reviewGroups, type Review } from '../turnReview';
import { relativeTo } from '../paths';
import { reviewSelection, showDiff } from '../workspace';
import { runItemKey, toggle, ui } from "../ui";
import ReceivedRow from "./ReceivedRow.vue";
import WorkNotice from './WorkNotice.vue';
import { linkedPath } from '../linkedPath';
import { formatElapsed } from '../turnProgress';
import Icon from "./Icon.vue";
import Reveal from './Reveal.vue';
import ToolRow from "./ToolRow.vue";
import SearchEvidence from './SearchEvidence.vue';
import { researchEvidence } from '../webSearch';
import CommandFailure from './CommandFailure.vue';
import GeneratedImage from "./GeneratedImage.vue";
import type { TextMatch } from '../chatFind';
import type { ToolEntry } from '../types';
import ReasoningDisclosure from './ReasoningDisclosure.vue';

/** A burst of tool calls on one line, with the coordination messages and status lines that
 * arrived among them. A single call or message shows as its own row; several show a summary
 * that updates in place while they run, with the files they changed and the images they made
 * beneath it. Opening the line lists every row. */
const props = defineProps<{ run: ToolRun; review?: Review; root: string; open: boolean; session: string | null; keyPrefix?: string; /** Inside the turn's work: `flat` lists the calls without a line of their own, `live` shows only the running call's controls. */ mode?: 'flat' | 'live'; /** The turn went on to answer, so calls that failed on the way are routine. */ answered?: boolean; /** The plan's steps are listed around these calls. */ planned?: boolean; match: number; occurrence?: TextMatch; stalled?: boolean; previewReasoning: boolean; reasoningOpen: (index: number) => boolean }>();
const rowKey = (item: RunItem) => runItemKey(props.session, item, props.keyPrefix);
const emit = defineEmits<{ toggle: [run: ToolRun, event: MouseEvent]; toggleThought: [index: number] }>();

const shown = computed(() => props.mode === 'flat' || (props.open && !props.mode));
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
/** Offered once a command has run for a while, so quick commands do not flash a control. */
const BACKGROUND_OFFER_MS = 5000;
const runningCommand = computed(() => {
  const { running, current } = activity.value;
  return running && current.activity === 'run' ? current.key : null;
});
const offerBackground = ref(false);
const movingToBackground = ref(false);
let offerTimer: ReturnType<typeof setTimeout> | undefined;
watch(runningCommand, (key) => {
  clearTimeout(offerTimer);
  offerBackground.value = false;
  movingToBackground.value = false;
  if (key) offerTimer = setTimeout(() => { offerBackground.value = true; }, BACKGROUND_OFFER_MS);
}, { immediate: true });
onBeforeUnmount(() => clearTimeout(offerTimer));
/** The engine confirms the request, not the move: the row settles when the call returns. */
async function moveToBackground() {
  const key = runningCommand.value;
  if (!key || movingToBackground.value) return;
  movingToBackground.value = true;
  try {
    await engineCall("background_command", props.session ? { session_id: props.session } : {}, props.root);
  } catch (error) {
    if (runningCommand.value !== key) return;
    movingToBackground.value = false;
    showToast(String(error));
  }
}
/** Shown once a step is long enough to wonder about. Counted from when this window first saw the
 *  step running, since the engine does not report a start time for each call. */
const LONG_STEP_SECS = 10;
const stepSecs = ref(0);
watch(() => (activity.value.running ? `${props.session ?? ''}\0${activity.value.current.key}` : null), (key, _, onCleanup) => {
  stepSecs.value = 0;
  if (!key) return;
  if (!stepSeen.has(key)) {
    if (stepSeen.size >= 64) stepSeen.delete(stepSeen.keys().next().value!);
    stepSeen.set(key, Date.now());
  }
  const started = stepSeen.get(key)!;
  const tick = () => { stepSecs.value = (Date.now() - started) / 1000; };
  tick();
  const timer = setInterval(tick, 1000);
  onCleanup(() => clearInterval(timer));
}, { immediate: true });
const drafts = computed(() => activity.value.running
  ? props.run.tools.filter(tool => tool.state === 'running' && tool.editPreview)
  : []);
/** A draft's lines with their diff role, so additions and removals read at a glance. The marker
 *  and the rest of each line render separately, but their text (newlines included) still joins
 *  to exactly the engine's preview. */
function draftLines(text: string) {
  const lines = text.split('\n');
  return lines.map((line, i) => {
    const tone = line.startsWith('@@') ? 'hunk' : line.startsWith('+') ? 'add' : line.startsWith('-') ? 'del' : '';
    const mark = tone === 'add' || tone === 'del' || line.startsWith(' ') ? line[0] : '';
    return { tone, mark, text: line.slice(mark.length) + (i < lines.length - 1 ? '\n' : '') };
  });
}
/** "src/a/File.vue" → name "File.vue", dir "src/a". */
const fileName = (path: string) => path.slice(path.lastIndexOf('/') + 1) || path;
const dirName = (path: string) => path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '';
/** Follow the newest drafted lines unless the reader scrolled up to look at earlier ones. */
const draftView = ref<HTMLElement | null>(null);
let followDraft = true;
function onDraftScroll() {
  const el = draftView.value;
  if (el) followDraft = el.scrollHeight - el.scrollTop - el.clientHeight < 32;
}
watch(() => [draftView.value, drafts.value.map(tool => tool.editPreview).join('\0')], () => {
  if (!drafts.value.length) followDraft = true;
  else if (followDraft && draftView.value) draftView.value.scrollTop = draftView.value.scrollHeight;
}, { flush: 'post' });
const summary = computed(() => runSummary(props.run));
// Only replace homogeneous completed lookups. Mixed work and active steps keep their normal headline.
const research = computed(() => !props.keyPrefix && !activity.value.running && !interrupted.value
  && props.run.tools.length > 1 && props.run.tools.every(t => t.activity === 'webSearch')
  ? researchEvidence(props.run.tools) : null);
// Never push a failure behind a success when the line wraps.
const outcomes = computed(() => runOutcomes(props.run).sort((a, b) =>
  Number(b.tone === 'failed') - Number(a.tone === 'failed')));
/** A closed run answers for its calls when one of their files is under the pointer. */
const linked = computed(() => linkedPath.value !== null && !props.open && !props.mode
  && props.run.tools.some(tool => tool.changedPaths.some(path => relativeTo(props.root, path) === linkedPath.value)));
const images = computed(() => runImages(props.run));
const files = computed(() => runFiles(props.run, props.root));
/** While calls run, the line names the phase ("Reading…", "Editing…"); once done, what was done, weightiest
 *  first and short enough for one line (the full list is in the tooltip and the open run). */
const headline = computed(() => {
  if (interrupted.value) return `Interrupted · ${runHeadline(props.run)}`;
  if (research.value) return `Web research · ${research.value.label}`;
  if (!activity.value.running) return runHeadline(props.run);
  return liveHeadline(props.run, activity.value.current);
});
/** The live line stays on one row: a long target gives way, the count of its peers does not. */
const live = computed(() => {
  const [, what, others] = /^(.*?)( · \d+ more running)?$/s.exec(headline.value) ?? [];
  return { what: what ?? headline.value, others: others ?? '' };
});
const progress = computed(() => {
  const line = activity.value.running && activity.value.current.progress;
  return line && !structuredSummary(line) ? line : null;
});
/** A wait's line goes on to the job's usual time and command, whose numbers are not progress. */
const jobParts = computed(() => (progress.value && waitsForJob(activity.value.current) ? progress.value.split(' · ') : null));
const measured = computed(() => jobParts.value?.[0] ?? progress.value);
/** "8 of 12 tests passed" in the running call's progress line, as a fraction for a bar. */
const fraction = computed(() => progressFraction(measured.value));
/** Test results in that line, so the bar shows passed and failed apart from what is still to run. */
const counts = computed(() => (activity.value.running && (activity.value.current.check || jobParts.value) ? progressCounts(measured.value) : null));
const jobDetail = computed(() => (counts.value ? jobParts.value?.slice(1) ?? [] : []).map(part => ` · ${part}`).join(''));
const pct = (n: number, total: number) => `${(n / total) * 100}%`;
/** A command or check that returned without a recorded result (see ToolRow's `unrecorded`). */
const unrecorded = (tool: ToolEntry) => (tool.activity === "run" || tool.activity === "verify") && tool.state === "succeeded" && !tool.outcome;
const tone = computed(() => (interrupted.value ? "unknown" : activity.value.running ? "running" : outcomes.value.some(o => o.tone === "failed") ? "mixed"
  : activity.value.unknown || outcomes.value.some(o => o.tone === "neutral") || props.run.tools.some(unrecorded) ? "unknown" : "succeeded"));
/** Activity keeps plan updates; beside the steps they moved, they repeat them. */
const items = computed(() => props.mode === 'flat' && props.planned
  ? props.run.items.filter(item => !planUpdate(item.entry) || item.index === props.match || ui.expanded.has(rowKey(item))) : props.run.items);
const only = computed(() => (items.value.length === 1 ? items.value[0] : null));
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
  ? [{ items: props.run.items, label: undefined }]
  : props.mode === 'flat' ? plainSections({ ...props.run, items: items.value }, !!props.answered) : routineGroups(props.run));
const groups = computed(() => sections.value.map(({ items, label }) => {
  const key = `${props.run.key}:section:${items[0].index}`;
  const matched = !!label && items.some(item => item.index === props.match);
  const open = !label || matched || ui.expanded.has(key) || items.some(item => ui.expanded.has(rowKey(item)) || (item.entry.kind === 'assistant' && props.reasoningOpen(item.index)));
  const linked = !open && linkedPath.value !== null && items.some(({ entry }) => entry.kind === 'tool'
    && entry.changedPaths.some(path => relativeTo(props.root, path) === linkedPath.value));
  return { key, label, matched, open, linked, items: open ? items : [], plain: props.mode === 'flat' && !label };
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
  const batchOf = (item?: RunItem) => item?.entry.kind === "tool" ? item.entry.batch : undefined;
  const linked = new Map<number, number>();
  for (let i = 0; i + 1 < items.length; i++) {
    const b = batchOf(items[i]);
    if (b !== undefined && b === batchOf(items[i + 1])) linked.set(items[i].index, items[i + 1].index);
  }
  return linked;
});
/** Rows drawn next to each other join; opened work can list a batch in two places. */
const joins = (items: RunItem[], i: number) => !!items[i + 1] && batched.value.get(items[i].index) === items[i + 1].index;
</script>

<template>
  <template v-if="!items.length" />
  <template v-else-if="mode !== 'live' && only?.entry.kind === 'tool' && !activity.running && !interrupted">
    <ToolRow
      :tool="only.entry"
      :turn="turn"
      @inspect="inspect"
      @toggle="emit('toggle', run, $event)"
      :standalone="!keyPrefix"
      :plain="mode === 'flat'"
      :open-key="rowKey(only)"
      :rerun="run.reruns.has(only.entry.key)"
      :recovered="run.recovered.has(only.entry.key)"
      :occurrence="hit(only)"
      :data-entry="run.start"
      :class="{ 'current-match': match === run.start }"
    />
  </template>
  <ReceivedRow
    v-else-if="mode !== 'live' && only?.entry.kind === 'received'"
    :entry="only.entry"
    :open-key="rowKey(only)"
    :highlighted="match === run.start"
    :occurrence="hit(only)"
    :data-entry="run.start"
    :class="{ 'current-match': match === run.start }"
  />
  <div v-else class="run" :class="[tone, mode, { open: shown, linked }]">
    <button
      v-if="!mode"
      class="line"
      :class="{ command: activity.running && ['run', 'verify'].includes(activity.current.activity) }"
      :aria-expanded="open"
      :title="`${open ? 'Hide' : 'Show'} ${contents} (⌥-click: all)`"
      @click="emit('toggle', run, $event)"
    >
      <span class="status" aria-hidden="true">
        <span v-if="activity.running" class="live" />
        <Icon v-else-if="research && tone === 'succeeded'" name="globe" :size="14" />
        <Icon v-else-if="tone === 'succeeded'" name="check" :size="12" />
        <Icon v-else-if="tone === 'mixed'" name="cross" :size="12" />
        <span v-else class="dot" />
      </span>
      <span class="details">
        <span class="summary" aria-live="polite" :title="activity.running ? headline : summary"><template v-if="activity.running"><span class="what">{{ live.what }}</span><span class="others">{{ live.others }}</span></template><template v-else>{{ headline }}</template></span>
        <span v-if="activity.running && counts" class="meter results" aria-hidden="true">
          <span class="passed" :style="{ width: pct(counts.passed, counts.total) }" />
          <span v-if="counts.skipped" :style="{ width: pct(counts.skipped, counts.total) }" />
          <span class="failed" :style="{ width: pct(counts.failed, counts.total) }" />
        </span>
        <span v-else-if="activity.running && fraction !== null" class="meter" aria-hidden="true"><span :style="{ width: `${Math.round(fraction * 100)}%` }" /></span>
        <span v-if="activity.running && counts" class="current truncate" :class="{ failing: counts.failed > 0 }" :title="activity.current.progress ?? undefined">{{ progressCountsLabel(counts) }}</span>
        <span v-else-if="progress" class="current truncate" :title="progress">{{ progress }}</span>
        <span v-if="activity.running && stepSecs >= LONG_STEP_SECS" class="step-time" title="Time on this step">{{ formatElapsed(stepSecs) }}</span>
        <span v-if="activity.unknown || outcomes.length" class="outcomes">
          <span v-for="outcome in outcomes" :key="outcome.kind" class="badge" :class="outcome.tone">{{ outcome.label }}</span>
          <span v-if="activity.unknown" class="badge">{{ activity.unknown }} unknown</span>
        </span>
      </span>
      <Icon class="chevron" name="chevronRight" :size="12" />
    </button>
    <div v-if="mode === 'live' && (progress || stepSecs >= LONG_STEP_SECS)" class="live-progress">
      <span v-if="counts" class="meter results" aria-hidden="true">
        <span class="passed" :style="{ width: pct(counts.passed, counts.total) }" />
        <span v-if="counts.skipped" :style="{ width: pct(counts.skipped, counts.total) }" />
        <span class="failed" :style="{ width: pct(counts.failed, counts.total) }" />
      </span>
      <span v-else-if="fraction !== null" class="meter" aria-hidden="true"><span :style="{ width: `${Math.round(fraction * 100)}%` }" /></span>
      <span v-if="progress" class="current truncate" :class="{ failing: !!counts?.failed }" :title="progress">{{ counts ? progressCountsLabel(counts) : progress }}<span v-if="jobDetail" class="job-detail">{{ jobDetail }}</span></span>
      <span v-if="stepSecs >= LONG_STEP_SECS" class="step-time" title="Time on this step">{{ formatElapsed(stepSecs) }}</span>
    </div>
    <button v-if="offerBackground" class="btn btn-secondary to-background" :disabled="movingToBackground"
      title="Keep this command running as a background job and let Dial continue" @click="moveToBackground">
      {{ movingToBackground ? 'Moving to background…' : 'Run in background' }}
    </button>
    <CommandFailure v-if="!mode && !open && outcomes.some(outcome => outcome.tone === 'failed')" :tools="run.tools" :recovered="run.recovered" />

    <div v-if="drafts.length" ref="draftView" class="drafts" role="region" aria-label="Draft changes, not applied" tabindex="0" @scroll.passive="onDraftScroll">
      <div v-for="tool in drafts" :key="tool.key" class="draft">
        <div class="draft-head">
          <span class="draft-live" aria-hidden="true" />
          <span v-if="toolTarget(tool)" class="draft-path" :title="toolTarget(tool)">
            <span class="name">{{ fileName(toolTarget(tool)) }}</span>
            <span v-if="dirName(toolTarget(tool))" class="dir">{{ dirName(toolTarget(tool)) }}</span>
          </span>
          <span v-else class="draft-path"><span class="name">Draft</span></span>
          <span class="draft-note">Not applied yet</span>
        </div>
        <pre class="mono"><span v-for="(line, i) in draftLines(tool.editPreview ?? '')" :key="i" :class="line.tone"><span class="mark">{{ line.mark }}</span>{{ line.text }}</span></pre>
      </div>
    </div>

    <!-- The turn summary lists changed files; a run repeats its own only when opened. -->
    <Reveal>
      <div v-if="!mode && open && files.length" class="previews">
        <FileChips :files="files" :turn="turn" :inspect="inspect" :root="root" />
      </div>
    </Reveal>
    <Reveal>
      <div v-if="!mode && !open && images.length" class="previews">
        <div class="thumbs">
          <GeneratedImage v-for="path in images" :key="path" :path="path" compact />
        </div>
      </div>
    </Reveal>

    <Reveal>
      <div v-if="shown" class="body">
        <SearchEvidence v-if="research" :evidence="research" />
        <FileChips v-if="mode === 'flat' && files.length" class="flat-files" brief :files="files" :turn="turn" :inspect="inspect" :root="root" />
        <div class="calls">
          <template v-for="group in groups" :key="group.key">
            <button v-if="group.label" class="routine" :class="{ linked: group.linked }" :aria-expanded="group.open" :disabled="group.matched" @click="toggleGroup(group)">
              <Icon name="chevronRight" :size="12" />{{ group.label }}
            </button>
            <Reveal>
              <div v-if="group.open" class="group">
                <div
                  v-for="(item, i) in group.items"
                  :key="item.entry.kind === 'tool' ? item.entry.key : item.index"
                  class="call"
                  :class="{ 'current-match': match === item.index, batched: joins(group.items, i) || (i > 0 && joins(group.items, i - 1)), 'batch-link': joins(group.items, i) }"
                  :data-entry="item.index"
                >
                  <ToolRow v-if="item.entry.kind === 'tool'" :tool="item.entry" :turn="turn" :plain="group.plain" :grouped-search="!!research" @inspect="inspect" @toggle="toggle(rowKey(item))" :open-key="rowKey(item)" :stalled="interrupted" :rerun="run.reruns.has(item.entry.key)" :recovered="run.recovered.has(item.entry.key)" :occurrence="hit(item)" />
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
                  <WorkNotice v-else class="note" :message="item.entry.message" :kind="item.entry.noticeKind" :match="hit(item)" />
                </div>
              </div>
            </Reveal>
          </template>
        </div>
      </div>
    </Reveal>
  </div>
</template>

<style scoped>
.to-background {
  margin: var(--space-xs) 0 var(--space-xs) calc(14px + var(--space-sm));
  font-size: var(--text-xs);
}
.run {
  --tone: var(--text-muted);
}
.live-progress { display: flex; align-items: center; gap: var(--space-md); min-height: 20px; margin-top: var(--space-xs-sm); font-size: var(--text-base); }
.live-progress .meter { flex: 0 1 220px; }
.live-progress .current { flex: 0 1 auto; }
.run.live .to-background { margin-inline-start: -8px; }
.run.live .drafts { margin-inline-start: 0; }
.run.flat .calls::before, .run.flat .routine::before { content: none; }
.run.flat .routine { margin-left: 0; padding-left: 0; gap: 6px; font-size: var(--text-ui); }
.run.flat .routine:hover { background: none; }
.run.flat .routine > :deep(svg) { order: 1; color: var(--text-faint); transition: transform var(--dur-slow) var(--ease); }
.run.flat .call:not(.batch-link)::before { content: none; }
.flat-files { margin: var(--space-xs) 0; }
.run.mixed { --tone: var(--danger); }
.run.unknown { --tone: var(--text-faint); }
.run.running { --tone: var(--success); }
.line {
  position: relative;
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: start;
  gap: var(--space-sm);
  max-width: 100%;
  margin-left: -8px;
  min-height: 28px;
  padding: var(--space-xs) var(--space-sm-md) var(--space-xs) var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
  text-align: left;
  transition: background var(--dur-base) var(--ease), color var(--dur-base) var(--ease);
}
.run.open > .line { color: var(--text); }
.run.linked > .line { background: color-mix(in srgb, var(--accent) 10%, transparent); color: var(--text); }
.run.linked > .line .status { color: var(--accent); }
.run > .line:hover { background: var(--hover); color: var(--text); }
.line:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 1px; }
.status {
  display: grid;
  margin-top: max(0px, (1lh - 15px) / 2);
  place-items: center;
  /* Odd, like the 5px dot and the 1px thread, so all three share a whole-pixel centre. */
  width: 15px;
  height: 15px;
  margin-inline-end: -1px;
  color: var(--tone);
  transition: color var(--dur-slow) var(--ease);
}
.status .live {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
  animation: pulse 1.5s ease-in-out infinite;
}
.status .dot { width: 5px; height: 5px; border-radius: 50%; background: var(--tone); }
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
  font-weight: 500;
}
.run.running .summary { display: flex; max-width: 100%; white-space: pre; }
.what { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
.others { flex: none; color: var(--text-muted); font-weight: 450; }
.run.running .details:not(:has(.outcomes)) { flex-wrap: nowrap; }
/* Work that went through is the quiet line between answers; work still running, failed or
   interrupted keeps the weight. */
.run.succeeded .summary {
  color: inherit;
  font-weight: 450;
}
.outcomes { display: flex; flex-wrap: wrap; gap: 3px 6px; min-width: 0; }
.badge {
  overflow-wrap: anywhere;
  padding: 1px 0;
  font-size: var(--text-xs);
  line-height: 16px;
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}
.badge.failed {
  padding-inline: 6px;
  border-radius: var(--radius-sm);
  color: var(--danger);
  background: color-mix(in srgb, var(--danger) 10%, transparent);
  font-weight: 500;
}
.current {
  flex: 0 1 auto;
  min-width: 0;
  font-size: var(--text-sm);
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
}
/* A changing progress string must not move the disclosure or reflow the command. */
.command { width: 100%; }
.command .summary { flex: 0 1 auto; max-width: 70%; }
.command .outcomes { flex-basis: 100%; }
.step-time { flex: none; font-size: var(--text-xs); color: var(--text-faint); font-variant-numeric: tabular-nums; }
.command .current { flex: 1 1 0; color: var(--text-muted); }
.current.failing { color: var(--danger); }
.job-detail { color: var(--text-muted); }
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
.chevron {
  margin-top: max(0px, (1lh - 12px) / 2);
  color: var(--text-faint);
  opacity: 0.8;
  transition: opacity var(--dur-base) var(--ease), transform var(--dur-slow) var(--ease);
}
.line:hover .chevron, .line:focus-visible .chevron, .run.open > .line .chevron { opacity: 1; }
.run.open > .line .chevron { transform: rotate(90deg); }

/* A live, quiet code card: one solid surface, a pinned header naming the file, and a diff
 *  gutter that carries the colour so the code itself stays calm and readable. */
.drafts {
  --draft-bg: color-mix(in srgb, var(--bg) 55%, var(--surface));
  margin: var(--space-xs-sm) 0 var(--space-xs) var(--space-lg);
  max-height: 240px;
  overflow: auto;
  overscroll-behavior: contain;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--draft-bg);
  scrollbar-width: thin;
}
.drafts:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 2px; }
.draft + .draft { border-top: 1px solid var(--border); }
.draft-head {
  position: sticky;
  top: 0;
  z-index: 1;
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  padding: 8px var(--space-sm-md) 6px;
  background: var(--draft-bg);
  font-size: var(--text-xs);
  color: var(--text-muted);
}
.draft-live {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--success);
  animation: pulse 1.4s var(--ease-in-out, ease-in-out) infinite;
}
.draft-path { display: flex; min-width: 0; gap: 0; }
.draft-path .name { flex: none; color: var(--text); font-weight: 500; }
.draft-path .dir { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-faint); margin-left: var(--space-xs-sm); }
.draft-note { flex: none; margin-left: auto; color: var(--text-faint); }
.drafts pre {
  margin: 0;
  padding: 2px 0 var(--space-sm);
  font-size: var(--text-xs);
  line-height: 1.65;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  color: var(--text-muted);
}
.drafts pre > span { display: block; padding: 0 var(--space-sm-md) 0 0; }
.drafts .mark { display: inline-block; width: 2.4ch; padding-left: 0.9ch; color: var(--text-faint); user-select: none; }
.drafts pre > .add { color: var(--text); background: linear-gradient(90deg, color-mix(in srgb, var(--success) 10%, transparent), color-mix(in srgb, var(--success) 3%, transparent) 40%, transparent); }
.drafts pre > .add .mark { color: var(--success); }
.drafts pre > .del { background: linear-gradient(90deg, color-mix(in srgb, var(--danger) 10%, transparent), color-mix(in srgb, var(--danger) 3%, transparent) 40%, transparent); }
.drafts pre > .del .mark { color: var(--danger); }
.drafts pre > .hunk { color: var(--text-faint); margin: var(--space-xs) 0 2px; }

.previews {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 12px;
  position: relative;
  margin: 6px 0 4px calc(14px + var(--space-sm));
}
.thumbs { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 2px; }
.routine {
  color: var(--text-muted);
  font-size: var(--text-sm);
  display: inline-flex;
  align-self: flex-start;
  align-items: center;
  gap: 10px;
  margin-left: -8px;
  padding: 3px var(--space-sm) 3px 9px;
  border-radius: var(--radius-sm);
}
.routine::before { left: 15px; }
.routine:focus-visible { outline: 1px solid var(--focus-border); }
.run .routine.linked { color: var(--text-strong); }
.routine:hover { background: var(--hover); color: var(--text); }
.routine[aria-expanded="true"] :deep(svg) { transform: rotate(90deg); }

/* One thread runs from the run's mark through the mark of every call. Each piece stops short of
   the marks it joins, so nothing is struck through. Marks are 15px wide: their centre is 7.5px. */
.calls {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 1px;
  padding: var(--space-xxs) 0;
}
.run.open > .line::after, .run.open > .previews::before, .calls::before, .call::before, .routine::before {
  content: "";
  position: absolute;
  left: 7px;
  width: 1px;
  background: var(--thread);
  transform-origin: top;
  pointer-events: none;
}
.run { --thread: color-mix(in srgb, var(--text-faint) 45%, transparent); }
.run.open > .line::after { left: 15px; top: calc(var(--space-xs) + (1lh + 15px) / 2 + 2px); bottom: 0; }
.run.open > .previews::before { left: calc(7px - 14px - var(--space-sm)); inset-block: -6px -4px; }
.calls::before { top: 0; font-size: var(--text-sm); height: calc(var(--space-xxs) + 3px + 1lh / 2 - 8px); }
.group { display: flex; flex-direction: column; gap: 1px; }
/* From this call's mark to the next one's: 3px of head padding, then half its line, and the 1px gap. */
.call, .routine { position: relative; }
.call::before, .routine::before {
  top: calc(3px + 1lh / 2);
  font-size: var(--text-sm);
  height: calc(100% + 1px);
  mask-image: linear-gradient(transparent 8px, #000 8px calc(100% - 8px), transparent calc(100% - 8px));
}
.calls > .routine:last-child::before, .calls > .group:last-child > :last-child::before { content: none; }
.call :deep(.head) { position: relative; z-index: 1; }
/* Calls sent together share a brighter stretch. */
.call.batch-link::before { background: color-mix(in srgb, var(--success) 60%, var(--text-faint)); }
/* An open call's evidence hangs from the same thread; only the last call needs its own. */
.calls > .group:not(:last-child) > .call :deep(.details::before), .call:not(:last-child) :deep(.details::before) { content: none; }
.note {
  margin: 0;
  padding: var(--space-xxs) 0;
  font-size: var(--text-xs);
  color: var(--text-muted);
  overflow-wrap: anywhere;
  user-select: text;
  -webkit-user-select: text;
}
/* Reasoning-only disclosure between calls. */
.work-note {
  padding: 0;
  color: var(--text-muted);
  font-size: var(--text-sm);
  user-select: text;
  -webkit-user-select: text;
}
.work-note :deep(.reasoning) { margin-bottom: 0; }
.work-note.abandoned { opacity: .6; }
.call.current-match,
.tool.current-match,
.received.current-match {
  border-radius: var(--radius-sm);
  box-shadow: inset 0 0 0 1px var(--accent);
  background: color-mix(in srgb, var(--accent) 7%, transparent);
}
/* Reveal moves the height; the thread and its calls follow it down. */
.body.revealing .group > .call::before, .group.revealing > .call::before, .body.revealing .calls::before { animation: grow-thread var(--dur-slow) var(--ease) both; }
.body.revealing .group > .call, .body.revealing .routine, .group.revealing > .call { animation: join-thread var(--dur-slow) var(--ease) both; animation-delay: var(--join, 0ms); }
.group > :nth-child(2) { --join: 30ms; }
.group > :nth-child(3) { --join: 60ms; }
.group > :nth-child(4) { --join: 90ms; }
.group > :nth-child(5) { --join: 120ms; }
.group > :nth-child(n + 6) { --join: 150ms; }
@keyframes grow-thread { from { transform: scaleY(0); } }
@keyframes join-thread { from { opacity: 0; transform: translateY(-5px); } }
@media (prefers-reduced-motion: reduce) {
  .status .live { animation: none; }
  .draft-live { animation: none; }
}
</style>
