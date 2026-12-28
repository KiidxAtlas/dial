<script setup lang="ts">
// The App panel's host setup: the hypervisor built into this computer (Apple Virtualization on a Mac,
// Hyper-V on Windows, KVM on Linux), each part it needs, and an install button for what is missing.
// Presentation only. The parent (AppPane) calls the backend; the backend owns every command and asks for
// native confirmation before it changes anything.
import { computed } from "vue";
import { openExternal } from "../../bridge";
import { installPercent } from "../../modelDownloadProgress";
import type { AppHostSetup } from "../../appRunner";

const props = defineProps<{
  setup: AppHostSetup | null;
  loading: boolean;
  error: string | null;
  /** The step whose install is running, if any. Every button is locked while one runs. */
  busy: string | null;
  /** The newest progress line per step. */
  progress: Record<string, string>;
  /** Every progress line per step, for **Show log**. */
  log: Record<string, string[]>;
  /** A cancel was asked for the running step. */
  cancelling: boolean;
  /** Locked by the parent (a start or import in flight). */
  locked: boolean;
}>();

const emit = defineEmits<{ install: [step: string]; import: []; refresh: []; cancel: [] }>();

const HOSTS: Record<string, string> = { macos: "This Mac", windows: "This PC", linux: "This computer", other: "This computer" };
const GUESTS: Record<string, string> = { macos: "macOS", windows: "Windows", linux: "Linux", default: "Guest" };
/** One vocabulary for every readiness list: Ready, Needs setup (the user must act), Missing (Dial can install it). */
const MARKS: Record<string, string> = { ready: "✓", blocked: "!", missing: "○" };
const STATES: Record<string, string> = { ready: "Ready", blocked: "Needs you", missing: "To do" };

const nextStep = computed(() => props.setup?.steps.find(step => step.status !== "ready"));
const done = computed(() => props.setup?.steps.filter(step => step.status === "ready").length ?? 0);
const percent = computed(() => props.busy && !props.cancelling
  ? installPercent(props.progress[props.busy] ?? "") : undefined);
</script>

