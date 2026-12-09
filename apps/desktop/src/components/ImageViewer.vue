<script setup lang="ts">
// A generated or mentioned image, shown large, with Open / Show in Finder / Copy path.
import { computed, ref, watch } from "vue";
import { files, type ImageFile } from "../bridge";
import { viewedImage } from "../imageViewer";
import { typeApi } from "../savedTypes";
import { openImageMenu } from "../imageActions";
import { copyText } from "../sessionActions";
import Icon from "./Icon.vue";
import Overlay from "./Overlay.vue";

const file = computed(() => viewedImage.value && 'path' in viewedImage.value ? viewedImage.value : null);
const loadedImage = ref<ImageFile | null>(null);
const image = computed(() => viewedImage.value && 'attachment' in viewedImage.value ? viewedImage.value.attachment : loadedImage.value);
const title = computed(() => file.value?.path ?? image.value?.name);
const error = ref<string | null>(null);

watch(
  file,
  async (viewed) => {
    loadedImage.value = null;
    error.value = null;
    if (!viewed) return;
    try {
      const loaded = viewed.asset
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
  if (!file.value) return;
  if (event.key === "Enter" || ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "o")) {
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
        <button v-if="file" class="btn btn-secondary" title="Open in the default viewer (Enter)" @click="open">
          <Icon name="external" :size="13" /> Open
        </button>
        <button v-if="file" class="btn btn-secondary" title="Show in Finder" @click="reveal">
          <Icon name="folder" :size="13" /> Show in Finder
        </button>
        <button v-if="file" class="icon-btn" title="Copy path (⌘C)" aria-label="Copy path" @click="copyPath">
          <Icon name="copy" :size="14" />
        </button>
        <button class="icon-btn" title="Close (Esc)" aria-label="Close" @click="close">
          <Icon name="cross" :size="14" />
        </button>
      </header>
      <div class="stage" @dblclick="open">
        <img v-if="image" :src="image.url" :alt="image.name" draggable="false" @contextmenu="menu" />
        <p v-else-if="error" class="error">Preview unavailable: {{ error }}</p>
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
  min-width: 120px;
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
.stage {
  display: grid;
  place-items: center;
  min-height: 0;
  overflow: hidden;
}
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
  height: 260px;
  border-radius: var(--radius-md);
  background: var(--hover);
}
.error {
  margin: 0;
  padding: var(--space-xl);
  color: var(--text-faint);
  font-size: var(--text-base);
}
</style>
