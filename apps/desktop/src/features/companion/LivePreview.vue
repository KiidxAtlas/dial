<script setup lang="ts">
import { computed, onScopeDispose, ref, watch, watchPostEffect } from 'vue';
import { parseLivePoint } from './livePoint';

const props = defineProps<{
  compact?: boolean;
  frame: string;
  reply: string;
  provisional?: string;
  preview?: MediaStream;
  observeChanges?: boolean;
  classify?: (before: string, after: string) => Promise<string>;
}>();
const emit = defineEmits<{ changed: [] }>();
const expanded = ref(false);
function toggle() { expanded.value = !expanded.value; }
defineExpose({ expanded, toggle });
const video = ref<HTMLVideoElement>();
const still = ref<HTMLImageElement>();
const changed = ref(false);
const point = computed(() => changed.value ? null : parseLivePoint(props.reply || props.provisional || ''));
const hint = ref('');
let revision = 0;
watch(() => [props.preview, props.reply, props.frame], () => {
  revision++;
  changed.value = false;
  hint.value = '';
});
watch(() => props.classify, () => { revision++; hint.value = ''; });
onScopeDispose(() => { revision++; });
const source = computed(() => `data:image/${props.frame.startsWith('iVBOR') ? 'png' : 'jpeg'};base64,${props.frame}`);

// One bounded pair per retired target, never the continuous stream or a chat attachment.
function thumbnail(input: HTMLVideoElement | HTMLImageElement, width: number, height: number) {
  const scale = Math.min(1, 640 / Math.max(width, height));
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  try {
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('Preview unavailable');
    ctx.drawImage(input, 0, 0, canvas.width, canvas.height);
    const url = canvas.toDataURL('image/jpeg', 0.8);
    if (!url.startsWith('data:image/jpeg;base64,')) throw new Error('JPEG unavailable');
    return url.slice('data:image/jpeg;base64,'.length);
  } finally { canvas.width = 0; }
}

async function explainChange(image: HTMLImageElement, player: HTMLVideoElement) {
  if (!props.classify) return;
  const track = props.preview?.getVideoTracks()[0];
  if (!track?.enabled || track.muted || track.readyState !== 'live') return;
  const token = revision;
  hint.value = 'Checking locally…';
  try {
    const label = await props.classify(
      thumbnail(image, image.naturalWidth, image.naturalHeight),
      thumbnail(player, player.videoWidth, player.videoHeight),
    );
    if (token !== revision) return;
    switch (label) {
      case 'error': hint.value = 'Possible error message'; break;
      case 'success': hint.value = 'Possible completion message'; break;
      case 'navigation': hint.value = 'Looks like a different page'; break;
      default: hint.value = '';
    }
  } catch {
    if (token === revision) hint.value = 'Local Omni unavailable';
  }
}

// Compare for a picker target or an explicitly armed change stream.
// Use the sent snapshot, not the first frame after a potentially slow reply.
watchPostEffect(onCleanup => {
  const player = video.value;
  const stream = props.preview;
  const image = still.value;
  if (!stream || !player || !image || changed.value || !props.frame || !props.reply) return;
  if (!point.value && !props.observeChanges) return;
  const canvas = document.createElement('canvas');
  canvas.width = 48;
  canvas.height = 27;
  const ctx = canvas.getContext('2d', { willReadFrequently: true });
  if (!ctx) return;
  const pixels = (input: HTMLVideoElement | HTMLImageElement) => {
    ctx.drawImage(input, 0, 0, canvas.width, canvas.height);
    return ctx.getImageData(0, 0, canvas.width, canvas.height).data;
  };
  let reference: Uint8ClampedArray | undefined;
  let nextCheck = 0;
  let stable = 0;
  const check = (now: number) => {
    if (!image.naturalWidth || player.readyState < 2) return;
    reference ??= pixels(image);
    const current = pixels(player);
    // Ignore compression noise and small moving elements like the cursor.
    let different = 0;
    for (let i = 0; i < current.length; i += 4) {
      const delta = Math.abs(reference[i] - current[i]) + Math.abs(reference[i + 1] - current[i + 1])
        + Math.abs(reference[i + 2] - current[i + 2]);
      if (delta > 96) different++;
    }
    if (different > canvas.width * canvas.height * 0.15) {
      changed.value = true;
      if (parseLivePoint(props.reply)) void explainChange(image, player);
      emit('changed');
      return;
    }
    // Back off once stable. No timer or canvas readback for a static source
    // that has stopped delivering frames.
    nextCheck = now + (++stable < 4 ? 500 : 1000);
  };
  let id: number | undefined;
  let timer: number | undefined;
  const compare = () => {
    check(performance.now());
    if (changed.value) return;
    id = player.requestVideoFrameCallback(now => {
      // Defer rather than discard the last frame before the source goes quiet.
      if (now < nextCheck) timer = window.setTimeout(compare, nextCheck - now);
      else compare();
    });
  };
  if (image.complete) compare();
  else image.addEventListener('load', compare, { once: true });
  onCleanup(() => {
    image.removeEventListener('load', compare);
    window.clearTimeout(timer);
    if (id !== undefined) player.cancelVideoFrameCallback(id);
    canvas.width = 0;
  });
});
</script>

