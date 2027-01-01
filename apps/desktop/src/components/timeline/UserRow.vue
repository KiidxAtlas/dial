<script setup lang="ts">
// A prompt you sent: its text, what was attached, and the actions under it (copy, fork, edit, undo).
import { computed, ref, watch } from "vue";
import CopyButton from "../CopyButton.vue";
import { engine } from "../../bridge";
import { sessionTreeView } from "../../commandRunner";
import type { TextMatch } from "../../chatFind";
import { viewAttachment } from "../../imageViewer";
import { isLongPrompt } from "../../quote";
import { promptParts } from "../../promptMentions";
import { showFile } from "../../workspace";
import { attachmentChip, recordingPrompt } from "../../recordingPrompt";
import { copyText, editFromHere, editLastPrompt, promptOccurrence, sentImagesFor } from "../../sessionActions";
import type { Entry, OpenSnapshot } from "../../types";
import { entryKey, toggle, ui } from "../../ui";
import FindText from "../FindText.vue";
import Icon from "../Icon.vue";
import { resize } from "../../disclosure";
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

const emit = defineEmits<{ quote: [text: string] }>();

/** Display, copy and quote the caption. Find and fork need the original text. */
const recording = computed(() => recordingPrompt(props.entry.text));
const chips = computed(() => recording.value?.otherFiles.map(file => ({ ...file, ...attachmentChip(file) })));
const caption = computed(() => recording.value?.caption ?? props.entry.text);
const promptText = ref<HTMLElement>();
const foldLines = 10;
const foldable = ref(false);
// Only measure long candidates. Narrow glyphs can fit even above the character limit.
watch([promptText, caption, () => props.highlighted], ([el, text, highlighted], _, cleanup) => {
  if (!el || highlighted || !isLongPrompt(text)) {
    foldable.value = false;
    return;
  }
  const measure = () => {
    const lineHeight = parseFloat(getComputedStyle(el).lineHeight);
    foldable.value = el.scrollHeight > lineHeight * foldLines + 1;
  };
  // Changing the clamp resizes the observed row; do it outside observer delivery.
  let frame = 0;
  const observer = new ResizeObserver(() => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(measure);
  });
  observer.observe(el);
  cleanup(() => {
    observer.disconnect();
    cancelAnimationFrame(frame);
  });
  measure();
}, { flush: 'post' });
const promptKey = computed(() => entryKey(props.session, 'prompt', props.index));
const expanded = computed(() => ui.expanded.has(promptKey.value));

function fork() {
  const snap = props.snapshot();
  if (!snap.sessionId) return;
  const { occurrence, matches } = promptOccurrence(snap.entries, props.index);
  void engine.forkBefore(snap, props.entry.text, occurrence, matches);
}
</script>

