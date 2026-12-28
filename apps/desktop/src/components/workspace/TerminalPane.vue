<script setup lang="ts">
// The Terminal panel: your own shells in the project folder (real terminals, one tab each), and a
// feed of the commands Dial ran with their output.
import { computed, nextTick, ref, watch } from "vue";
import { ask } from "../../confirmation";
import { showToast, type TerminalTask } from "../../bridge";
import PtyView from "./PtyView.vue";
import { addToPrompt, restoredTerminal, terminalInsert } from "../../workspace";
import { terminalRequest } from "../../commandRunner";
import type { OpenSnapshot, ToolEntry } from "../../types";
import { rowOutcome } from "../../toolFolds";
import Icon from "../Icon.vue";

const props = defineProps<{ snap: OpenSnapshot; active: boolean }>();

type TaskSlot = TerminalTask["kind"];
const mode = ref<"shell" | TaskSlot | "agent">(restoredTerminal ? "agent" : "shell");
/** Open shells, in tab order. `key` remounts a shell's view (a restart); `id` names the tab. */
const shells = ref<{ id: number; key: number; ended: boolean; persistent?: boolean }[]>([{ id: 1, key: 0, ended: false }]);
const currentShell = ref(1);
const shellViews = new Map<number, InstanceType<typeof PtyView>>();
const shellVisited = ref(false);
const tasks = ref<Partial<Record<TaskSlot, { task: TerminalTask; root: string; key: number; ended: boolean }>>>({});
const taskSlots: TaskSlot[] = ["slash", "scheduler", "attach", "prepareGguf"];
const slotLabel = { slash: "Command", scheduler: "Scheduler", attach: "Attached chat", prepareGguf: "Prepare weights" };
let nextKey = 0;
let nextShell = 1;
const feed = ref<HTMLElement | null>(null);
const tabs = ref<HTMLElement>();
watch([() => props.active, mode, currentShell], ([active]) => {
  if (active) tabs.value?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}, { flush: 'post' });
const isMac = navigator.platform.includes("Mac");

function shellLabel(index: number) {
  if (shells.value[index].persistent) return "Persistent";
  return shells.value.length > 1 ? `Shell ${index + 1}` : "Shell";
}
function showShell(id: number) {
  currentShell.value = id;
  mode.value = "shell";
}
/** Open another shell beside the others; nothing running is touched. */
function newShell() {
  if (!shellVisited.value) return showShell(currentShell.value);
  const id = ++nextShell;
  shells.value.push({ id, key: ++nextKey, ended: false });
  showShell(id);
}
const persistent = computed(() => shells.value.find(s => s.persistent));
const supportsPersistence = /Mac|Linux/.test(navigator.platform);
function persistentShell() {
  if (persistent.value) return showShell(persistent.value.id);
  const id = ++nextShell;
  // A restored terminal showing command history has not launched any shells yet.
  if (!shellVisited.value) shells.value = [];
  shells.value.push({ id, key: ++nextKey, ended: false, persistent: true });
  showShell(id);
}
function restartShell(id: number) {
  const shell = shells.value.find((s) => s.id === id);
  if (shell) Object.assign(shell, { key: ++nextKey, ended: false });
}
async function closeShell(id: number) {
  const index = shells.value.findIndex((s) => s.id === id);
  if (index < 0 || (!shells.value[index].persistent && shells.value.length === 1)) return;
  const label = shellLabel(index);
  const key = shells.value[index].key;
  const message = shells.value[index].persistent
    ? 'Close the persistent shell and stop anything running in it? Hide the panel instead to keep it running after you quit Dial.'
    : `Close ${label}? Anything running in it is stopped.`;
  if (!shells.value[index].ended && !(await ask(message, { title: `Close ${label.toLowerCase()}`, kind: "warning", okLabel: "Close shell" }))) return;
  const now = shells.value.findIndex((s) => s.id === id);
  if (now < 0 || shells.value[now].key !== key) return;
  const wasPersistent = shells.value[now].persistent;
  if (wasPersistent) shellViews.get(id)?.stop();
  shells.value.splice(now, 1);
  shellViews.delete(id);
  if (!shells.value.length) {
    if (wasPersistent) {
      mode.value = "agent";
      shellVisited.value = false;
    }
    shells.value.push({ id: ++nextShell, key: ++nextKey, ended: false });
  }
  if (currentShell.value === id) currentShell.value = shells.value[Math.min(now, shells.value.length - 1)].id;
}

