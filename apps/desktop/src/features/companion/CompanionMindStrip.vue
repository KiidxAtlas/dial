<script setup lang="ts">
// Collapsible collaborator strip shown only inside the project's Companion chat.
import { computed, ref } from "vue";
import { collabApi, engine, showToast } from "../../bridge";
import { goToSession } from "../../sessionActions";
import type { CollabDelegation, CollabMind, Session } from "../../types";
import Icon from "../../components/Icon.vue";
import CompanionResearchResults from "./CompanionResearchResults.vue";

const props = defineProps<{
  workspaceRoot: string;
  mind: CollabMind;
  sessions: Session[];
}>();

const expanded = ref(false);
const busy = ref(false);

const hasContent = computed(() => {
  const m = props.mind;
  return (
    m.tasks.length > 0 ||
    !!m.findings?.length ||
    m.delegations.length > 0 ||
    m.notes.length > 0 ||
    m.proposals.length > 0 ||
    m.leads.length > 0
  );
});

const blockedDelegations = computed(() =>
  props.mind.delegations.filter((d) => d.state === "needs_approval" || d.state === "needs_answer"),
);
const activeDelegations = computed(() =>
  props.mind.delegations.filter((d) => d.state === "running" || d.state === "queued"),
);
const runningResearch = computed(() => props.mind.tasks.find((t) => t.state === "running") ?? null);

const summary = computed(() => {
  const m = props.mind;
  const parts: string[] = [];
  if (blockedDelegations.value.length) {
    const first = blockedDelegations.value[0];
    parts.push(`${first.state === "needs_approval" ? "needs approval" : "needs answer"}: ${first.goal}`);
  } else if (activeDelegations.value.length) {
    const first = activeDelegations.value[0];
    parts.push(
      activeDelegations.value.length === 1
        ? `working on: ${first.goal}`
        : `${activeDelegations.value.length} sessions running`,
    );
  }
  if (runningResearch.value) {
    parts.push(`researching: ${runningResearch.value.goal}`);
  } else if (m.held && m.tasks.length) {
    parts.push("research paused");
  }
  if (m.findings?.length) {
    parts.push(`${m.findings.length} research ${m.findings.length === 1 ? "result" : "results"}`);
  }
  if (m.proposals.length) {
    parts.push(`${m.proposals.length} waiting on ok`);
  }
  if (m.notes.length) {
    parts.push(`${m.notes.length} ${m.notes.length === 1 ? "note" : "notes"}`);
  }
  if (!parts.length && m.delegations.length) {
    parts.push(`${m.delegations.length} delegated ${m.delegations.length === 1 ? "session" : "sessions"}`);
  }
  if (!parts.length && m.leads.length) {
    parts.push(`${m.leads.length} ${m.leads.length === 1 ? "thread" : "threads"}`);
  }
  return parts.join(" · ") || "Ready to research project & memory";
});

function stateLabel(state: string): string {
  switch (state) {
    case "needs_approval": return "needs ok";
    case "needs_answer": return "needs answer";
    case "running": return "running";
    case "queued": return "queued";
    case "done": return "done";
    case "failed": return "failed";
    default: return state;
  }
}

function stateTone(state: string): string {
  switch (state) {
    case "needs_approval":
    case "needs_answer":
      return "warn";
    case "running":
      return "active";
    case "failed":
      return "error";
    case "done":
      return "done";
    default:
      return "muted";
  }
}

async function toggleAutonomy() {
  if (busy.value) return;
  busy.value = true;
  try {
    await collabApi.setAutonomy(props.workspaceRoot, props.mind.held);
  } catch (error) {
    showToast(String(error));
  } finally {
    busy.value = false;
  }
}

async function dismissNote(id: number) {
  try {
    await collabApi.removeNote(props.workspaceRoot, id);
  } catch (error) {
    showToast(String(error));
  }
}

function jumpToDelegation(d: CollabDelegation) {
  if (!d.sessionId) return;
  const session = props.sessions.find((s) => s.id === d.sessionId);
  if (session) void goToSession(session);
  else void engine.resume(d.sessionId, props.workspaceRoot);
}
</script>

