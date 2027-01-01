<script lang="ts">
import { shallowRef, watch as watchShared } from "vue";
import { snapshot, type ImageFile } from "../bridge";

// Shared by every row. Generated files are never overwritten, so a path's preview is reused
// across snapshots and re-renders instead of being read again.
const cache = new Map<string, Promise<ImageFile>>();
// The open project, followed once for all rows: a conversation with many images would otherwise
// run one watcher per image for every snapshot of a streaming answer.
const projectRoot = shallowRef(snapshot.value?.workspace?.root);
watchShared(() => snapshot.value?.workspace?.root, (root) => { projectRoot.value = root; }, { flush: "sync" });
</script>

<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { motionReduced, useAnimationPlaceholder, useOnScreen } from '../autoplay';
import { files } from "../bridge";
import { copyImage, openImageMenu } from "../imageActions";
import { viewAttachment, viewImage } from "../imageViewer";
import Icon from "./Icon.vue";

/** One image a tool wrote, shown in the conversation. Click opens it larger in the viewer;
 * right-click copies or saves it. `compact`: a thumbnail under a folded run of calls. */
const props = defineProps<{ path: string; compact?: boolean }>();
/** A file name cut in the middle to fit under a thumbnail, keeping its start and its extension:
 *  "128x128@2x.png" → "128…x.png". */
function shortName(name: string, room = 9) {
  if (name.length <= room) return name;
  return `${name.slice(0, room - 6)}…${name.slice(-5)}`;
}

const image = ref<ImageFile | null>(null);
const pathName = computed(() => props.path.startsWith('artifact://') ? 'Image' : props.path.split(/[\\/]/).at(-1)!);
const error = ref<string | null>(null);
const figure = ref<HTMLElement | null>(null);
const visible = useOnScreen(figure, '0px');
// Defer the read until first displayed, without clearing a loaded preview every time it scrolls out.
const requested = ref(false);
const retries = ref(0);
watch(visible, on => { if (on) requested.value = true; });
const { height, rememberSize } = useAnimationPlaceholder();
const animated = computed(() => /^data:image\/gif[;,]/i.test(image.value?.url ?? ''));
const key = computed(() => JSON.stringify([projectRoot.value, props.path]));
function decodeFailed() {
  cache.delete(key.value);
  image.value = null;
  error.value = 'unsupported or damaged image';
}

watch(
  [() => props.path, projectRoot, requested, retries],
  async ([path, root, loadNow], _, onCleanup) => {
    let current = true;
    onCleanup(() => { current = false; });
    image.value = null;
    error.value = null;
    height.value = 0;
    if (!root) { error.value = 'No project open'; return; }
    if (!loadNow) return;
    let load = cache.get(key.value);
    if (!load) {
      load = files.readTranscriptImage(root, path);
      if (cache.size >= 16) cache.delete(cache.keys().next().value!);
      cache.set(key.value, load);
      // Rejects and empty replies should not poison the shared cache after unmount.
      const cacheKey = key.value;
      const forget = () => { if (cache.get(cacheKey) === load) cache.delete(cacheKey); };
      void load.then(result => { if (!result?.url) forget(); }, forget);
    }
    try {
      const loaded = await load;
      if (!current) return;
      // An empty reply would otherwise leave the placeholder shimmering for good.
      if (loaded?.url) image.value = loaded;
      else error.value = 'the file could not be read';
    } catch (failure) {
      if (current) error.value = String(failure) || 'the file could not be read';
    }
  },
  { immediate: true },
);

function openInViewer() {
  if (props.path.startsWith("artifact://") && image.value) viewAttachment(image.value);
  else viewImage(props.path);
}

function menu(event: MouseEvent) {
  const shown = image.value;
  if (!shown) return;
  openImageMenu(event, {
    name: shown.name,
    url: shown.url,
    absolute: props.path.startsWith("artifact://") ? undefined : shown.path,
    open: { label: "View larger", run: openInViewer },
  });
}
</script>

