<script setup lang="ts">
import type { Ref } from "vue";
import Icon from "../../components/Icon.vue";
import WakePreview from "../../components/WakePreview.vue";
const props = defineProps<{
  view: Ref<{ stage: string; title: string; preview: string | null } | null>;
  act: (open: boolean) => void;
}>();
</script>

<template>
  <aside v-if="props.view.value" :data-stage="props.view.value.stage">
    <button class="open" title="Open chat" @click="act(true)">
      <span class="wave" aria-hidden="true"><i v-for="n in 5" :key="n" /></span>
      <span class="label" aria-live="polite">
        <strong>{{ props.view.value.stage }}</strong>
        <WakePreview v-if="props.view.value.preview" :text="props.view.value.preview" />
        <span v-else class="title" dir="auto">{{ props.view.value.title }}</span>
      </span>
    </button>
    <button class="dismiss" title="Dismiss (Esc)" aria-label="Dismiss voice indicator" @click="act(false)"><Icon name="cross" :size="14" /></button>
  </aside>
</template>

<style scoped>
aside {
  --signal: var(--voice-listening);
  display: flex; align-items: center; box-sizing: border-box;
  width: min(100vw, 300px); height: 60px; padding: var(--space-xs) var(--space-sm-md) var(--space-xs) var(--space-xs);
  border: 1px solid var(--border-strong); border-radius: var(--radius-xl);
  color: var(--text); background: var(--surface);
  font: var(--text-ui)/1.3 var(--font-ui); user-select: none;
}
[data-stage="Thinking"] { --signal: var(--voice-thinking); }
[data-stage="Working"] { --signal: var(--voice-working); }
[data-stage="Speaking"] { --signal: var(--voice-speaking); }
button { background: transparent; border: 0; color: inherit; cursor: pointer; font: inherit; border-radius: var(--radius-lg); }
button:hover { background: var(--hover); }
.open { display: flex; gap: var(--space-md-lg); align-items: center; flex: 1; min-width: 0; height: 100%; padding: 0 var(--space-md); text-align: left; }
.label { min-width: 0; }
.title { display: block; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--text-muted); }
strong { font-size: var(--text-base); color: var(--signal); }
.dismiss { display: grid; place-items: center; flex: none; width: 32px; height: 32px; color: var(--text-muted); }
.wave { display: flex; align-items: center; gap: 3px; }
i { width: 3px; height: 9px; border-radius: 4px; background: var(--signal); animation: pulse .75s ease-in-out infinite alternate; }
i:nth-child(even) { height: 20px; animation-delay: -.35s; }
i:nth-child(3) { height: 27px; animation-delay: -.55s; }
@keyframes pulse { to { transform: scaleY(.35); } }
@media (prefers-reduced-motion: reduce) { i { animation: none; } }
</style>
