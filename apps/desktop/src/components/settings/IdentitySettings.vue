<script setup lang="ts">
// Every Identity on this computer, including ones listed only in another project.
import { computed, onMounted, ref } from "vue";
import LoadingRows from "../LoadingRows.vue";
import ErrorNotice from "../ErrorNotice.vue";
import { showToast, snapshot } from "../../bridge";
import { createIdentity, identities, refreshIdentities, setIdentityProject, type IdentitySummary } from "../../identities";
import SGroup from "./SGroup.vue";
import SRow from "./SRow.vue";

const root = computed(() => snapshot.value?.workspace?.root ?? null);
const busy = ref<string | null>(null);

const sorted = computed(() =>
  [...identities.list].sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" })),
);

onMounted(() => void refreshIdentities());

const newName = ref("");
async function create() {
  if (busy.value || !newName.value.trim()) return;
  busy.value = "new";
  try {
    // Made from a list, not chosen for the open chat.
    await createIdentity(newName.value.trim(), { activate: false, openEditor: false });
    newName.value = "";
  } catch (error) {
    showToast(String(error));
  } finally {
    busy.value = null;
  }
}

function folderName(path: string): string {
  return path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || path;
}

function where(item: IdentitySummary): string {
  if (!item.project) return "Shown in all projects";
  if (item.project === root.value) return `Only in this project · ${item.project}`;
  return `Only in ${folderName(item.project)} · ${item.project}`;
}

async function scope(item: IdentitySummary, project: string) {
  busy.value = item.id;
  try {
    await setIdentityProject(item.id, project);
  } catch (error) {
    showToast(String(error));
  } finally {
    busy.value = null;
  }
}
</script>

<template>
  <SGroup title="All Identities">
    <ErrorNotice v-if="identities.listError" title="Could not load Identities" :error="identities.listError" @retry="refreshIdentities" />
    <LoadingRows v-else-if="!sorted.length && !identities.loaded" label="Loading Identities" />
    <div v-else-if="!sorted.length" class="s-empty">
      An Identity gives Dial its own name, instructions and tools for one kind of work.
      <form class="first" @submit.prevent="create">
        <input v-model="newName" class="s-input" aria-label="Identity name" placeholder="Name, e.g. Reviewer" />
        <button class="btn btn-primary" :disabled="!newName.trim() || busy === 'new'">Create Identity</button>
      </form>
    </div>
    <SRow
      v-for="item in sorted"
      v-else
      :key="item.id"
      :label="`${item.icon || '✦'} ${item.name}`"
      :description="where(item)"
      :badge="item.project && item.project !== root ? { label: 'Other project', title: item.project } : null"
    >
      <button
        v-if="item.project"
        type="button"
        class="btn btn-secondary"
        :disabled="busy === item.id"
        @click="scope(item, '')"
      >
        Show in all projects
      </button>
      <button
        v-else-if="root"
        type="button"
        class="btn btn-secondary"
        :disabled="busy === item.id"
        @click="scope(item, root)"
      >
        Only this project
      </button>
    </SRow>
  </SGroup>
</template>

<style scoped>
.first { display: flex; justify-content: center; gap: var(--space-sm); margin-top: var(--space-md); }
</style>
