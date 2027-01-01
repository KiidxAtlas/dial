<script setup lang="ts">
import CommandLens from './CommandLens.vue';
import { researchEvidence } from '../webSearch';
import SearchEvidence from './SearchEvidence.vue';
import { coverageHint } from '../commandLens';
import { approvalActionFor } from '../approvalText';
import CommandFailure from './CommandFailure.vue';
import { computed } from "vue";
import type { ToolEntry } from "../types";
import { ui } from "../ui";
import { linkedPath } from '../linkedPath';
import Reveal from './Reveal.vue';
import { snapshot } from "../bridge";
import { addToPrompt, insertInTerminal, showFile } from "../workspace";
import { relativeTo } from "../paths";
import { statusText } from '../activityWatch';
import { compactCommand, namesFile, plainLabel, resultImages, rowOutcome, structuredSummary, toolTarget } from "../toolFolds";
import Icon from "./Icon.vue";
import CodeBlock from "./CodeBlock.vue";
import GeneratedImage from "./GeneratedImage.vue";
import FindText from './FindText.vue';
import type { TextMatch } from '../chatFind';

const props = defineProps<{ tool: ToolEntry; turn?: number | null; openKey: string; standalone?: boolean; groupedSearch?: boolean; rerun?: boolean; recovered?: boolean; /** In the opened work: say what it did, and keep the command for when the row opens. */ plain?: boolean; occurrence?: TextMatch; stalled?: boolean }>();
const interrupted = computed(() => props.stalled && props.tool.state === 'running');
const open = computed(() => !!props.occurrence || ui.expanded.has(props.openKey));
// A progress message isn't the outcome of a call lost during replay. A failure that a later
// attempt fixed keeps its name but loses the alarm colour.
const outcome = computed(() => {
  if (props.tool.state === 'unknown') return { label: 'Outcome unknown', tone: 'neutral' };
  const recorded = rowOutcome(props.tool, !!props.rerun);
  return props.recovered && recorded?.tone === 'failed' ? { label: `${recorded.label} · Recovered`, tone: 'neutral' } : recorded;
});
const target = computed(() => toolTarget(props.tool));
// Preserve specific actions like “Wait for” and show friendly names for raw IDs.
const label = computed(() => props.tool.label === props.tool.toolId
  ? approvalActionFor(props.tool.toolId) ?? props.tool.label : props.tool.label);
// Keep the same disclosure for a single call: opening it goes straight to the evidence.
const compact = computed(() => props.standalone && !open.value && compactCommand(props.tool));
const brief = computed(() => props.plain && !open.value);
const briefFile = computed(() => brief.value && !outcome.value && (props.tool.activity === 'edit' || props.tool.activity === 'write'));
/** A command or check whose call returned but whose own result was not recorded (older
 *  transcripts): the dot stays neutral, as the icon does, so it is not read as a pass. */
const unrecorded = computed(() => (props.tool.activity === 'run' || props.tool.activity === 'verify')
  && props.tool.state === 'succeeded' && !props.tool.outcome);
/** `{"path": "src/a.rs"}` under a row that already reads "Read src/a.rs" says nothing new. */
const showInput = computed(() => {
  const { input, output, target: named } = props.tool;
  if (!input || !output || props.occurrence?.field === 'input') return !!input;
  try {
    const args = JSON.parse(input.text);
    const values = args && typeof args === 'object' && !Array.isArray(args) ? Object.values(args) : [];
    return !(values.length === 1 && values[0] === named);
  } catch { return true; }
});
/** Named arguments in plain rows; long or nested values stay in the raw block below them. */
const readableArguments = computed(() => {
  const input = props.tool.input;
  if (input?.caption !== 'arguments') return null;
  try {
    const args = JSON.parse(input.text);
    if (!args || typeof args !== 'object' || Array.isArray(args)) return null;
    const rows = Object.entries(args).flatMap(([name, value]) => {
      const list = Array.isArray(value) && value.length > 0 && value.length <= 6 && value.every(item => typeof item === 'string' || typeof item === 'number');
      const text = list ? (value as unknown[]).join(', ') : typeof value === 'boolean' ? (value ? 'yes' : 'no')
        : typeof value === 'string' || typeof value === 'number' ? String(value) : '';
      return text && text.length <= 200 && !text.includes('\n') ? [{ name: name.replaceAll('_', ' '), text }] : [];
    });
    return rows.length ? { rows: rows.slice(0, 8), more: Object.keys(args).length - Math.min(rows.length, 8) } : null;
  } catch { return null; }
});
const statusLabel = computed(() => interrupted.value ? 'Interrupted'
  : unrecorded.value ? 'Finished, result not recorded' : outcome.value?.label ?? statusText(props.tool.state));
