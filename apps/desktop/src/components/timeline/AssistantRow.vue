<script setup lang="ts">
// One of Dial's messages: who answered, its reasoning, the text, what an Identity drew on, and the
// actions under it (save, quote, copy, regenerate, read aloud).
import { computed, ref } from "vue";
import CopyButton from "../CopyButton.vue";
import type { TextMatch } from "../../chatFind";
import { reportedAnswer } from '../../timelineEntries';
import type { TurnMark, TurnSource } from "../../identityTurns";
import { pendingSave, saveMenu } from "../../savedTypes";
import { moveChatToProject, regenerateBlocker, regenerateLast } from "../../sessionActions";
import { modelShortlist, regenerateWith } from "../../modelRetry";
import { showToast } from "../../bridge";
import { openMenu, ui } from "../../ui";
import { formatLastInference, inferenceHint } from "../../turnProgress";
import type { Entry, OpenSnapshot, Session } from "../../types";
import FindText from "../FindText.vue";
import Icon from "../Icon.vue";
import Markdown from "../Markdown.vue";
import { answerEvidence, answerSources, claimIndex, type AnswerSources } from '../../answerSources';
import SearchEvidence from '../SearchEvidence.vue';
import { openInBrowser } from '../../workspace';
import ReasoningDisclosure from "../ReasoningDisclosure.vue";

const body = ref<HTMLElement>();
const expanded = ref(false);
const props = defineProps<{
  snapshot: () => OpenSnapshot;
  index: number;
  cardScope?: string;
  root: string;
  preview: boolean;
  inference?: OpenSnapshot['lastInference'];
  outputTokens?: number | null;
  entry: Extract<Entry, { kind: "assistant" }>;
  earlierCopy: boolean;
  /** The find occurrence in this row, if the current one is here. */
  match?: TextMatch;
  /** The Identity that shaped this answer: its name above, what it drew on below. */
  mark?: TurnMark;
  /** Speaker above the first message of the turn. */
  name?: string;
  /** The last answer with text in its turn, unlike notes between tool calls. */
  closing: boolean;
  /** The latest finished answer, eligible for inference stats. */
  last: boolean;
  reasoningOpen: boolean;
  /** A move of a chat to another project that this answer proposes. */
  move?: { path: string; chat?: string; before: string; session: Session | null } | null;
  /** The turn can be undone and sent again. */
  canRegenerate: boolean;
  /** The conversation is loaded and its engine is live, so it can be read aloud. */
  live: boolean;
  /** This answer is being read aloud. */
  reading: boolean;
}>();
const emit = defineEmits<{
  quote: [text: string];
  read: [];
  "toggle-thought": [];
  "edit-identity": [id: string];
}>();

const SOURCE_ICONS = { agents: "sparkle", file: "file", link: "globe", doc: "book" } as const satisfies Record<TurnSource["kind"], string>;
function sourceTitle(source: TurnSource): string {
  return source.inContext ? `${source.label}: in this answer's context` : `${source.label}: read during this answer`;
}

