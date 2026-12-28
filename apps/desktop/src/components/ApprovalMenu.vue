<script setup lang="ts">
// How much Dial may do without asking, like a terminal agent's permission modes.
import { computed, ref, watch } from "vue";
import type { ApprovalMode, OpenSnapshot } from "../types";
import { engine } from "../bridge";
import { APPROVAL_MODES as MODES, approvalMode } from "../approvalModes";
import Icon from "./Icon.vue";

const props = defineProps<{ snap: OpenSnapshot }>();
const emit = defineEmits<{ modes: [] }>();

const root = ref<HTMLElement | null>(null);
const trigger = ref<HTMLButtonElement | null>(null);
const open = ref(false);
const current = computed(() => approvalMode(props.snap.approval));
const usable = computed(() => props.snap.connection.state === "live" || props.snap.connection.state === "preview");
defineExpose({ show: () => {
  if (!usable.value || !current.value) return;
  open.value = true;
  trigger.value?.focus();
} });

function close() {
  open.value = false;
  trigger.value?.focus();
}

function escape(event: KeyboardEvent) {
  if (!open.value) return;
  event.stopPropagation();
  close();
}

function pick(mode: ApprovalMode) {
  void engine.setApproval(props.snap, mode);
  close();
}

watch(open, (shown, _, cleanup) => {
  if (!shown) return;
  const outside = (event: Event) => { if (!root.value?.contains(event.target as Node)) open.value = false; };
  document.addEventListener('pointerdown', outside);
  document.addEventListener('focusin', outside);
  cleanup(() => {
    document.removeEventListener('pointerdown', outside);
    document.removeEventListener('focusin', outside);
  });
});
watch([usable, () => props.snap.workspace.root, () => props.snap.engineId, () => props.snap.sessionId], () => { open.value = false; });
</script>

<template>
  <div ref="root" class="approval-menu" @keydown.esc="escape">
    <button
      ref="trigger"
      class="trigger"
      :class="current?.mode"
      :disabled="!usable || !current"
      :title="current ? `${current.label}: ${current.detail}` : 'Approval mode'"
      :aria-label="`Approval mode: ${current?.label ?? 'not set'}`"
      :aria-description="current?.detail"
      :aria-expanded="open"
      @click.stop="open = !open"
    >
      <Icon name="shield" :size="13" />
      <span class="mode-label">{{ current?.label ?? "Approvals" }}</span>
      <Icon name="chevronDown" :size="12" />
    </button>
    <Transition name="pop">
      <div v-if="open" class="menu" role="group" aria-label="Approval mode">
        <button v-for="m in MODES" :key="m.mode" class="row" :class="{ on: m.mode === snap.approval }" :aria-pressed="m.mode === snap.approval" @click="pick(m.mode)">
          <span class="label">{{ m.label }}</span>
          <span class="detail" :class="m.mode">{{ m.detail }}</span>
          <Icon v-if="m.mode === snap.approval" class="tick" name="check" :size="14" />
        </button>
        <p v-if="current?.mode === 'yolo'" class="note yolo">This chat is in YOLO. {{ current.detail }}. Choose a mode above to leave it.</p>
        <p class="note">
          Plan mode and read-only tools can still limit changes.
          <button v-if="snap.connection.state === 'live'" @click="close(); emit('modes')">Review chat modes</button>
        </p>
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.approval-menu { display: flex; }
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
  opacity: var(--disabled);
}
.trigger.ask, .trigger.readonly, .detail.ask, .detail.readonly { color: var(--success); }
.trigger.write, .detail.write { color: var(--accent); }
.trigger.auto, .detail.auto { color: var(--warning); }
.trigger.yolo, .note.yolo { color: var(--danger); }
@container composer-bar (max-width: 520px) {
  .trigger > svg:last-child { display: none; }
}
.menu {
  position: absolute;
  left: 0;
  bottom: calc(100% + var(--pop-gap));
  z-index: var(--z-popover);
  width: min(300px, 100%);
  max-height: 55vh;
  overflow-y: auto;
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
.note { margin: var(--space-sm); }
.note button { color: var(--text); text-decoration: underline; }
.detail, .note {
  font-size: var(--text-sm);
  color: var(--text-muted);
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
