<script setup lang="ts">
// A new session, above the prompt box: the project's name and, until a model is set up, how to
// finish setup. The starters sit below the prompt box (EmptyStarters.vue).
import { computed, ref, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { models } from "../bridge";
import { needsModelSetup } from "../setupState";
import Logo from "./Logo.vue";
import Icon from "./Icon.vue";
import { ui } from "../ui";
import { activeIdentitySummary, openIdentityEditor } from "../identities";

const props = defineProps<{ snap: OpenSnapshot }>();
/** The Identity switched on for this session, said above the prompt box before the first message. */
const identity = computed(() => activeIdentitySummary(props.snap.workspace.root, props.snap.sessionId));

/** Dismissing setup for one project should not hide onboarding in a new one. */
const dismissalKey = computed(() => `dial.setupCardDismissed:${props.snap.workspace.root}`);
const dismissed = ref(false);
watch(dismissalKey, (key) => { dismissed.value = localStorage.getItem(key) === "1"; }, { immediate: true });
const setup = computed(() => !dismissed.value && needsModelSetup(props.snap.connection.state === "live", props.snap.model, models.value));
function dismiss() {
  dismissed.value = true;
  localStorage.setItem(dismissalKey.value, "1");
}
function providers() {
  ui.settingsTab = "providers";
  ui.settingsOpen = true;
}
</script>

<template>
  <div class="empty">
    <div class="hero">
      <h2><Logo :size="30" /><span class="truncate" :title="snap.workspace.name">{{ snap.workspace.name }}</span></h2>
      <p class="mono" :title="snap.workspace.display">{{ snap.workspace.display }}</p>
    </div>
    <button
      v-if="identity"
      class="identity"
      :style="{ '--id-accent': identity.accent || 'var(--accent)' }"
      :title="`Edit ${identity.name}`"
      @click="openIdentityEditor(identity.id)"
    >
      <span class="glyph">{{ identity.icon || "✦" }}</span>
      <span><b>{{ identity.name }}</b> is on for this session</span>
    </button>
    <div v-if="setup" class="setup" role="region" aria-label="Finish setup">
      <div class="setup-text">
        <b>Finish setup</b>
        <span>{{ snap.model ? `Couldn’t confirm setup for ${snap.model.label}. Check its provider or choose another model.` : 'Choose a model to start. Connect a provider if needed.' }}</span>
      </div>
      <div class="setup-actions">
        <button class="btn btn-primary" @click="providers">Set up a provider</button>
        <button class="btn btn-secondary" @click="ui.modelPickerOpen = true">Choose a model</button>
        <button class="dismiss" title="Hide for this project" aria-label="Hide setup for this project" @click="dismiss"><Icon name="cross" :size="12" /></button>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* Bottom-aligned above the prompt. The transcript scrolls this group as a unit. */
.empty {
  flex: 1 0 auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: flex-end;
  gap: 22px;
  padding: var(--space-xl) min(var(--space-xl), 4%) 26px;
}
/* A short window: less air, so the title, the setup card and the prompt box still fit. */
@media (max-height: 520px) {
  .empty {
    gap: var(--space-md);
    padding-top: var(--space-sm);
    padding-bottom: var(--space-md-lg);
  }
}
.hero, h2, .identity { max-width: 100%; }
.identity, .setup-text { overflow-wrap: anywhere; }
.hero {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-sm);
  text-align: center;
  animation: rise 360ms var(--ease) both;
}
h2 {
  display: flex;
  align-items: center;
  gap: var(--space-md-lg);
  margin: 0;
  font: 500 32px/1.2 var(--font-ui);
  letter-spacing: -0.02em;
  color: var(--text);
  text-shadow: var(--hero-shadow);
}
/* The path sits on a soft glass pill: a text shadow alone leaves it unreadable over a bright or
   busy background picture. */
p {
  margin: 0;
  padding: 3px 10px;
  border-radius: 999px;
  font: var(--text-xs) / 1.5 var(--font-label);
  color: var(--text-muted);
  background: var(--glass-soft);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  max-width: min(560px, 100%);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.setup {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-md) var(--space-lg);
  max-width: min(560px, 100%);
  padding: var(--space-md) var(--space-md-lg);
  border-radius: var(--radius-md);
  background: var(--glass-soft);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 45%, transparent);
  animation: rise 360ms var(--ease) both;
}
.setup-text {
  display: flex;
  flex: 1 1 240px;
  flex-direction: column;
  gap: var(--space-xxs);
  font-size: var(--text-sm);
  line-height: 1.45;
  color: var(--text-muted);
}
.setup-text b {
  font-weight: 600;
  color: var(--text);
}
.setup-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-sm);
}
.dismiss {
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 6px;
  color: var(--text-faint);
}
.dismiss:hover {
  background: var(--hover);
  color: var(--text);
}
/* The session's Identity, announced like a title card: its glyph above, the sentence below. */
.identity {
  display: inline-flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-sm-md);
  padding: var(--space-xs-sm) var(--space-md-lg);
  border-radius: var(--radius-md);
  font-size: 17px;
  color: var(--text-muted);
  text-shadow: var(--hero-shadow);
  animation: rise 360ms var(--ease) both;
}
.identity:hover { color: var(--text); background: var(--glass-soft); }
.identity b { font-weight: 600; color: var(--text); }
.identity .glyph { font-size: 30px; line-height: 1; color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade)); }
</style>
