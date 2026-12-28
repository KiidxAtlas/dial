<script setup lang="ts">
import { computed, nextTick, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { draftReady, type Draft } from "../draftInput";
import { RECORDING_INVESTIGATION } from "../taskRecipes";
import { addToPrompt } from "../workspace";
import { installMediaTools, loadMediaTools, mediaKind, mediaTools, missingMediaTools, reviewingMedia } from "../mediaTools";
import { sendsNatively } from "../attachmentFormats";
import AttachmentChip from './AttachmentChip.vue';
import Icon from "./Icon.vue";

const props = defineProps<{
  snap: OpenSnapshot;
  draft: Draft;
  input: HTMLTextAreaElement | null;
  pasted?: string;
}>();
const emit = defineEmits<{ selectPaste: [] }>();

/** Tools the attached video or audio needs that aren't installed. */
const mediaMissing = computed(() => missingMediaTools(props.draft.attachments.map((a) => a.name), mediaTools.report));
/** Attached video and audio, prepared on send unless the user turns it off (the one approval). */
const mediaAttached = computed(() => props.draft.attachments.filter((a) => !a.url && mediaKind(a.name)));
const hasVideo = computed(() => mediaAttached.value.some(a => mediaKind(a.name) === 'video'));
/** Attached media the active model takes as the file itself, so nothing needs preparing. */
const mediaNative = computed(() => mediaAttached.value.length > 0 && mediaAttached.value.every((a) => sendsNatively(a.name, props.snap.model)));
const mediaLabel = computed(() => {
  if (mediaNative.value) return "Send the file to the model";
  const frames = props.snap.model?.acceptsImages !== false && hasVideo.value;
  const speech = !mediaMissing.value.some((t) => t.id === "whisper-cpp");
  return frames && speech ? "Send frames and a transcript" : frames ? "Send frames" : speech ? "Send a transcript" : "Prepare video and audio on send";
});
function setMediaPrepare(on: boolean) {
  props.draft.attachments = props.draft.attachments.map((a) => (mediaKind(a.name) && !a.url ? { ...a, skipMedia: !on } : a));
}
watch(() => props.draft.attachments.some((a) => mediaKind(a.name)), (media) => { if (media) void loadMediaTools(); }, { immediate: true });

function removeAttachment(key: string) {
  const target = props.draft;
  const index = target.attachments.findIndex(file => file.key === key);
  if (index < 0) return;
  target.attachments.splice(index, 1);
  nextTick(() => {
    if (target !== props.draft) return;
    // TransitionGroup keeps departing chips in the DOM until the animation ends.
    const buttons = props.input?.parentElement?.querySelectorAll<HTMLButtonElement>('.thumb:not([inert]) .remove');
    (buttons?.[index] ?? buttons?.[index - 1] ?? props.input)?.focus();
  });
}
</script>

<template>
  <TransitionGroup tag="div" name="attachment" class="thumbs" :key="JSON.stringify([snap.workspace.root, snap.sessionId])"
    role="group" aria-label="Attachments" @click.stop @before-leave="(el: Element) => el.setAttribute('inert', '')">
    <AttachmentChip v-for="a in draft.attachments" :key="a.key" :name="a.name" :url="a.url" :path="a.path" @remove="removeAttachment(a.key)" />
    <button v-if="pasted" key="paste" type="button" class="file-chip paste-chip" title="Select pasted text in the prompt" @click="emit('selectPaste')">
      <Icon name="copy" :size="14" /> Pasted text · {{ pasted.split('\n').length }} {{ pasted.includes('\n') ? 'lines' : 'line' }}
    </button>
  </TransitionGroup>
  <div v-if="mediaAttached.length" class="media-missing" :role="mediaMissing.length ? 'status' : undefined" @click.stop>
    <template v-if="!mediaNative && mediaMissing.some((t) => t.id === 'ffmpeg')">
      <Icon name="help" :size="13" />
      <span>Dial can't look inside video or audio until FFmpeg is installed.</span>
    </template>
    <label v-else class="media-toggle" :title="mediaNative ? 'This model takes the audio or video itself; files over 14 MiB are re-encoded smaller with FFmpeg, and only recordings too long for that get frames and a transcript instead' : snap.model?.acceptsImages === false ? 'This model cannot view images, so only speech is transcribed' : 'Frames go to the model as images; the transcript is saved next to the file'">
      <input type="checkbox" :checked="mediaAttached.some((a) => !a.skipMedia)" @change="setMediaPrepare(($event.target as HTMLInputElement).checked)" />
      {{ mediaLabel }}
    </label>
    <button v-if="!mediaNative && mediaMissing.length" :disabled="reviewingMedia || !!mediaTools.installing" @click="installMediaTools(mediaMissing)">
      {{ mediaTools.progress || (reviewingMedia ? 'Reviewing setup…' : 'Set up recording support…') }}
    </button>
    <button v-if="draftReady(draft) && hasVideo" type="button" title="Draft an investigation prompt using this recording and any supporting files"
      :disabled="draft.text.includes(RECORDING_INVESTIGATION)" @click="addToPrompt(RECORDING_INVESTIGATION)">
      Investigate this recording
    </button>
  </div>
</template>

<style scoped src="./fileChip.css"></style>
<style scoped>
.thumbs {
  display: flex;
  flex-wrap: wrap;
  max-height: clamp(56px, 16vh, 132px);
  overflow-y: auto;
  padding: var(--space-xxs);
  gap: var(--space-xs-sm);
  margin-bottom: var(--space-sm-md);
  cursor: default;
}
.thumbs:empty { display: none; }
.paste-chip { display: inline-flex; align-items: center; gap: var(--space-xs-sm); padding: var(--space-xs) var(--space-sm); color: var(--text-muted); }
.paste-chip:is(:hover, :focus-visible) { color: var(--accent); }
.attachment-enter-active, .attachment-leave-active {
  transition: transform var(--dur-base) var(--ease), opacity var(--dur-base) var(--ease);
}
.attachment-leave-active { transition-duration: var(--dur-fast); }
.attachment-enter-from, .attachment-leave-to { opacity: 0; transform: translateY(4px) scale(.95); }
.media-missing {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-xs-sm) var(--space-sm-md);
  padding: 0 var(--space-xxs) var(--space-xs-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.media-missing svg { flex: none; color: var(--warning); }
.media-missing button {
  padding: 3px 9px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  color: var(--text);
  font-size: var(--text-sm);
}
.media-missing button:hover:not(:disabled) { background: var(--hover); }
.media-missing button:disabled { opacity: var(--disabled); }
.media-toggle { display: inline-flex; align-items: center; gap: var(--space-xs-sm); cursor: pointer; color: var(--text); }
.media-toggle input { margin: 0; accent-color: var(--accent); }
</style>
