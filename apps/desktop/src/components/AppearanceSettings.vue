<script setup lang="ts">
import { localComparison } from "./settings/rowComparison";
import { vRadioGroup } from './settings/radioGroup';
import { DEFAULTS } from "../appearancePrefs";
import { computed } from "vue";
// How the app looks on this computer: light, dark or the system's theme, zoom, and the
// background behind sessions.
import { appearance, PALETTES, resolvedTheme, TRANSCRIPT_SIZE, zoomBy, ZOOM_STEPS, type PerformanceProfile, type Theme } from "../appearance";
import Icon from "./Icon.vue";
import BackgroundSettings from "./BackgroundSettings.vue";
import SSegmented from './settings/SSegmented.vue';
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SSwitch from "./settings/SSwitch.vue";
import SNumber from "./settings/SNumber.vue";
import { terminalPrefs, TERMINAL_FONT_SIZE, TERMINAL_SCROLLBACK } from "../terminalPrefs";

const THEMES: { id: Theme; name: string }[] = [
  { id: "system", name: "Match system" },
  { id: "light", name: "Light" },
  { id: "dark", name: "Dark" },
];
const PROFILES: { value: PerformanceProfile; label: string }[] = [
  { value: "economy", label: "Economy" },
  { value: "balanced", label: "Balanced" },
  { value: "performance", label: "Performance" },
];
const profileDescription = computed(() => {
  if (appearance.performanceProfile === "economy") return "Hold chat backgrounds still, skip text fades and wait for a click before starting new GIFs, demos and walkthroughs. Running tasks are unaffected.";
  if (appearance.performanceProfile === "performance") return "Keep animations, live previews and proactive interface updates active when the machine has headroom.";
  return "Balanced motion and background responsiveness. Recommended default.";
});
function setProfile(profile: PerformanceProfile) {
  appearance.performanceProfile = profile;
  appearance.economy = profile === "economy";
}
/** The Light/Dark sketches show the chosen colour theme. */
const current = computed(() => PALETTES.find((p) => p.id === appearance.palette) ?? PALETTES[0]);
</script>

