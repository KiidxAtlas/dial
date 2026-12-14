<script setup lang="ts">
// How much Dial may do without asking, like a terminal agent's permission modes.
import { computed, onBeforeUnmount, ref, watch } from "vue";
import type { ApprovalMode, OpenSnapshot } from "../types";
import { engine } from "../bridge";
import { APPROVAL_MODES as MODES } from "../approvalModes";
import Icon from "./Icon.vue";

const props = defineProps<{ snap: OpenSnapshot }>();

const root = ref<HTMLElement | null>(null);
const open = ref(false);
const current = computed(() => MODES.find((m) => m.mode === props.snap.approval) ?? null);
const usable = computed(() => props.snap.connection.state === "live" || props.snap.connection.state === "preview");
defineExpose({ show: () => { if (usable.value && current.value) open.value = true; } });

function pick(mode: ApprovalMode) {
  void engine.setApproval(props.snap, mode);
  open.value = false;
}

function onOutside(event: MouseEvent) {
  if (root.value && !root.value.contains(event.target as Node)) open.value = false;
}

watch(open, (isOpen) =>
  isOpen ? document.addEventListener("mousedown", onOutside) : document.removeEventListener("mousedown", onOutside),
);
onBeforeUnmount(() => document.removeEventListener("mousedown", onOutside));
</script>

<template>
  <div ref="root" class="approval-menu">
    <button
      class="trigger"
      :class="current?.mode"
      :disabled="!usable || !current"
      :title="current ? `${current.label}: ${current.detail}` : 'Approval mode'"
      :aria-label="`Approval mode: ${current?.label ?? 'not set'}`"
      :aria-expanded="open"
      @click.stop="open = !open"
    >
      <Icon name="shield" :size="13" />
      <span class="mode-label">{{ current?.label ?? "Approvals" }}</span>
      <Icon name="chevronDown" :size="12" />
    </button>
    <Transition name="pop">
      <div v-if="open" class="menu" @keydown.esc.stop="open = false">
        <button v-for="m in MODES" :key="m.mode" class="row" :class="{ on: m.mode === snap.approval }" @click="pick(m.mode)">
          <span class="label">{{ m.label }}</span>
          <span class="detail">{{ m.detail }}</span>
          <Icon v-if="m.mode === snap.approval" class="tick" name="check" :size="14" />
        </button>
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.approval-menu {
  position: relative;
}
.trigger {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  height: 28px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
  white-space: nowrap;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.trigger:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}
.trigger[aria-expanded="true"] { background: var(--active); color: var(--text); }
.trigger > svg:last-child { transition: transform var(--dur-base) var(--ease); }
.trigger[aria-expanded="true"] > svg:last-child { transform: rotate(180deg); }
.trigger:disabled {
  opacity: 0.5;
}
.trigger.auto {
  color: var(--warning);
}
/* In a narrow composer the shield and its color carry the mode; the name is in the tooltip. */
@container composer-bar (max-width: 440px) {
  .mode-label { display: none; }
}
.menu {
  position: absolute;
  left: 0;
  bottom: calc(100% + var(--pop-gap));
  z-index: var(--z-popover);
  width: 300px;
  padding: var(--space-xs-sm);
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  transform-origin: left bottom;
}
.row {
  position: relative;
  display: flex;
  flex-direction: column;
  width: 100%;
  padding: 7px 30px 7px 10px;
  border-radius: var(--radius-sm);
  text-align: left;
  transition: background-color var(--dur-fast) var(--ease);
}
.row:hover {
  background: var(--hover);
}
.label {
  font-size: var(--text-ui);
}
.on .label {
  font-weight: 500;
}
.detail {
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.tick {
  position: absolute;
  right: 10px;
  top: 50%;
  transform: translateY(-50%);
  color: var(--text);
}
.pop-enter-active,
.pop-leave-active {
  transition:
    opacity var(--dur-base) var(--ease),
    transform var(--dur-base) var(--ease);
}
.pop-leave-active { pointer-events: none; transition-duration: var(--dur-fast); }
.pop-enter-from,
.pop-leave-to {
  opacity: 0;
  transform: translateY(4px) scale(.985);
}
</style>
