<script setup lang="ts">
import { nextTick, ref } from "vue";
import { ask } from "../confirmation";
import { showToast, snapshot } from "../bridge";
import { testCheck, type ProjectCheck } from "../commandRunner";
import { applySaved, tryEngine } from "../engineTools";
import SGroup from "./settings/SGroup.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { reloadFailed, useProjectPage, type ProjectPageProps } from "./projectPage";

const props = defineProps<ProjectPageProps>();
const { data, load, page } = useProjectPage(props, "list_checks");

const checkName = ref("");
const checkCommand = ref("");
const checkExt = ref("");
/** The saved check the form is changing; empty while it adds a new one. */
const editingCheck = ref("");
const checkCommandInput = ref<HTMLInputElement | null>(null);
function clearCheckForm() {
  editingCheck.value = checkName.value = checkCommand.value = checkExt.value = "";
}
async function editCheck(check: ProjectCheck) {
  editingCheck.value = checkName.value = check.name;
  checkCommand.value = check.command;
  checkExt.value = (check.file_extensions ?? []).join(", ");
  await nextTick();
  checkCommandInput.value?.focus();
}
async function saveCheck() {
  const name = checkName.value.trim();
  const command = checkCommand.value.trim();
  if (!name || !command) return;
  const file_extensions = checkExt.value.split(/[\s,]+/).map((x) => x.replace(/^\./, "")).filter(Boolean);
  if (await writeCheck({ name, command, file_extensions }, !!editingCheck.value)) clearCheckForm();
}
async function writeCheck(check: ProjectCheck, edit = false): Promise<boolean> {
  const when = check.file_extensions?.length ? `after edits to ${check.file_extensions.join(", ")} files` : "after every edit";
  if (!(await ask(`Dial will run this ${when}:\n\n${check.command}`, { title: `${edit ? "Save" : "Add"} check “${check.name}”`, okLabel: edit ? "Save" : "Add check" }))) return false;
  const saved = await tryEngine(edit ? "edit_check" : "add_check",
    { name: check.name, command: check.command, file_extensions: check.file_extensions ?? [], confirm: true },
    `Could not ${edit ? "save" : "add"} the check`);
  if (saved === null) return false;
  await applySaved().catch(reloadFailed);
  await load();
  return true;
}
async function removeCheck(check: ProjectCheck) {
  const { name } = check;
  const root = props.snap.workspace.root;
  if ((await tryEngine("remove_check", { name, confirm: true }, "Could not remove the check")) === null) return;
  showToast(`Removed the check “${name}”`, { action: { label: "Undo", run: () => void restoreCheck(check, root) } });
  if (editingCheck.value === name) clearCheckForm();
  await applySaved().catch(reloadFailed);
  await load();
}
/** Put a removed check back with everything it had. The engine refuses a name that is in use again. */
async function restoreCheck({ name, command, file_extensions = [], timeout_secs }: ProjectCheck, root: string) {
  if (snapshot.value?.workspace?.root !== root) return showToast("Another project is open, so the check was not put back.");
  const saved = await tryEngine("add_check", { name, command, file_extensions, ...(timeout_secs ? { timeout_secs } : {}), confirm: true }, "Could not restore the check");
  if (saved === null) return;
  await applySaved().catch(reloadFailed);
  await load();
}
</script>

<template>
  <ProjectToolPage which="checks" v-bind="page">
    <SGroup title="Your checks">
      <div v-if="!(data.configured ?? []).length" class="s-empty">None yet. Add one, such as your test or lint command.</div>
      <div v-for="c in data.configured ?? []" :key="c.name" class="s-row">
        <div class="s-row-text">
          <div class="s-label"><b>{{ c.name }}</b></div>
          <p class="s-desc mono">{{ c.command }}</p>
          <p v-if="c.file_extensions?.length" class="s-desc">Only after edits to {{ c.file_extensions.join(", ") }} files</p>
        </div>
        <button class="s-link" :aria-label="`Test ${c.name}`" title="Run it once now in this chat" @click="testCheck(snap, c)">Test</button>
        <button class="s-link" :aria-label="`Edit ${c.name}`" @click="editCheck(c)">Edit</button>
        <button class="s-link danger" :aria-label="`Remove ${c.name}`" @click="removeCheck(c)">Remove</button>
      </div>
      <form class="s-row stacked" @submit.prevent="saveCheck">
        <div class="inline">
          <input v-model="checkName" class="s-input narrow" aria-label="Check name" placeholder="Name, e.g. tests" :disabled="!!editingCheck" />
          <input ref="checkCommandInput" v-model="checkCommand" class="s-input grow mono" aria-label="Check command" placeholder="Command, e.g. npm test" />
        </div>
        <div class="inline">
          <input v-model="checkExt" class="s-input grow" aria-label="Only for file types (optional)" placeholder="Only for file types (optional): ts, vue" />
          <button v-if="editingCheck" type="button" class="btn btn-secondary" @click="clearCheckForm">Cancel</button>
          <button class="btn btn-primary" :disabled="!checkName.trim() || !checkCommand.trim()">{{ editingCheck ? "Save check" : "Add check" }}</button>
        </div>
      </form>
    </SGroup>
    <SGroup v-if="(data.suggested ?? []).length" title="Suggested" description="Found in this project. They do not run until you add them.">
      <div v-for="c in data.suggested" :key="c.name" class="s-row">
        <div class="s-row-text">
          <div class="s-label"><b>{{ c.name }}</b></div>
          <p class="s-desc mono">{{ c.command }}</p>
        </div>
        <button class="s-link" :aria-label="`Test ${c.name}`" title="Run it once now in this chat" @click="testCheck(snap, c)">Test</button>
        <button class="s-link" :aria-label="`Add ${c.name}`" @click="writeCheck(c)">Add</button>
      </div>
    </SGroup>
    <SGroup v-if="(data.automatic ?? []).length" title="Automatic" description="For files changed now">
      <div v-for="c in data.automatic" :key="c.name" class="s-row"><span class="grow text">{{ c.name }}</span></div>
    </SGroup>
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
