<script setup lang="ts">
// A small fill bar shows usage when reported (a bar, so it never reads as a loading spinner);
// editing the budget does not require a first turn.
import { computed, nextTick, ref, watch } from "vue";
import type { ContextView, OpenSnapshot } from "../types";
import { settings, settingsPage } from "../bridge";
import { PERCENT_KEY, TOKENS_KEY } from "../compactionSettings";
import SettingRow from "./SettingRow.vue";
import CompactionTrigger from "./settings/CompactionTrigger.vue";

const props = defineProps<{ context: ContextView | null; live: boolean; snap: OpenSnapshot; canCompact?: boolean; local?: boolean }>();
const emit = defineEmits<{ compact: [] }>();
const open = ref(false);
const root = ref<HTMLElement | null>(null);
const trigger = ref<HTMLButtonElement | null>(null);
const find = (key: string) => settingsPage.value?.settings.find(s => s.key === key);
// `context_window` is the current model's limit and takes precedence over the cloud/local
// defaults, so one control covers whichever model is selected.
const modelContext = computed(() => {
  const s = find('context_window');
  return s && { ...s, label: 'Model context' };
});
const percentTrigger = computed(() => find(PERCENT_KEY));
const tokenTrigger = computed(() => find(TOKENS_KEY));
const hasTrigger = computed(() => [percentTrigger.value, tokenTrigger.value].every(s =>
  s?.control.type === 'number' && s.control.auto && !s.redacted));
watch(open, (shown, _, cleanup) => {
  if (!shown) return;
  void settings.load(props.snap);
  const outside = (event: Event) => { if (!root.value?.contains(event.target as Node)) open.value = false; };
  document.addEventListener('pointerdown', outside);
  document.addEventListener('focusin', outside);
  cleanup(() => {
    document.removeEventListener('pointerdown', outside);
    document.removeEventListener('focusin', outside);
  });
});
watch([() => props.live, () => props.snap.workspace.root, () => props.snap.engineId, () => props.snap.sessionId], () => { open.value = false; });
function close() {
  open.value = false;
  trigger.value?.focus();
}
function show() {
  open.value = true;
  void nextTick(() => trigger.value?.focus());
}
defineExpose({ show });
function escape(event: KeyboardEvent) {
  if (!open.value) return;
  event.stopPropagation();
  close();
}

// Neither a larger catalog window nor a larger server allocation overrides a smaller limit.
const capacity = computed(() => {
  const { window, loadedWindow } = props.context ?? {};
  return window && loadedWindow ? Math.min(window, loadedWindow) : window || loadedWindow;
});
/** Share of the window in use, 0–1; `null` when the window is unknown. */
const share = computed(() =>
  props.context && capacity.value ? Math.min(1, props.context.tokens / capacity.value) : null,
);
const tone = computed(() => (share.value === null ? "" : share.value >= 0.9 ? "danger" : share.value >= 0.75 ? "warning" : ""));

