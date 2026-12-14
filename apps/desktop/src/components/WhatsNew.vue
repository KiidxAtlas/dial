<script setup lang="ts">
import { ref } from "vue";
import { ui, type SettingsTab } from "../ui";
import { updates } from "../updates";
import Icon from "./Icon.vue";

const props = defineProps<{ inSettings?: boolean }>();
// This version belongs to the highlights, not the current app build.
const version = "0.4.9";
const key = `dial.whatsNew.${version}`;
const dismissed = ref(false);
try { dismissed.value = localStorage.getItem(key) === "1"; } catch { /* Session only. */ }

function dismiss() {
  dismissed.value = true;
  try { localStorage.setItem(key, "1"); } catch { /* Storage may be disabled. */ }
}
function open(tab: SettingsTab) {
  if (!props.inSettings) dismiss();
  if (tab === "library") ui.modelLibrarySection = "Decision models";
  ui.settingsTab = tab;
  ui.settingsOpen = true;
}

const highlights = [
  { icon: "mic", label: "Wake word", detail: "Say “Hey Dial” to talk to this chat.", tab: "companion" },
  { icon: "activity", label: "Hearing", detail: "Ask about sounds in screen replay.", tab: "roles" },
  { icon: "brain", label: "Local decisions", detail: "Route requests on-device with Omni.", tab: "library" },
  { icon: "bell", label: "Background work", detail: "Get alerts when a chat needs you.", tab: "notifications" },
] as const;
</script>

<template>
  <section v-if="updates.appVersion === version && (inSettings || !dismissed)" class="whats-new" aria-label="What’s new">
    <header>
      What’s new in Dial {{ version }}
      <button v-if="!inSettings" aria-label="Dismiss what’s new" title="Dismiss · see again in Settings → Updates" @click="dismiss">
        <Icon name="cross" :size="14" />
      </button>
    </header>
    <div class="highlights">
      <button v-for="item in highlights" :key="item.tab" @click="open(item.tab)">
        <Icon :name="item.icon" :size="16" />
        <span><strong>{{ item.label }}</strong> {{ item.detail }}</span>
      </button>
    </div>
  </section>
</template>

<style scoped>
.whats-new {
  flex: none;
  max-height: 28vh;
  overflow: auto;
  background: color-mix(in srgb, var(--accent) 5%, var(--bg));
  border-bottom: 1px solid var(--border);
  container-type: inline-size;
  padding: var(--space-sm) var(--space-lg);
  font-size: var(--text-sm);
}
.highlights { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); }
@container (width < 450px) { .highlights { grid-template-columns: 1fr; } }
@container (width >= 1024px) { .highlights { grid-template-columns: repeat(4, minmax(0, 1fr)); } }
header { justify-content: space-between; font-weight: 600; padding-left: var(--space-sm); }
header, button { display: flex; align-items: center; gap: var(--space-sm); }
button { text-align: left; color: var(--text-muted); padding: var(--space-sm); border-radius: var(--radius-sm); }
button:hover, button:focus-visible { background: var(--hover); color: var(--text); }
strong { color: var(--text); font-weight: 500; display: block; }
.highlights svg { flex: none; color: var(--accent); }
</style>
