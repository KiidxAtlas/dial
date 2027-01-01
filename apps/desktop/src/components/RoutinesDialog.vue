<script setup lang="ts">
// The sidebar's Routines dialog, opened from the button under Companion chat. The panel is shared
// with Settings → Routines, which also holds the sidebar switch.
import Overlay from "./Overlay.vue";
import Icon from "./Icon.vue";
import RoutinesPanel from "./RoutinesPanel.vue";
import { ui } from "../ui";

defineProps<{ open: boolean; root: string; live: boolean }>();
const emit = defineEmits<{ close: [] }>();

function openSettings() {
  emit("close");
  ui.settingsTab = "routines";
  ui.settingsOpen = true;
}
</script>

<template>
  <Overlay :open="open" label="Routines" width="640px" max-height="86vh" top teleport class="routines" @close="emit('close')">
    <header class="dialog-head head">
      <div>
        <h2>Routines</h2>
        <p>Schedule recurring tasks for this project.</p>
      </div>
      <button type="button" class="icon-btn" aria-label="Routine settings" title="Routine settings" @click="openSettings"><Icon name="gear" :size="14" /></button>
      <button type="button" class="icon-btn" aria-label="Close routines" title="Close" @click="emit('close')"><Icon name="cross" :size="14" /></button>
    </header>
    <div class="body">
      <RoutinesPanel :root="root" :live="live" :active="open" @close="emit('close')" />
    </div>
  </Overlay>
</template>

<style scoped>
.head { padding: var(--space-lg) var(--space-lg) var(--space-sm); }
.body { padding: var(--space-sm) var(--space-lg) var(--space-lg); overflow: auto; }
</style>
