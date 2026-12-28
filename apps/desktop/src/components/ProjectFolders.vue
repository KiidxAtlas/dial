<script setup lang="ts">
import { computed } from "vue";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { showToast } from "../bridge";
import { changeSession } from "../engineTools";
import SGroup from "./settings/SGroup.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { TITLES, usePendingChanges, useProjectPage, type ProjectPageProps } from "./projectPage";

const props = defineProps<ProjectPageProps>();
const { data, load, page } = useProjectPage(props, "list_dirs");
const { waitingChanges, undoChange } = usePendingChanges(props);

async function addFolder() {
  const path = await openDialog({ directory: true, multiple: false, title: "Let Dial use another folder" });
  if (typeof path !== "string") return;
  if (await changeSession(props.snap, "add_dir", { path }, "Could not add the folder")) await load();
}
async function removeFolder(path: string) {
  const snap = props.snap;
  if (!await changeSession(snap, "remove_dir", { path }, "Could not remove the folder")) return;
  showToast(`Dial can no longer use ${path}`, { action: { label: "Undo", run: () => void restoreFolder(snap, path) } });
  await load();
}
/** Give the folder back to the chat it was removed from, even if another chat is open now. */
async function restoreFolder(snap: typeof props.snap, path: string) {
  if (await changeSession(snap, "add_dir", { path }, "Could not add the folder back")) await load();
}
/** Granted at launch with --read-only-dir; the engine cannot remove these while it runs. */
const readOnlyDirs = computed<string[]>(() => data.value?.read_only_dirs ?? []);
const dirs = computed<string[]>(() => (data.value?.dirs ?? []).map((d: any) => (typeof d === "string" ? d : d.path ?? JSON.stringify(d))));

const removingDir = (path: string) => waitingChanges.value.find(c => c.method === "remove_dir" && c.params.path === path);
const addingDirs = computed(() => waitingChanges.value.filter(c => c.method === "add_dir" && !dirs.value.includes(c.params.path)));
</script>

<template>
  <ProjectToolPage which="folders" v-bind="page">
    <SGroup :title="embedded ? 'Extra folders' : 'Folders'" :description="embedded ? TITLES.folders[1] : undefined">
      <template #aside><button class="btn btn-secondary" @click="addFolder">Add folder…</button></template>
      <div class="s-row"><span class="grow text mono">{{ data.root }}</span><span class="s-tag">Project</span></div>
      <div v-if="!dirs.length && !readOnlyDirs.length && !addingDirs.length" class="s-empty">No extra folders. Dial works only inside this project.</div>
      <div v-for="d in dirs" :key="d" class="s-row">
        <span class="grow text mono">{{ d }}</span>
        <span class="s-tag" title="Saved with this chat; other chats do not get it">Read and write · this chat</span>
        <button v-if="removingDir(d)" class="s-link" @click="undoChange(removingDir(d)!)">Removes after this turn · Undo</button>
        <button v-else class="s-link danger" @click="removeFolder(d)">Remove</button>
      </div>
      <div v-for="d in readOnlyDirs" :key="`ro:${d}`" class="s-row">
        <span class="grow text mono">{{ d }}</span>
        <span class="s-tag" title="Granted when Dial started; not saved">Read-only · until Dial restarts</span>
      </div>
      <div v-for="c in addingDirs" :key="`add:${c.params.path}`" class="s-row">
        <span class="grow text mono">{{ c.params.path }}</span>
        <button class="s-link" @click="undoChange(c)">Adds after this turn · Undo</button>
      </div>
    </SGroup>
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
