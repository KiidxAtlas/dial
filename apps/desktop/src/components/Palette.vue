<script setup lang="ts">
// The command palette (⌘K): type to find an action or a session, arrows to move, Enter to run.
import { computed, nextTick, ref, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { ui } from "../ui";
import { commandSnapshot, commands, filterCommands, highlightMatch, slashOf, type Command } from "../commands";
import Icon, { PATHS } from "./Icon.vue";
import Overlay from "./Overlay.vue";
import { shortcutLabel } from "../keysGuard";
import { workspaceFiles } from "../bridge";
import { showFile } from "../workspace";
import { loadRecentProjects } from "../projects";

const props = defineProps<{ snap: OpenSnapshot }>();
const mac = navigator.platform.toLowerCase().includes("mac");

const query = ref("");
const active = ref(0);
const input = ref<HTMLInputElement | null>(null);
const list = ref<HTMLElement | null>(null);

const paths = ref<string[]>([]);
const status = ref("");
const searching = ref(false);
const failed = ref(false);
const retry = ref(0);
watch([() => ui.filePalette, () => ui.paletteOpen, () => props.snap.workspace.root, query, retry], ([files, open, root, q], previous, cleanup) => {
  failed.value = false;
  if (!files || !open || !q.trim() || root !== previous[2]) paths.value = [];
  searching.value = false;
  status.value = "Type part of a file path";
  if (!files || !open || !q.trim()) return;
  // Keep the previous matches in place until the next search settles.
  status.value = "Searching…";
  searching.value = true;
  let current = true;
  const timer = setTimeout(async () => {
    try {
      const found = await workspaceFiles.search(q.trim());
      if (current) { paths.value = found; status.value = "No matching files"; }
    } catch (e) {
      if (current) {
        paths.value = [];
        failed.value = true;
        status.value = `Could not search project files. ${String(e)}`;
      }
    }
    finally { if (current) searching.value = false; }
  }, 100);
  cleanup(() => { current = false; clearTimeout(timer); });
});
// Keep everyday shortcuts in reach without promoting destructive commands after use.
const quickActions = ["new", "stop", "find", "search-sessions", "quick-open", "model", "settings"];
const RECENT_KEY = "dial.paletteRecent";
const RECENT_MAX = 4;
const repeatable = (id: string) => !id.startsWith("session-") && !id.startsWith("project-") &&
  !quickActions.includes(id) && !["trash-chat", "collab-reset", "undo"].includes(id);
function readRecent(): string[] {
  try {
    const ids = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(ids) ? ids.filter((id): id is string => typeof id === "string" && repeatable(id)).slice(0, RECENT_MAX) : [];
  } catch {
    return [];
  }
}
const recent = ref<string[]>(readRecent());
function remember(id: string) {
  if (!repeatable(id)) return;
  recent.value = [id, ...recent.value.filter((r) => r !== id)].slice(0, RECENT_MAX);
  try { localStorage.setItem(RECENT_KEY, JSON.stringify(recent.value)); } catch { /* Still run the command. */ }
}
const indexSnapshot = computed<OpenSnapshot | undefined>(previous =>
  ui.paletteOpen && !ui.filePalette ? commandSnapshot(props.snap, previous) : undefined);
const sessionLimit = computed(() => query.value.trim() ? Infinity : 12);
const index = computed(() => indexSnapshot.value ? commands(indexSnapshot.value, sessionLimit.value) : []);
const results = computed<Command[]>(() => {
  if (ui.filePalette) return paths.value.map(path => ({ id: path, group: "Project files", label: path, icon: "file", run: () => showFile(path) }));
  const found = filterCommands(index.value, query.value);
  if (query.value.trim()) return found;
  const byId = new Map(found.map(c => [c.id, c]));
  const take = (ids: string[], group: string) => ids.flatMap(id => {
    const command = byId.get(id);
    if (!command) return [];
    byId.delete(id);
    return [{ ...command, group }];
  });
  return [...take(quickActions, "Quick actions"), ...take(recent.value, "Recent"), ...byId.values()];
});
/** One keyed loop lets Vue memoize every option, not just the last group.
 * Keep rank indices for selection but walk in displayed group order. */
const ordered = computed(() => {
  const groups = new Map<string, { command: Command; index: number; heading?: string }[]>();
  results.value.forEach((command, index) => {
    const rows = groups.get(command.group);
    if (rows) rows.push({ command, index });
    else groups.set(command.group, [{ command, index, heading: command.group }]);
  });
  return [...groups.values()].flat();
});

const icon = (name?: string) => (name && name in PATHS ? (name as keyof typeof PATHS) : null);

// Restore the opener before running a command, so its own focus change wins.
let opener: HTMLElement | null = null;
watch(() => ui.paletteOpen, open => {
  if (open) opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  else {
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    opener = null;
  }
}, { flush: "sync" });

watch(
  () => [ui.paletteOpen, ui.filePalette] as const,
  async ([open]) => {
    if (!open) return;
    if (!ui.filePalette) void loadRecentProjects();
    query.value = ui.filePalette ? ui.filePaletteQuery : '';
    ui.filePaletteQuery = '';
    active.value = 0;
    await nextTick();
    input.value?.focus();
  },
);
watch(query, () => (active.value = 0));
watch(results, items => { if (active.value >= items.length) active.value = 0; });

function close() {
  ui.paletteOpen = false;
  ui.filePalette = false;
}

function run(command: Command | undefined) {
  if (!command || searching.value) return;
  if (!ui.filePalette) {
    // Cached closures may capture an earlier transcript (copy, export, undo…).
    if (props.snap !== indexSnapshot.value) command = commands(props.snap, sessionLimit.value).find(c => c.id === command?.id);
    if (!command) return;
    remember(command.id);
  }
  close();
  command.run();
}

async function move(by: number) {
  const n = ordered.value.length;
  if (!n) return;
  const at = ordered.value.findIndex((item) => item.index === active.value);
  active.value = ordered.value[(at + by + n) % n].index;
  await nextTick();
  list.value?.querySelector(".on")?.scrollIntoView({ block: "nearest" });
}

function onKey(event: KeyboardEvent) {
  if (event.isComposing) return;
  if (event.key === 'Tab' && !event.ctrlKey && !event.metaKey) {
    event.preventDefault();
    const controls = (event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('input, .recover button');
    const index = Array.from(controls).indexOf(event.target as HTMLElement);
    controls[(index + (event.shiftKey ? -1 : 1) + controls.length) % controls.length]?.focus();
    return;
  }
  if (event.target !== input.value) return;
  if (event.key === "ArrowDown" || (mac && event.ctrlKey && event.key === "n")) {
    event.preventDefault();
    move(1);
  } else if (event.key === "ArrowUp" || (mac && event.ctrlKey && event.key === "p")) {
    event.preventDefault();
    move(-1);
  } else if (event.key === "Enter") {
    event.preventDefault();
    run(results.value[active.value]);
  }
  // Esc is the overlay's: it closes the palette.
}
</script>

<template>
  <Overlay
    :open="ui.paletteOpen"
    :label="ui.filePalette ? 'Quick-open project file' : 'Command palette'"
    width="600px"
    max-height="min(460px, 70vh)"
    top
    @close="close"
    @keydown="onKey"
  >
    <label class="field">
      <Icon name="search" :size="16" />
      <input
        ref="input"
        v-model="query"
        :placeholder="ui.filePalette ? 'Find a project file' : 'Search actions and chats'"
        spellcheck="false"
        role="combobox"
        aria-expanded="true"
        aria-controls="palette-results"
        :aria-activedescendant="results[active] ? `palette-option-${active}` : undefined"
        :aria-label="ui.filePalette ? 'Find a project file' : 'Search actions and chats'"
      />
      <kbd>Esc</kbd>
    </label>
    <div v-if="!results.length" class="none">
      <span role="status">{{ ui.filePalette ? status : `Nothing matches “${query}”.` }}</span>
      <div v-if="!searching && query.trim()" class="recover">
        <button v-if="failed" class="btn btn-secondary" @click="retry++; input?.focus()">Try again</button>
        <button class="btn btn-secondary" @click="query = ''; input?.focus()">Clear search</button>
      </div>
    </div>
    <div id="palette-results" ref="list" class="results" role="listbox" :aria-busy="searching">
      <template v-for="{ command, index, heading } in ordered" :key="command.id"
        v-memo="[command, index, heading, index === active, query, searching]">
        <div v-if="heading" class="group">{{ heading }}</div>
        <button
          role="option"
          :disabled="searching"
          :id="`palette-option-${index}`"
          tabindex="-1"
          @mousedown.prevent
          :aria-selected="index === active"
          :class="{ on: index === active }"
          @mousemove="active = index"
          @click="run(command)"
        >
          <Icon v-if="icon(command.icon)" :name="icon(command.icon)!" :size="15" />
          <span v-else class="blank" />
          <span class="label truncate"><template v-for="(part, p) in highlightMatch(command.label, query)" :key="p"><mark v-if="part.hit">{{ part.text }}</mark><template v-else>{{ part.text }}</template></template></span>
          <kbd v-if="command.hint">{{ shortcutLabel(command.hint, mac) }}</kbd>
          <span v-else-if="slashOf(command)" class="slash" :title="`${slashOf(command)} does the same in the terminal`">{{ slashOf(command) }}</span>
        </button>
      </template>
    </div>
  </Overlay>
</template>

<style scoped>
.field {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  height: 50px;
  flex: none;
  padding: 0 var(--space-lg);
  border-bottom: 1px solid var(--border);
  color: var(--text-faint);
}
.field input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: none;
  color: var(--text);
  font: inherit;
  font-size: var(--text-input);
}
.field input::placeholder {
  color: var(--text-faint);
}
.results {
  overflow-y: auto;
  padding: var(--space-xs-sm);
}
.group {
  padding: var(--space-sm-md) var(--space-sm-md) var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.group:first-child {
  padding-top: var(--space-xs);
}
button {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  width: 100%;
  height: 36px;
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-ui);
  color: var(--text-muted);
  text-align: left;
  transition: background-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
button svg {
  flex: none;
  color: var(--text-faint);
}
button.on {
  background: var(--hover);
  color: var(--text);
}
.blank {
  width: 15px;
  flex: none;
}
.label {
  flex: 1;
}
.label mark {
  background: none;
  color: var(--text-strong);
  font-weight: 600;
  text-decoration: underline;
  text-decoration-color: color-mix(in srgb, var(--accent) 70%, transparent);
  text-underline-offset: 3px;
}
button.on::before {
  content: "";
  position: absolute;
  left: 0;
  top: 8px;
  bottom: 8px;
  width: 2px;
  border-radius: 2px;
  background: var(--accent);
}
button {
  position: relative;
}
kbd {
  flex: none;
}
/* The terminal command for the same action: one name to learn across both apps. */
.slash {
  flex: none;
  font-family: var(--font-mono);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.none {
  margin: var(--space-md-lg) var(--space-sm-md);
  font-size: var(--text-base);
  overflow: auto;
  overflow-wrap: anywhere;
  color: var(--text-muted);
}
.recover {
  display: flex;
  gap: var(--space-sm);
  margin-top: var(--space-sm);
}
</style>
