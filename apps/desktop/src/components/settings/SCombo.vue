<script setup lang="ts">
// Pick one value from a long list (models, themes, providers) by clicking or by filtering.
// `custom` also accepts a value that is not listed, typed into the filter.
// `collapsible` folds each group under a heading that opens it; a search shows every match.
import { computed, nextTick, onBeforeUnmount, ref, useId, watch } from "vue";
import Icon from "../Icon.vue";

export interface ComboOption {
  value: string;
  label: string;
  group?: string;
  detail?: string;
}

const props = defineProps<{
  modelValue: string;
  options: ComboOption[];
  label: string;
  /** What the empty value means ("Default", "Follow main model"); omitted: no empty choice. */
  emptyLabel?: string;
  custom?: boolean;
  placeholder?: string;
  disabled?: boolean;
  collapsible?: boolean;
}>();
const emit = defineEmits<{ "update:modelValue": [value: string] }>();

const open = ref(false);
const query = ref("");
const active = ref(0);
const listId = useId();
const face = ref<HTMLButtonElement | null>(null);
const root = ref<HTMLElement | null>(null);
const input = ref<HTMLInputElement | null>(null);
const list = ref<HTMLElement | null>(null);
/** Groups opened by the user; on opening, only the selected value's group. */
const expanded = ref(new Set<string>());
const searching = computed(() => query.value.trim() !== "");

const current = computed(() => props.options.find((o) => o.value === props.modelValue));
const shown = computed(() => {
  if (props.modelValue === "") return props.emptyLabel ?? "";
  return current.value?.label ?? props.modelValue;
});

const filtered = computed<ComboOption[]>(() => {
  const terms = query.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const hits = props.options.filter((o) => {
    const hay = `${o.label} ${o.value} ${o.group ?? ""} ${o.detail ?? ""}`.toLowerCase();
    return terms.every((t) => hay.includes(t));
  });
  const out: ComboOption[] = [];
  if (props.emptyLabel !== undefined && !terms.length) out.push({ value: "", label: props.emptyLabel });
  out.push(...(props.collapsible ? hits : hits.slice(0, 300)));
  const typed = query.value.trim();
  if (props.custom && typed && !props.options.some((o) => o.value === typed))
    out.push({ value: typed, label: `Use “${typed}”`, group: "\u0000custom" });
  return out;
});
const more = computed(() => props.collapsible ? 0 : Math.max(0, props.options.length - 300));

const folds = (group?: string) => !!props.collapsible && !searching.value && !!group && !group.startsWith("\u0000");
/** The options a click or arrow key can reach: everything outside a closed group. */
const visible = computed(() => filtered.value.filter((o) => !folds(o.group) || expanded.value.has(o.group!)));
const counts = computed(() => {
  const by = new Map<string, number>();
  for (const o of filtered.value) if (o.group) by.set(o.group, (by.get(o.group) ?? 0) + 1);
  return by;
});

/** Rows with a heading before the first option of each group; a closed group shows only it. */
const rows = computed(() => {
  let last: string | undefined;
  const reachable = new Map(visible.value.map((o, index) => [o, index]));
  return filtered.value.flatMap((o) => {
    const heading = o.group && o.group !== last && !o.group.startsWith("\u0000") ? o.group : "";
    last = o.group;
    const index = reachable.get(o);
    if (index === undefined) return heading ? [{ o, index: -1, heading }] : [];
    return [{ o, index, heading }];
  });
});
function toggleGroup(group: string) {
  const next = new Set(expanded.value);
  if (!next.delete(group)) next.add(group);
  expanded.value = next;
  active.value = Math.max(0, visible.value.findIndex((o) => o.group === group));
}

function toggle() {
  if (props.disabled) return;
  open.value = !open.value;
}
watch(open, async (now) => {
  if (!now) return;
  query.value = "";
  expanded.value = new Set(current.value?.group ? [current.value.group] : []);
  active.value = Math.max(0, visible.value.findIndex((o) => o.value === props.modelValue));
  await nextTick();
  input.value?.focus();
  scrollActive();
});
watch(query, () => (active.value = 0));

function close() {
  open.value = false;
  face.value?.focus({ preventScroll: true });
}
function pick(o: ComboOption) {
  close();
  if (o.value !== props.modelValue) emit("update:modelValue", o.value);
}
function scrollActive() {
  nextTick(() => list.value?.querySelector<HTMLElement>(".opt.active")?.scrollIntoView({ block: "nearest" }));
}
function key(event: KeyboardEvent) {
  if (event.isComposing) return;
  const n = visible.value.length;
  if (event.key === "ArrowDown" && n) {
    active.value = (active.value + 1) % n;
    scrollActive();
  } else if (event.key === "ArrowUp" && n) {
    active.value = (active.value - 1 + n) % n;
    scrollActive();
  } else if (event.key === "Enter") {
    const o = visible.value[active.value];
    if (o) pick(o);
  } else return;
  event.preventDefault();
  event.stopPropagation();
}