<template>
  <section class="host" aria-label="Virtualization on this computer">
    <div class="head">
      <div class="heading">
        <h3>{{ setup ? `Set up ${GUESTS[setup.guest] ?? setup.guest}` : 'Guest setup' }}</h3>
        <p v-if="setup" class="sub">{{ HOSTS[setup.platform] }} · {{ setup.backend }} · {{ done }} of {{ setup.steps.length }} ready</p>
      </div>
      <button type="button" class="check" :disabled="loading || !!busy" @click="emit('refresh')">{{ loading && setup ? 'Checking…' : 'Check again' }}</button>
    </div>
    <div v-if="setup" class="meter" aria-hidden="true"><span :style="{ transform: `scaleX(${done / Math.max(1, setup.steps.length)})` }" /></div>
    <div v-if="loading && !setup" class="sub" role="status">Checking this computer…</div>
    <div v-if="error" class="error" role="alert">{{ error }}</div>
    <p v-if="setup?.ready" class="detail" role="status">Setup checklist complete.</p>
    <ul v-if="setup" class="steps">
      <li v-for="step in setup.steps" :key="step.id" class="step" :class="[step.status, { next: nextStep?.id === step.id }]" :aria-current="nextStep?.id === step.id ? 'step' : undefined">
        <span class="mark" aria-hidden="true">{{ MARKS[step.status] ?? '•' }}</span>
        <div class="body">
          <div class="line">
            <span class="label">{{ step.label }}</span>
            <span class="state">{{ busy === step.id ? (cancelling ? 'Stopping' : 'Running') : (nextStep?.id === step.id ? 'Next · ' : '') + (STATES[step.status] ?? step.status) }}</span>
          </div>
          <p v-if="step.status !== 'ready'" class="detail">{{ step.detail }}</p>
          <button v-if="step.id === 'qemu' && step.status !== 'ready' && !step.action" type="button" class="btn btn-secondary"
            @click="openExternal('https://github.com/KiidxAtlas/dial/blob/main/apps/desktop/docs/app-runtime-packaging.md')">QEMU runtime requirements</button>
          <template v-if="busy === step.id">
            <div
              v-if="percent !== undefined"
              class="bar"
              role="progressbar"
              aria-valuemin="0"
              aria-valuemax="100"
              :aria-valuenow="percent"
              :aria-label="`${step.label} progress`"
            ><span :style="{ transform: `scaleX(${percent / 100})` }" /></div>
            <progress v-else :aria-label="`${step.label} progress`" />
            <p class="progress" role="status">{{ cancelling ? 'Stopping…' : progress[step.id] || `Preparing ${step.label}…` }}</p>
          </template>
          <button
            v-if="step.action"
            type="button"
            class="btn" :class="nextStep?.id === step.id ? 'btn-primary' : 'btn-secondary'"
            :disabled="!!busy || locked"
            :title="step.action.admin ? 'Your system will ask for administrator approval' : undefined"
            @click="step.action.kind === 'import' ? emit('import') : emit('install', step.id)"
          >
            {{ busy === step.id ? 'Working…' : step.action.label }}<span v-if="step.action.admin" class="admin"> (admin)</span>
          </button>
          <template v-if="busy === step.id && step.action?.kind === 'install'">
            <button v-if="step.action.cancellable" type="button" class="btn btn-secondary" :disabled="cancelling" @click="emit('cancel')">
              {{ cancelling ? 'Stopping…' : 'Stop' }}
            </button>
            <p v-else class="hint">
              This step runs with administrator approval, which Dial cannot stop once it has started. It ends when the
              system installer finishes or you decline its prompt.
            </p>
          </template>
          <details v-if="log[step.id]?.length" class="log">
            <summary>Show log ({{ log[step.id].length }} line{{ log[step.id].length === 1 ? '' : 's' }})</summary>
            <pre>{{ log[step.id].join('\n') }}</pre>
          </details>
        </div>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.host {
  display: flex;
  flex-direction: column;
  gap: var(--space-sm-md);
  padding: var(--space-md) var(--space-md-lg);
  border: 1px solid var(--border);
  border-radius: var(--radius-md, 10px);
  background: var(--surface);
}
.head {
  display: flex;
  align-items: flex-start;
  gap: var(--space-sm);
}
.heading {
  flex: 1;
  min-width: 0;
}
.head h3 {
  margin: 0;
  font-size: var(--text-base);
  font-weight: 600;
  line-height: 1.3;
}
.sub {
  margin: var(--space-xxs) 0 0;
  color: var(--text-faint);
  font-size: var(--text-xs);
}
/* A quiet text button: the step's own action is the one to press. */
.check {
  flex: none;
  height: 26px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  color: var(--text-muted);
  font-size: var(--text-sm);
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.check:hover:not(:disabled) {
  background: var(--hover);
  color: var(--text);
}
.check:disabled {
  opacity: var(--disabled);
}
.meter,
.bar {
  height: 3px;
  border-radius: 999px;
  background: var(--hover);
  overflow: hidden;
}
.meter span,
.bar span {
  display: block;
  height: 100%;
  background: var(--success);
  transform-origin: left;
  transition: transform var(--dur-slow) var(--ease);
}
.bar {
  align-self: stretch;
  height: 4px;
}
.bar span {
  background: var(--accent);
}
@media (prefers-reduced-motion: reduce) {
  .meter span,
  .bar span { transition: none; }
}
.steps {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: var(--space-xxs);
}
.step {
  display: flex;
  gap: var(--space-sm);
  padding: var(--space-xs-sm) var(--space-sm);
  margin: 0 -8px;
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
}
.step.next {
  padding-block: var(--space-sm-md);
  background: var(--hover);
  box-shadow: inset 2px 0 var(--accent);
}
.mark {
  flex: none;
  width: 16px;
  text-align: center;
  color: var(--text-faint);
}
.step.ready .mark {
  color: var(--success);
}
.step.blocked .mark {
  color: var(--warning);
}
/* Not done yet is not an error: an open circle, in the accent when it is the next step. */
.step.missing .mark {
  color: var(--text-faint);
}
.step.next .mark {
  color: var(--accent);
}
.body {
  display: flex;
  flex-direction: column;
  gap: var(--space-xs);
  min-width: 0;
  flex: 1;
  align-items: flex-start;
}
.line {
  align-self: stretch;
  display: flex;
  gap: var(--space-sm);
}
.label {
  font-weight: 600;
}
.state {
  margin-left: auto;
  color: var(--text-faint);
}
.detail,
.progress,
.hint {
  margin: 0;
  color: var(--text-faint);
  font-size: var(--text-sm);
}
.progress {
  color: var(--text);
  overflow-wrap: anywhere;
}
.error {
  color: var(--danger);
  font-size: var(--text-sm);
}
.log summary {
  cursor: pointer;
  font-size: var(--text-xs);
  font-size: var(--text-sm);
}
.log,
.log pre {
  align-self: stretch;
}
.log pre {
  margin: var(--space-xs) 0 0;
  max-height: 220px;
  overflow: auto;
  padding: var(--space-xs-sm) var(--space-sm);
  border-radius: var(--radius-sm);
  background: var(--surface);
  font-family: var(--font-mono, monospace);
  font-size: var(--text-xs);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.admin {
  color: var(--text-faint);
}
</style>
