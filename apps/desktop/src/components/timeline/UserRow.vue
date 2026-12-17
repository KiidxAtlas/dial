<script setup lang="ts">
// A prompt you sent: its text, what was attached, and the actions under it (copy, fork, edit, undo).
import { computed } from "vue";
import { engine } from "../../bridge";
import type { TextMatch } from "../../chatFind";
import { viewAttachment } from "../../imageViewer";
import { isLongPrompt } from "../../quote";
import { recordingPrompt } from "../../recordingPrompt";
import { copyText, editFromHere, editLastPrompt, promptOccurrence, sentImagesFor } from "../../sessionActions";
import type { Entry, OpenSnapshot } from "../../types";
import { entryKey, toggle, ui } from "../../ui";
import FindText from "../FindText.vue";
import Icon from "../Icon.vue";
import TranscriptMedia from "../TranscriptMedia.vue";

const props = defineProps<{
  snapshot: () => OpenSnapshot;
  session: string | null;
  root: string;
  running: boolean;
  entry: Extract<Entry, { kind: "user" }>;
  index: number;
  /** The find occurrence in this row, if the current one is here. */
  match?: TextMatch;
  /** The row a search or find landed on: shown whole, however long. */
  highlighted: boolean;
  /** The latest prompt, whose actions stay in view once its turn has ended. */
  last: boolean;
  /** The latest turn can be undone, files included. */
  undoable: boolean;
  /** The conversation is loaded and its engine is live, so it can be forked. */
  live: boolean;
}>();

/** A screen recording sent with the prompt, and the prompt's text without its attachment notes. */
const recording = computed(() => recordingPrompt(props.entry.text));
const caption = computed(() => recording.value?.caption ?? props.entry.text);

function fork() {
  const snap = props.snapshot();
  if (!snap.sessionId) return;
  const { occurrence, matches } = promptOccurrence(snap.entries, props.index);
  void engine.forkBefore(snap, props.entry.text, occurrence, matches);
}
</script>

<template>
  <div class="user">
    <div class="speaker">You</div>
    <div class="bubble">
      <div v-if="caption" class="user-text" :class="{ clamped: !highlighted && isLongPrompt(caption) && !ui.expanded.has(entryKey(session, 'prompt', index)) }"><FindText v-if="match && match.end <= caption.length" :text="caption" :match="match" /><template v-else>{{ caption }}</template></div>
      <button v-if="!highlighted && isLongPrompt(caption)" class="more" :aria-expanded="ui.expanded.has(entryKey(session, 'prompt', index))" @click="toggle(entryKey(session, 'prompt', index))">
        {{ ui.expanded.has(entryKey(session, 'prompt', index)) ? "Show less" : `Show all ${caption.split("\n").length} lines` }}
      </button>
      <template v-if="recording">
        <div v-for="clip in recording!.videos" :key="clip.path" class="sent-video">
          <TranscriptMedia kind="video" :path="clip.path" :label="clip.name" :workspace-root="root" />
          <details class="video-input">
            <summary>Prepared model input: {{ clip.input }}</summary>
            <p v-for="(note, n) in clip.notes" :key="n">{{ note }}</p>
            <p>This describes attachment preparation, not a provider receipt. To inspect a specific moment, ask Dial to read a range of the original recording. This uses local FFmpeg tools and requires approval.</p>
            <button type="button" class="btn btn-secondary" @click="copyText(`read ${clip.path}:9s-12s@4fps`, 'Video inspection example copied')">Copy inspection example</button>
          </details>
        </div>
        <details v-if="recording!.otherFiles.length" class="video-input">
          <summary>Other attached files</summary>
          <div v-for="file in recording!.otherFiles" :key="file.path"><code>{{ file.path }}</code><p v-for="(note, n) in file.notes" :key="n">{{ note }}</p></div>
        </details>
        <details v-if="match && match.end > caption.length" open class="video-input">
          <summary>Attachment search match</summary>
          <p>…<mark class="find-current">{{ entry.text.slice(match.start, match.end) }}</mark>…</p>
        </details>
      </template>
      <div v-if="entry.images" class="images">
        <template v-if="!recording"><Icon name="image" :size="13" />
        {{ entry.images === 1 ? "1 image" : `${entry.images} images` }}</template>
        <button v-for="(image, n) in sentImagesFor(entry)" :key="n" class="sent-image" :aria-label="`Enlarge ${image.name}`" :title="`Enlarge ${image.name}`" @click="viewAttachment(image)"><img :src="image.url" :alt="image.name" loading="lazy" /></button>
      </div>
    </div>
    <div class="actions" :class="{ shown: last && !running }">
      <button v-if="caption" class="act" title="Copy" aria-label="Copy prompt" @click="copyText(caption)">
        <Icon name="copy" :size="14" />
      </button>
      <button v-if="session && !running && live" class="act" title="Fork conversation before this prompt (files unchanged)" aria-label="Fork conversation before this prompt" @click="fork()"><Icon name="duplicate" :size="14" /></button>
      <template v-if="last && undoable">
        <button class="act" title="Edit: undo this turn and put the prompt back in the box" aria-label="Edit prompt" @click="editLastPrompt(snapshot())">
          <Icon name="pencil" :size="14" />
        </button>
        <button class="act" title="Undo this turn: restore its files and remove it" aria-label="Undo this turn" @click="engine.undoTurn(snapshot())">
          <Icon name="undo" :size="14" />
        </button>
      </template>
      <button
        v-else-if="session && !running && live"
        class="act"
        title="Edit from here: copy the conversation before this prompt and put the prompt in the box (files unchanged)"
        aria-label="Edit from here in a copy"
        @click="editFromHere(snapshot(), index)"
      >
        <Icon name="pencil" :size="14" />
      </button>
    </div>
  </div>
</template>

<style scoped src="./rowParts.css"></style>
<style scoped>
.images { flex-wrap: wrap; }
.sent-image img { display: block; max-width: 90px; max-height: 66px; border-radius: var(--radius-sm); object-fit: contain; }
.user > .speaker { padding-inline-end: var(--space-xs); }
.user-text.clamped {
  max-height: calc(1.5em * 10);
  overflow: hidden;
  -webkit-mask-image: linear-gradient(to bottom, #000 70%, transparent);
  mask-image: linear-gradient(to bottom, #000 70%, transparent);
}
.more {
  margin-top: var(--space-xs);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.more:hover { color: var(--text); text-decoration: underline; }
.row.k-user.flash .bubble { animation: flash 900ms var(--ease); }
@keyframes flash {
  0%, 40% { box-shadow: inset 0 0 0 1px var(--accent), 0 0 0 4px color-mix(in srgb, var(--accent) 20%, transparent); }
  100% { box-shadow: inset 0 0 0 1px var(--border); }
}
.images {
  display: flex;
  align-items: center;
  gap: 5px;
  margin-top: var(--space-xs);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
</style>