const voiceLabels = { queued: 'Queued for speech', speaking: 'Speaking', spoken: 'Spoken', unavailable: 'Audio unavailable', interrupted: 'Speech interrupted' };
const evidence = computed(() => {
  if (props.entry.streaming || props.entry.abandoned || !props.entry.text.trim()) return null;
  if (!props.closing && !/https?:\/\//i.test(props.entry.text)) return null;
  return answerEvidence(props.snapshot().entries, props.index);
});
const sources = computed<AnswerSources | undefined>(previous => answerSources(evidence.value, previous));
const citations = computed(() => expanded.value && body.value && sources.value
  ? claimIndex(body.value, sources.value) : undefined);
const featured = computed(() => {
  const hosts = new Set<string>();
  const rows = [];
  for (const row of evidence.value?.rows ?? []) {
    if (hosts.has(row.host)) continue;
    hosts.add(row.host);
    rows.push(row);
    if (rows.length === 2) break;
  }
  return rows;
});
const report = computed(() => !props.entry.streaming && !props.entry.abandoned && !props.move ? reportedAnswer(props.entry.text) : null);
const voiceLabel = computed(() => props.reading ? 'Reading aloud' : props.entry.voiceState ? voiceLabels[props.entry.voiceState] : '');
/** "Regenerate" on the last answer: why not, or `""` when it can. */
const regenerateNote = computed(() => regenerateBlocker(props.snapshot()));
const retryModels = computed(() => props.canRegenerate ? modelShortlist(props.snapshot().model) : []);
function chooseRetryModel(event: MouseEvent) {
  if (regenerateNote.value) return showToast(regenerateNote.value);
  openMenu(event, retryModels.value.map(m => ({ label: m.label, hint: m.provider, run: () => void regenerateWith(props.snapshot(), m) })),
    event.currentTarget as HTMLElement, 'Regenerate with another model');
}
const lastInferenceLabel = computed(() =>
  formatLastInference(props.inference, props.outputTokens),
);
</script>

<template>
  <button
    v-if="mark?.label"
    class="id-mark"
    :style="{ '--id-accent': mark!.turn.accent || 'var(--accent)' }"
    :title="`Answered as ${mark!.turn.name}. Edit this Identity`"
    @click="emit('edit-identity', mark!.turn.id)"
  ><span class="glyph">{{ mark!.turn.icon || "✦" }}</span>{{ mark!.turn.name }}</button>
  <div v-else-if="name" class="speaker answer-mark" :class="{ 'sr-only': name === 'Dial' }"><span aria-hidden="true" />{{ name }}</div>
  <ReasoningDisclosure v-if="entry.reasoning" :text="entry.reasoning" :open="reasoningOpen"
    :active="entry.streaming && !entry.text" :preview="preview"
    :match="match?.field === 'reasoning' ? match : undefined" @toggle="emit('toggle-thought')" />
  <div v-if="entry.abandoned" class="aside">Discarded attempt</div>
  <details v-if="earlierCopy && !match" class="aside earlier-copy">
    <summary>Earlier copy of this answer</summary>
    <div class="search-source">{{ entry.text }}</div>
  </details>
  <div v-else ref="body" class="message-body" :class="{ voiced: voiceLabel, narration: !closing && !entry.streaming && !entry.abandoned && !report && !match && !move }">
    <span v-if="voiceLabel" class="voice-marker" role="img" :aria-label="voiceLabel" :title="voiceLabel">
      <Icon name="volume" :size="13" />
    </span>
    <div v-if="match?.field === 'text'" class="search-source"><small>Markdown source · Find match</small><FindText :text="entry.text" :match="match" /></div>
    <p v-else-if="report" class="report-warning">{{ report.warning }}</p>
    <Markdown v-show="match?.field !== 'text'" :class="{ abandoned: entry.abandoned }" :text="move ? move.before : report ? report.body : entry.text" :streaming="entry.streaming" :workspace-root="root" :card-scope="cardScope" :sources="sources" />
  </div>
  <div v-if="closing && !earlierCopy && evidence?.rows.length" class="answer-sources">
    <details :key="cardScope" class="source-list" @toggle="expanded = ($event.target as HTMLDetailsElement).open">
      <summary>
        <Icon name="globe" :size="14" />
        {{ evidence.rows.length }} {{ evidence.rows.length === 1 ? 'source' : 'sources' }}
        <Icon name="chevronDown" :size="12" />
      </summary>
      <SearchEvidence v-if="expanded" :evidence="evidence" :citations="citations" />
    </details>
    <div class="source-links">
      <a v-for="row of featured" :key="row.url" class="truncate" :href="row.url" :title="row.title || row.url"
        @click.prevent.stop="openInBrowser(row.url)">{{ row.host }}</a>
      <span v-if="evidence.poweredByExa">Exa</span>
    </div>
  </div>
  <div v-if="move" class="chat-move-proposal">
    <p>Proposed move: <strong>{{ move.session?.title ?? move.chat ?? 'Current chat' }}</strong> → <span class="mono">{{ move.path }}</span></p>
    <button v-if="move.session" class="btn btn-secondary" @click="moveChatToProject(root, move.session, move.path)">Review move…</button>
    <p v-else>No unique chat matches. Use the chat’s sidebar menu or ask Dial again with the exact chat ID.</p>
  </div>
  <div
    v-if="mark?.drewOn"
    class="drew-on"
    :style="{ '--id-accent': mark!.turn.accent || 'var(--accent)' }"
    :aria-label="`${mark!.turn.name} drew on`"
  >
    <span class="drew-label">Drew on</span>
    <span v-for="(source, n) in mark!.drewOn" :key="`${source.kind}:${source.label}`" class="drew-chip" :class="{ read: !source.inContext }" :title="sourceTitle(source)" :style="{ animationDelay: `${n * 70}ms` }">
      <Icon :name="SOURCE_ICONS[source.kind]" :size="11" />{{ source.label }}
    </span>
  </div>
  <div class="answer-end">
  <slot name="results" />
  <CopyButton v-if="closing && !entry.streaming && entry.text.trim()" class="copy-answer" words="Copy" label="Copy answer as Markdown" :text="entry.text" />
  <div v-if="!entry.streaming && entry.text.trim()" class="message-footer">
    <span v-if="voiceLabel" class="voice-state" role="status" :class="{ active: reading || entry.voiceState === 'speaking', warning: entry.voiceState === 'unavailable' && !reading, done: !reading && entry.voiceState === 'spoken' }">
      {{ voiceLabel }}
    </span>
    <div class="actions" :class="{ reading, mid: !closing }">
      <button
        class="act save"
        title="Save to a type…" aria-label="Save"
        @click="saveMenu($event, pendingSave(entry.text, [], root, snapshot().sessionId), $event.currentTarget as HTMLElement)"
      >
        <Icon name="bookmark" :size="14" />
      </button>
      <button class="act" title="Quote in your reply" aria-label="Quote in your reply" @click="emit('quote', entry.text)">
        <Icon name="quote" :size="14" />
      </button>
      <CopyButton v-if="!closing" class="act" label="Copy answer as Markdown" :text="entry.text" />
      <button
        v-if="canRegenerate"
        class="act"
        :class="{ off: !!regenerateNote }"
        :title="regenerateNote || 'Regenerate: undo this turn (files included) and send the same prompt again'"
        aria-label="Regenerate answer"
        :aria-disabled="!!regenerateNote"
        @click="regenerateLast(snapshot())"
      >
        <Icon name="refresh" :size="14" />
      </button>
      <button
        v-if="canRegenerate && retryModels.length"
        class="act"
        :class="{ off: !!regenerateNote }"
        :title="regenerateNote || 'Regenerate with another model. The chat keeps its own model.'"
        aria-label="Regenerate with another model"
        aria-haspopup="menu"
        :aria-disabled="!!regenerateNote"
        @click="chooseRetryModel"
      >
        <Icon name="chevronDown" :size="14" />
      </button>
      <button
        v-if="live && entry.voiceState !== 'speaking'"
        class="act"
        :title="reading ? 'Stop reading' : 'Read aloud'"
        :aria-label="reading ? 'Stop reading' : 'Read aloud'"
        @click="emit('read')"
      >
        <Icon :name="reading ? 'volumeOff' : 'volume'" :size="14" />
      </button>
      <button v-if="live && (reading || entry.voiceState === 'speaking')" class="act"
        title="Voice settings · Speech program and speed" aria-label="Voice settings"
        @click="ui.settingsTab = 'voice'; ui.settingsOpen = true">
        <Icon name="gear" :size="14" />
      </button>
    </div>
    <span v-if="last && lastInferenceLabel" class="inference" :title="inferenceHint(inference)" tabindex="0" :aria-description="inferenceHint(inference)">{{ lastInferenceLabel }}</span>
  </div>
  </div>
</template>

<style scoped src="./rowParts.css"></style>
<style scoped>
.answer-sources, .source-links, .source-list summary { display: flex; align-items: center; gap: var(--space-sm); }
.answer-sources { margin-top: var(--space-sm); color: var(--text-muted); font-size: var(--text-sm); }
.source-list summary { width: fit-content; gap: var(--space-xs); cursor: pointer; white-space: nowrap; min-height: 28px; }
.source-list summary::-webkit-details-marker { display: none; }
.source-list[open] { width: 100%; }
.source-list[open] summary svg:last-child { transform: rotate(180deg); }
.source-list[open] + .source-links { display: none; }
.source-links { min-width: 0; }
.source-links a { max-width: 18ch; color: inherit; text-decoration: none; }
.source-links span { font-size: var(--text-xs); color: var(--text-faint); }
.source-links a:hover, .source-list summary:hover { color: var(--text-strong); text-decoration: underline; }
.answer-mark > span { width: 6px; height: 6px; background: var(--text-faint); border-radius: 50%; }
.message-footer { display: flex; align-items: center; gap: var(--space-xs-sm); flex-wrap: wrap; }
.message-footer .actions.mid { margin-left: -6px; }
.message-footer .actions { align-items: center; flex-wrap: wrap; }
/* At rest an answer offers Copy and Undo. The rest appears with the pointer or the keyboard. */
@media (hover: hover) and (pointer: fine) {
  .answer-end :deep(.quiet) { transition: opacity var(--dur-fast) var(--ease); }
  .row:not(:hover, :focus-within) .answer-end :deep(.turn-summary:not(.open) .quiet) { opacity: 0; }
}
.copy-answer { min-height: 28px; margin: var(--space-xs) 0 0 -8px; padding: 4px 8px; border-radius: var(--radius-sm); font-size: var(--text-base); color: var(--text-muted); transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease); }
.copy-answer:hover { background: var(--hover); color: var(--text-strong); }
.copy-answer:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 1px; }
/* The answer's own actions and the turn's results share one line, below the changed files. */
.answer-end { container-type: inline-size; }
.answer-end { display: flex; flex-wrap: wrap; align-items: center; gap: 0 var(--space-xs); }
.answer-end > .copy-answer { order: 1; }
.answer-end > .message-footer { order: 2; }
.answer-end :deep(.turn-summary) { display: contents; }
.answer-end :deep(.turn-summary > *) { order: 3; flex: 1 0 100%; min-width: 0; }
.answer-end :deep(.turn-summary > .changed) { order: 0; margin-top: 18px; }
/* Each action wraps on its own, so Copy and Undo stay together in a narrow window. */
.answer-end :deep(.turn-summary > .head) { display: contents; }
.answer-end :deep(.turn-summary > .head > *) { order: 2; margin-top: var(--space-xs); }
.sr-only { position: absolute; width: 1px; height: 1px; margin: 0; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
@media (hover: hover) and (pointer: fine) {
  .inference { opacity: 0; transition: opacity var(--dur-fast) var(--ease); }
  .row:is(:hover, :focus-within) .inference { opacity: 1; }
}
.message-footer .actions.mid { margin-top: 0; }
.message-footer .actions.mid .act { height: 24px; }
.message-body.voiced { position: relative; padding-inline-start: 20px; }
.voice-marker { position: absolute; inset-inline-start: 0; top: 0.3em; display: flex; color: var(--text-muted); }
/* Distinguish working notes without changing the reading size or reflowing a live reply. */
.narration :deep(.prose) { color: var(--text-muted); }
.voice-state { font-size: var(--text-xs); color: var(--text-muted); }
/* The speaker marker already names completed speech. Keep failures quiet until hovered/focused;
   live speech stays explicit. */
@media (hover: hover) and (pointer: fine) {
  .row:not(:hover, :focus-within) .voice-state:is(.done, .warning) { opacity: 0; }
}
.voice-state.active { color: var(--accent); }
.voice-state.warning { color: var(--text-faint); transition: opacity var(--dur-fast) var(--ease); }
.earlier-copy summary { cursor: pointer; color: var(--text-muted); }
.report-warning { white-space: pre-wrap; overflow-wrap: anywhere; color: var(--warning); border-left: 2px solid currentColor; margin: 0 0 var(--space-md); padding-left: var(--space-md); font-size: var(--text-sm); }
.aside {
  margin-bottom: var(--space-xs);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.inference {
  margin-top: var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
  text-wrap: balance;
}
.abandoned {
  color: var(--text-faint);
}
.drew-on {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-xs-sm);
  margin-top: var(--space-sm-md);
  font-family: var(--font-label);
  font-size: var(--text-xs);
}
.drew-label { color: var(--text-faint); }
.drew-chip {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  max-width: min(100%, 220px);
  padding: 3px 8px;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  background: var(--surface);
  border: 1px solid var(--border);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  animation: rise var(--dur-slow) var(--ease) both;
}
.drew-chip svg { flex: none; color: var(--text-muted); }
.drew-chip.read { border-color: color-mix(in srgb, var(--id-accent) 50%, var(--border)); }
@media (prefers-reduced-motion: reduce) {
  .drew-chip { animation: none; }
}
.chat-move-proposal { margin: var(--space-sm) 0; padding: var(--space-sm-md) var(--space-md); border: 1px solid var(--border); border-radius: var(--radius-md); overflow-wrap: anywhere; }
.chat-move-proposal p { margin: 0 0 var(--space-xs-sm); }
</style>
