<script setup lang="ts">
// A new session, above the prompt box: the project's name and, until a model is set up, how to
// finish setup. The starters sit below the prompt box (EmptyStarters.vue).
import { computed, ref, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { models } from "../bridge";
import { needsModelSetup } from "../setupState";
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
/** The same two paths, names and order as the terminal's first launch. */
function openSetup(tab: "library" | "providers") {
  ui.settingsTab = tab;
  ui.settingsOpen = true;
}
</script>

<template>
  <div class="empty">
    <div class="hero">
      <h2 :title="snap.workspace.display">What’s next in {{ snap.workspace.name }}?</h2>
    </div>
    <button
      v-if="identity"
      class="identity"
      :style="{ '--id-accent': identity.accent || 'var(--accent)' }"
      :title="`Edit ${identity.name}`"
      @click="openIdentityEditor(identity.id)"
    >
      <span class="glyph">{{ identity.icon || "✦" }}</span>
      <span><b>{{ identity.name }}</b> is on for this chat</span>
    </button>
    <div v-if="setup" class="setup" role="region" aria-label="Finish setup">
      <div class="setup-text">
        <b>Finish setup</b>
        <span>{{ snap.model ? `Couldn’t confirm setup for ${snap.model.label}. Check its provider or choose another model.` : 'Use a local model, or sign in to a hosted provider or add its API key.' }}</span>
      </div>
      <div class="setup-actions">
        <button v-if="models.length" class="btn btn-primary" @click="ui.modelPickerOpen = true">Choose a model</button>
        <button class="btn btn-secondary" @click="openSetup('library')">Local model</button>
        <button class="btn btn-secondary" @click="openSetup('providers')">Hosted provider</button>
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
  animation: rise var(--dur-slow) var(--ease) both;
}
h2 {
  margin: 0;
  overflow-wrap: anywhere;
  font: 550 var(--text-title)/1.25 var(--font-ui);
  letter-spacing: -0.02em;
  color: var(--text);
  text-shadow: var(--hero-shadow);
}
/* Built-in artwork leaves a quiet centre for the title; the user's own image may not. */
.photo h2,
.photo .identity {
  padding: var(--space-xs-sm) var(--space-md-lg);
  border-radius: var(--radius-lg);
  background: var(--glass);
  -webkit-backdrop-filter: var(--glass-blur);
  backdrop-filter: var(--glass-blur);
  text-shadow: none;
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
  animation: rise var(--dur-slow) var(--ease) both;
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
  border-radius: var(--radius-sm);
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
  font-size: var(--text-lg);
  color: var(--text-muted);
  text-shadow: var(--hero-shadow);
  animation: rise var(--dur-slow) var(--ease) both;
}
.identity:hover { color: var(--text); background: var(--glass-soft); }
.identity b { font-weight: 600; color: var(--text); }
.identity .glyph { font-size: 30px; line-height: 1; color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade)); }
</style>