<template>
  <div class="user" aria-label="You">
    <div class="prompt-head">
      <div class="actions">
        <button v-if="session && !running && live" class="act" title="Fork chat before this prompt (files unchanged)" aria-label="Fork chat before this prompt" @click="fork()"><Icon name="duplicate" :size="14" /></button>
        <button v-if="session && !running && live" class="act" title="Browse and compare chat paths (files unchanged)" aria-label="Browse chat paths" @click="sessionTreeView(entry.text)"><Icon name="list" :size="14" /></button>
        <CopyButton v-if="caption" class="act" label="Copy prompt" :text="caption" />
        <button v-if="caption" class="act" title="Quote prompt in your reply" aria-label="Quote prompt" @click="emit('quote', caption)"><Icon name="quote" :size="14" /></button>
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
          title="Edit from here: copy the chat before this prompt and put the prompt in the box (files unchanged)"
          aria-label="Edit from here in a copy"
          @click="editFromHere(snapshot(), index)"
        >
          <Icon name="pencil" :size="14" />
        </button>
      </div>
      <div v-if="entry.voice" class="voice-badge"><Icon name="mic" :size="12" />Voice</div>
    </div>
    <div class="bubble">
      <div v-if="caption" ref="promptText" class="user-text" :class="{ clamped: foldable && !expanded }">
        <FindText v-if="match && match.end <= caption.length" :text="caption" :match="match" />
        <template v-else-if="isLongPrompt(caption) && !expanded && !highlighted">{{ caption }}</template>
        <template v-for="(part, n) in promptParts(caption)" v-else :key="n">
          <button v-if="part.path" type="button" class="file-chip mention" :aria-label="`Open ${part.path}`"
            @click="showFile(part.path, null, $event.currentTarget as HTMLElement)"><Icon name="file" :size="12" />{{ part.text }}</button>
          <a v-else-if="part.url" :href="part.url">{{ part.text }}</a>
          <template v-else>{{ part.text }}</template>
        </template>
      </div>
      <button v-if="foldable" class="more" :aria-expanded="expanded" @click="resize(promptText, () => toggle(promptKey))">
        {{ expanded ? "Show less" : "Show full prompt" }}
      </button>
      <template v-if="recording">
        <div v-for="clip in recording!.videos" :key="clip.path" class="sent-video">
          <TranscriptMedia kind="video" :path="clip.path" :label="clip.name" :workspace-root="root" />
          <details class="video-input">
            <summary>Prepared model input: {{ clip.input }}</summary>
            <p v-for="(note, n) in clip.notes" :key="n">{{ note }}</p>
            <p>This shows what Dial prepared, not what the model confirmed receiving. To inspect a specific moment, ask Dial to read a range of the original recording. This uses local FFmpeg tools and requires approval.</p>
            <button type="button" class="btn btn-secondary" @click="copyText(`read ${clip.path}:9s-12s@4fps`, 'Video inspection example copied')">Copy inspection example</button>
          </details>
        </div>
        <div v-if="chips?.length" class="attachments">
          <details v-for="file in chips" :key="file.path" class="attachment file-chip">
            <summary>
              <Icon :name="file.audio ? 'volume' : 'file'" :size="14" />
              <span>{{ file.label }}</span>
              <span v-if="file.status" class="chip-status">{{ file.status }}</span>
              <span aria-hidden="true" class="chevron">›</span>
            </summary>
            <code>{{ file.path }}</code>
            <p v-for="(note, n) in file.notes" :key="n">{{ note }}</p>
          </details>
        </div>
        <details v-if="match && match.end > caption.length" open class="video-input">
          <summary>Attachment search match</summary>
          <p>…<mark class="find-current">{{ entry.text.slice(match.start, match.end) }}</mark>…</p>
        </details>
      </template>
      <div v-if="entry.images" class="images">
        <template v-if="!recording?.videos.length"><Icon name="image" :size="13" />
        {{ entry.images === 1 ? "1 image" : `${entry.images} images` }}</template>
        <button v-for="(image, n) in sentImagesFor(entry)" :key="n" class="sent-image" :aria-label="`Enlarge ${image.name}`" :title="`Enlarge ${image.name}`" @click="viewAttachment(image)"><img :src="image.url" :alt="image.name" loading="lazy" /></button>
      </div>
    </div>
  </div>
</template>

<style scoped src="./rowParts.css"></style>
<style scoped src="../fileChip.css"></style>
<style scoped>
.images { flex-wrap: wrap; }
.sent-image img { display: block; max-width: 90px; max-height: 66px; border-radius: var(--radius-sm); object-fit: contain; }
.prompt-head, .voice-badge, .attachments, .attachment summary {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-xs-sm);
}
.prompt-head { justify-content: flex-end; max-width: 100%; margin-bottom: var(--space-xxs); }
.prompt-head .actions { margin: 0; flex-wrap: wrap; justify-content: flex-end; }
.voice-badge { font-size: var(--text-xs); color: var(--accent); gap: 3px; }
.attachments, .sent-video, .video-input { margin-top: var(--space-xs-sm); }
.attachments:first-child, .sent-video:first-child { margin-top: 0; }
.video-input { font-size: var(--text-sm); }
.attachment, .video-input { color: var(--text-muted); overflow-wrap: anywhere; }
.mention { display: inline-flex; align-items: center; gap: var(--space-xxs); padding: 0 6px; overflow-wrap: anywhere; text-align: start; vertical-align: baseline; cursor: pointer; }
.user-text a { color: inherit; text-decoration-color: var(--text-faint); text-underline-offset: 3px; cursor: pointer; }
.user-text a:hover { text-decoration-color: currentColor; }
.mention svg { flex: none; color: var(--text-muted); }
.mention:is(:hover, :focus-visible) { color: var(--accent); }
.attachment summary, .video-input summary { cursor: pointer; }
.attachment summary { padding: 5px 8px; list-style: none; color: var(--text); }
.attachment summary::-webkit-details-marker { display: none; }
.attachment summary:hover, .video-input summary:hover { color: var(--accent); }
.attachment code, .attachment p { display: block; margin: 0 8px 6px; font-size: var(--text-xs); }
.chip-status { color: var(--text-muted); font-size: var(--text-xs); }
.chevron { margin-inline-start: auto; }
.attachment[open]:not([data-closing]) .chevron { transform: rotate(90deg); }
.user-text.clamped {
  max-height: calc(1lh * v-bind(foldLines));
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
