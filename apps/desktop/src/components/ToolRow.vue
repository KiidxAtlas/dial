<script setup lang="ts">
import { computed } from "vue";
import type { ToolEntry } from "../types";
import { toggle, ui } from "../ui";
import { snapshot } from "../bridge";
import { addToPrompt, showDiff, showFile } from "../workspace";
import { relativeTo } from "../paths";
import { namesFile, rowOutcome } from "../toolFolds";
import Icon from "./Icon.vue";
import CodeBlock from "./CodeBlock.vue";
import GeneratedImage from "./GeneratedImage.vue";
import FindText from './FindText.vue';
import type { TextMatch } from '../chatFind';

const props = defineProps<{ tool: ToolEntry; rerun?: boolean; occurrence?: TextMatch }>();
const open = computed(() => !!props.occurrence || ui.expanded.has(props.tool.key));
const outcome = computed(() => rowOutcome(props.tool, !!props.rerun));
const openDiff = showDiff;
function askAboutFailure() {
  const t = props.tool;
  const detail = t.output?.text || t.progress || t.facts.join("\n");
  addToPrompt(`Help diagnose this ${t.label} result (${t.target}).${detail ? `\n\nReported output:\n${detail.slice(-4000)}` : ""}`);
}
/** The project file a read or edit call names, to open in the Files panel. */
const file = computed(() => {
  const t = props.tool;
  if (!namesFile(t)) return null;
  const root = snapshot.value?.workspace?.root ?? "";
  // `relativeTo` accepts either separator under a Windows root and returns a `/`-separated path.
  const path = root ? relativeTo(root, t.target.trim()) : t.target.trim();
  return path && !/\s/.test(path) && !/^(?:[\\/]|[a-z]:[\\/])/i.test(path) && /[./\\]/.test(path) ? path : null;
});

/** The one-line result under the call, as a terminal agent prints it. Failures stay tucked
 *  into the pill on the header and open with the call details. */
const result = computed(() => {
  const t = props.tool;
  if (t.state === "failed") return null;
  if (t.progress) return t.progress;
  if (t.changedPaths.length === 1) return t.changedPaths[0] === t.target ? null : `Updated ${t.changedPaths[0]}`;
  if (t.changedPaths.length > 1) return `Updated ${t.changedPaths.length} files`;
  if (t.state === "unknown") return "Outcome unknown";
  return null;
});
</script>

<template>
  <div class="tool" :class="[tool.state, outcome?.tone, { open }]" :data-tool="tool.key">
    <button class="head" :aria-expanded="open" @click="toggle(tool.key)">
      <span class="status" :title="outcome?.label ?? tool.state">
        <span v-if="tool.state === 'running'" class="spinner run-spin" />
        <span v-else class="dot" />
      </span>
      <span class="label"><FindText v-if="occurrence?.field === 'label'" :text="tool.label" :match="occurrence" /><template v-else>{{ tool.label }}</template></span>
      <span class="target mono" :class="{ truncate: occurrence?.field !== 'target' }"><FindText v-if="occurrence?.field === 'target'" :text="tool.target" :match="occurrence" /><template v-else>{{ tool.target }}</template></span>
      <span v-if="outcome" class="badge" :class="outcome.tone">{{ outcome.label }}</span>
      <Icon class="chevron" name="chevronRight" :size="12" />
    </button>
    <div v-if="result" class="result">
      <span class="elbow">⎿</span>
      <span class="truncate">{{ result }}</span>
    </div>
    <div v-if="tool.images.length" class="images">
      <GeneratedImage v-for="path in tool.images" :key="path" :path="path" />
    </div>
    <div v-if="open" class="details">
      <div v-if="tool.input && occurrence?.field === 'input'" class="search-block"><small>{{ tool.input.caption }}</small><pre><FindText :text="tool.input.text" :match="occurrence" /></pre></div>
      <CodeBlock
        v-else-if="tool.input"
        :caption="tool.input.caption"
        :text="tool.input.text"
        :lang="tool.input.caption === 'arguments' ? 'json' : ''"
        :max-height="200"
      />
      <div v-if="tool.output && occurrence?.field === 'output'" class="search-block"><small>{{ tool.output.caption }}</small><pre><FindText :text="tool.output.text" :match="occurrence" /></pre></div>
      <CodeBlock
        v-else-if="tool.output"
        :caption="tool.output.caption"
        :text="tool.output.text"
        :lang="tool.output.caption === 'diff' ? 'diff' : ''"
        :max-height="280"
      />
      <div v-if="tool.state === 'failed' || file || tool.changedPaths.length" class="tool-actions">
        <button v-if="tool.state === 'failed'" class="btn btn-secondary" @click="askAboutFailure">Ask about failure</button>
        <button v-if="file" class="btn btn-secondary" :title="`Open ${file} in the Files panel`" @click="showFile(file)"><Icon name="file" :size="13" /> Open file</button>
        <button v-for="path in tool.changedPaths" :key="path" class="btn btn-secondary mono" :title="`Show diff: ${path}`" @click="openDiff(path)"><Icon name="diff" :size="13" /> <span class="truncate">{{ path }}</span></button>
      </div>
      <div v-if="tool.facts.length" class="facts" :class="{ failed: tool.state === 'failed' }">{{ tool.facts.join(" · ") }}</div>
    </div>
  </div>
