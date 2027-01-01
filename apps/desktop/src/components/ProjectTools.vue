<script setup lang="ts">
import { computed } from "vue";
import type { OpenSnapshot, Snapshot } from "../types";
import type { ProjectTab } from "./projectPage";
import ProjectUsage from "./ProjectUsage.vue";
import ProjectMemory from "./ProjectMemory.vue";
import ProjectSkills from "./ProjectSkills.vue";
import ProjectConnectors from "./ProjectConnectors.vue";
import ProjectChecks from "./ProjectChecks.vue";
import ProjectFolders from "./ProjectFolders.vue";
import ProjectPermissions from "./ProjectPermissions.vue";
import ProjectSchedules from "./ProjectSchedules.vue";

/** Only Skills and Connectors take a snapshot without a project; Settings keeps the rest behind one.
 *  `embedded`: drawn under another page (Extra folders under Permissions), so it has no page header. */
const props = defineProps<{ which: ProjectTab; snap: Snapshot; embedded?: boolean }>();
const open = computed(() => props.snap as OpenSnapshot);
const emit = defineEmits<{ providers: []; changed: [] }>();
</script>

<template>
  <ProjectUsage v-if="which === 'usage'" :snap="open" :embedded="embedded" @providers="emit('providers')" />
  <ProjectMemory v-else-if="which === 'memory'" :snap="open" :embedded="embedded" />
  <ProjectSkills v-else-if="which === 'skills'" :snap="snap" :embedded="embedded" />
  <ProjectConnectors v-else-if="which === 'extensions'" :snap="snap" :embedded="embedded" />
  <ProjectChecks v-else-if="which === 'checks'" :snap="open" :embedded="embedded" />
  <ProjectFolders v-else-if="which === 'folders'" :snap="open" :embedded="embedded" />
  <ProjectPermissions v-else-if="which === 'permissions'" :snap="open" :embedded="embedded" />
  <ProjectSchedules v-else-if="which === 'schedules'" :snap="open" :embedded="embedded" @changed="emit('changed')" />
</template>
