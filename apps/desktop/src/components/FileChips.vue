<script setup lang="ts">
// Changed files as chips: the name, the lines added and removed when known, and a click that
// opens the file's diff in the Changes panel.
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import type { FileChange } from "../toolFolds";
import type { ChangesetFile } from "../types";
import { relativeTo } from "../paths";
import { linkedPath } from "../linkedPath";
import { ui } from "../ui";
import { showDiff } from "../workspace";
import Icon from "./Icon.vue";
import { resize } from "../disclosure";

const props = defineProps<{
  files: (FileChange & ChangesetFile)[];
  settled?: Set<string>;
  root?: string;
  turn?: number | null;
  inspect?: (path: string) => void;
  /** One file per line in a card, as under an answer. */
  card?: boolean;
  /** Just the names, as in the opened work. */
  brief?: boolean;
  /** Why each file changed, by project path; shown in the card in place of its folder. */
  steps?: ReadonlyMap<string, string>;
}>();

// Keep the inline preview short. The detailed turn review always lists every file.
const limit = 3;
const expanded = ref(false);
const list = ref<HTMLElement | null>(null);
const hiddenOverlaps = computed(() => props.files.slice(limit).filter(file => file.overlap).length);
watch(() => props.files[0]?.path, () => { expanded.value = false; });

function title(file: FileChange & ChangesetFile) {
  const parts = [props.turn != null ? `Review turn changes: ${file.path}` : `Show changes: ${file.path}`];
  if (props.settled?.has(file.path)) parts.push("no longer differs from the last commit");
  if (file.binary) parts.push('Binary file');
  else if (file.added == null || file.removed == null) parts.push('Line counts unavailable');
  else parts.push(file.net ? 'Net line changes this turn' : 'Lines reported by tool calls');
  if (file.contract_rules?.length) parts.push(`Contract rules: ${file.contract_rules.join(', ')}`);
  if (file.overlap) parts.push(file.overlap);
  return parts.join(" · ");
}

const link = (path: string) => relativeTo(props.root ?? '', path);
const unlink = (path: string) => { if (linkedPath.value === link(path)) linkedPath.value = null; };
onBeforeUnmount(() => { if (props.files.some(file => link(file.path) === linkedPath.value)) linkedPath.value = null; });

const name = (path: string) => path.split(/[\\/]/).pop() || path;
const folder = (path: string) => { const shown = link(path); return shown.slice(0, Math.max(0, shown.length - name(shown).length - 1)); };
</script>

<template>
  <div ref="list" class="files" :class="{ detailed: $slots.default, card, brief }">
    <template v-for="file in ($slots.default || expanded ? files : files.slice(0, limit))" :key="file.path">
      <button
        class="file file-pill"
        :class="{ settled: settled?.has(file.path), linked: linkedPath === link(file.path), active: inspect && ui.inspectorOpen && ui.inspectorTab === 'changes' && ui.diffPath === file.path && ui.diffTurn === (turn ?? null) }"
        :title="title(file)"
        @pointerenter="linkedPath = link(file.path)"
        @pointerleave="unlink(file.path)"
        @focus="linkedPath = link(file.path)"
        @blur="unlink(file.path)"
        @click="inspect ? inspect(file.path) : showDiff(file.path, turn)"
      >
        <Icon name="file" :size="card ? 15 : 12" />
        <template v-if="card"><span class="name truncate">{{ name(file.path) }}</span><small class="truncate">{{ steps?.get(link(file.path)) ?? folder(file.path) }}</small><span class="gap" /></template>
        <span v-else class="mono truncate">{{ root && !brief ? relativeTo(root, file.path) : name(file.path) }}</span>
        <template v-if="brief" />
        <span v-else-if="file.binary" class="unknown">Binary</span>
        <span v-else-if="file.added == null || file.removed == null" class="unknown" aria-label="Line counts unavailable">—</span>
        <template v-else>
          <span class="added">+{{ file.added }}</span>
          <span class="removed">−{{ file.removed }}</span>
        </template>
        <span v-if="file.overlap" class="overlap" :title="file.overlap">!</span>
      </button>
      <slot :path="file.path" />
    </template>
    <button v-if="!$slots.default && files.length > limit" class="file" :aria-expanded="expanded" @click="resize(list, () => { expanded = !expanded; })">
      {{ expanded ? 'Show fewer' : `Show ${files.length - limit} more ${files.length - limit === 1 ? 'file' : 'files'}` }}
      <span v-if="!expanded && hiddenOverlaps" class="sr-only">{{ hiddenOverlaps }} overlapping</span>
    </button>
  </div>
</template>

<style scoped>
.files { display: flex; flex-wrap: wrap; gap: 4px 6px; min-width: 0; }
.file {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  max-width: min(260px, 100%);
  height: 24px;
  padding: 0 8px 0 6px;
  border-radius: 999px;
  font-size: var(--text-xs);
  color: var(--text-muted);
  background: color-mix(in srgb, var(--surface) 60%, transparent);
  box-shadow: inset 0 0 0 1px var(--border);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease), box-shadow var(--dur-fast) var(--ease);
}
.detailed { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 2px 6px; }
.detailed .file {
  max-width: 100%;
  justify-self: start;
  border-radius: var(--radius-sm);
  background: transparent;
  box-shadow: none;
}
.files:not(.detailed) .file:not(:hover, :focus-visible, .active) { background: color-mix(in srgb, var(--hover) 45%, transparent); box-shadow: none; }
.files:not(.detailed) .file { border-radius: var(--radius-sm); }
.files:not(.detailed) .file[aria-expanded] { color: var(--accent); flex-wrap: wrap; height: auto; min-height: 24px; }
.file:hover, .file.active { background: var(--hover); color: var(--text); }
.files:not(.detailed) .file:hover, .files:not(.detailed) .file.active { box-shadow: inset 0 0 0 1px var(--border-strong); }
.files .file.linked { color: var(--text); background: color-mix(in srgb, var(--accent) 12%, transparent); box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 45%, transparent); }
.file:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 1px; }
.file .mono { min-width: 0; font-size: var(--text-xs); }
.unknown { flex: none; color: var(--text-muted); font-size: var(--text-xs); }
.added, .removed { flex: none; font-family: var(--font-mono); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
.added { color: var(--success); }
.removed { color: var(--danger); }
.files.card { display: block; padding: 5px; border-radius: var(--radius-lg); background: var(--surface); box-shadow: inset 0 0 0 1px var(--border); }
.files.card .file { display: flex; width: 100%; max-width: 100%; height: auto; min-height: 39px; gap: 10px; padding: 7px 10px; border-radius: var(--radius-md); font-size: var(--text-md); color: var(--text); text-align: left; }
.files.card .file:not(:hover, :focus-visible, .active, .linked) { background: transparent; }
.files.card .file:hover, .files.card .file.active { box-shadow: none; }
.files.card .file[aria-expanded] { color: var(--text-muted); font-size: var(--text-ui); }
.files:is(.card, .brief) .file :deep(svg) { flex: none; color: var(--accent); }
.overlap { flex: none; color: var(--warning); font-size: var(--text-xs); }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
.card .name { flex: 0 1 auto; min-width: 0; }
.card small { flex: 0 100 auto; min-width: 0; font-size: var(--text-ui); color: var(--text-faint); }
.card .gap { flex: 1; }
.card :is(.added, .removed, .unknown) { font-size: var(--text-sm); }
.files.card .file.settled { color: var(--text-faint); }
/* Quieter through colour, not opacity, so the name stays readable over any background. */
.file.settled, .file.settled :is(.unknown, .added, .removed) { color: var(--text-faint); }
</style>
