<script setup lang="ts">
import type { TextMatch } from '../chatFind';
import FindText from './FindText.vue';
import Icon from './Icon.vue';

defineProps<{ text: string; open: boolean; active?: boolean; preview: boolean; match?: TextMatch }>();
defineEmits<{ toggle: [] }>();

function words(text: string) {
  const n = text.trim().split(/\s+/).filter(Boolean).length;
  return n >= 1000 ? `${(n / 1000).toFixed(1)}k words` : n === 1 ? '1 word' : `${n} words`;
}
function snippet(text: string) {
  const line = text.trim().split(/\n+/).map(s => s.trim()).filter(Boolean).at(-1) ?? '';
  return line.length > 76 ? `${line.slice(0, 75)}…` : line;
}
</script>

<template>
  <div class="reasoning">
    <button type="button" class="thinking" :class="{ 'is-thinking': active }" :aria-expanded="open" @click="$emit('toggle')">
      <Icon class="thought-chevron" name="chevronRight" :size="12" />
      <span class="thought-label">{{ active ? 'Thinking…' : 'Reasoning' }}</span>
      <span v-if="!open && preview" class="thought-preview">{{ snippet(text) }}</span>
      <span v-if="!active && (open || !preview)" class="thought-count">{{ words(text) }}</span>
    </button>
    <Transition name="thought-reveal">
      <div v-if="open" class="thought-frame">
        <div class="thought"><FindText v-if="match" :text="text" :match="match" /><template v-else>{{ text }}</template></div>
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.reasoning { margin-bottom: var(--space-xs-sm); }
.thinking {
  display: inline-flex;
  align-items: center;
  gap: var(--space-sm);
  box-sizing: border-box;
  max-width: 100%;
  min-height: 27px;
  margin-inline-start: -7px;
  padding: 3px 9px 3px 7px;
  border: 1px solid transparent;
  border-radius: var(--radius-sm);
  background: transparent;
  font-size: var(--text-sm);
  color: var(--text-muted);
  transition: background var(--dur-base) var(--ease), border-color var(--dur-base) var(--ease);
}
.thinking:hover { background: var(--hover); }
.thinking.is-thinking { background: var(--glass-soft); border-color: color-mix(in srgb, var(--accent) 38%, var(--border)); }
.thinking[aria-expanded="true"] { background: var(--hover); }
.thinking:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 2px; }
.thought-label { flex: none; font-weight: 500; }
.is-thinking .thought-label { color: var(--text); }
.thought-count { flex: none; color: var(--text-faint); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
.thought-chevron { flex: none; transition: transform var(--dur-base) var(--ease); }
.thinking[aria-expanded="true"] .thought-chevron { transform: rotate(90deg); }
.thought-preview {
  min-width: 0;
  max-width: 44ch;
  padding-inline-start: var(--space-sm);
  border-inline-start: 1px solid var(--border-strong);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-faint);
}
.thought-frame { display: grid; grid-template-rows: 1fr; }
.thought-reveal-enter-active, .thought-reveal-leave-active { overflow: hidden; transition: grid-template-rows var(--dur-slow) var(--ease-in-out), opacity var(--dur-base) var(--ease); }
.thought-reveal-enter-from, .thought-reveal-leave-to { grid-template-rows: 0fr; opacity: 0; }
.thought {
  min-height: 0;
  overflow: hidden;
  margin: 5px 0 8px 12px;
  padding: 3px 12px;
  border-inline-start: 2px solid var(--border-strong);
  overflow-wrap: anywhere;
  font-size: var(--text-sm);
  line-height: 1.65;
  color: var(--text-muted);
  white-space: pre-wrap;
  user-select: text;
  -webkit-user-select: text;
}
.is-thinking + .thought-frame .thought { border-inline-start-color: var(--accent); }
@media (prefers-reduced-motion: reduce) {
  .thinking, .thought-chevron, .thought-reveal-enter-active, .thought-reveal-leave-active { transition: none; }
}
</style>