<template>
  <button v-if="preview || frame" class="live-preview" :class="{ compact }" type="button" :aria-expanded="expanded"
    :aria-label="expanded ? 'Shrink screen preview' : 'Expand screen preview'"
    :title="expanded ? 'Shrink screen preview' : 'Expand screen preview'"
    @click="toggle">
    <span class="live-image">
      <video v-if="preview" ref="video" :class="{ behind: point }" :srcObject="preview" muted autoplay playsinline aria-hidden="true" />
      <img v-if="!preview || point || (observeChanges && reply)" ref="still" :src="source" :class="{ reference: preview && !point }" alt="" draggable="false" />
      <span v-if="point" class="live-point" aria-hidden="true"
        :style="{ left: `${point.x / 10}%`, top: `${point.y / 10}%` }">
        <svg viewBox="0 0 24 24" :style="{ transform: `scale(${point.x > 800 ? -1 : 1}, ${point.y > 800 ? -1 : 1})` }">
          <path d="M2 2L21 10L13 13L10 21Z" fill="white" stroke="black" stroke-width="2" stroke-linejoin="round" />
        </svg>
      </span>
    </span>
    <span v-if="!compact || expanded">{{ expanded ? 'Shrink' : 'Expand' }} screen preview</span>
    <span role="status" aria-atomic="true">
      <template v-if="point && provisional">Draft target</template>
      <template v-else-if="point && compact && !expanded">Target marked</template>
      <template v-else-if="point">Target: {{ point.x / 10 }}% from left, {{ point.y / 10 }}% from top</template>
      <template v-else-if="changed">Screen changed · {{ hint || 'Ask again for a new target' }}</template>
    </span>
  </button>
</template>

<style scoped>
.live-preview {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-xs);
  width: 100%;
  padding: var(--space-sm);
  color: var(--text-muted);
  font-size: var(--text-sm);
  cursor: zoom-in;
}
.live-preview[aria-expanded='true'] { cursor: zoom-out; }
.live-preview:hover { color: var(--text); background: var(--hover); }
.live-image { position: relative; max-width: 100%; }
.live-image :is(img, video) { display: block; max-width: 100%; max-height: 72px; user-select: none; }
.live-image video.behind { position: absolute; inset: 0; width: 100%; height: 100%; }
.live-image img { position: relative; }
.live-image img.reference { display: none; }
.live-preview[aria-expanded='true'] :is(img, video) { max-height: 45vh; }
.compact[aria-expanded='false'] {
  width: auto;
  max-width: 90px;
  padding: 0;
  font-size: var(--text-xs);
}
.compact[aria-expanded='false'] :is(img, video) { max-height: 24px; border-radius: var(--radius-sm); }
.compact[aria-expanded='false']:has(.live-point) { flex-direction: row; max-width: none; }
.compact[aria-expanded='false'] [role='status']:empty { display: none; }
.compact[aria-expanded='true'] { order: 1; padding: 0; }
.compact[aria-expanded='true'] :is(img, video) { max-height: 28vh; }
.live-point {
  position: absolute;
  transform: translate(-50%, -50%);
  pointer-events: none;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  border: 2px solid #ffda55;
  box-shadow: 0 0 0 1px black, inset 0 0 0 1px black, 0 0 0 5px rgb(255 218 85 / 25%);
}
.live-point svg {
  position: absolute;
  left: 50%;
  top: 50%;
  width: 100%;
  height: 100%;
  transform-origin: top left;
}
.live-preview[aria-expanded='true'] .live-point { width: 28px; height: 28px; }
.compact[aria-expanded='false'] .live-point {
  width: 12px;
  height: 12px;
  border-width: 1px;
}
</style>
