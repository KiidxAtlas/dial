<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, useId, watch } from "vue";
import type { Approval, Decision, OpenSnapshot } from "../types";
import { engine, snapshot } from "../bridge";
import { sameSessionWorker } from "../draftInput";
import { denyKeyLabel, isDenyKey } from "../approvalKeys";
import { approvalActionFor, needsPlace, summaryLine } from '../approvalText';
import { decisionOwnsKeys } from '../decisionKeys';
import { workspaceGitApi } from '../workspaceGitApi';
import Icon from "./Icon.vue";

const props = defineProps<{ snap: OpenSnapshot; offline: boolean; hasContent: boolean }>();
const emit = defineEmits<{ focusPrompt: [] }>();
const coversId = useId();
const approval = computed(() => props.snap.approvals[0] ?? null);
// Respect engine-emitted available_actions when present; fall back on legacy snapshots lacking `operation`.
const actions = computed(() => approval.value?.operation?.available_actions ?? ['approve_once', 'deny']);

/** Use structured scopes first. Older engines append the same details as text. */
const scopes = computed(() => {
  const request = approval.value;
  if (!request) return null;
  if (request.preview) return request.preview;
  const tail = request.summary.trimEnd().split("\n");
  const take = (prefix: string) => tail.at(-1)?.startsWith(prefix) ? tail.pop()!.slice(prefix.length) : null;
  take('Reusable approval unavailable: ');
  const project = take('Project: ');
  return { project, session: take('Session: ') };
});
const ONE_TIME_TOOLS = new Set(["request_directory", "request_sensitive_directory", "batch"]);
const oneTime = computed(() => !approval.value || ONE_TIME_TOOLS.has(approval.value.tool) ||
  (!scopes.value?.session && !scopes.value?.project));
