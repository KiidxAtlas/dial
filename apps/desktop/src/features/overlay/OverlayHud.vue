<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { Channel, invoke } from "@tauri-apps/api/core";

type OverlayMode =
  | "hidden"
  | "watching"
  | "acting"
  | "paused_for_risk"
  | "tutor_pointing"
  | "yielded_to_user";

interface OverlayRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface OverlayState {
  mode: OverlayMode;
  statusText?: string;
  targetBounds?: OverlayRect;
  targetLabel?: string;
  cursor?: [number, number];
  clicking: boolean;
  canInterrupt: boolean;
  pendingRiskStepId?: number;
}

const state = ref<OverlayState>({
  mode: "hidden",
  clicking: false,
  canInterrupt: false,
});

const visible = computed(() => state.value.mode !== "hidden");

const accentClass = computed(() => {
  switch (state.value.mode) {
    case "paused_for_risk":
      return "is-risk";
    case "tutor_pointing":
      return "is-tutor";
    case "yielded_to_user":
      return "is-yielded";
    case "acting":
      return "is-acting";
    default:
      return "is-watching";
  }
});

const modeLabel = computed(() => {
  switch (state.value.mode) {
    case "acting":
      return "Acting";
    case "paused_for_risk":
      return "Confirm";
    case "tutor_pointing":
      return "Tutor";
    case "yielded_to_user":
      return "Yielded";
    default:
      return "Watching";
  }
});

onMounted(async () => {
  try {
    const channel = new Channel<OverlayState>();
    channel.onmessage = (next) => {
      state.value = next;
    };
    await invoke("desktop_overlay_subscribe", { updates: channel });
  } catch {
    // Non-Tauri preview environments leave the overlay hidden.
  }
});
</script>

<template>
  <div v-if="visible" class="hud-root" :class="accentClass" aria-hidden="true">
    <div v-if="state.statusText" class="status-pill">
      <span class="dot" />
      <span class="badge">{{ modeLabel }}</span>
      <span class="text">{{ state.statusText }}</span>
      <span v-if="state.canInterrupt" class="hint">Esc or move mouse to take over</span>
    </div>

    <div
      v-if="state.targetBounds"
      class="target-box"
      :style="{
        left: `${state.targetBounds.x}px`,
        top: `${state.targetBounds.y}px`,
        width: `${state.targetBounds.width}px`,
        height: `${state.targetBounds.height}px`,
      }"
    >
      <div v-if="state.targetLabel" class="target-label">
        {{ state.targetLabel }}
      </div>
    </div>

    <div
      v-if="state.cursor"
      class="agent-cursor"
      :class="{ clicking: state.clicking, tutor: state.mode === 'tutor_pointing' }"
      :style="{
        transform: `translate3d(${state.cursor[0]}px, ${state.cursor[1]}px, 0)`,
      }"
    >
      <span class="cursor-ring" />
      <span class="cursor-dot" />
    </div>
  </div>
</template>

<style scoped>
.hud-root {
  position: fixed;
  inset: 0;
  pointer-events: none;
  user-select: none;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  --accent: #38bdf8;
  --accent-bg: rgba(56, 189, 248, 0.14);
}
.hud-root.is-risk {
  --accent: #f59e0b;
  --accent-bg: rgba(245, 158, 11, 0.18);
}
.hud-root.is-tutor {
  --accent: #34d399;
  --accent-bg: rgba(52, 211, 153, 0.16);
}
.hud-root.is-yielded {
  --accent: #94a3b8;
  --accent-bg: rgba(148, 163, 184, 0.14);
}

.status-pill {
  position: fixed;
  top: 14px;
  left: 50%;
  transform: translateX(-50%);
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 7px 14px;
  border-radius: 999px;
  background: rgba(15, 23, 42, 0.86);
  border: 1px solid var(--accent);
  color: #f8fafc;
  font-size: 12px;
  line-height: 1.2;
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
}
.dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--accent);
}
.badge {
  font-weight: 600;
  color: var(--accent);
  text-transform: uppercase;
  font-size: 10px;
  letter-spacing: 0.06em;
}
.hint {
  color: #94a3b8;
  font-size: 11px;
  padding-left: 6px;
  border-left: 1px solid rgba(148, 163, 184, 0.3);
}

.target-box {
  position: fixed;
  border: 2px solid var(--accent);
  background: var(--accent-bg);
  border-radius: 6px;
  box-sizing: border-box;
  transition: left 60ms linear, top 60ms linear, width 60ms linear, height 60ms linear;
}
.target-label {
  position: absolute;
  top: -24px;
  left: 0;
  padding: 2px 8px;
  border-radius: 4px;
  background: var(--accent);
  color: #0f172a;
  font-weight: 600;
  font-size: 11px;
  white-space: nowrap;
}

.agent-cursor {
  position: fixed;
  top: 0;
  left: 0;
  width: 0;
  height: 0;
  transition: transform 60ms linear;
}
.cursor-dot {
  position: absolute;
  left: -6px;
  top: -6px;
  width: 12px;
  height: 12px;
  border-radius: 50%;
  background: var(--accent);
  border: 2px solid #0f172a;
}
.cursor-ring {
  position: absolute;
  left: -16px;
  top: -16px;
  width: 32px;
  height: 32px;
  border-radius: 50%;
  border: 2px solid var(--accent);
  opacity: 0.65;
  transform: scale(0.85);
  transition: transform 120ms ease-out, opacity 120ms ease-out;
}
.agent-cursor.clicking .cursor-ring,
.agent-cursor.tutor .cursor-ring {
  transform: scale(1.25);
  opacity: 0.95;
}
</style>
