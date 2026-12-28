<script setup lang="ts">
import type { OpenSnapshot } from "../types";
import type { ProjectTab } from "./projectPage";
import ProjectUsage from "./ProjectUsage.vue";
import ProjectMemory from "./ProjectMemory.vue";
import ProjectSkills from "./ProjectSkills.vue";
import ProjectConnectors from "./ProjectConnectors.vue";
import ProjectChecks from "./ProjectChecks.vue";
import ProjectFolders from "./ProjectFolders.vue";
import ProjectPermissions from "./ProjectPermissions.vue";
import ProjectSchedules from "./ProjectSchedules.vue";

/** `embedded`: drawn under another page (Extra folders under Permissions), so it has no page header. */
defineProps<{ which: ProjectTab; snap: OpenSnapshot; embedded?: boolean }>();
const emit = defineEmits<{ providers: []; changed: [] }>();
</script>

<template>
  <ProjectUsage v-if="which === 'usage'" :snap="snap" :embedded="embedded" @providers="emit('providers')" />
  <ProjectMemory v-else-if="which === 'memory'" :snap="snap" :embedded="embedded" />
  <ProjectSkills v-else-if="which === 'skills'" :snap="snap" :embedded="embedded" />
  <ProjectConnectors v-else-if="which === 'extensions'" :snap="snap" :embedded="embedded" />
  <ProjectChecks v-else-if="which === 'checks'" :snap="snap" :embedded="embedded" />
  <ProjectFolders v-else-if="which === 'folders'" :snap="snap" :embedded="embedded" />
  <ProjectPermissions v-else-if="which === 'permissions'" :snap="snap" :embedded="embedded" />
  <ProjectSchedules v-else-if="which === 'schedules'" :snap="snap" :embedded="embedded" @changed="emit('changed')" />
</template>