<template>
  <section v-if="hasContent" class="collab-strip" aria-label="Companion shared state">
    <div class="strip-bar">
      <button
        type="button"
        class="strip-toggle"
        :aria-expanded="expanded"
        @click="expanded = !expanded"
      >
        <Icon name="sparkle" :size="13" class="strip-icon" />
        <span class="strip-summary truncate" :title="summary">{{ summary }}</span>
        <Icon :name="expanded ? 'chevronUp' : 'chevronDown'" :size="13" class="strip-chevron" />
      </button>
      <button
        v-if="mind.tasks.length"
        type="button"
        class="strip-action"
        :disabled="busy"
        @click="toggleAutonomy"
      >
        {{ mind.held ? "Resume" : "Pause" }}
      </button>
    </div>

    <div v-if="expanded" class="strip-body">
      <div v-if="mind.delegations.length || mind.tasks.length" class="strip-section">
        <div class="section-label">Active work</div>
        <ul class="item-list">
          <li v-for="d in mind.delegations" :key="`d-${d.id}`" class="item-row">
            <span class="badge" :class="stateTone(d.state)">{{ stateLabel(d.state) }}</span>
            <button
              v-if="d.sessionId"
              type="button"
              class="item-link truncate"
              :title="d.summary || d.goal"
              @click="jumpToDelegation(d)"
            >
              <span class="item-title">{{ d.goal }}</span>
              <span v-if="d.summary" class="item-detail"> — {{ d.summary }}</span>
              <Icon name="chevronRight" :size="12" class="jump-icon" />
            </button>
            <div v-else class="item-text truncate" :title="d.summary || d.goal">
              <span class="item-title">{{ d.goal }}</span>
              <span v-if="d.summary" class="item-detail"> — {{ d.summary }}</span>
            </div>
          </li>
          <li v-for="t in mind.tasks" :key="`t-${t.id}`" class="item-row">
            <span class="badge" :class="stateTone(t.state)">{{ t.state === "running" ? "research" : t.state }}</span>
            <div class="item-text truncate" :title="t.goal">
              <span class="item-title">{{ t.goal }}</span>
            </div>
          </li>
        </ul>
      </div>

      <CompanionResearchResults v-if="mind.findings?.length" :key="workspaceRoot" :findings="mind.findings" />

      <div v-if="mind.notes.length" class="strip-section">
        <div class="section-label">Shared notes</div>
        <ul class="item-list">
          <li v-for="n in mind.notes" :key="`n-${n.id}`" class="item-row">
            <span v-if="n.kind" class="badge muted">{{ n.kind }}</span>
            <span class="item-text">{{ n.text }}</span>
            <button
              type="button"
              class="dismiss-btn"
              title="Remove note"
              aria-label="Remove note"
              @click="dismissNote(n.id)"
            >
              <Icon name="cross" :size="11" />
            </button>
          </li>
        </ul>
      </div>

      <div v-if="mind.proposals.length" class="strip-section">
        <div class="section-label">Waiting on your ok</div>
        <ul class="item-list">
          <li v-for="p in mind.proposals" :key="`p-${p.id}`" class="item-row">
            <span class="badge warn">{{ p.kind || "ok?" }}</span>
            <div class="item-text">
              <span class="item-title">{{ p.title }}</span>
              <span v-if="p.detail" class="item-detail"> — {{ p.detail }}</span>
            </div>
          </li>
        </ul>
      </div>

      <div v-if="mind.leads.length" class="strip-section">
        <div class="section-label">Open threads</div>
        <ul class="item-list">
          <li v-for="l in mind.leads" :key="`l-${l.id}`" class="item-row">
            <div class="item-text">
              <span class="item-title">{{ l.title }}</span>
              <span v-if="l.why" class="item-detail"> — {{ l.why }}</span>
            </div>
          </li>
        </ul>
      </div>
    </div>
  </section>
</template>

<style scoped>
.collab-strip {
  flex: none;
  border-bottom: 1px solid var(--border);
  background: color-mix(in srgb, var(--surface, var(--bg)) 60%, var(--bg));
  font-size: var(--text-sm);
  color: var(--text-muted);
}

.strip-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 16px;
}

.strip-toggle {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 8px;
  text-align: left;
  color: var(--text-muted);
  padding: 2px 0;
}

.strip-toggle:hover {
  color: var(--text);
}

.strip-icon {
  flex: none;
  color: var(--accent);
}

.strip-summary {
  flex: 1;
  min-width: 0;
}

.strip-chevron {
  flex: none;
  color: var(--text-faint);
}

.strip-action {
  flex: none;
  font-size: var(--text-xs);
  color: var(--text-muted);
  padding: 2px 8px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
}

.strip-action:hover:not(:disabled) {
  color: var(--text);
  background: var(--hover);
}

.strip-action:disabled {
  opacity: 0.5;
}

.strip-body {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 6px 16px 12px;
  border-top: 1px solid color-mix(in srgb, var(--border) 60%, transparent);
  max-height: 240px;
  overflow-y: auto;
}

.strip-section {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.section-label {
  font-size: var(--text-xs);
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.04em;
  color: var(--text-faint);
}

.item-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.item-row {
  display: flex;
  align-items: baseline;
  gap: 8px;
  min-width: 0;
}

.badge {
  flex: none;
  font-size: 11px;
  line-height: 1.4;
  padding: 0 6px;
  border-radius: 999px;
  border: 1px solid var(--border);
  color: var(--text-muted);
}

.badge.active {
  color: var(--accent);
  border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
  background: color-mix(in srgb, var(--accent) 10%, transparent);
}

.badge.warn {
  color: var(--warning, #d97706);
  border-color: color-mix(in srgb, var(--warning, #d97706) 45%, var(--border));
  background: color-mix(in srgb, var(--warning, #d97706) 10%, transparent);
}

.badge.error {
  color: var(--danger, #dc2626);
  border-color: color-mix(in srgb, var(--danger, #dc2626) 45%, var(--border));
}

.badge.done {
  color: var(--success, #16a34a);
  border-color: color-mix(in srgb, var(--success, #16a34a) 45%, var(--border));
}

.item-text {
  flex: 1;
  min-width: 0;
  color: var(--text);
}

.item-link {
  flex: 1;
  min-width: 0;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  text-align: left;
  color: var(--text);
}

.item-link:hover .item-title {
  text-decoration: underline;
}

.item-title {
  font-weight: 500;
}

.item-detail {
  color: var(--text-muted);
}

.jump-icon {
  flex: none;
  color: var(--text-faint);
}

.dismiss-btn {
  flex: none;
  display: grid;
  place-items: center;
  width: 20px;
  height: 20px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
}

.dismiss-btn:hover {
  background: var(--hover);
  color: var(--text);
}
</style>
