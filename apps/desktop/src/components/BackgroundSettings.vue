<script setup lang="ts">
import { localComparison } from "./settings/rowComparison";
import { vRadioGroup } from './settings/radioGroup';
// Artwork behind sessions: built-in or an image of your own, and how it sits behind them.
import { computed, ref } from "vue";
import { files, showToast } from "../bridge";
import { DEFAULT_PREFS, background, CAFE, customUrl, forgetImage, MAX_BLUR, MAX_DIM, PRESETS, useImage } from "../backgrounds";
import { appearance } from "../appearance";
import CafeArtwork from "../features/companion/CafeArtwork.vue";
import BackgroundThumb from "./BackgroundThumb.vue";
import Icon from "./Icon.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SSwitch from "./settings/SSwitch.vue";
import SSegmented from "./settings/SSegmented.vue";

const still = computed(() => PRESETS.filter((p) => !p.moving));
const moving = computed(() => [...PRESETS.filter((p) => p.moving), CAFE]);
const previewCafe = ref(false);
const reduced = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

async function chooseImage() {
  try {
    const path = await files.chooseBackground();
    if (path) await useImage(path);
  } catch (error) {
    showToast(String(error));
  }
}

function pickCustom() {
  if (customUrl.value) background.id = "custom";
  else chooseImage();
}

const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;
const PLACEMENTS = [
  { value: "always", label: "Every chat" },
  { value: "empty", label: "New chats" },
];
</script>

<template>
  <SGroup title="Background" description="Artwork behind your chats, on this computer for every project.">
    <SRow v-if="background.id !== DEFAULT_PREFS.id" label="Artwork"
        v-bind="localComparison(background.id, DEFAULT_PREFS.id, v => background.id = v, 'None')" />
    <div v-radio-group class="s-tiles" role="radiogroup" aria-label="Background">
      <button
        class="s-tile"
        role="radio"
        :aria-checked="background.id === 'none'"
        :class="{ on: background.id === 'none' }"
        @click="background.id = 'none'"
      >
        <span class="art plain" />
        <span>None</span>
      </button>
      <button
        v-for="p in still"
        :key="p.id"
        class="s-tile"
        role="radio"
        :aria-checked="background.id === p.id"
        :class="{ on: background.id === p.id }"
        @click="background.id = p.id"
      >
        <BackgroundThumb :preset="p" class="art" />
        <span>{{ p.name }}</span>
      </button>
      <button
        v-for="p in moving"
        :key="p.id"
        class="s-tile"
        role="radio"
        :aria-checked="background.id === p.id"
        :class="{ on: background.id === p.id }"
        @click="background.id = p.id"
      >
        <BackgroundThumb v-if="'paint' in p" :preset="p" class="art" />
        <span v-else class="art cafe-thumb" @pointerenter="previewCafe = true" @pointerleave="previewCafe = false">
          <CafeArtwork :animated="previewCafe && background.motion" />
        </span>
        <span>{{ p.name }} <span class="s-muted">· animated</span></span>
      </button>
      <button
        class="s-tile"
        role="radio"
        :aria-checked="background.id === 'custom'"
        :data-explicit="customUrl ? undefined : ''"
        :class="{ on: background.id === 'custom' }"
        :title="background.path ?? 'Choose an image'"
        @click="pickCustom"
      >
        <img v-if="customUrl" class="art" :src="customUrl" alt="" />
        <span v-else class="art add"><Icon name="image" :size="20" /></span>
        <span>{{ customUrl ? "Your image" : "Your image…" }}</span>
      </button>
    </div>

    <SRow v-if="background.path" label="Your image" :description="fileName(background.path)">
      <button class="btn btn-secondary" @click="chooseImage">Change…</button>
      <button class="btn btn-secondary" @click="forgetImage">Remove</button>
    </SRow>
    <template v-if="background.id !== 'none'">
      <SRow label="Show behind"
        v-bind="localComparison(background.placement, DEFAULT_PREFS.placement, v => background.placement = v, PLACEMENTS.find(p => p.value === DEFAULT_PREFS.placement)?.label)"
        description="Every chat, or only a new one before the first prompt.">
        <SSegmented v-model="background.placement" :options="PLACEMENTS" label="Show behind" />
      </SRow>
    </template>
    <template v-if="(background.id !== 'none' && background.placement === 'always') || appearance.companionCafe !== 'off'">
      <SRow label="Dim behind chats"
        v-bind="localComparison(background.dim, DEFAULT_PREFS.dim, v => background.dim = v, `${Math.round(DEFAULT_PREFS.dim * 100)}%`)"
        description="Fade artwork evenly across the chat.">
        <label class="slider">
          <input v-model.number="background.dim" type="range" min="0" :max="MAX_DIM" step="0.01" aria-label="Dim" :aria-valuetext="`${Math.round(background.dim * 100)}%`" />
          <span class="mono">{{ Math.round(background.dim * 100) }}%</span>
        </label>
      </SRow>
      <SRow label="Background blur"
        v-bind="localComparison(background.blur, DEFAULT_PREFS.blur, v => background.blur = v, `${DEFAULT_PREFS.blur} px`)"
        description="Soften details while messages are on screen.">
        <label class="slider">
          <input v-model.number="background.blur" type="range" min="0" :max="MAX_BLUR" aria-label="Background blur" :aria-valuetext="`${background.blur} px`" />
          <span class="mono">{{ background.blur }}px</span>
        </label>
      </SRow>
    </template>
    <template v-if="background.id !== 'none'">
      <SRow
        label="Motion"
        v-bind="localComparison(background.motion, DEFAULT_PREFS.motion, v => background.motion = v)"
        :description="reduced ? 'Your system asks to reduce motion, so animated artwork holds still anyway.' : 'Animated artwork moves slowly. It pauses while you type or scroll, and holds still on battery power.'"
      >
        <SSwitch v-model="background.motion" label="Motion" />
      </SRow>
    </template>
  </SGroup>
</template>

<style scoped>
.cafe-thumb {
  position: relative;
  overflow: hidden;
}
.add {
  display: grid;
  place-items: center;
  border: 1px dashed var(--border-strong);
  box-shadow: none !important;
  color: var(--text-faint);
}
.plain {
  background: var(--bg);
}
.slider {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.slider input {
  width: clamp(96px, 24vw, 150px);
  accent-color: var(--accent);
}
.slider span {
  width: 34px;
  text-align: right;
}
</style>
