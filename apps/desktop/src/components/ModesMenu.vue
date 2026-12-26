<script setup lang="ts">
// Session controls call the engine's mode operations directly.
import { computed, ref, watch } from "vue";
import type { OpenSnapshot } from "../types";
import { loadModes, modes, READ_ONLY_TOOLS_LABEL, setMode, setPlanMode } from "../engineTools";
import { APPROVAL_MODES } from "../approvalModes";

const props = defineProps<{ snap: OpenSnapshot }>();

const busy = ref("");
const live = computed(() => props.snap.connection.state === "live");
const approval = computed(() => APPROVAL_MODES.find(m => m.mode === props.snap.approval));
interface Row { id: string; label: string; detail: string; on: boolean; run: () => Promise<boolean> }

const rows = computed<{ title: string; items: Row[] }[]>(() => {
  const m = modes.value;
  if (!m) return [];
  const toggle = (mode: string, on: boolean) => () => setMode({ mode, enabled: !on });
  return [
    {
      title: "How Dial works",
      items: [
        { id: "plan", label: "Plan mode", detail: "Read-only: Dial plans and asks before changing anything", on: m.plan, run: () => setPlanMode(!m.plan) },
        { id: "vibe", label: READ_ONLY_TOOLS_LABEL, detail: "Explore and chat without using tools that change files", on: m.modes.vibe, run: toggle("vibe", m.modes.vibe) },
        { id: "skillful", label: "Offer skills", detail: "Show the skill catalog to the model this session", on: m.modes.skillful === true, run: () => setMode({ mode: "skillful", enabled: m.modes.skillful !== true }) },
      ],
    },
    {
      title: "Speed and cost",
      items: [
        { id: "fast", label: "Fast", detail: "Priority service tier where the provider offers one", on: m.settings.fast_mode, run: () => setMode({ mode: "fast", state: m.settings.fast_mode ? "off" : "on" }) },
        { id: "slow", label: "Slow and cheaper", detail: "Flex service tier for lower cost", on: m.settings.slow_mode, run: toggle("slow", m.settings.slow_mode) },
        { id: "extended_context", label: "Extended context", detail: "Ask for the model's larger context window", on: m.settings.extended_context, run: toggle("extended_context", m.settings.extended_context) },
        { id: "drafter", label: "Draft prompts first", detail: "Review an improved draft before it goes to the agent (this project)", on: m.settings.turn_optimizer, run: toggle("drafter", m.settings.turn_optimizer) },
      ],
    },
  ];
});

async function run(row: Row) {
  // A change made during a turn waits for it, so it must not hold up the next one.
  if (busy.value && !props.snap.turnRunning) return;
  busy.value = row.id;
  try {
    await row.run();
  } finally {
    busy.value = "";
  }
}

// Fresh modes for each session and after reconnecting.
watch(() => [props.snap.sessionId, live.value] as const, ([, now]) => now && void loadModes(), { immediate: true });
</script>

<template>
      <div class="modes-list" aria-label="Session modes">
        <p v-if="live && !modes" class="empty">Loading modes…</p>
        <p v-if="approval" class="note">Approvals: <strong>{{ approval.label }}</strong> · {{ approval.detail }}. Turning off read-only modes does not change this permission.</p>
        <template v-for="group in rows" :key="group.title">
          <div class="head">{{ group.title }}</div>
          <button
            v-for="r in group.items"
            :key="r.id"
            class="row"
            role="switch"
            :aria-checked="r.on"
            :disabled="!live || (!!busy && !snap.turnRunning)"
            @click="run(r)"
          >
            <span class="text">
              <span class="label">{{ r.label }}</span>
              <span class="detail">{{ r.detail }}</span>
            </span>
            <span class="switch" :class="{ on: r.on, busy: busy === r.id && !snap.turnRunning }"><i /></span>
          </button>
        </template>
        <p v-if="!live" class="note">Reconnect to change modes.</p>
        <p v-else-if="snap.turnRunning" class="note">Changes apply when this turn ends.</p>
      </div>
</template>

<style scoped>
.modes-list { min-height: 0; max-height: 52vh; overflow: auto; padding: var(--space-xs); }
.head {
  padding: var(--space-sm) var(--space-sm-md) var(--space-xs);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.row {
  display: flex;
  align-items: center;
  gap: var(--space-md);
  width: 100%;
  padding: 7px 10px;
  border-radius: var(--radius-sm);
  text-align: left;
  transition: background-color var(--dur-fast) var(--ease), opacity var(--dur-fast) var(--ease);
}
.row:hover:not(:disabled) {
  background: var(--hover);
}
.row:disabled {
  opacity: 0.6;
}
.text {
  display: flex;
  flex: 1;
  min-width: 0;
  flex-direction: column;
}
.label {
  font-size: var(--text-ui);
}
.detail {
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.switch {
  position: relative;
  flex: none;
  width: 28px;
  height: 16px;
  border-radius: 999px;
  background: var(--border-strong);
  transition: background var(--dur-base) var(--ease), opacity var(--dur-fast) var(--ease);
}
.switch i {
  position: absolute;
  top: 2px;
  left: 2px;
  width: 12px;
  height: 12px;
  border-radius: 50%;
  background: var(--text);
  transition: transform var(--dur-base) var(--ease-in-out), background-color var(--dur-base) var(--ease);
}
.switch.on {
  background: var(--accent);
}
.switch.on i {
  background: var(--on-accent);
  transform: translateX(12px);
}
.switch.busy {
  opacity: 0.5;
}
.empty,
.note {
  margin: 0;
  padding: var(--space-sm) var(--space-sm-md);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
</style>