function outside(event: MouseEvent) {
  if (open.value && root.value && !root.value.contains(event.target as Node)) open.value = false;
}
document.addEventListener("mousedown", outside, true);
onBeforeUnmount(() => document.removeEventListener("mousedown", outside, true));
</script>

<template>
  <div ref="root" class="combo">
    <button
      ref="face" type="button"
      class="s-select face"
      :class="{ empty: modelValue === '' }"
      :aria-label="label"
      aria-haspopup="listbox"
      :aria-expanded="open"
      :disabled="disabled"
      :title="modelValue || emptyLabel"
      @click="toggle"
    >
      <span class="truncate">{{ shown || placeholder || "Choose…" }}</span>
    </button>
    <div v-if="open" class="pop" @keydown.esc.stop.prevent="close">
      <label class="find">
        <Icon name="search" :size="13" />
        <input ref="input" v-model="query" role="combobox" :aria-label="label" aria-expanded="true"
          :aria-controls="listId" aria-autocomplete="list" @keydown="key"
          :aria-activedescendant="visible[active] ? `${listId}-${active}` : undefined"
          :placeholder="custom ? 'Search, or type a value' : 'Search'" spellcheck="false" />
      </label>
      <div :id="listId" ref="list" class="list" role="listbox" :aria-label="label">
        <template v-for="r in rows" :key="`${r.o.group ?? ''}:${r.o.value}`">
          <button
            v-if="r.heading && folds(r.o.group)"
            type="button"
            class="heading fold"
            :aria-expanded="expanded.has(r.heading)"
            @click="toggleGroup(r.heading)"
          >
            <Icon :name="expanded.has(r.heading) ? 'chevronDown' : 'chevronRight'" :size="12" />
            <span class="truncate">{{ r.heading }}</span>
            <span class="count">{{ counts.get(r.heading) }}</span>
          </button>
          <div v-else-if="r.heading" class="heading">{{ r.heading }}</div>
          <button
            v-if="r.index >= 0"
            class="opt"
            type="button" :id="`${listId}-${r.index}`" @focus="active = r.index"
            role="option"
            :aria-selected="r.o.value === modelValue"
            :class="{ active: r.index === active, custom: r.o.group === '\u0000custom' }"
            @mouseenter="active = r.index"
            @click="pick(r.o)"
          >
            <span class="truncate">{{ r.o.label }}</span>
            <span v-if="r.o.detail" class="detail truncate">{{ r.o.detail }}</span>
            <Icon v-if="r.o.value === modelValue" name="check" :size="13" class="tick" />
          </button>
        </template>
        <p v-if="!filtered.length" class="none">Nothing matches.</p>
        <p v-else-if="more && !query" class="none">Type to search {{ options.length }} options.</p>
      </div>
    </div>
  </div>
</template>

<style scoped>
.combo {
  position: relative;
  min-width: 0;
}
.face {
  display: flex;
  align-items: center;
  width: 240px;
  max-width: 100%;
  text-align: left;
}
.face.empty {
  color: var(--text-muted);
}
.pop {
  position: absolute;
  z-index: var(--z-popover);
  top: calc(100% + var(--pop-gap));
  right: 0;
  width: 340px;
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  overflow: hidden;
}
.find {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  padding: 0 var(--space-md);
  height: 38px;
  border-bottom: 1px solid var(--border);
  color: var(--text-faint);
}
.find input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: none;
  color: var(--text);
  font: inherit;
  font-size: var(--text-base);
}
.list {
  max-height: 300px;
  overflow-y: auto;
  padding: var(--space-xs);
}
.heading {
  padding: var(--space-sm) var(--space-sm) var(--space-xs);
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-faint);
}
.heading.fold {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  width: 100%;
  padding: var(--space-xs-sm) var(--space-sm);
  border-radius: var(--radius-sm);
  text-align: left;
}
.heading.fold:hover {
  background: var(--active);
  color: var(--text-muted);
}
.count {
  margin-left: auto;
  font-weight: 400;
}
.opt {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  width: 100%;
  min-height: var(--control-height);
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-base);
  color: var(--text);
  text-align: left;
}
.opt.active {
  background: var(--active);
}
.opt.custom {
  color: var(--accent);
}
.detail {
  flex: none;
  max-width: 40%;
  margin-left: auto;
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.tick {
  flex: none;
  margin-left: auto;
  color: var(--accent);
}
.detail + .tick {
  margin-left: 0;
}
.none {
  margin: 0;
  padding: var(--space-sm-md) var(--space-sm);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
</style>