<template>
  <figure ref="figure" class="generated" :class="{ compact }">
    <button v-if="image" class="frame" :title="compact ? `${image.name} — click to view` : `View ${image.name}`" @click.stop="openInViewer" @contextmenu="menu">
      <span v-if="animated && (!visible || motionReduced)" class="still" :style="{ height: height ? `${height}px` : undefined }">View GIF</span>
      <img v-else :src="image.url" :alt="image.name" draggable="false" @load="rememberSize" @error="decodeFailed" />
    </button>
    <div v-else-if="error" class="missing" :title="`${path}: ${error}`" role="status">
      <template v-if="compact">No preview<span class="sr-only"> of {{ path }}</span></template>
      <template v-else>Preview unavailable for {{ path }}: {{ error }}</template>
      <button v-if="projectRoot" class="btn btn-secondary" type="button" :aria-label="`Retry preview of ${path}`" @click.stop="retries++">Retry</button>
    </div>
    <div v-else class="loading" :class="{ pending: visible && !motionReduced }" />
    <figcaption v-if="image && !compact">
      <button class="name mono truncate" :title="path" @click.stop="openInViewer">{{ image.name }}</button>
      <button class="act" title="Copy image" aria-label="Copy image" @click.stop="copyImage(image.url)"><Icon name="copy" :size="13" /></button>
      <button v-if="!path.startsWith('artifact://')" class="act" title="Show in Finder" aria-label="Show in Finder" @click.stop="files.reveal(path)">
        <Icon name="folder" :size="13" />
      </button>
    </figcaption>
    <!-- Named before it loads, so the finished thumbnail does not push the text below it down. -->
    <figcaption v-if="compact" class="chip-name mono" :title="path">{{ shortName(image?.name ?? pathName, 20) }}</figcaption>
  </figure>
</template>

<style scoped>
.generated {
  margin: 0;
  max-width: 100%;
}
.frame {
  display: block;
  max-width: 100%;
  padding: 0;
  border-radius: var(--radius-md);
  overflow: hidden;
  box-shadow: inset 0 0 0 1px var(--border);
  cursor: zoom-in;
  -webkit-user-select: none;
  user-select: none;
}
img {
  display: block;
  max-width: 100%;
  max-height: 240px;
  object-fit: contain;
  -webkit-user-drag: none;
  pointer-events: none;
  animation: fade-in var(--dur-slow) var(--ease) both;
}
@keyframes fade-in { from { opacity: 0; } }
.loading {
  width: 240px;
  max-width: 100%;
  height: 160px;
  border-radius: var(--radius-md);
  background: linear-gradient(90deg, var(--hover) 0%, var(--active) 50%, var(--hover) 100%) 0 0 / 200% 100%;
}
.pending {
  animation: shimmer 1.4s linear infinite;
}
@keyframes shimmer { to { background-position: -200% 0; } }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
/* Under a folded run: a small thumbnail named like the file chips beside it. */
.compact {
  display: flex;
  flex-direction: column;
  gap: 5px;
  width: 96px;
}
.compact .frame {
  border-radius: var(--radius-md);
  box-shadow: inset 0 0 0 1px var(--border-strong), 0 2px 8px rgb(0 0 0 / 18%);
  transition: transform var(--dur-base) var(--ease), box-shadow var(--dur-base) var(--ease);
}
.compact .frame:hover {
  transform: translateY(-1px);
  box-shadow: inset 0 0 0 1px var(--focus-border), 0 6px 18px rgb(0 0 0 / 26%);
}
.compact img {
  width: 96px;
  height: 64px;
  object-fit: cover;
}
.compact .loading,
.compact .missing {
  width: 96px;
  height: 64px;
}
.chip-name {
  font-size: var(--text-xs);
  color: var(--text-faint);
  line-height: 1.35;
  overflow-wrap: anywhere;
  text-align: center;
}
.compact .missing {
  display: grid;
  place-items: center;
  margin: 0;
  padding: var(--space-xs-sm);
  border-radius: var(--radius-md);
  box-shadow: inset 0 0 0 1px var(--border);
  font-size: var(--text-xs);
  text-align: center;
}
@media (prefers-reduced-motion: reduce) {
  img, .loading { animation: none; }
}
.still { display: block; padding: var(--space-sm); font-size: var(--text-sm); }
.missing {
  overflow-wrap: anywhere;
  margin-top: var(--space-xs);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
figcaption {
  display: flex;
  align-items: center;
  gap: var(--space-xxs);
  max-width: 100%;
  margin-top: var(--space-xs);
}
.name {
  min-width: 0;
  padding: var(--space-xxs) var(--space-xs);
  margin-left: -4px;
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--accent);
  text-align: left;
  cursor: pointer;
}
.name:hover {
  text-decoration: underline;
}
.act {
  display: grid;
  flex: none;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
}
.act:hover,
.name:hover {
  background: var(--hover);
}
.act:hover {
  color: var(--text);
}
</style>