/** A file chip for something this call changed is under the pointer. */
const linked = computed(() => linkedPath.value !== null
  && props.tool.changedPaths.some(path => relativeTo(snapshot.value?.workspace?.root ?? '', path) === linkedPath.value));
const emit = defineEmits<{ inspect: [path: string]; toggle: [event: MouseEvent] }>();
function askAboutFailure() {
  const t = props.tool;
  const detail = t.output?.text || t.progress || t.facts.join("\n");
  addToPrompt(`Help diagnose this ${t.label} result (${t.target}).${detail ? `\n\nReported output:\n${detail.slice(-4000)}` : ""}`);
}
/** The project file a read or edit call names, to open in the Files panel. */
const file = computed(() => {
  const t = props.tool;
  if (!namesFile(t) || structuredSummary(t.target)) return null;
  const root = snapshot.value?.workspace?.root ?? "";
  // `relativeTo` accepts either separator under a Windows root and returns a `/`-separated path.
  const path = root ? relativeTo(root, t.target.trim()) : t.target.trim();
  return path && !/\s/.test(path) && !/^(?:[\\/]|[a-z]:[\\/])/i.test(path) && /[./\\]/.test(path) ? path : null;
});

/** In the opened work, a screenshot Dial took for itself waits until its row is opened. */
const images = computed(() => brief.value ? resultImages(props.tool) : props.tool.images);
const evidence = computed(() => researchEvidence([props.tool]));

/** Retire progress after success, keeping changes visible and the receipt intact. */
const result = computed(() => {
  const t = props.tool;
  if (interrupted.value) return 'Interrupted';
  if (t.state === 'failed' || t.state === 'unknown') return null;
  if (evidence.value) return [evidence.value.label, t.search?.intent, t.search?.note && 'See note'].filter(Boolean).join(' · ');
  const coverage = coverageHint(t);
  if (coverage) return coverage;
  const passed = t.outcome === 'commandSucceeded' || t.outcome === 'checkPassed';
  if (t.progress && !structuredSummary(t.progress) && (open.value || !passed)) return t.progress;
  const verb = t.pathsObserved ? 'Changed' : 'Updated';
  if (t.changedPaths.length === 1) return t.changedPaths[0] === t.target ? null : `${verb} ${t.changedPaths[0]}`;
  if (t.changedPaths.length > 1) return `${verb} ${t.changedPaths.length} files`;
  return null;
});
</script>