// The engine appends lifetime copy to each matcher. Never describe one grant with the other’s matcher.
const sessionMatch = computed(() => scopes.value?.session?.split(" Lifetime:")[0]);
const projectMatch = computed(() => scopes.value?.project?.split(" Lifetime:")[0]);
const sharedMatch = computed(() => sessionMatch.value === projectMatch.value ? sessionMatch.value : null);
const scopeToggle = ref<HTMLButtonElement | null>(null);
const scopeOptions = ref<HTMLElement | null>(null);
function closeScope(event: KeyboardEvent) {
  if (!scopeOpen.value || event.isComposing) return;
  event.stopPropagation();
  scopeTarget.value = null;
  scopeToggle.value?.focus();
}
function requestSummary(request: Approval | null) {
  if (!request?.preview) return request?.summary;
  const { session, project, unavailableReason, undo } = request.preview;
  const suffix = [undo && `Undo: ${undo}`, session && `Session: ${session}`, project && `Project: ${project}`,
    unavailableReason && `Reusable approval unavailable: ${unavailableReason}`].filter(Boolean).join("\n");
  return suffix && request.summary.endsWith(`\n${suffix}`) ? request.summary.slice(0, -suffix.length - 1) : request.summary;
}
const approvalSummary = computed(() => requestSummary(approval.value));
/** The folder a directory request names, from its "Canonical directory:" line. */
const requestedFolder = computed(() => {
  if (!approval.value?.tool.includes("directory")) return null;
  return /^Canonical directory: (.+)$/m.exec(approval.value.summary)?.[1]?.trim() ?? null;
});
// Request ids are local to a worker. Keep successful answers locked until the engine
// removes them, even if another member of an Allow all batch disappears first.
function requestKey(request: Approval) {
  return JSON.stringify([props.snap.workspace.root, props.snap.sessionId, props.snap.engineId, request.approvalId]);
}
const approvalKey = computed(() => approval.value && requestKey(approval.value));
const requestKeys = computed(() => props.snap.approvals.map(requestKey));
const batchKey = computed(() => JSON.stringify(requestKeys.value));
const answering = ref(new Map<string, symbol>());
const pendingAnswer = computed(() => !!approvalKey.value && answering.value.has(approvalKey.value));
const batchPending = computed(() => requestKeys.value.some(key => answering.value.has(key)));
watch(batchKey, () => {
  const visible = new Set(requestKeys.value);
  for (const key of answering.value.keys()) if (!visible.has(key)) answering.value.delete(key);
});
const card = ref<HTMLElement | null>(null);
function answer(event: Event, decision: Decision, all = false) {
  const snap = props.snap;
  const current = snapshot.value;
  // A decision cannot reach an engine that has ended or failed; the card stays visible so the
  // request is not lost, but nothing is sent until Dial reconnects.
  if (props.offline || !approval.value || !sameSessionWorker(current, snap) || (all ? batchPending.value : pendingAnswer.value)) return;
  // A detached control must never answer its replacement.
  if (event.currentTarget instanceof Element && !card.value?.contains(event.currentTarget)) return;
  if (current.approvals[0]?.approvalId !== approval.value.approvalId || (all &&
    JSON.stringify(current.approvals.map(requestKey)) !== batchKey.value)) return;
  const restoreFocus = card.value?.contains(document.activeElement) && (all || snap.approvals.length === 1);
  scopeTarget.value = null;
  const token = Symbol();
  for (const request of all ? [...snap.approvals] : [approval.value]) {
    const key = requestKey(request);
    if (answering.value.has(key)) continue;
    answering.value.set(key, token);
    void engine.approve(snap, request.approvalId, decision).then(ok => {
      if (!ok && answering.value.get(key) === token) answering.value.delete(key);
    });
  }
  if (restoreFocus) emit("focusPrompt");
}
const approvalAction = computed(() => approval.value && approvalActionFor(approval.value.tool));
/** Where a push, publish or deletion would land. The command may still name another place itself. */
const place = ref<{ key: string; branch: string | null } | null>(null);
watch(approvalKey, async key => {
  place.value = null;
  const request = approval.value;
  if (!key || !request || !needsPlace(request.tool, request.summary)) return;
  place.value = { key, branch: null };
  const branch = await workspaceGitApi.branches(props.snap.workspace.root).then(info => info?.current ?? null, () => null);
  if (place.value?.key === key) place.value = { key, branch };
}, { immediate: true });
const scopeTarget = ref<string | null>(null);
const scopeOpen = computed(() => !!scopeTarget.value && scopeTarget.value === approvalKey.value && !oneTime.value);
watch([approvalKey, oneTime], () => { scopeTarget.value = null; });
function toggleScope(event: Event) {
  if (props.offline || pendingAnswer.value || oneTime.value || !card.value?.contains(event.currentTarget as Node)) return;
  scopeTarget.value = scopeOpen.value ? null : approvalKey.value;
  // Expand above the trigger so a second click cannot grant a persistent permission.
  if (scopeOpen.value) void nextTick(() => scopeOptions.value?.focus());
}
function remember(event: Event, decision: "project" | "always") {
  if (!scopeOpen.value || !(decision === "project" ? scopes.value?.project : scopes.value?.session)) return;
  answer(event, decision);
}

const mac = computed(() => props.snap.platform === "macos");
const denyKey = computed(() => denyKeyLabel(mac.value));
function onApprovalKey(event: KeyboardEvent) {
  if (!approval.value || event.defaultPrevented) return;
  // Consume native button activation on held or composing keys.
  if ((event.repeat || event.isComposing) && (event.key === "Enter" || event.key === " ") &&
    event.target instanceof Node && card.value?.contains(event.target)) {
    event.preventDefault();
    event.stopPropagation();
    return;
  }
  if (!isDenyKey(event, mac.value) || !decisionOwnsKeys(card.value, !props.hasContent)) return;
  event.preventDefault();
  event.stopPropagation();
  if (!event.repeat) answer(event, "deny");
}
// Capture, so the sidebar's ⌫ (delete the picked sessions) never sees it.
onMounted(() => window.addEventListener("keydown", onApprovalKey, true));
onUnmounted(() => window.removeEventListener("keydown", onApprovalKey, true));
</script>

