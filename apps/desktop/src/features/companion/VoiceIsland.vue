<script setup lang="ts">
import type { Ref } from "vue";
import WakePreview from "../../components/WakePreview.vue";
const props = defineProps<{
  view: Ref<{ stage: string; title: string; preview: string | null } | null>;
  act: (open: boolean) => void;
}>();
</script>

<template>
  <aside v-if="props.view.value" :data-stage="props.view.value.stage">
    <button class="open" title="Open conversation" @click="act(true)">
      <span class="wave" aria-hidden="true"><i v-for="n in 5" :key="n" /></span>
      <span class="label" aria-live="polite">
        <strong>{{ props.view.value.stage }}</strong>
        <WakePreview v-if="props.view.value.preview" :text="props.view.value.preview" />
        <span v-else class="title" dir="auto">{{ props.view.value.title }}</span>
      </span>
    </button>
    <button class="dismiss" title="Dismiss (Esc)" aria-label="Dismiss voice indicator" @click="act(false)">×</button>
  </aside>
</template>

<style scoped>
aside {
  --signal: #77e4ca;
  display: flex; align-items: center; box-sizing: border-box;
  width: min(100vw, 300px); height: 60px; padding: 4px 10px 4px 4px;
  border: 1px solid #ffffff30; border-radius: 16px;
  color: #fafaff; background: #181a22;
  font: 13px/1.3 "Space Grotesk Variable", sans-serif; user-select: none;
}
[data-stage="Thinking"] { --signal: #c1afff; }
[data-stage="Working"] { --signal: #ffca88; }
[data-stage="Speaking"] { --signal: #92caff; }
button { background: transparent; border: 0; color: inherit; cursor: pointer; font: inherit; border-radius: 12px; }
button:hover { background: #ffffff12; }
.open { display: flex; gap: 14px; align-items: center; flex: 1; min-width: 0; height: 100%; padding: 0 12px; text-align: left; }
.label { min-width: 0; }
.title { display: block; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: #bcc1d3; }
strong { font-size: 15px; color: var(--signal); }
.dismiss { width: 32px; height: 32px; font-size: 21px; color: #bcc1d3; }
.wave { display: flex; align-items: center; gap: 3px; }
i { width: 3px; height: 9px; border-radius: 4px; background: var(--signal); animation: pulse .75s ease-in-out infinite alternate; }
i:nth-child(even) { height: 20px; animation-delay: -.35s; }
i:nth-child(3) { height: 27px; animation-delay: -.55s; }
@keyframes pulse { to { transform: scaleY(.35); } }
@media (prefers-reduced-motion: reduce) { i { animation: none; } }
</style>
