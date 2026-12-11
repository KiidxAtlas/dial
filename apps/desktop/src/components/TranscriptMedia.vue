<script setup lang="ts">
import { ref, watch } from 'vue';
import { motionReduced, useOnScreen } from '../autoplay';
import { files } from '../bridge';

const props = defineProps<{ kind: 'gif' | 'video'; path: string; label: string; workspaceRoot: string }>();
const playing = ref(false);
const loading = ref(false);
const url = ref('');
const error = ref('');
// A GIF plays by itself once it comes on screen, unless the system asks to reduce motion or the
// reader stopped it. Videos always wait for the reader.
const root = ref<HTMLElement | null>(null);
const onScreen = useOnScreen(root);
let stopped = false;
let tried = false;
watch([onScreen, motionReduced], ([on, reduced]) => {
  if (props.kind !== 'gif' || !on || reduced || stopped || tried) return;
  tried = true;
  void show();
});
function stop() {
  stopped = true;
  playing.value = false;
}
async function show() {
  if (loading.value || playing.value) return;
  error.value = '';
  loading.value = true;
  try {
    if (!url.value) {
      url.value = props.kind === 'gif'
        ? (await files.readTranscriptImage(props.workspaceRoot, decodeURIComponent(props.path))).url
        : await files.readTranscriptVideo(props.workspaceRoot, decodeURIComponent(props.path));
    }
    if (!url.value) throw new Error('No media returned');
    playing.value = true;
  } catch { unavailable(); }
  finally { loading.value = false; }
}

function unavailable() {
  playing.value = false;
  url.value = '';
  error.value = props.kind === 'video' ? 'Video unavailable or unsupported by this player.' : 'Animation unavailable.';
}
</script>

<template>
  <span ref="root" class="transcript-media" :title="path">
    <span class="caption">{{ label }}</span>
    <button v-if="!playing" type="button" class="btn btn-secondary" :disabled="loading" @click.stop.prevent="show">
      {{ loading ? 'Loading…' : kind === 'gif' ? 'Play animation' : 'Load video' }}
    </button>
    <button v-else-if="kind === 'gif'" type="button" class="btn btn-secondary" @click.stop.prevent="stop">Stop animation</button>
    <span v-if="error" class="error" role="status">{{ error }}</span>
    <span v-if="playing" class="preview">
      <video v-if="kind === 'video'" :src="url" controls playsinline preload="metadata" :aria-label="label" @error="unavailable" />
      <img v-else :src="url" :alt="label" @error="unavailable" />
    </span>
  </span>
</template>

<style scoped>
.transcript-media { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm); margin: var(--space-xs) 0; }
.caption, .error { font-size: var(--text-sm); color: var(--text-muted); }
.preview { display: block; flex-basis: 100%; min-width: 0; }
video, img { display: block; max-width: 100%; max-height: 360px; object-fit: contain; border-radius: var(--radius-md); }
video { width: 100%; background: #111; }
</style>