<template>
  <!-- Replace permission controls immediately: leaving cards must never answer a new request. -->
  <section v-if="approval" :key="approvalKey" ref="card" class="card approval" @keydown.esc="closeScope" aria-label="Permission request" :aria-busy="pendingAnswer">
    <div class="request-details">
      <div class="card-head" role="alert" aria-live="assertive">
        <span class="card-icon"><Icon name="shield" :size="14" /></span>
        <span v-if="requestedFolder">{{ approval.tool === 'request_sensitive_directory' ? 'Allow protected-file access in' : 'Give Dial access to' }} <strong class="mono">{{ requestedFolder }}</strong>?</span>
        <span v-else-if="approvalAction">Allow Dial to <strong>{{ approvalAction }}</strong>? <span class="tool-id mono">{{ approval.tool }}</span></span>
        <span v-else>Allow <strong>{{ approval.tool }}</strong>?</span>
      </div>
      <p v-if="place" class="place"><Icon name="folder" :size="13" /> In <strong>{{ snap.workspace.name }}</strong><template v-if="place.branch"> on branch <strong class="mono">{{ place.branch }}</strong></template></p>
      <pre v-if="approvalSummary" class="summary">{{ approvalSummary }}</pre>
      <p v-if="approval.preview?.undo" class="once-note undo-note">{{ approval.preview.undo }}</p>
      <p v-if="approval.preview?.unavailableReason" class="once-note">{{ approval.preview.unavailableReason }}</p>
      <p v-if="offline" class="once-note" role="status">Dial is not connected, so this request can’t be answered.</p>
      <!-- Only offer batch approval alongside the queue it applies to. -->
      <div v-if="!scopeOpen && snap.approvals.length > 1" class="waiting">
        <p :id="coversId" class="waiting-head">{{ snap.approvals.length - 1 }} more waiting<span class="covers"> · “Allow all” covers the request above and {{ snap.approvals.length === 2 ? 'this one' : 'these' }}</span></p>
        <ol :aria-label="`${snap.approvals.length - 1} more waiting`">
          <li v-for="other in snap.approvals.slice(1)" :key="requestKey(other)">
            <details>
              <summary><strong>{{ approvalActionFor(other.tool) ?? other.tool }}</strong> <span>{{ summaryLine(other.summary) }}</span></summary>
              <pre v-if="other.summary.includes('\n')" class="summary">{{ requestSummary(other) }}</pre>
              <p v-if="other.preview?.undo" class="once-note undo-note">{{ other.preview.undo }}</p>
            </details>
          </li>
        </ol>
      </div>
    </div>
    <div v-if="scopeOpen" ref="scopeOptions" tabindex="-1" class="actions scope-options" role="group" aria-label="Always allow">
      <p v-if="sharedMatch" class="once-note">Allow without asking: {{ sharedMatch }}</p>
      <button v-if="scopes?.session" class="btn btn-secondary" :disabled="offline" @click="remember($event, 'always')">
        For this chat <small>Not saved</small>
        <span v-if="!sharedMatch">{{ sessionMatch }}</span>
      </button>
      <button v-if="scopes?.project" class="btn btn-secondary" :disabled="offline" @click="remember($event, 'project')">
        For this project <small>Saved until revoked</small>
        <span v-if="!sharedMatch">{{ projectMatch }}</span>
      </button>
    </div>
    <div class="actions">
      <button v-if="actions.includes('approve_once')" class="btn btn-primary" :disabled="pendingAnswer || offline"
        title="Allow this request (Enter while the button has focus)"
        @click="answer($event, 'allow')">Allow once<kbd class="key" aria-hidden="true">↩</kbd></button>
      <button v-if="actions.includes('deny')" class="btn btn-danger deny" :disabled="pendingAnswer || offline"
        :title="`Deny this request (${denyKey})`" :aria-keyshortcuts="mac ? 'Meta+Backspace' : 'Control+Backspace'"
        @click="answer($event, 'deny')">Deny<kbd class="key" aria-hidden="true">{{ denyKey }}</kbd></button>
      <div class="alternatives">
        <button v-if="!scopeOpen && snap.approvals.length > 1" class="btn btn-secondary" :title="`Allow each of the ${snap.approvals.length} waiting requests once`" :aria-describedby="coversId" :key="batchKey" :disabled="batchPending || offline" @click="answer($event, 'allow', true)">
          Allow all {{ snap.approvals.length }} once
        </button>
        <button v-if="!oneTime" ref="scopeToggle" class="btn btn-secondary"
          title="Choose how long to remember permission for matching requests"
          :aria-expanded="scopeOpen" :disabled="pendingAnswer || offline" @click="toggleScope">
          {{ scopeOpen ? "Fewer options" : "Always allow…" }}
        </button>
        <span v-else-if="!approval.preview?.unavailableReason" class="once-note">Applies to this request only</span>
      </div>
    </div>
  </section>