<template>
  <div class="tool" :class="[interrupted ? 'unknown' : tool.state, outcome?.tone, { open, compact, brief, unrecorded, linked }]" :data-tool="tool.key">
    <button class="head" :aria-expanded="open" @click="emit('toggle', $event)">
      <span class="status" role="img" :aria-hidden="!!outcome" :aria-label="unrecorded || interrupted ? statusLabel : statusText(tool.state)"
        :title="statusLabel">
        <span v-if="tool.state === 'running' && !interrupted" class="spinner run-spin" />
        <Icon v-else-if="briefFile" class="file-mark" name="file" :size="14" />
        <Icon v-else-if="outcome?.tone === 'failed'" name="cross" :size="12" />
        <Icon v-else-if="tool.state === 'succeeded' && (tool.outcome === 'commandSucceeded' || tool.outcome === 'checkPassed')" name="check" :size="12" />
        <span v-else class="dot" />
      </span>
      <span v-if="brief" class="label" :title="target">{{ plainLabel(tool) }}</span>
      <span v-else-if="compact" class="label" :title="target">{{ tool.activity === 'verify' ? 'Ran a check' : 'Ran a command' }}</span>
      <template v-else>
        <span class="label" :title="label !== tool.label ? tool.label : undefined"><FindText v-if="occurrence?.field === 'label'" :text="tool.label" :match="occurrence" /><template v-else>{{ label }}</template></span>
        <!-- A pointer shortcut; the keyboard reaches the same action as "Open file" in the details. -->
        <span v-if="target && file" class="target mono truncate opens" :title="`Open ${file}`" @click.stop="showFile(file, null, ($event.currentTarget as HTMLElement).closest('button') ?? undefined)">{{ target }}</span>
        <span v-else-if="target" class="target mono truncate" :title="target">{{ target }}</span>
      </template>
      <span v-if="outcome && !(brief && !rerun && outcome.tone === 'passed')" class="badge" :class="outcome.tone">{{ outcome.label }}</span>
      <Icon class="chevron" name="chevronRight" :size="12" />
    </button>
    <CommandFailure v-if="!open && !recovered && outcome?.tone === 'failed'" :tools="[tool]" />
    <div v-if="result && !compact" class="result">
      <span class="elbow">⎿</span>
      <span class="truncate" :title="result">{{ result }}</span>
    </div>
    <div v-if="images.length" class="images">
      <GeneratedImage v-for="path in images" :key="path" :path="path" :compact="plain" />
    </div>
    <Reveal>
    <div v-if="open" class="details">
      <div v-if="occurrence?.field === 'target'" class="search-block"><small>target</small><pre><FindText :text="tool.target" :match="occurrence" /></pre></div>
      <CodeBlock v-else-if="tool.target !== tool.input?.text && (structuredSummary(tool.target) || compactCommand(tool))" caption="target" :text="tool.target" :lang="structuredSummary(tool.target) ? 'json' : ''" :max-height="200" />
      <CodeBlock v-if="tool.progress && (structuredSummary(tool.progress) || tool.state === 'unknown')" caption="progress"
        :text="tool.progress" :lang="structuredSummary(tool.progress) ? 'json' : ''" :max-height="200" />
      <div v-if="showInput && tool.input && occurrence?.field === 'input'" class="search-block"><small>{{ tool.input.caption }}</small><pre><FindText :text="tool.input.text" :match="occurrence" /></pre></div>
      <div v-else-if="showInput && tool.input && readableArguments" class="arguments">
        <dl>
          <template v-for="row in readableArguments.rows" :key="row.name"><dt>{{ row.name }}</dt><dd>{{ row.text }}</dd></template>
        </dl>
        <details>
          <summary>Raw arguments{{ readableArguments.more ? ` · ${readableArguments.more} more` : '' }}</summary>
          <CodeBlock :caption="tool.input.caption" :text="tool.input.text" lang="json" :max-height="200" />
        </details>
      </div>
      <CodeBlock
        v-else-if="showInput && tool.input"
        :caption="tool.input.caption"
        :text="tool.input.text"
        :lang="tool.input.caption === 'arguments' ? 'json' : ''"
        :max-height="200"
      />
      <div v-if="tool.output && occurrence?.field === 'output'" class="search-block"><small>{{ tool.output.caption }}</small><pre><FindText :text="tool.output.text" :match="occurrence" /></pre></div>
      <div v-else-if="evidence" :key="`sources:${openKey}`" class="receipt">
        <SearchEvidence v-if="standalone || !groupedSearch" :evidence="evidence" />
        <details v-if="tool.output">
          <summary>Full search output</summary>
          <CodeBlock :caption="tool.output.caption" :text="tool.output.text" :max-height="240" />
        </details>
      </div>
      <CommandLens v-else-if="tool.output" :key="openKey" :tool="tool">
        <CodeBlock
          :caption="tool.output.caption"
          :text="tool.output.text"
          :lang="tool.output.caption === 'diff' ? 'diff' : ''"
          :max-height="240"
        />
      </CommandLens>
      <div v-if="tool.state === 'failed' || file || tool.tone === 'shell' || tool.changedPaths.length" class="tool-actions">
        <button v-if="tool.state === 'failed'" class="btn btn-secondary" @click="askAboutFailure">Ask about failure</button>
        <button v-if="tool.tone === 'shell' && tool.target" class="btn btn-secondary" title="Put this command at your terminal's prompt, without running it" @click="insertInTerminal(tool.target)"><Icon name="terminal" :size="13" /> Insert in terminal</button>
        <button v-if="file" class="btn btn-secondary" :title="`Open ${file} in the Files panel`" @click="showFile(file)"><Icon name="file" :size="13" /> Open file</button>
        <button v-for="path in tool.changedPaths" :key="path" class="btn btn-secondary mono" :title="turn != null ? `Review turn changes: ${path}` : `Show diff: ${path}`" @click="emit('inspect', path)"><Icon name="diff" :size="13" /> <span class="truncate">{{ path }}</span></button>
      </div>
      <div v-if="tool.facts.length" class="facts" :class="{ failed: tool.state === 'failed' }">{{ tool.facts.join(" · ") }}</div>
    </div>
    </Reveal>
  </div>
