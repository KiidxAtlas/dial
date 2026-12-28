<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import type { OpenSnapshot } from "../../types";
import { showToast } from "../../bridge";
import {
  activeIdentitySummary,
  createIdentity,
  identitiesForProject,
  identitySwitchedByAgent,
  openIdentityEditor,
  setActiveIdentity,
  type IdentitySummary,
} from "../../identities";
import Icon from "../Icon.vue";

const props = defineProps<{ snap: OpenSnapshot }>();

const open = ref(false);
const root = ref<HTMLElement | null>(null);
const creating = ref(false);
const newName = ref("");
const nameInput = ref<HTMLInputElement | null>(null);
const busy = ref(false);

const active = computed(() => activeIdentitySummary(props.snap.workspace.root, props.snap.sessionId));
const switchedByAgent = computed(() => identitySwitchedByAgent(props.snap.workspace.root, props.snap.sessionId));
const listed = computed(() => identitiesForProject(props.snap.workspace.root));

function show() {
  open.value = true;
  void nextTick(() => root.value?.querySelector<HTMLElement>(".pill-btn")?.focus());
}
defineExpose({ show });
function toggle() {
  open.value = !open.value;
  if (!open.value) creating.value = false;
}

async function choose(item: IdentitySummary | null) {
  try {
    await setActiveIdentity(item?.id ?? null, props.snap.workspace.root, props.snap.sessionId);
    open.value = false;
    creating.value = false;
    showToast(item ? `Switched to ${item.name}` : "Switched to default Dial");
  } catch (error) {
    showToast(String(error));
  }
}

function edit(item: IdentitySummary) {
  open.value = false;
  creating.value = false;
  void openIdentityEditor(item.id);
}

async function startCreate() {
  creating.value = true;
  newName.value = "";
  await nextTick();
  nameInput.value?.focus();
}

async function submitCreate() {
  const trimmed = newName.value.trim();
  if (!trimmed || busy.value) return;
  busy.value = true;
  try {
    await createIdentity(trimmed, { activate: true, openEditor: true });
    open.value = false;
    creating.value = false;
    newName.value = "";
  } catch (error) {
    showToast(String(error));
  } finally {
    busy.value = false;
  }
}

function summaryLine(item: IdentitySummary): string {
  const parts: string[] = [];
  if (item.hasAgentsMd) parts.push("AGENTS.md");
  if (item.fileCount) parts.push(`${item.fileCount} ${item.fileCount === 1 ? "file" : "files"}`);
  if (item.linkCount) parts.push(`${item.linkCount} ${item.linkCount === 1 ? "link" : "links"}`);
  if (item.docCount) parts.push(`${item.docCount} ${item.docCount === 1 ? "doc" : "docs"}`);
  return parts.join(" · ") || item.description || "Empty Identity";
}

function onOutside(event: MouseEvent) {
  if (root.value && !root.value.contains(event.target as Node)) {
    open.value = false;
    creating.value = false;
  }
}
function onKey(event: KeyboardEvent) {
  if (event.key === "Escape" && !event.isComposing) {
    event.preventDefault();
    event.stopPropagation();
    if (creating.value) creating.value = false;
    else open.value = false;
  }
}
watch(open, (isOpen, _, cleanup) => {
  if (!isOpen) return;
  document.addEventListener("mousedown", onOutside);
  document.addEventListener("keydown", onKey, true);
  cleanup(() => {
    document.removeEventListener("mousedown", onOutside);
    document.removeEventListener("keydown", onKey, true);
  });
});
</script>

