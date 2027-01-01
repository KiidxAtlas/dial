<script setup lang="ts">
import { ref, computed, watch } from "vue";
import { formatElapsed, type CacheState } from "../turnProgress";
import { BASE_MS, EASE } from '../disclosure';
import Icon from './Icon.vue';

// `waiting`: the turn is paused on the user (an approval or a question), so it reads as a prompt
// to act rather than as work in progress, and Esc-to-stop is not offered as the next step.
const props = defineProps<{
  label: string;
  detail?: string;
  meta?: string;
  elapsed?: number;
  fraction?: number;
  waiting?: boolean;
  canWrapUp?: boolean;
  wrappingUp?: boolean;
  cacheState?: CacheState;
  /** Beside a work line, which already has the mark and says the phase. */
  inline?: boolean;
}>();
const emit = defineEmits<{ wrapUp: [] }>();
const statusText = ref<HTMLElement>();
let handoff: Animation | undefined;
watch(() => props.label, () => {
  const el = statusText.value;
  if (!el || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  // Update the same live text immediately. If phases arrive in a burst, let the current
  // entrance finish instead of restarting it on every update.
  if (handoff?.playState === "running") return;
  handoff = el.animate([
    { transform: "translateY(3px)", opacity: 0.7 },
    { transform: "none", opacity: 1 },
  ], { duration: BASE_MS, easing: EASE });
}, { flush: "post" });

// Only measured prompt prefill has a denominator. Other phases indicate activity, not completion.
const measured = computed(() => !props.waiting && props.fraction !== undefined);

const elapsedLabel = computed(() => formatElapsed(props.elapsed));
// Measured waits and low cache warnings are useful at a glance. Keep continuously
// changing throughput and token counts out of the main reading path.
const metrics = computed(() => Boolean(props.detail && !measured.value && props.cacheState !== 'low'));
const showMetrics = ref(false);
</script>

<template>
  <div class="working" :class="{ waiting, inline }">
    <span v-if="!inline || measured" class="glyph" :class="{ 'prefill-bar': measured }"
      :role="measured ? 'progressbar' : undefined" :aria-hidden="!measured"
      :aria-valuenow="measured ? Math.round((fraction ?? 0) * 100) : undefined"
      :aria-label="measured ? label : undefined">
      <svg width="14" height="14" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
        <circle v-if="waiting || measured" cx="10" cy="10" r="8" opacity=".24" />
        <path v-if="waiting" d="M8 7v6m4-6v6" stroke-linecap="round" />
        <circle v-else-if="fraction !== undefined" class="prefill-fill" cx="10" cy="10" r="8" transform="rotate(-90 10 10)"
          pathLength="100" stroke-dasharray="100" :stroke-dashoffset="100 * (1 - fraction)" />
        <g v-else class="dots" fill="currentColor" stroke="none">
          <circle cx="2.5" cy="10" r="2.25" />
          <circle cx="10" cy="10" r="2.25" />
          <circle cx="17.5" cy="10" r="2.25" />
        </g>
      </svg>
    </span>
    <span v-if="!inline" ref="statusText" class="label" role="status">{{ label }}</span>
    <span v-if="elapsedLabel" class="elapsed">{{ elapsedLabel }}</span>
    <button v-if="metrics" type="button" class="show-metrics" :aria-expanded="showMetrics"
      :title="showMetrics ? 'Hide model metrics' : 'Show model metrics'"
      aria-label="Model metrics" @click="showMetrics = !showMetrics">
      <Icon name="chevronRight" :size="13" />
    </button>
    <Transition name="metric"><span v-if="detail && (!metrics || showMetrics)" class="metric">{{ detail }}</span></Transition>
    <Transition name="metric"><span
      v-if="meta && (!metrics || showMetrics)"
      class="meta"
      :class="cacheState ? `cache-${cacheState}` : undefined"
      :title="cacheState === 'low' ? 'Low KV cache hit — prompt prefix was rebuilt for this step' : cacheState === 'high' ? 'High KV cache reuse — prompt prefix stayed warm' : undefined"
    >{{ meta }}</span></Transition>
    <button
      v-if="canWrapUp && !waiting"
      type="button"
      class="wrap-up"
      :disabled="wrappingUp"
      title="Stop deliberating and act immediately using what’s been reasoned so far"
      @click="emit('wrapUp')"
    >{{ wrappingUp ? "Wrapping up…" : "Wrap up & act" }}</button>
    <span v-if="waiting" class="hint">answer below</span>
  </div>
</template>

<style scoped>
.working {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  min-height: 28px;
  margin-top: var(--space-sm);
  font-size: var(--text-sm);
}
.working.inline { margin-top: 0; }
.glyph {
  display: flex;
  flex: none;
  color: var(--success);
}
.show-metrics {
  display: grid;
  place-items: center;
  width: 26px;
  height: 26px;
  border-radius: var(--radius-sm);
  color: var(--text-muted);
}
.show-metrics:is(:hover, :focus-visible) { background: var(--hover); color: var(--text); }
.show-metrics[aria-expanded=true] svg { transform: rotate(90deg); }
.elapsed {
  font-variant-numeric: tabular-nums;
  color: var(--text-faint);
}
.label {
  color: var(--text-muted);
  font-weight: 450;
}
@keyframes pulse-dot {
  0%, 65%, 100% { opacity: .32; }
  32% { opacity: 1; }
}
@media (prefers-reduced-motion: no-preference) {
  .show-metrics svg { transition: transform var(--dur-base) var(--ease); }
  .metric-enter-active, .metric-leave-active { transition: opacity var(--dur-base) var(--ease), transform var(--dur-base) var(--ease); }
  .metric-enter-from, .metric-leave-to { opacity: 0; transform: translateX(-6px); }
  .dots circle { animation: pulse-dot 1.5s ease-in-out infinite; }
  .dots circle:nth-child(2) { animation-delay: -1.3s; }
  .dots circle:nth-child(3) { animation-delay: -1.1s; }
  .prefill-fill { transition: stroke-dashoffset var(--dur-base) var(--ease); }
  .glyph, .label { transition: color var(--dur-base) var(--ease); }
}
.waiting .glyph,
.waiting .label {
  color: var(--warning);
}
.hint {
  font-variant-numeric: tabular-nums;
  font-size: var(--text-xs);
  color: var(--text-faint);
  opacity: 0.75;
}
.metric {
  font-size: var(--text-sm);
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}
.meta {
  font-size: var(--text-sm);
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
}
.meta.cache-low {
  color: var(--warning);
}
.meta.cache-high {
  color: var(--text-muted);
}
.wrap-up {
  padding: var(--space-xxs) var(--space-sm);
  border: 1px solid var(--border-strong);
  border-radius: 999px;
  background: var(--surface);
  color: var(--text);
  font-size: var(--text-xs);
  line-height: 1.4;
  cursor: pointer;
}
.wrap-up:hover:not(:disabled) {
  border-color: var(--accent);
  color: var(--accent);
}
.wrap-up:disabled {
  opacity: var(--disabled);
  cursor: default;
}
</style>