</template>

<style scoped>
.search-block pre { white-space: pre-wrap; overflow-wrap: anywhere; max-height: 280px; overflow: auto; user-select: text; cursor: text; }
.tool {
  --tone: var(--text-faint);
}
.tool.succeeded {
  --tone: var(--success);
}
.tool.failed { --tone: var(--danger); }
.tool.neutral { --tone: var(--text-faint); }
.tool.passed { --tone: var(--success); }
.tool.unrecorded { --tone: var(--text-faint); }
.tool.compact { --tone: var(--text-muted); }
.brief .label { font-size: var(--text-ui); font-weight: 450; color: var(--text-muted); }
.brief .head:hover .label { color: var(--text-strong); }
.file-mark { color: var(--accent); }
.compact .label { color: var(--tone); font-size: var(--text-sm); font-weight: 450; }
.head {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  max-width: 100%;
  margin-left: -8px;
  min-height: 28px;
  padding: 3px var(--space-sm-md) 3px var(--space-sm);
  border-radius: var(--radius-sm);
  text-align: left;
  transition: background var(--dur-base) var(--ease);
}
.tool:where(.open) > .head { background: color-mix(in srgb, var(--hover) 70%, transparent); }
.tool > .head:hover {
  background: var(--hover);
}
.tool.linked > .head { background: color-mix(in srgb, var(--accent) 10%, transparent); }
.tool.linked > .head .status { color: var(--accent); }
.head:focus-visible {
  outline: 1px solid var(--focus-border);
  outline-offset: 1px;
}
.status {
  display: grid;
  flex: none;
  place-items: center;
  width: 15px;
  height: 15px;
  margin-inline-end: -1px;
  color: var(--tone);
  transition: color var(--dur-base) var(--ease);
}
.run-spin {
  width: 10px;
  height: 10px;
  color: var(--success);
}
.dot {
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: var(--tone);
}
.unknown .dot {
  background: none;
  box-shadow: inset 0 0 0 1.5px var(--text-faint);
}
.label {
  min-width: 0;
  overflow-wrap: anywhere;
  font-size: var(--text-sm);
  font-weight: 500;
  color: var(--text);
}
/* Recorded calls can carry the raw tool name ("bash"); show it like a card label. */
.label::first-letter { text-transform: uppercase; }
.target {
  /* Give the target only the space left after the label and status. */
  flex: 1 1 0;
  min-width: 0;
  font-size: var(--text-mono, 12px);
  color: var(--text-faint);
}
.target.opens { flex: 0 1 auto; }
.target.opens:hover { color: var(--text-strong); text-decoration: underline; text-underline-offset: 3px; }
.head:hover .target, .tool.open .target { color: var(--text-muted); }
.badge {
  flex: 0 0 auto;
  max-width: max(50%, 24ch);
  overflow-wrap: anywhere;
  padding: 0 5px;
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  line-height: 16px;
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}
.badge.failed {
  color: var(--danger);
  font-weight: 550;
  background: color-mix(in srgb, var(--danger) 8%, transparent);
}
.badge.passed {
  color: var(--success);
}
.chevron {
  flex: none;
  color: var(--text-faint);
  opacity: 0.8;
  transition: opacity var(--dur-base) var(--ease), transform var(--dur-slow) var(--ease);
}
.head:hover .chevron,
.head:focus-visible .chevron,
.tool.open > .head .chevron {
  opacity: 1;
}
.tool.open > .head .chevron {
  transform: rotate(90deg);
}
.result {
  display: flex;
  gap: var(--space-sm);
  padding-left: calc(14px + var(--space-sm));
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.elbow {
  flex: none;
  color: var(--text-faint);
}
/* Evidence hangs from its call: the line drops from the status mark as the details open. */
.details {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
  margin: var(--space-xs-sm) 0 var(--space-sm-md) calc(14px + var(--space-sm));
}
.details::before {
  content: "";
  position: absolute;
  inset-block: calc(-1 * var(--space-xs)) 0;
  inset-inline-start: calc(7px - 14px - var(--space-sm));
  width: 1px;
  background: color-mix(in srgb, var(--text-faint) 45%, transparent);
  transform-origin: top;
  animation: drop-line var(--dur-slow) var(--ease) both;
}
@keyframes drop-line { from { transform: scaleY(0); } }
.details :deep(.detail-code) { border-radius: var(--radius-md); background: var(--surface); }
.details :deep(.detail-code:has(+ .detail-code)) { border-bottom: none; border-end-start-radius: 0; border-end-end-radius: 0; }
.details :deep(.detail-code + .detail-code) { margin-top: calc(-1 * var(--space-sm)); border-start-start-radius: 0; border-start-end-radius: 0; }
.details :deep(.code-head) {
  height: 30px; padding-inline: var(--space-md) var(--space-xs); background: transparent;
  font: 550 var(--text-xs)/1 var(--font-ui); color: var(--text-muted);
}
.details :deep(.code-head > span::before) { content: none; }
.details :deep(.code-head > span::first-letter) { text-transform: uppercase; }
.details :deep(.code-head .copy) { font: inherit; text-transform: none; }
.details :deep(.code-block pre) { padding: var(--space-sm-md) var(--space-md); font-size: var(--text-xs); line-height: 1.55; }
.details :deep(.code-block pre.plain) { color: var(--text); }
.receipt summary { width: fit-content; cursor: pointer; font-size: var(--text-xs); color: var(--text-muted); }
.receipt summary:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 1px; }
.arguments { font-size: var(--text-xs); }
.arguments dl { display: grid; grid-template-columns: fit-content(40%) minmax(0, 1fr); gap: var(--space-xxs) var(--space-md); margin: 0; }
.arguments dt { color: var(--text-muted); }
.arguments dt::first-letter { text-transform: uppercase; }
.arguments dd { margin: 0; overflow-wrap: anywhere; color: var(--text); user-select: text; -webkit-user-select: text; }
.arguments details { margin-top: var(--space-xs-sm); }
.arguments summary { width: fit-content; cursor: pointer; color: var(--text-muted); }
.arguments summary:hover { color: var(--text); }
.arguments details > :deep(.detail-code) { margin-top: var(--space-xs); }
.tool-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs-sm);
}
.tool-actions .btn {
  gap: var(--space-xs-sm);
  max-width: 100%;
  font-size: var(--text-xs);
}
.images {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-sm-md);
  margin: var(--space-sm) 0 var(--space-xs) calc(14px + var(--space-sm));
}
.facts {
  overflow-wrap: anywhere;
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.facts.failed {
  color: var(--danger);
}
@media (prefers-reduced-motion: reduce) {
  .run-spin, .details::before { animation: none; }
}
</style>
