<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { motionReduced, useAnimationPlaceholder, useOnScreen } from '../autoplay';
import { files } from '../bridge';

const props = defineProps<{ kind: 'gif' | 'video'; path: string; label: string; workspaceRoot: string }>();
const playing = ref(false);
const loading = ref(false);
const url = ref('');
const error = ref('');
const loadedVideo = ref('');
// A GIF plays by itself once it comes on screen, unless the system asks to reduce motion or the
// reader stopped it. Videos always wait for the reader.
const root = ref<HTMLElement | null>(null);
const video = ref<HTMLVideoElement | null>(null);
const inlineGif = computed(() => props.kind === 'gif' && /^data:image\/gif[;,]/i.test(props.path));
const onScreen = useOnScreen(root, '0px');
const { height: imageHeight, rememberSize } = useAnimationPlaceholder();
let stopped = false;
let tried = false;
let generation = 0;
function reset() {
  video.value?.pause();
  generation++;
  stopped = tried = false;
  playing.value = loading.value = false;
  url.value = error.value = '';
  loadedVideo.value = '';
  imageHeight.value = 0;
}
onBeforeUnmount(reset);
const source = [() => props.path, () => props.kind, () => props.workspaceRoot] as const;
watch(source, reset);
watch([onScreen, motionReduced, ...source], ([on, reduced], [, wasReduced]) => {
  if (!on) video.value?.pause();
  if (props.kind !== 'gif') return;
  if (reduced) {
    // A delayed visibility callback must not cancel an explicit Play under reduced motion.
    if (!wasReduced && (playing.value || loading.value)) stop();
    return;
  }
  if (!on || stopped || tried) return;
  tried = true;
  void show();
});
function stop() {
  stopped = true;
  generation++;
  loading.value = false;
  playing.value = false;
}
async function show() {
  if (loading.value || playing.value) return;
  error.value = '';
  loading.value = true;
  const request = generation;
  try {
    if (!url.value) {
      const result = inlineGif.value ? props.path : props.kind === 'gif'
        ? (await files.readTranscriptImage(props.workspaceRoot, decodeURIComponent(props.path))).url
        : await files.readTranscriptVideo(props.workspaceRoot, decodeURIComponent(props.path));
      if (request !== generation) return;
      url.value = result;
    }
    if (!url.value) throw new Error('No media returned');
    if (props.kind === 'video') loadedVideo.value = decodeURIComponent(props.path);
    playing.value = true;
  } catch { if (request === generation) unavailable(); }
  finally { if (request === generation) loading.value = false; }
}

function unavailable() {
  playing.value = false;
  url.value = '';
  error.value = props.kind === 'video' ? 'Video unavailable or unsupported by this player.' : 'Animation unavailable.';
}
const actionLabel = computed(() => {
  if (loading.value) return 'Loading…';
  if (error.value) return props.kind === 'gif' ? 'Retry animation' : 'Retry video';
  return props.kind === 'gif' ? 'Play animation' : 'Load video';
});
</script>

<template>
  <span ref="root" class="transcript-media" :title="inlineGif ? undefined : path">
    <span class="caption">{{ label }}</span>
    <button v-if="!playing" type="button" class="btn btn-secondary" :disabled="loading" :aria-busy="loading" @click.stop.prevent="show">
      {{ actionLabel }}
    </button>
    <button v-else-if="kind === 'gif'" type="button" class="btn btn-secondary" @click.stop.prevent="stop">Stop animation</button>
    <template v-if="loadedVideo">
      <button type="button" class="btn btn-secondary" @click.stop.prevent="files.openTranscriptVideo(workspaceRoot, loadedVideo)">Open video</button>
      <button type="button" class="btn btn-secondary" @click.stop.prevent="files.saveTranscriptVideo(workspaceRoot, loadedVideo)">Save video…</button>
    </template>
    <span v-if="error" class="error" role="status">{{ error }}</span>
    <span v-if="playing" class="preview">
      <video v-if="kind === 'video'" ref="video" :src="url" controls playsinline preload="metadata" :aria-label="label" @error="unavailable" />
      <img v-else-if="onScreen" :src="url" :alt="label" @load="rememberSize" @error="unavailable" />
      <span v-else aria-hidden="true" :style="{ display: 'block', height: `${imageHeight}px` }" />
    </span>
  </span>
</template>

<style scoped>
.transcript-media { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm); margin: var(--space-xs) 0; }
.caption, .error { font-size: var(--text-sm); color: var(--text-muted); overflow-wrap: anywhere; }
.preview { display: block; flex-basis: 100%; min-width: 0; }
video, img { display: block; max-width: 100%; max-height: 360px; object-fit: contain; border-radius: var(--radius-md); }
video { width: 100%; background: #111; }
</style>