</template>

<style scoped>
.search-block pre { white-space: pre-wrap; overflow-wrap: anywhere; max-height: 280px; overflow: auto; user-select: text; cursor: text; }
.tool {
  --tone: var(--text-faint);
}
.tool.flash {
  border-radius: var(--radius-sm);
  animation: flash 1.4s var(--ease);
}
@keyframes flash {
  0%, 30% { background: color-mix(in srgb, var(--accent) 16%, transparent); box-shadow: 0 0 0 6px color-mix(in srgb, var(--accent) 16%, transparent); }
  100% { background: transparent; box-shadow: 0 0 0 6px transparent; }
}
.tool.succeeded {
  --tone: var(--success);
}
.tool.failed { --tone: var(--danger); }
.tool.neutral { --tone: var(--text-faint); }
.tool.passed { --tone: var(--success); }
.head {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  max-width: 100%;
  margin-left: -8px;
  padding: var(--space-xs) var(--space-sm-md) var(--space-xs) var(--space-sm);
  border-radius: var(--radius-sm);
  text-align: left;
  transition: background var(--dur-base) var(--ease);
}
.head:hover {
  background: var(--hover);
}
.head:focus-visible {
  outline: 1px solid var(--focus-border);
  outline-offset: 1px;
}
.status {
  display: grid;
  flex: none;
  place-items: center;
  width: 16px;
  height: 16px;
}
.run-spin {
  width: 10px;
  height: 10px;
  color: var(--text-muted);
}
.dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--tone);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--tone) 16%, transparent);
}
.unknown .dot {
  background: none;
  box-shadow: inset 0 0 0 1.5px var(--text-faint);
}
.label {
  flex: none;
  font-size: var(--text-ui);
  font-weight: 560;
  white-space: nowrap;
}
.target {
  flex: 0 1 auto;
  min-width: 0;
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.badge {
  flex: none;
  padding: 0 5px;
  border-radius: 999px;
  font-size: var(--text-xs);
  line-height: 16px;
  color: var(--text-muted);
  background: var(--hover);
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.badge.failed {
  color: color-mix(in srgb, var(--danger) 85%, var(--text-muted));
  background: color-mix(in srgb, var(--danger) 10%, transparent);
}
.badge.passed {
  color: var(--success);
  background: color-mix(in srgb, var(--success) 10%, transparent);
}
.chevron {
  flex: none;
  color: var(--text-faint);
  opacity: 0.45;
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
  padding-left: var(--space-lg);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.elbow {
  flex: none;
  color: var(--text-faint);
}
.details {
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
  margin: var(--space-xs-sm) 0 var(--space-xs-sm) var(--space-lg);
  animation: rise var(--dur-slow) var(--ease) both;
}
.tool-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs-sm);
}
.tool-actions .btn {
  gap: var(--space-xs-sm);
  max-width: 100%;
  font-size: 12px;
}
.images {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-sm-md);
  margin: var(--space-sm) 0 var(--space-xs) var(--space-lg);
}
.facts {
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.facts.failed {
  color: var(--danger);
}
</style>