<template>
  <!-- The title bar names the active Identity; here it shows only when an agent changed it. -->
  <div v-show="switchedByAgent || open" ref="root" class="id-picker">
    <button
      type="button"
      class="pill-btn"
      :class="{ on: !!active }"
      :style="active ? { '--id-accent': active.accent || 'var(--accent)' } : undefined"
      :title="active ? `Active Identity: ${active.name} — click to switch or edit` : 'Switch agent Identity for this chat'"
      :aria-label="`${active ? `Identity: ${active.name}` : 'Identity: Default Dial'}${switchedByAgent ? ' — changed by agent' : ''}`"
      aria-haspopup="menu"
      :aria-expanded="open"
      @click="toggle"
    >
      <span v-if="active" class="glyph">{{ active.icon || "✦" }}</span>
      <Icon v-else name="identity" :size="13" />
      <span v-if="active" class="truncate label">{{ active.name }}</span>
      <span v-if="switchedByAgent" class="agent-mark" title="Changed by agent" aria-label="Changed by agent">Agent</span>
      <Icon v-if="active" name="chevronDown" :size="11" class="chev" />
    </button>

    <Transition name="pop">
      <div v-if="open" class="popover" role="menu" aria-label="Choose Identity">
        <div class="pop-head">
          <span>{{ switchedByAgent ? 'Chat Identity · Changed by agent' : 'Chat Identity' }}</span>
          <button
            v-if="active"
            type="button"
            class="head-link"
            @click="edit(active)"
          >
            Edit active
          </button>
        </div>

        <div class="pop-list">
          <button
            type="button"
            class="opt"
            :class="{ selected: !active }"
            role="menuitemradio"
            :aria-checked="!active"
            @click="choose(null)"
          >
            <span class="opt-glyph muted"><Icon name="identity" :size="13" /></span>
            <span class="opt-body">
              <span class="opt-name">Default Dial</span>
              <span class="opt-sub">No persona or extra reference resources</span>
            </span>
            <Icon v-if="!active" name="check" :size="13" class="check" />
          </button>

          <div v-if="listed.length" class="sep" />

          <div
            v-for="item in listed"
            :key="item.id"
            class="opt-row"
            :class="{ selected: active?.id === item.id }"
            :style="{ '--id-accent': item.accent || 'var(--accent)' }"
          >
            <button
              type="button"
              class="opt"
              role="menuitemradio"
              :aria-checked="active?.id === item.id"
              @click="choose(item)"
            >
              <span class="opt-glyph">{{ item.icon || "✦" }}</span>
              <span class="opt-body">
                <span class="opt-name truncate">{{ item.name }}</span>
                <span class="opt-sub truncate">{{ summaryLine(item) }}</span>
              </span>
              <Icon v-if="active?.id === item.id" name="check" :size="13" class="check" />
            </button>
            <button
              type="button"
              class="opt-edit"
              title="Edit files, AGENTS.md, links & docs"
              aria-label="Edit Identity"
              @click.stop="edit(item)"
            >
              <Icon name="pencil" :size="12" />
            </button>
          </div>
        </div>

        <div class="pop-foot">
          <form v-if="creating" class="create-form" @submit.prevent="submitCreate">
            <input
              ref="nameInput"
              v-model="newName"
              class="create-input"
              placeholder="Identity title…"
              maxlength="60"
              :disabled="busy"
            />
            <button type="submit" class="create-go" :disabled="busy || !newName.trim()">Create</button>
          </form>
          <button v-else type="button" class="new-btn" @click="startCreate">
            <Icon name="plus" :size="13" />
            <span>New Identity…</span>
          </button>
        </div>
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.id-picker {
  position: relative;
  display: inline-flex;
}
.agent-mark { flex: none; color: var(--text-muted); font-size: var(--text-xs); }
.pill-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  max-width: 165px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font: var(--text-sm) / 1 var(--font-ui);
  color: var(--text-muted);
  background: transparent;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease);
}
.pill-btn:hover {
  background: var(--hover);
  color: var(--text);
}
.pill-btn.on {
  color: var(--text);
  font-weight: 700;
  background: color-mix(in srgb, var(--id-accent, var(--accent)) 20%, transparent);
  box-shadow: inset 0 0 0 var(--edge) var(--id-accent, var(--accent));
}
.pill-btn.on:hover {
  background: color-mix(in srgb, var(--id-accent, var(--accent)) 28%, transparent);
}
.glyph {
  flex: none;
  font-size: var(--text-xs);
  line-height: 1;
  color: color-mix(in srgb, var(--id-accent, var(--accent)), var(--ink) var(--glyph-shade));
}
.label { min-width: 0; }
.chev { flex: none; opacity: 0.65; }
/* A narrow composer keeps the model name readable; an unset Identity shows only its icon. */
@container composer-bar (max-width: 520px) {
  .pill-btn:not(.on) .label { display: none; }
}

.popover {
  position: absolute;
  bottom: calc(100% + 8px);
  left: 0;
  z-index: var(--z-float);
  width: 288px;
  max-width: calc(100vw - 32px);
  border-radius: var(--radius-md);
  background: var(--surface, var(--bg));
  box-shadow: var(--shadow-pop), 0 0 0 1px var(--border-strong);
  overflow: hidden;
}
.pop-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: var(--space-sm) var(--space-md) var(--space-xs-sm);
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-faint);
  border-bottom: 1px solid var(--border);
}
.head-link {
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--accent);
}
.head-link:hover { text-decoration: underline; }

.pop-list {
  max-height: 280px;
  overflow-y: auto;
  padding: var(--space-xs);
  display: flex;
  flex-direction: column;
  gap: var(--space-xxs);
}
.sep {
  height: 1px;
  margin: var(--space-xs) var(--space-xs-sm);
  background: var(--border);
}
.opt-row {
  display: flex;
  align-items: center;
  border-radius: var(--radius-sm);
  transition: background var(--dur-fast) var(--ease);
}
.opt-row:hover { background: var(--hover); }
.opt-row.selected {
  background: color-mix(in srgb, var(--id-accent, var(--accent)) 12%, transparent);
}
.opt {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  padding: var(--space-xs-sm) var(--space-sm);
  border-radius: var(--radius-sm);
  text-align: left;
  color: var(--text);
}
.opt:hover { background: var(--hover); }
.opt-row .opt:hover { background: transparent; }
.opt.selected { background: var(--hover); }

.opt-glyph {
  flex: none;
  width: 22px;
  height: 22px;
  display: grid;
  place-items: center;
  border-radius: var(--radius-sm);
  font-size: var(--text-base);
  color: var(--id-accent, var(--accent));
  background: color-mix(in srgb, var(--id-accent, var(--accent)) 14%, transparent);
}
.opt-glyph.muted {
  color: var(--text-faint);
  background: var(--hover);
}
.opt-body {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.opt-name {
  font-size: var(--text-sm);
  font-weight: 500;
  color: var(--text);
}
.opt-sub {
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.check {
  flex: none;
  color: var(--id-accent, var(--accent));
}
.opt-edit {
  flex: none;
  display: grid;
  place-items: center;
  width: 26px;
  height: 26px;
  margin-right: var(--space-xs);
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.opt-edit:hover {
  background: var(--hover);
  color: var(--text);
}

.pop-foot {
  padding: var(--space-xs-sm);
  border-top: 1px solid var(--border);
}
.new-btn {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 7px;
  height: 30px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.new-btn:hover { background: var(--hover); color: var(--text); }

.create-form {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
}
.create-input {
  flex: 1;
  min-width: 0;
  height: 28px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  border: 1px solid var(--border-strong);
  background: var(--bg);
  color: var(--text);
  font-size: var(--text-sm);
  outline: none;
}
.create-input:focus { border-color: var(--accent); }
.create-go {
  flex: none;
  height: 28px;
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  font-weight: 500;
  background: var(--accent);
  color: var(--on-accent);
}
.create-go:disabled { opacity: var(--disabled); }
</style>