async function closeTask(slot: TaskSlot) {
  const active = tasks.value[slot];
  if (!active) return;
  if (!active.ended && !(await ask(`Stop the separate ${slotLabel[slot].toLowerCase()} session? Your shell will stay open.`, { title: `Stop ${slotLabel[slot].toLowerCase()}`, kind: "warning", okLabel: "Stop session" }))) return;
  if (tasks.value[slot]?.key !== active.key) return;
  delete tasks.value[slot];
  mode.value = "shell";
}
watch(terminalRequest, request => {
  if (!request || request.root !== props.snap.workspace.root) return;
  terminalRequest.value = null;
  const slot = request.task.kind;
  mode.value = slot;
  const active = tasks.value[slot];
  if (request.task.kind === "attach") {
    if (!active?.ended && active?.task.kind === "attach" && active.task.session === request.task.session) return;
    tasks.value[slot] = { ...request, key: ++nextKey, ended: false };
    return;
  }
  if (active && !active.ended) return showToast(slot === "scheduler" ? "The project scheduler is already open" : "Stop the current command session before starting another");
  tasks.value[slot] = { ...request, key: ++nextKey, ended: false };
}, { immediate: true });
/** Commands Dial ran, oldest first. */
const commands = computed(() =>
  props.snap.entries.filter((e): e is ToolEntry => e.kind === "tool" && e.tone === "shell").slice(-60),
);

function commandStatus(tool: ToolEntry) {
  return rowOutcome(tool, false)?.label ?? {
    running: "Running", succeeded: "Done", failed: "Failed", unknown: "Outcome unknown",
  }[tool.state];
}

