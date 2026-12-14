<script setup lang="ts">
// One of Dial's messages: who answered, its reasoning, the text, what an Identity drew on, and the
// actions under it (save, quote, copy, regenerate, read aloud).
import { computed } from "vue";
import type { TextMatch } from "../../chatFind";
import type { TurnMark, TurnSource } from "../../identityTurns";
import { pendingSave, saveMenu } from "../../savedTypes";
import { copyText, moveChatToProject, regenerateBlocker, regenerateLast } from "../../sessionActions";
import { cacheHitState, formatLastInference } from "../../turnProgress";
import type { Entry, OpenSnapshot, Session } from "../../types";
import FindText from "../FindText.vue";
import Icon from "../Icon.vue";
import Markdown from "../Markdown.vue";
import ReasoningDisclosure from "../ReasoningDisclosure.vue";

const props = defineProps<{
  snap: OpenSnapshot;
  entry: Extract<Entry, { kind: "assistant" }>;
  /** The find occurrence in this row, if the current one is here. */
  match?: TextMatch;
  /** The Identity that shaped this answer: its name above, what it drew on below. */
  mark?: TurnMark;
  /** Speaker above the first message of the turn. */
  name?: string;
  /** The last answer with text in its turn. Notes between tool calls are not; their actions wait
   *  for the pointer or the keyboard. */
  closing: boolean;
  /** The latest finished answer, whose actions stay in view. */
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

const voiceLabels = { queued: 'Queued for speech', speaking: 'Speaking', spoken: 'Spoken', unavailable: 'Audio unavailable', interrupted: 'Interrupted' };
const voiceLabel = computed(() => props.reading ? 'Reading aloud' : props.entry.voiceState ? voiceLabels[props.entry.voiceState] : '');
/** "Regenerate" on the last answer: why not, or `""` when it can. */
const regenerateNote = computed(() => regenerateBlocker(props.snap));
const lastInferenceLabel = computed(() =>
  !props.snap.turnRunning ? formatLastInference(props.snap.lastInference) : "",
);
const lastInferenceCacheState = computed(() =>
  !props.snap.turnRunning
    ? cacheHitState(props.snap.lastInference?.cachedTokens, props.snap.lastInference?.promptTokens)
    : undefined,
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
  <div v-else-if="name" class="speaker answer-mark"><span aria-hidden="true" />{{ name }}</div>
  <ReasoningDisclosure v-if="entry.reasoning" :text="entry.reasoning" :open="reasoningOpen"
    :active="entry.streaming && !entry.text" :preview="snap.showThinking !== false"
    :match="match?.field === 'reasoning' ? match : undefined" @toggle="emit('toggle-thought')" />
  <div v-if="entry.abandoned" class="aside">Discarded attempt</div>
  <div class="message-body">
    <div v-if="match?.field === 'text'" class="search-source"><small>Markdown source · Find match</small><FindText :text="entry.text" :match="match" /></div>
    <Markdown v-show="match?.field !== 'text'" :class="{ abandoned: entry.abandoned }" :text="move ? move.before : entry.text" :streaming="entry.streaming" :workspace-root="snap.workspace.root" />
  </div>
  <div v-if="move" class="chat-move-proposal">
    <p>Proposed move: <strong>{{ move.session?.title ?? move.chat ?? 'Current chat' }}</strong> → <span class="mono">{{ move.path }}</span></p>
    <button v-if="move.session" class="btn btn-secondary" @click="moveChatToProject(snap.workspace.root, move.session, move.path)">Review move…</button>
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
  <div v-if="!entry.streaming && entry.text.trim()" class="message-footer">
    <span v-if="voiceLabel" class="voice-state" :class="{ active: reading || entry.voiceState === 'speaking', warning: entry.voiceState === 'unavailable' && !reading }">
      <Icon name="volume" :size="13" />{{ voiceLabel }}
    </span>
    <div class="actions" :class="{ shown: last || reading, mid: !closing }">
      <button
        class="act save"
        title="Save to a type…"
        @click="saveMenu($event, pendingSave(entry.text, [], snap.workspace.root, snap.sessionId), $event.currentTarget as HTMLElement)"
      >
        <Icon name="bookmark" :size="14" /> Save
      </button>
      <button class="act" title="Quote in your reply" aria-label="Quote in your reply" @click="emit('quote', entry.text)">
        <Icon name="quote" :size="14" />
      </button>
      <button class="act" title="Copy answer as Markdown" aria-label="Copy answer as Markdown" @click="copyText(entry.text)">
        <Icon name="copy" :size="14" />
      </button>
      <button
        v-if="canRegenerate"
        class="act"
        :class="{ off: !!regenerateNote }"
        :title="regenerateNote || 'Regenerate: undo this turn (files included) and send the same prompt again'"
        aria-label="Regenerate answer"
        :aria-disabled="!!regenerateNote"
        @click="regenerateLast(snap)"
      >
        <Icon name="refresh" :size="14" />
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
      <span
        v-if="last && lastInferenceLabel"
        class="inference-stat"
        :class="lastInferenceCacheState ? `cache-${lastInferenceCacheState}` : undefined"
        :title="lastInferenceCacheState === 'low' ? 'Low KV cache hit — prompt prefix was rebuilt on this turn' : 'Last turn speed and prompt cache reuse'"
      >{{ lastInferenceLabel }}</span>
    </div>
  </div>
</template>

<style scoped src="./rowParts.css"></style>
<style scoped>
.answer-mark > span { width: 10px; height: 10px; border: 2px solid var(--accent); border-radius: 50%; }
.message-footer { display: flex; align-items: center; gap: var(--space-md); flex-wrap: wrap; }
.message-footer .actions { flex: 1; margin-left: -6px; align-items: center; }
.message-footer .actions.mid .act { height: 22px; }
.voice-state { display: inline-flex; align-items: center; gap: 6px; font-size: var(--text-xs); color: var(--text-muted); }
.voice-state.active { color: var(--accent); }
.voice-state.warning { color: var(--warning); }
.aside {
  margin-bottom: var(--space-xs);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.inference-stat {
  margin-left: auto;
  font-size: var(--text-xs);
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
}
.inference-stat.cache-low {
  color: var(--warning);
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
  font-size: 11.5px;
}
.drew-label { color: var(--text-faint); }
.drew-chip {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs);
  max-width: 220px;
  padding: 3px 8px;
  border-radius: 2px;
  color: var(--text);
  background: var(--surface);
  box-shadow: inset 0 0 0 var(--edge) var(--ink);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  animation: rise 300ms var(--ease) both;
}
.drew-chip svg { flex: none; color: var(--text-muted); }
.drew-chip.read { box-shadow: inset 0 0 0 var(--edge) var(--id-accent), 3px 3px 0 color-mix(in srgb, var(--id-accent) 45%, transparent); }
@media (prefers-reduced-motion: reduce) {
  .drew-chip { animation: none; }
}
.chat-move-proposal { margin: var(--space-sm) 0; padding: var(--space-sm-md) var(--space-md); border: 1px solid var(--border); border-radius: var(--radius-md); overflow-wrap: anywhere; }
.chat-move-proposal p { margin: 0 0 var(--space-xs-sm); }
</style>