function count(n: number) {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : 0)}k`;
  return `${(n / 1_000_000).toFixed(1)}M`;
}

const remaining = computed(() => {
  if (!props.context || !capacity.value) return '';
  const left = Math.max(0, capacity.value - props.context.tokens);
  return `${props.context.estimated ? 'About ' : ''}${count(left)} tokens left`;
});

const windowMismatch = computed(() => {
  const c = props.context;
  if (!c?.loadedWindow || !c.requestedWindow || c.loadedWindow >= c.requestedWindow) return null;
  return `Server loaded ${count(c.loadedWindow)} (requested ${count(c.requestedWindow)} — capped by RAM or server config)`;
});

const label = computed(() => {
  if (!props.context) return 'Context usage not reported yet';
  const { tokens, loadedWindow, estimated } = props.context;
  const about = estimated ? "About " : "";
  const effective = capacity.value;
  const suffix = loadedWindow && loadedWindow === effective ? " loaded" : "";
  if (!effective || share.value === null) return `${about}${count(tokens)} tokens of context in use`;
  return `${about}${count(tokens)} of ${count(effective)}${suffix} tokens in use (${Math.round(share.value * 100)}%) · ${remaining.value}`;
});
const title = computed(() => {
  const base = windowMismatch.value ? `${label.value} · ${windowMismatch.value}` : label.value;
  return props.live ? `${base}. Open context controls.` : base;
});
</script>

<template>
  <div ref="root" class="context-control" @keydown.esc="escape">
    <button
      ref="trigger"
      type="button"
      class="meter"
      :class="tone"
      :aria-label="title"
      :aria-expanded="open"
      :disabled="!live"
      @click.stop="open = !open"
    >
      <span class="bar" aria-hidden="true"><span v-if="share !== null" class="fill" :style="{ width: `${Math.max(share * 100, 4)}%` }" /></span>
      <span class="pct">{{ share === null ? 'Context' : `${Math.round(share * 100)}%` }}</span>
    </button>
    <div v-if="!open" class="meter-hint" aria-hidden="true">
      <strong>{{ share === null ? 'Chat memory' : `Chat memory: ${Math.round(share * 100)}% full` }}</strong>
      <span>{{ label }}</span>
      <span>{{ tone ? 'Space is running low. Compact to make room.' : 'What the model can keep in view of this chat. Compacting summarizes earlier messages to make room.' }}</span>
    </div>
    <section v-if="open" class="context-panel" aria-label="Context window">
      <header>
        <strong>Context window</strong>
        <span>{{ label }}</span>
        <span v-if="windowMismatch" class="mismatch">{{ windowMismatch }}</span>
        <span v-else-if="local && context && !context.loadedWindow" class="faint-note">Configured limit — actual server window is confirmed after the first request.</span>
      </header>
      <p v-if="snap.turnRunning">Wait for this turn to finish before compacting.</p>
      <p v-else-if="!canCompact">Start a chat before compacting.</p>
      <p v-else>{{ tone ? 'Space is running low. ' : '' }}Compact to summarize earlier messages and make room for new ones. Some details may be lost.</p>
      <button class="btn btn-secondary" :disabled="!canCompact" @click="close(); emit('compact')">Compact chat</button>
      <template v-if="modelContext || (hasTrigger && percentTrigger && tokenTrigger)">
        <p>Changes here apply to this project.</p>
        <SettingRow v-if="modelContext" :setting="{ ...modelContext, modified: modelContext.modified && modelContext.source !== 'global' }" :snap="snap" page-scope="project" reset-at="project" />
        <CompactionTrigger v-if="hasTrigger && percentTrigger && tokenTrigger" :percent="percentTrigger" :tokens="tokenTrigger" :snap="snap" scope="project" />
      </template>
      <p v-else>{{ settingsPage ? 'This engine does not offer context settings.' : 'Waiting for engine settings…' }}</p>
    </section>
  </div>
</template>

<style scoped>
.context-control { display: flex; }
.context-panel {
  position: absolute;
  z-index: var(--z-popover);
  right: 0;
  bottom: calc(100% + var(--pop-gap));
  width: min(390px, 100%);
  max-height: 60vh;
  overflow-y: auto;
  padding: var(--space-md-lg);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  cursor: default;
}
.context-panel header { display: grid; gap: var(--space-xs); }
.context-panel header span, .context-panel p { color: var(--text-muted); font-size: var(--text-sm); }
.context-panel .mismatch { color: var(--warning); font-size: var(--text-xs); }
.context-panel .faint-note { color: var(--text-faint); font-size: var(--text-xs); }
.context-panel :deep(.s-row) { flex-direction: column; align-items: stretch; gap: 7px; padding: var(--space-sm-md) 0; border-top: 1px solid var(--border); }
.context-panel :deep(.s-control) { max-width: none; justify-content: flex-start; flex-wrap: wrap; }
.context-panel .btn { margin-bottom: var(--space-sm); }
.meter-hint {
  visibility: hidden;
  position: absolute;
  z-index: var(--z-popover);
  right: 0;
  bottom: calc(100% + var(--pop-gap));
  display: grid;
  gap: var(--space-xxs);
  width: min(300px, 100%);
  padding: var(--space-sm) var(--space-md);
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  color: var(--text-muted);
  font-size: var(--text-sm);
  pointer-events: none;
}
.meter-hint strong { color: var(--text); font-weight: 600; }
.meter:is(:hover, :focus-visible) + .meter-hint { visibility: visible; }
.meter {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 var(--space-xs-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  color: var(--text-faint);
  --tone: var(--text-muted);
}
.meter:hover:not(:disabled) {
  background: var(--hover);
}
.meter:disabled {
  cursor: default;
}
.meter.warning {
  --tone: var(--warning);
  color: var(--warning);
}
.meter.danger {
  --tone: var(--danger);
  color: var(--danger);
}
.bar {
  position: relative;
  width: 18px;
  height: 4px;
  overflow: hidden;
  border-radius: 999px;
  background: var(--border-strong);
}
.fill {
  position: absolute;
  inset: 0 auto 0 0;
  border-radius: inherit;
  background: var(--tone);
  transition: width 300ms var(--ease);
}
.pct {
  min-width: 4ch;
  text-align: right;
  font-variant-numeric: tabular-nums;
}
</style>