</template>

<style scoped src="./composerCard.css"></style>
<style scoped>
.column:has(> .card.question) > .approval .summary { margin-top: var(--space-xs); padding-block: var(--space-xs); }
.column:has(> .card.question) > .approval .waiting { display: flex; gap: var(--space-sm); margin-top: var(--space-xs); }
.column:has(> .card.question) > .approval .waiting-head { flex: none; line-height: inherit; }
.column:has(> .card.question) > .approval .waiting ol { min-width: 0; }
.column:has(> .card.question) > .approval .covers { display: none; }
.card.approval {
  container: approval / inline-size;
  display: flex;
  flex-direction: column;
  /* At least 160px, so the decision stays readable; below about 520px of window height (200% zoom
     of a laptop window) a 250px floor left the conversation a sliver too short to scroll to. */
  max-height: min(56vh, max(160px, 100vh - 270px));
  overflow-wrap: anywhere;
  border-color: color-mix(in srgb, var(--warning) 45%, var(--border-strong));
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--warning) 10%, transparent), 0 8px 28px rgb(0 0 0 / 22%);
}
.request-details { overflow: auto; min-height: 64px; }
.card-icon {
  flex: none;
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: color-mix(in srgb, var(--warning) 16%, transparent);
  color: var(--warning);
}
.once-note { margin: var(--space-xs) 0 0; align-self: center; font-size: var(--text-sm); color: var(--text-muted); }
.actions .key {
  margin-left: var(--space-xs-sm);
  padding: 0 var(--space-xs);
  border: 0;
  background: color-mix(in srgb, currentColor 14%, transparent);
  color: inherit;
  font-size: var(--text-xs);
  opacity: 0.7;
}
.waiting { margin-top: var(--space-sm); font-size: var(--text-sm); color: var(--text-muted); }
.place { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-xs); margin: var(--space-xs) 0 0; font-size: var(--text-sm); color: var(--text-muted); }
.place strong { color: var(--text); font-weight: 600; }
.waiting-head { margin: 0; color: var(--text-faint); line-height: 24px; }
.waiting ol { margin: 0; padding: 0; list-style: none; max-height: 120px; overflow-y: auto; }
.waiting summary { cursor: pointer; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.waiting details[open] summary { white-space: normal; overflow-wrap: anywhere; }
.waiting summary:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
.waiting summary::first-letter { text-transform: uppercase; }
.waiting strong { font-weight: 600; color: var(--text); }
.waiting .summary { max-height: none; }
.card-head .mono { font-family: var(--font-mono); font-weight: 500; overflow-wrap: anywhere; }
.card-head .tool-id { margin-left: var(--space-xs); font-size: var(--text-xs); color: var(--text-faint); }
.alternatives { display: flex; flex-wrap: wrap; justify-content: flex-end; margin-left: auto; gap: var(--space-xs-sm); }
.scope-options {
  border-top: 1px solid var(--border);
  padding-top: var(--space-xs-sm);
  overflow: auto;
  min-height: 70px;
  max-height: max(100px, 23vh);
}
.scope-options .btn {
  flex-wrap: wrap;
  justify-content: flex-start;
  white-space: normal;
  text-align: left;
  height: auto;
  min-height: var(--control-height);
  padding-block: var(--space-xs);
  max-width: 100%;
}
.scope-options .once-note, .scope-options .btn span { flex-basis: 100%; margin: 0; }
.scope-options small, .scope-options .btn span { color: var(--text-muted); font-size: var(--text-sm); }
@container approval (max-width: 500px) {
  .actions .key { display: none; }
  .actions .btn { padding-inline: var(--space-sm); }
  .actions { margin-top: var(--space-xs-sm); }
}
</style>
