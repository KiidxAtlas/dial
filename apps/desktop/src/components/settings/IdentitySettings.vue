<script setup lang="ts">
// Every Identity on this computer, including ones listed only in another project.
import { computed, onMounted, ref } from "vue";
import { showToast, snapshot } from "../../bridge";
import { identities, refreshIdentities, setIdentityProject, type IdentitySummary } from "../../identities";
import SGroup from "./SGroup.vue";
import SRow from "./SRow.vue";

const root = computed(() => snapshot.value?.workspace?.root ?? null);
const busy = ref<string | null>(null);

const sorted = computed(() =>
  [...identities.list].sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" })),
);

onMounted(() => void refreshIdentities());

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
  <SGroup title="All Identities" description="Every Identity on this computer, including ones shown only in other projects.">
    <button v-if="identities.listError" type="button" class="s-empty retry" @click="refreshIdentities">
      Couldn’t load Identities · Retry
    </button>
    <div v-else-if="!sorted.length" class="s-empty">{{ identities.loaded ? "No Identities yet." : "Loading…" }}</div>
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
.retry {
  width: 100%;
}
.retry:hover {
  color: var(--text);
}
</style>
