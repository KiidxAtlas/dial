<script setup lang="ts">
// An Identity's actions: the Actions card of the editor's overview, split into manual and scheduled,
// with the dialog that adds, edits, schedules and removes one.
import { computed, ref, watch } from "vue";
import { identityActionTarget, runIdentityAction } from "../../identityActions";
import { confirmResourceRemoval, identityApi, loadIdentity, type IdentityAction, type IdentityActionDraft } from "../../identities";
import Icon from "../Icon.vue";

const props = defineProps<{
  id: string;
  /** The Identity's actions; one saved before actions existed has none. */
  actions?: IdentityAction[];
}>();

type Schedule = "none" | "once" | "repeat";
const actionDialog = ref<HTMLDialogElement | null>(null);
const actionDraft = ref<{
  id: string | null;
  name: string;
  instruction: string;
  trigger: "manual" | "automatic";
  onLoad: boolean;
  schedule: Schedule;
  date: string;
  everyMinutes: number | null;
} | null>(null);
const actionBusy = ref(false);
const actionError = ref("");
const draggedActionId = ref<string | null>(null);
const actionGroups = computed(() => {
  const actions = props.actions ?? [];
  const scheduled = (a: IdentityAction) => a.onLoad || a.everyMinutes != null || a.scheduledAt != null;
  return [
    { name: "Manual actions", scheduled: false, actions: actions.filter(a => !scheduled(a)) },
    { name: "Scheduled actions", scheduled: true, actions: actions.filter(scheduled) },
  ];
});
const canRunAction = computed(() => !!identityActionTarget(props.id));
const actionFields = computed((): IdentityActionDraft | null => {
  const draft = actionDraft.value;
  if (!draft?.name.trim() || !draft.instruction.trim()) return null;
  const automatic = draft.trigger === "automatic";
  const onLoad = automatic && draft.onLoad;
  const everyMinutes = automatic && draft.schedule === "repeat" ? draft.everyMinutes : null;
  const scheduledAt = automatic && draft.schedule === "once" ? new Date(draft.date).getTime() : null;
  if (automatic && !onLoad && draft.schedule === "none") return null;
  if (automatic && draft.schedule === "repeat" && (everyMinutes == null || !Number.isInteger(everyMinutes) || everyMinutes < 1 || everyMinutes > 10080)) return null;
  if (scheduledAt != null && !Number.isFinite(scheduledAt)) return null;
  return { name: draft.name, prompt: draft.instruction, onLoad, everyMinutes, scheduledAt };
});