<template>
  <SGroup title="Theme">
    <SRow v-if="appearance.theme !== DEFAULTS.theme" label="App theme"
        v-bind="localComparison(appearance.theme, DEFAULTS.theme, v => appearance.theme = v, 'Match system')" />
    <div v-radio-group class="s-tiles" role="radiogroup" aria-label="Theme">
      <button
        v-for="t in THEMES"
        :key="t.id"
        class="s-tile"
        role="radio"
        :aria-checked="appearance.theme === t.id"
        :class="{ on: appearance.theme === t.id }"
        @click="appearance.theme = t.id"
      >
        <span class="art sketch" :class="t.id">
          <span class="half light" :style="{ background: current.light.bg, '--dot': current.light.accent }"><i /><b /><b class="short" /></span>
          <span class="half dark" :style="{ background: current.dark.bg, '--dot': current.dark.accent }"><i /><b /><b class="short" /></span>
        </span>
        <span>{{ t.name }}</span>
      </button>
    </div>
    <SRow label="Zoom"
      v-bind="localComparison(appearance.zoom, DEFAULTS.zoom, () => zoomBy(0), '100%')"
      description="Text and controls everywhere. ⌘+ and ⌘− work anywhere; ⌘0 resets.">
      <div class="zoom">
        <button title="Zoom out (⌘−)" aria-label="Zoom out" :disabled="appearance.zoom === ZOOM_STEPS[0]" @click="zoomBy(-1)">
          <Icon name="minus" :size="12" />
        </button>
        <button class="value mono" title="Actual size (⌘0)" @click="zoomBy(0)">{{ Math.round(appearance.zoom * 100) }}%</button>
        <button
          title="Zoom in (⌘+)"
          aria-label="Zoom in"
          :disabled="appearance.zoom === ZOOM_STEPS[ZOOM_STEPS.length - 1]"
          @click="zoomBy(1)"
        >
          <Icon name="plus" :size="12" />
        </button>
      </div>
    </SRow>
    <SRow label="Transcript text size"
      v-bind="localComparison(appearance.transcriptSize, TRANSCRIPT_SIZE.default, v => appearance.transcriptSize = v, `${TRANSCRIPT_SIZE.default} px`)"
      description="Messages only.">
      <SNumber v-model="appearance.transcriptSize" label="Transcript text size" unit="px" integer :min="TRANSCRIPT_SIZE.min" :max="TRANSCRIPT_SIZE.max" />
    </SRow>
    <SRow label="Performance profile"
      v-bind="localComparison(appearance.performanceProfile, DEFAULTS.performanceProfile, setProfile, 'Balanced')"
      :description="profileDescription">
      <SSegmented :model-value="appearance.performanceProfile" :options="PROFILES" label="Performance profile" @update:model-value="setProfile($event as PerformanceProfile)" />
    </SRow>
  </SGroup>
  <SGroup title="Color theme">
    <SRow v-if="appearance.palette !== DEFAULTS.palette" label="Color theme"
        v-bind="localComparison(appearance.palette, DEFAULTS.palette, v => appearance.palette = v, PALETTES.find(p => p.id === DEFAULTS.palette)?.name)" />
    <div v-radio-group class="s-tiles palettes" role="radiogroup" aria-label="Color theme">
      <button
        v-for="p in PALETTES"
        :key="p.id"
        class="s-tile"
        role="radio"
        :aria-checked="appearance.palette === p.id"
        :class="{ on: appearance.palette === p.id }"
        @click="appearance.palette = p.id"
      >
        <!-- The theme in effect leads; the other set shows beside it. -->
        <span class="art swatch">
          <span
            v-for="mode in (resolvedTheme() === 'light' ? ['light', 'dark'] as const : ['dark', 'light'] as const)"
            :key="mode"
            class="half"
            :style="{ background: p[mode].bg, '--card': p[mode].surface, '--dot': p[mode].accent }"
          ><i /><b /><b class="short" /></span>
        </span>
        <span>{{ p.name }}</span>
      </button>
    </div>
  </SGroup>
  <SGroup title="In answers">
    <SRow label="Interactive cards"
      v-bind="localComparison(appearance.cards, DEFAULTS.cards, v => appearance.cards = v)"
      description="Calculators, guides, comparisons and more, added when they help. Off stops asking for them and shows their JSON.">
      <SSwitch v-model="appearance.cards" label="Interactive cards" />
    </SRow>
    <SRow label="Diagrams and charts"
      v-bind="localComparison(appearance.diagrams, DEFAULTS.diagrams, v => appearance.diagrams = v)"
      description="Mermaid diagrams and charts, added when they help. Off stops asking for them and shows their source.">
      <SSwitch v-model="appearance.diagrams" label="Diagrams and charts" />
    </SRow>
  </SGroup>
  <SGroup title="Terminal">
    <SRow label="Font size"
      v-bind="localComparison(terminalPrefs.fontSize, TERMINAL_FONT_SIZE.default, v => terminalPrefs.fontSize = v, `${TERMINAL_FONT_SIZE.default} px`)"
      description="Your own shells in the Terminal panel. Open terminals change at once.">
      <SNumber v-model="terminalPrefs.fontSize" label="Terminal font size" unit="px" :min="TERMINAL_FONT_SIZE.min" :max="TERMINAL_FONT_SIZE.max" :step="TERMINAL_FONT_SIZE.step" />
    </SRow>
    <SRow label="Scrollback"
      v-bind="localComparison(terminalPrefs.scrollback, TERMINAL_SCROLLBACK.default, v => terminalPrefs.scrollback = v, `${TERMINAL_SCROLLBACK.default} lines`)"
      description="Lines each terminal keeps above the screen. More uses more memory.">
      <SNumber v-model="terminalPrefs.scrollback" label="Terminal scrollback" unit="lines" integer :min="TERMINAL_SCROLLBACK.min" :max="TERMINAL_SCROLLBACK.max" :step="TERMINAL_SCROLLBACK.step" />
    </SRow>
  </SGroup>
  <SGroup title="Companion background">
    <SRow label="Rainy Day Café"
      v-bind="localComparison(appearance.companionCafe, DEFAULTS.companionCafe, v => appearance.companionCafe = v, 'Off')"
      description="For Companion chats and the floating widget. Reduce Motion keeps the artwork still.">
      <SSegmented v-model="appearance.companionCafe" label="Rainy Day Café" :options="[
        { value: 'off', label: 'Off' }, { value: 'still', label: 'Still' }, { value: 'animated', label: 'Animated' },
      ]" />
    </SRow>
  </SGroup>
  <BackgroundSettings />
</template>

<style scoped>
/* A sketch of the window in each theme; "Match system" shows both halves. */
.sketch {
  display: flex;
}
.half {
  flex: 1;
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
  padding: var(--space-md-lg) var(--space-md);
}
.sketch.light .dark,
.sketch.dark .light {
  display: none;
}
/* The Graphite page, outline and accent of each theme (styles.css). */
.half.light {
  background: #f6f6f4;
  --line: rgb(22 22 22 / 14%);
  --dot: #7b5400;
}
.half.dark {
  background: #161616;
  --line: rgb(235 235 235 / 18%);
  --dot: #e3b341;
}
.half i {
  width: 10px;
  height: 10px;
  margin-bottom: var(--space-xs);
  border-radius: 50%;
  background: var(--dot);
}
.half b {
  height: 6px;
  border-radius: 3px;
  background: var(--line);
}
.half b.short {
  width: 60%;
}
/* A colour theme's two sets, as small windows: accent dot and surface bars. */
.swatch { display: flex; }
.swatch .half { --line: var(--card); }
.swatch .half:first-child { flex: 1.6; }
.zoom {
  display: flex;
  align-items: center;
  height: var(--control-height);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-sm);
  background: var(--bg);
}
.zoom button {
  display: grid;
  place-items: center;
  width: 28px;
  height: 100%;
  color: var(--text-faint);
}
.zoom button:hover:not(:disabled) {
  color: var(--text);
}
.zoom button:disabled {
  opacity: var(--disabled);
}
.zoom .value {
  width: 56px;
  font-size: var(--text-sm);
  color: var(--text);
}
</style>