function shareCommand(tool: ToolEntry) {
  const output = tool.output?.text?.trim().slice(-6000) ?? "";
  addToPrompt(`About the command \`${tool.target}\`${output ? `:\n\n\`\`\`\n${output}\n\`\`\`` : ""}`);
}

function copyCommand(tool: ToolEntry) {
  navigator.clipboard.writeText(tool.target).then(() => showToast("Command copied"), () => showToast("Could not copy to the clipboard"));
}

/** Put text at the current shell's prompt, without pressing Enter. A new shell takes a moment. */
async function insertText(text: string) {
  showShell(currentShell.value);
  const id = currentShell.value, root = props.snap.workspace.root;
  for (let wait = 0; wait < 30; wait++) {
    await nextTick();
    if (currentShell.value !== id || mode.value !== "shell" || props.snap.workspace.root !== root) return;
    if (shellViews.get(id)?.paste(text)) return;
    if (/[\r\n]/.test(text) || shells.value.find(s => s.id === id)?.ended) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  showToast(/[\r\n]/.test(text)
    ? "This shell would run a multi-line command line by line; copy it instead"
    : "The shell isn’t ready. Press Enter in it for a new one, then try again");
}
watch(terminalInsert, request => {
  if (!request || request.root !== props.snap.workspace.root) return;
  terminalInsert.value = null;
  void insertText(request.text);
}, { immediate: true });

watch(
  () => [props.active, mode.value] as const,
  async ([active, now]) => {
    if (!active) return;
    if (now === "shell") shellVisited.value = true;
    if (now === "agent") { await nextTick(); feed.value?.scrollTo({ top: feed.value.scrollHeight }); }
  },
  { immediate: true },
);

watch(
  () => commands.value.at(-1)?.output?.text,
  async () => {
    if (mode.value !== "agent" || !feed.value) return;
    const el = feed.value;
    const atEnd = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
    await nextTick();
    if (atEnd) el.scrollTo({ top: el.scrollHeight });
  },
);

</script>

<template>
  <div class="terminal">
    <div class="head">
      <div ref="tabs" class="seg" role="tablist" aria-label="Terminals">
        <div
          v-for="(shell, i) in shells"
          :key="shell.id"
          class="shell-tab"
          role="presentation"
          :class="{ on: mode === 'shell' && currentShell === shell.id }"
        >
          <button
            role="tab"
            :aria-selected="mode === 'shell' && currentShell === shell.id"
            :title="shell.persistent || shells.length > 1 ? `${shellLabel(i)} (Delete closes it)` : undefined"
            @click="showShell(shell.id)"
            @auxclick.middle.prevent="closeShell(shell.id)"
            @keydown.delete.prevent="(shell.persistent || shells.length > 1) && closeShell(shell.id)"
          >{{ shellLabel(i) }}</button>
          <button
            v-if="shell.persistent || shells.length > 1"
            class="close"
            :aria-label="`Close ${shellLabel(i)}`"
            :title="`Close ${shellLabel(i)}`"
            @click="closeShell(shell.id)"
          ><Icon name="cross" :size="10" /></button>
        </div>
        <template v-for="slot in taskSlots" :key="slot">
          <button v-if="tasks[slot]" role="tab" :aria-selected="mode === slot" :class="{ on: mode === slot }" @click="mode = slot">{{ slotLabel[slot] }}</button>
        </template>
        <button role="tab" :aria-selected="mode === 'agent'" :class="{ on: mode === 'agent' }" title="Commands Dial ran, with their output" @click="mode = 'agent'">
          Dial’s commands <span v-if="commands.length" class="count">{{ commands.length }}</span>
        </button>
      </div>
      <div class="spacer" />
      <template v-if="mode === 'shell'">
        <button class="icon-btn" :title="`Find in terminal (${isMac ? '⌘F' : 'Ctrl+Shift+F'})`" aria-label="Find in terminal" @click="shellViews.get(currentShell)?.openFind()">
          <Icon name="search" :size="14" />
        </button>
        <button class="icon-btn" title="Give the selection (or visible terminal lines) to Dial" aria-label="Give the selection or visible terminal lines to Dial" @click="shellViews.get(currentShell)?.shareShell()">
          <Icon name="send" :size="14" />
        </button>
      </template>
      <button v-if="supportsPersistence && !persistent" class="btn persistent" aria-label="Persistent shell"
        title="Start or reconnect to this project's persistent shell. It stays running after quitting Dial until you close the shell or type exit."
        @click="persistentShell"><Icon name="pin" :size="14" /><span>Persistent shell</span></button>
      <button class="icon-btn" title="New shell (keeps the others running)" aria-label="New shell" @click="newShell">
        <Icon name="plus" :size="14" />
      </button>
      <button v-if="mode === 'attach'" class="btn" @click="delete tasks.attach; mode = 'shell'">Detach</button>
      <button v-if="mode === 'slash' || mode === 'scheduler'" class="btn" @click="closeTask(mode)">{{ tasks[mode]?.ended ? "Close" : "Stop " + slotLabel[mode].toLowerCase() }}</button>
    </div>

    <template v-if="shellVisited">
      <PtyView
        v-for="shell in shells"
        v-show="mode === 'shell' && currentShell === shell.id"
        :key="'shell' + shell.key"
        :ref="(view) => { if (view) shellViews.set(shell.id, view as InstanceType<typeof PtyView>); }"
        :root="snap.workspace.root"
        :persistent="shell.persistent"
        :active="active && mode === 'shell' && currentShell === shell.id"
        @restart="restartShell(shell.id)"
        @ended="shell.ended = true"
      />
    </template>
    <template v-for="slot in taskSlots" :key="slot">
      <PtyView v-if="tasks[slot]" v-show="mode === slot" :key="tasks[slot]!.key" :task="tasks[slot]!.task" :root="tasks[slot]!.root" :active="active && mode === slot" @ended="tasks[slot]!.ended = true" />
    </template>

    <div v-show="mode === 'agent'" ref="feed" class="feed">
      <div v-if="!commands.length" class="empty">
        <strong>No commands yet</strong>
        <span>Commands Dial runs show here with their output.</span>
      </div>
      <div v-for="tool in commands" :key="tool.key" class="cmd">
        <div class="cmd-head">
          <span class="command-status" role="status" :data-state="tool.state">{{ commandStatus(tool) }}</span>
          <span class="mono truncate prompt" :title="tool.target">$ {{ tool.target }}</span>
          <button class="icon-btn" title="Type it at your shell's prompt (doesn't press Enter)" aria-label="Insert command into my shell" @click="insertText(tool.target)">
            <Icon name="terminal" :size="13" />
          </button>
          <button class="icon-btn" title="Copy command" aria-label="Copy command" @click="copyCommand(tool)">
            <Icon name="copy" :size="13" />
          </button>
          <button v-if="tool.state === 'failed'" class="btn btn-secondary ask-failed" @click="shareCommand(tool)">Ask Dial about this</button>
          <button v-else class="icon-btn" title="Ask Dial about this command" aria-label="Ask Dial about this command" @click="shareCommand(tool)">
            <Icon name="chat" :size="13" />
          </button>
        </div>
        <pre v-if="tool.output?.text || tool.progress" class="out">{{ (tool.output?.text ?? tool.progress ?? "").slice(-20000) }}</pre>
        <div v-for="fact in tool.facts" :key="fact" class="fact">{{ fact }}</div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.terminal {
  container-type: inline-size;
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}
.head {
  display: flex;
  align-items: center;
  gap: var(--space-xs);
  padding-bottom: var(--space-sm);
  container-type: inline-size;
}
.head > .icon-btn,
.head > .btn {
  flex: none;
}
.spacer {
  flex: 1;
}
/* Terminals scroll sideways rather than wrapping their names onto several lines. */
.seg {
  display: flex;
  gap: var(--space-xxs);
  padding: var(--space-xxs);
  min-width: 0;
  overflow-x: auto;
  scrollbar-width: none;
  border-radius: var(--radius-sm);
  background: var(--active);
}
.seg::-webkit-scrollbar {
  display: none;
}
.seg > * {
  flex: none;
  white-space: nowrap;
}
@container (max-width: 500px) {
  .persistent span { display: none; }
}
@container (max-width: 390px) {
  .head { flex-wrap: wrap; }
  .head .seg { flex-basis: 100%; }
}
.seg button {
  padding: 3px 10px;
  border-radius: var(--radius-xs);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.seg button.on,
.seg .shell-tab.on {
  background: var(--raised);
  color: var(--text);
  box-shadow: var(--shadow-lift);
}
.seg .shell-tab {
  display: flex;
  align-items: center;
  border-radius: var(--radius-xs);
}
.seg .shell-tab.on > button {
  color: var(--text);
}
.seg .shell-tab:has(.close) > button[role="tab"] {
  padding-right: var(--space-xxs);
}
.seg .close {
  display: grid;
  place-items: center;
  width: 16px;
  height: 16px;
  margin-right: var(--space-xs);
  padding: 0;
  border-radius: var(--radius-xs);
  color: var(--text-faint);
}
.seg .close:hover {
  background: var(--hover);
  color: var(--text);
}
.count {
  margin-left: var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.feed {
  flex: 1;
  min-height: 0;
  overflow: auto;
  display: flex;
  flex-direction: column;
  gap: var(--space-sm-md);
}
.cmd {
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--bg);
  container-type: inline-size;
}
.cmd-head {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  padding: var(--space-xs) var(--space-xs) var(--space-xs) var(--space-sm-md);
  border-bottom: 1px solid var(--border);
  font-size: var(--text-xs);
}
.prompt {
  flex: 1;
  min-width: 0;
}
.out {
  margin: 0;
  padding: var(--space-sm) var(--space-sm-md);
  max-height: 280px;
  overflow: auto;
  font-family: var(--font-mono);
  font-size: var(--text-xs);
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-word;
  color: var(--text-muted);
  user-select: text;
  -webkit-user-select: text;
}
.fact {
  padding: 0 var(--space-sm-md) var(--space-xs-sm);
  font-size: var(--text-xs);
  color: var(--warning);
}
.command-status {
  flex: none;
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--text-muted);
}
.command-status[data-state="running"] { color: var(--accent); }
.command-status[data-state="succeeded"] { color: var(--success); }
.command-status[data-state="failed"] { color: var(--danger); }
@container (max-width: 360px) {
  .cmd-head { flex-wrap: wrap; row-gap: 0; }
  .command-status { flex-basis: 100%; }
}
.empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-xxs);
  margin-top: var(--space-xl);
  text-align: center;
}
.empty strong {
  font-weight: 500;
  color: var(--text-muted);
}
.empty span {
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.ask-failed { flex: none; min-height: 24px; padding: 2px var(--space-sm); font-size: var(--text-xs); }
</style>