function localDateTime(timestamp: number) {
  const date = new Date(timestamp);
  return new Date(timestamp - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}

function editAction(action?: IdentityAction, scheduled = false, opener?: EventTarget | null) {
  if (actionBusy.value || actionDraft.value) return;
  // Safari doesn't focus buttons on click. Give the dialog a focus target to restore.
  if (opener instanceof HTMLElement) opener.focus();
  actionError.value = "";
  actionDraft.value = {
    id: action?.id ?? null,
    name: action?.name ?? "",
    instruction: action?.prompt ?? "",
    trigger: scheduled ? "automatic" : "manual",
    onLoad: action?.onLoad ?? false,
    schedule: action?.scheduledAt != null ? "once" : action?.everyMinutes != null ? "repeat" : "none",
    date: action?.scheduledAt != null ? localDateTime(action.scheduledAt) : "",
    everyMinutes: action?.everyMinutes ?? null,
  };
}

watch(actionDraft, (draft) => {
  if (draft) actionDialog.value?.showModal();
  else actionDialog.value?.close();
}, { flush: "post" });

function cancelAction() {
  if (!actionBusy.value) actionDraft.value = null;
}

function dragAction(event: DragEvent, action: IdentityAction) {
  if (actionBusy.value || !event.dataTransfer) { event.preventDefault(); return; }
  event.dataTransfer.setData("application/x-dial-identity-action", action.id);
  event.dataTransfer.effectAllowed = "move";
  draggedActionId.value = action.id;
}

function allowActionDrop(event: DragEvent, scheduled: boolean) {
  if (!scheduled || !draggedActionId.value || !event.dataTransfer) return;
  event.preventDefault();
  event.dataTransfer.dropEffect = "move";
}

function dropAction(event: DragEvent, scheduled: boolean) {
  if (!scheduled || !draggedActionId.value) return;
  event.preventDefault();
  const actionId = event.dataTransfer?.getData("application/x-dial-identity-action");
  const action = actionGroups.value[0].actions.find(action => action.id === actionId && action.id === draggedActionId.value);
  draggedActionId.value = null;
  if (action) editAction(action, true);
}

async function saveAction() {
  const draft = actionDraft.value;
  const fields = actionFields.value;
  if (!draft || !fields || actionBusy.value) return;
  if (fields.scheduledAt != null && fields.scheduledAt <= Date.now()) {
    actionError.value = "Choose a date and time in the future.";
    return;
  }
  const id = props.id;
  actionBusy.value = true;
  actionError.value = "";
  try {
    await identityApi.saveAction(id, draft.id, fields);
    await loadIdentity(id);
    if (actionDraft.value === draft) actionDraft.value = null;
  } catch (error) {
    actionError.value = String(error);
  } finally { actionBusy.value = false; }
}

async function removeAction(actionId: string) {
  if (actionBusy.value) return;
  const id = props.id;
  actionBusy.value = true;
  actionError.value = "";
  try {
    const action = props.actions?.find(item => item.id === actionId);
    if (!action || !await confirmResourceRemoval("action", action.name) || props.id !== id) return;
    await identityApi.removeAction(id, actionId);
    await loadIdentity(id);
    if (actionDraft.value?.id === actionId) actionDraft.value = null;
  } catch (error) {
    actionError.value = String(error);
  } finally { actionBusy.value = false; }
}

async function runAction(action: IdentityAction) {
  actionBusy.value = true;
  try { await runIdentityAction(props.id, action); }
  finally { actionBusy.value = false; }
}

function actionTriggers(action: IdentityAction) {
  return [
    action.onLoad && "On start",
    action.everyMinutes && `Every ${action.everyMinutes} min`,
    action.scheduledAt != null && `Once · ${new Date(action.scheduledAt).toLocaleString([], { dateStyle: "medium", timeStyle: "short" })}`,
  ].filter(Boolean).join(" · ") || "Manual";
}

watch(() => props.id, () => {
  actionDraft.value = null;
  draggedActionId.value = null;
});

defineExpose({
  /** Whether the action dialog is up; it then owns Esc and the other keys. */
  isOpen: () => actionDialog.value?.open ?? false,
});
</script>

<template>
  <section class="card" aria-label="Actions">
    <header class="card-head">
      <Icon name="sparkle" :size="13" />
      <span class="card-title">Actions</span>
    </header>
    <div class="action-groups">
      <section
        v-for="group in actionGroups" :key="group.name" class="action-group" :aria-label="group.name"
        :class="{ 'action-drop-ready': group.scheduled && draggedActionId }"
        @dragover="allowActionDrop($event, group.scheduled)" @drop="dropAction($event, group.scheduled)"
      >
        <header class="action-group-head">
          <strong>{{ group.name }}</strong>
          <button type="button" class="card-open" :aria-label="group.scheduled ? 'Add scheduled action' : 'Add action'"
            :title="group.scheduled ? 'Add scheduled action' : 'Add action'" :disabled="actionBusy" @click="editAction(undefined, group.scheduled, $event.currentTarget)">
            <Icon name="plus" :size="14" />
          </button>
        </header>
        <p v-if="!group.actions.length" class="action-empty">
          {{ group.scheduled ? "Drag a manual action here or add a scheduled action." : "No manual actions yet." }}
        </p>
        <ul v-else class="action-list">
          <li v-for="action in group.actions" :key="action.id" class="card-item">
            <div class="card-item-top">
              <button type="button" class="card-item-col" :disabled="actionBusy" :draggable="!group.scheduled && !actionBusy"
                @dragstart="!group.scheduled && dragAction($event, action)" @dragend="draggedActionId = null"
                @click="editAction(action, group.scheduled, $event.currentTarget)">
                <strong class="truncate">{{ action.name }}</strong>
                <span v-if="group.scheduled" class="mono">{{ actionTriggers(action) }}</span>
              </button>
              <button v-if="!group.scheduled" type="button" class="btn btn-secondary btn-xs" :disabled="actionBusy"
                @click="editAction(action, true, $event.currentTarget)">Schedule</button>
              <button type="button" class="btn btn-secondary btn-xs" :disabled="!canRunAction || actionBusy"
                :title="canRunAction ? 'Run this action' : 'Activate this Identity in a ready chat to run it'" @click="runAction(action)">Run now</button>
            </div>
          </li>
        </ul>
      </section>
    </div>
    <dialog ref="actionDialog" class="action-dialog" aria-label="Action editor" aria-describedby="identity-action-help"
      @cancel.prevent="cancelAction" @keydown.stop>
      <form v-if="actionDraft" class="action-form" @submit.prevent="saveAction">
        <header>
          <h2>{{ actionDraft.id ? "Edit action" : "Add action" }}</h2>
          <p id="identity-action-help">Automatic actions run in the active Desktop chat with its normal tool approvals.</p>
        </header>
        <label class="action-label">Name
          <input v-model="actionDraft.name" class="field-input" maxlength="80" required autofocus />
        </label>
        <fieldset class="action-trigger">
          <legend>Trigger</legend>
          <select v-model="actionDraft.trigger" aria-label="Trigger type" class="field-input">
            <option value="manual">Manual</option>
            <option value="automatic">Automatic</option>
          </select>
          <template v-if="actionDraft.trigger === 'automatic'">
            <label class="action-check">
              <input v-model="actionDraft.onLoad" type="checkbox" /> Run on start
            </label>
            <p class="action-hint">Runs when this Identity becomes active in a chat.</p>
            <div class="action-label">
              <label for="identity-action-schedule">Schedule</label>
              <select id="identity-action-schedule" v-model="actionDraft.schedule" class="field-input">
                <option value="none">No schedule</option>
                <option value="once">Once at a date and time</option>
                <option value="repeat">Repeat at an interval</option>
              </select>
            </div>
            <label v-if="actionDraft.schedule === 'once'" class="action-label">Run once at
              <input v-model="actionDraft.date" type="datetime-local" class="field-input" required />
            </label>
            <label v-else-if="actionDraft.schedule === 'repeat'" class="action-label">Repeat every (minutes)
              <input v-model.number="actionDraft.everyMinutes" class="field-input" type="number" min="1" max="10080" required />
            </label>
            <p v-if="!actionDraft.onLoad && actionDraft.schedule === 'none'" class="action-hint">Choose at least one automatic trigger.</p>
          </template>
        </fieldset>
        <label class="action-label">Instruction
          <textarea v-model="actionDraft.instruction" class="mini-area" rows="4" placeholder="What should the agent do?" required />
        </label>
        <p v-if="actionError" class="action-error" role="alert">{{ actionError }}</p>
        <footer class="expand-actions">
          <button v-if="actionDraft.id" type="button" class="btn btn-secondary action-remove" :disabled="actionBusy" @click="removeAction(actionDraft.id)">Remove action</button>
          <button type="button" class="btn btn-secondary" :disabled="actionBusy" @click="cancelAction">Cancel</button>
          <button type="submit" class="btn btn-primary" :disabled="actionBusy || !actionFields">{{ actionBusy ? "Saving…" : "Save action" }}</button>
        </footer>
      </form>
    </dialog>
  </section>
</template>

<style scoped src="./editorParts.css"></style>
<style scoped>
.action-groups { min-height: 0; flex: 1; overflow: auto; display: flex; flex-direction: column; gap: var(--space-sm); }
.action-group { flex: none; padding: 5px 6px; border: 1px solid var(--border); border-radius: var(--radius-xs); }
.action-group.action-drop-ready { border-color: var(--id-accent); background: color-mix(in srgb, var(--id-accent) 8%, var(--surface)); }
.action-group-head { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); font-size: var(--text-xs); }
.action-empty { margin: 3px 0; color: var(--text-muted); font-size: var(--text-xs); }
.action-list { display: grid; gap: 5px; list-style: none; margin: 3px 0 0; padding: 0; }
.action-list .card-item { padding: var(--space-xs) var(--space-xs-sm); }
.action-list [draggable="true"] { cursor: grab; }
.action-list [draggable="true"]:active { cursor: grabbing; }
.action-dialog {
  margin: auto;
  width: min(500px, calc(100vw - 32px));
  max-height: calc(100dvh - 32px);
  padding: var(--space-lg-xl);
  background: var(--surface);
  color: var(--text);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-pop);
}
.action-dialog::backdrop { background: var(--scrim); }
.action-form { display: grid; gap: var(--space-md-lg); font-size: var(--text-base); }
.action-form h2 { margin: 0; font-size: var(--text-lg); }
.action-form header p { margin: var(--space-xs) 0 0; color: var(--text-muted); }
.action-label { display: grid; gap: 5px; }
.action-trigger { min-width: 0; margin: 0; padding: var(--space-sm) var(--space-sm-md) var(--space-sm-md); border: 1px solid var(--border); border-radius: var(--radius-sm); display: grid; gap: var(--space-sm); }
.action-trigger legend { padding: 0 var(--space-xs); }
.action-check { display: flex; align-items: center; gap: var(--space-xs-sm); }
.action-hint, .action-error { margin: 0; font-size: var(--text-xs); }
.action-hint { color: var(--text-muted); }
.action-error { color: var(--danger); }
.action-remove { margin-right: auto; }
</style>
