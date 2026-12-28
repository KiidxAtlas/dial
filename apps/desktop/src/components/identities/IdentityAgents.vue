<script setup lang="ts">
// An Identity's AGENTS.md: its card on the editor's overview and the full-size pane behind it.
import { computed, ref, watch } from "vue";
import { showToast } from "../../bridge";
import { ui } from "../../ui";
import { formatBytes, identities, identityApi, refreshIdentities } from "../../identities";
import Icon from "../Icon.vue";

const props = defineProps<{
  id: string;
  /** AGENTS.md as saved. */
  agentsMd: string;
  /** Which of the two to show; neither while another section is open full size. */
  view: "card" | "pane" | null;
}>();
const emit = defineEmits<{ open: [] }>();

const savingAgents = ref(false);
const agentsDraft = ref("");
const agentsDirty = computed(() => agentsDraft.value !== props.agentsMd);
const agentsBytes = computed(() => new TextEncoder().encode(agentsDraft.value).length);

// A save or reload replaces the draft only where it still matched what was saved.
watch(
  () => [props.id, props.agentsMd] as const,
  ([id, saved], prev) => {
    if (!prev || prev[0] !== id || agentsDraft.value === prev[1]) agentsDraft.value = saved;
  },
  { immediate: true },
);

/** AGENTS.md typed into its card is kept when the field loses focus, as the site sketch shows. */
function saveAgentsOnBlur() {
  if (agentsDirty.value) void saveAgentsMd();
}

async function saveAgentsMd() {
  if (savingAgents.value) return;
  savingAgents.value = true;
  const id = props.id;
  try {
    const updated = await identityApi.update(id, { agentsMd: agentsDraft.value });
    // The editor may have closed while saving; keep it closed.
    if (ui.identityEditorId === id) identities.current = updated;
    await refreshIdentities();
    showToast("Saved AGENTS.md");
  } catch (error) {
    showToast(String(error));
  } finally {
    savingAgents.value = false;
  }
}

async function importAgentsMd() {
  try {
    const picked = await identityApi.pickAgentsMd();
    if (!picked) return;
    identities.current = await identityApi.importAgentsMd(props.id, picked);
    agentsDraft.value = identities.current.agentsMd;
    await refreshIdentities();
    showToast("Imported AGENTS.md");
  } catch (error) {
    showToast(String(error));
  }
}

defineExpose({
  /** Whether the draft differs from what is saved. */
  isDirty: () => agentsDirty.value,
  save: saveAgentsMd,
});
</script>

<template>
  <section v-if="view === 'card'" class="card" :class="{ live: agentsDirty || savingAgents }" aria-label="AGENTS.md">
    <header class="card-head">
      <Icon name="sparkle" :size="13" />
      <span class="card-title">AGENTS.md</span>
      <span class="card-hint">how it works</span>
      <button type="button" class="card-open" title="Open AGENTS.md full size" aria-label="Open AGENTS.md full size" @click="emit('open')">
        <Icon name="expand" :size="12" />
      </button>
    </header>
    <textarea
      v-model="agentsDraft"
      class="agents-inline"
      spellcheck="true"
      placeholder="Role, principles, standards…"
      aria-label="AGENTS.md"
      @blur="saveAgentsOnBlur"
    />
    <footer class="card-foot">
      <span class="mono">{{ formatBytes(agentsBytes) }} / 64 KB<template v-if="savingAgents"> · saving…</template><template v-else-if="agentsDirty"> · unsaved</template></span>
      <button type="button" class="card-add" @click="importAgentsMd">
        <Icon name="download" :size="11" /> Import AGENTS.md
      </button>
    </footer>
  </section>

  <section v-else-if="view === 'pane'" class="pane agents-pane">
    <div class="pane-head">
      <div class="pane-copy">
        <strong>Alignment & instructions (AGENTS.md)</strong>
        <span>Defines how this agent thinks, aligns, communicates, and uses its tools whenever this Identity is active.</span>
      </div>
      <div class="pane-actions">
        <button type="button" class="btn btn-secondary" @click="importAgentsMd">
          <Icon name="file" :size="13" /> Import AGENTS.md…
        </button>
        <button type="button" class="btn btn-primary" :disabled="!agentsDirty || savingAgents" @click="saveAgentsMd">
          {{ savingAgents ? "Saving…" : agentsDirty ? "Save changes" : "Saved" }}
        </button>
      </div>
    </div>
    <textarea
      v-model="agentsDraft"
      class="code-area"
      spellcheck="true"
      placeholder="# Role & Alignment&#10;Write instructions, principles, coding standards, tone, and how this Identity should approach tasks…"
      @blur="saveAgentsOnBlur"
    />
    <div class="pane-foot">
      <span class="mono">{{ formatBytes(agentsBytes) }} / 64 KB</span>
      <span v-if="savingAgents" class="dirty-note">Saving…</span>
      <span v-else-if="agentsDirty" class="dirty-note">Unsaved · saves when you click away, or press ⌘S</span>
    </div>
  </section>
</template>

<style scoped src="./editorParts.css"></style>
<style scoped>
.agents-inline {
  flex: 1;
  min-height: 0;
  width: 100%;
  resize: none;
  padding: var(--space-sm-md) var(--space-md);
  border: 1px solid transparent;
  border-radius: var(--radius-xs);
  /* Ink-dark in both themes, like code. */
  background: #121a16;
  color: #f0e9d8;
  font-family: var(--font-mono);
  font-size: var(--text-sm);
  line-height: 1.6;
  outline: none;
}
.agents-inline::placeholder { color: #8f978f; font-style: italic; }
.agents-inline:focus { border-color: var(--id-accent); }

.code-area {
  flex: 1;
  min-height: 260px;
  width: 100%;
  resize: none;
  padding: var(--space-md) var(--space-md-lg);
  border-radius: var(--radius-md);
  border: 1px solid var(--border-strong);
  background: var(--surface, var(--bg-2));
  color: var(--text);
  font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
  font-size: var(--text-sm);
  line-height: 1.55;
  outline: none;
}
.code-area:focus { border-color: var(--id-accent); }

.pane-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.dirty-note { color: var(--id-accent); font-weight: 500; }
</style>
