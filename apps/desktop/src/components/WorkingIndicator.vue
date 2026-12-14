<script setup lang="ts">
import { ref, computed, watch } from "vue";
import type { CacheState } from "../turnProgress";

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
  ], { duration: 180, easing: "ease-out" });
}, { flush: "post" });

// Only measured prompt prefill has a denominator. Other phases indicate activity, not completion.
const measured = computed(() => !props.waiting && props.fraction !== undefined);

const elapsedLabel = computed(() => {
  if (props.elapsed == null) return '';
  const s = Math.floor(props.elapsed);
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`;
});
</script>

<template>
  <div class="working" :class="{ waiting }">
    <span class="glyph" :class="{ 'prefill-bar': measured }"
      :role="measured ? 'progressbar' : undefined" :aria-hidden="!measured"
      :aria-valuenow="measured ? Math.round((fraction ?? 0) * 100) : undefined"
      :aria-label="measured ? label : undefined">
      <svg width="18" height="18" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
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
    <span ref="statusText" class="label" role="status">{{ label }}</span>
    <span v-if="detail" class="metric">{{ detail }}</span>
    <span
      v-if="meta"
      class="meta"
      :class="cacheState ? `cache-${cacheState}` : undefined"
      :title="cacheState === 'low' ? 'Low KV cache hit — prompt prefix was rebuilt for this step' : cacheState === 'high' ? 'High KV cache reuse — prompt prefix stayed warm' : undefined"
    >{{ meta }}</span>
    <button
      v-if="canWrapUp && !waiting"
      type="button"
      class="wrap-up"
      :disabled="wrappingUp"
      title="Stop deliberating and act immediately using what’s been reasoned so far"
      @click="emit('wrapUp')"
    >{{ wrappingUp ? "Wrapping up…" : "Wrap up & act" }}</button>
    <span class="hint"><template v-if="elapsedLabel">{{ elapsedLabel }} · </template>{{ waiting ? 'answer below' : 'Esc to stop' }}</span>
  </div>
</template>

<style scoped>
.working {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--space-sm);
  margin-top: 18px;
  font-size: var(--text-md);
}
.glyph {
  display: flex;
  flex: none;
  color: var(--accent);
}
.label {
  color: var(--text);
  font-weight: 500;
}
@keyframes pulse-dot {
  0%, 60%, 100% { opacity: .35; }
  30% { opacity: 1; }
}
@media (prefers-reduced-motion: no-preference) {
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
  font-size: var(--text-base);
  color: var(--text-faint);
}
.metric {
  font-size: var(--text-base);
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
  font-size: 12px;
  line-height: 1.4;
  cursor: pointer;
}
.wrap-up:hover:not(:disabled) {
  border-color: var(--accent);
  color: var(--accent);
}
.wrap-up:disabled {
  opacity: 0.6;
  cursor: default;
}
</style>
