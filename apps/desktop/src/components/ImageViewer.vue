<script setup lang="ts">
// A generated or mentioned image, shown large, with Open / Show in Finder / Copy path.
import { computed, ref, watch } from "vue";
import { files, snapshot, type ImageFile } from "../bridge";
import { viewedImage } from "../imageViewer";
import { typeApi } from "../savedTypes";
import { openImageMenu, saveImage } from "../imageActions";
import { copyText } from "../sessionActions";
import Icon from "./Icon.vue";
import Overlay from "./Overlay.vue";

const file = computed(() => viewedImage.value && 'path' in viewedImage.value ? viewedImage.value : null);
const loadedImage = ref<ImageFile | null>(null);
const image = computed(() => viewedImage.value && 'attachment' in viewedImage.value ? viewedImage.value.attachment : loadedImage.value);
const title = computed(() => file.value?.path ?? image.value?.name);
const error = ref<string | null>(null);
const actualSize = ref(false);

// This teleported overlay outlives transcript rows. Retire their file actions too.
watch([() => snapshot.value?.workspace?.root, () => snapshot.value?.sessionId], close);

watch(
  viewedImage,
  async (viewed) => {
    loadedImage.value = null;
    error.value = null;
    actualSize.value = false;
    if (!viewed || !('path' in viewed)) return;
    try {
      const loaded = viewed.asset || viewed.external
        ? await files.readImage(viewed.absolute)
        : await files.readTranscriptImage(viewed.root!, viewed.path);
      if (viewedImage.value === viewed) loadedImage.value = loaded;
    } catch (failure) {
      if (viewedImage.value === viewed) error.value = String(failure);
    }
  },
  { immediate: true },
);

function close() {
  viewedImage.value = null;
}

function open() {
  const v = file.value;
  if (!v) return;
  if (v.asset) void typeApi.openAsset(v.absolute);
  else if (v.external) void files.openExternalFile(v.absolute);
  else if (v.root) void files.openTranscriptImage(v.root, v.path);
}
function reveal() {
  const v = file.value;
  if (v) void files.reveal(v.absolute);
}

function copyPath() {
  const v = file.value;
  if (v) void copyText(v.absolute, "Path copied");
}

function menu(event: MouseEvent) {
  const shown = image.value;
  if (!shown) return;
  const v = file.value;
  openImageMenu(event, {
    name: shown.name,
    url: shown.url,
    absolute: v?.absolute,
    open: v ? { label: "Open", run: open } : undefined,
  });
}

/** Keys beyond Esc, which the overlay handles. */
function onKey(event: KeyboardEvent) {
  if (!file.value || event.defaultPrevented || event.isComposing) return;
  // Enter on a focused control belongs to that control, not the dialog shortcut.
  if ((event.key === "Enter" && event.target === event.currentTarget) || ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "o")) {
    event.preventDefault();
    open();
  } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "c" && !getSelection()?.toString()) {
    event.preventDefault();
    copyPath();
  }
}
</script>

<template>
  <Overlay :open="!!viewedImage" :label="title" width="1100px" max-height="100%" media teleport @close="close" @keydown="onKey">
    <div class="viewer">
      <header>
        <span class="name mono truncate" :title="file?.absolute ?? title">{{ title }}</span>
        <template v-if="image?.url && !error">
          <button class="icon-btn" :title="actualSize ? 'Fit image' : 'Actual size'" :aria-label="actualSize ? 'Fit image' : 'Actual size'" @click="actualSize = !actualSize">
            <Icon :name="actualSize ? 'minus' : 'plus'" :size="14" />
          </button>
          <button class="icon-btn" title="Save image as…" aria-label="Save image as…" @click="saveImage(image)">
            <Icon name="download" :size="14" />
          </button>
        </template>
        <button v-if="file" class="btn btn-secondary" aria-label="Open" title="Open in the default viewer (Enter)" @click="open">
          <Icon name="external" :size="13" /> <span>Open</span>
        </button>
        <button v-if="file" class="btn btn-secondary" aria-label="Show in folder" title="Show in folder" @click="reveal">
          <Icon name="folder" :size="13" /> <span>Show in folder</span>
        </button>
        <button v-if="file" class="icon-btn" title="Copy path (⌘C)" aria-label="Copy path" @click="copyPath">
          <Icon name="copy" :size="14" />
        </button>
        <button class="icon-btn" title="Close (Esc)" aria-label="Close" @click="close">
          <Icon name="cross" :size="14" />
        </button>
      </header>
      <div class="stage" :class="{ actual: actualSize }" :tabindex="actualSize ? 0 : undefined" @dblclick="open">
        <p v-if="error || (image && !image.url)" class="error" role="status">Preview unavailable: {{ error || 'Empty image' }}</p>
        <img v-else-if="image" :key="image.url" :src="image.url" :alt="image.name" draggable="false"
          @error="error = 'Could not decode image'" @contextmenu="menu" />
        <div v-else class="loading" />
      </div>
    </div>
  </Overlay>
</template>

<style scoped>
.viewer {
  display: flex;
  flex-direction: column;
  gap: var(--space-sm-md);
  min-height: 0;
  padding: var(--space-md);
}
header {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  min-width: 0;
}
.name {
  flex: 1;
  min-width: 0;
  margin-right: var(--space-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
header .btn {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  white-space: nowrap;
}
@media (max-width: 560px) {
  header .btn { width: 28px; padding: 0; justify-content: center; }
  header .btn span { display: none; }
}
.stage {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  place-items: center;
  min-height: 0;
  overflow: hidden;
}
.stage.actual {
  display: block;
  overflow: auto;
  max-height: calc(100vh - 140px);
}
.actual img { max-width: none; max-height: none; margin: auto; }
img {
  display: block;
  max-width: 100%;
  max-height: calc(100vh - 140px);
  border-radius: var(--radius-md);
  object-fit: contain;
  -webkit-user-drag: none;
}
.loading {
  width: 360px;
  max-width: 100%;
  height: 260px;
  border-radius: var(--radius-md);
  background: var(--hover);
}
.error {
  margin: 0;
  overflow-wrap: anywhere;
  padding: var(--space-xl);
  color: var(--text-faint);
  font-size: var(--text-base);
}
</style>
