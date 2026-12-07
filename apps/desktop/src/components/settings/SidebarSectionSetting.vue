<script setup lang="ts">
import { sidebarSections, type SidebarSection } from "../../sidebarSections";
import SGroup from "./SGroup.vue";
import SRow from "./SRow.vue";
import SSwitch from "./SSwitch.vue";

defineProps<{ section: SidebarSection; name: string }>();
</script>

<template>
  <SGroup title="Sidebar">
    <SRow :label="`Show ${name} in sidebar`" description="Applies to every project on this computer. Hiding it doesn’t change your data or settings.">
      <SSwitch v-model="sidebarSections[section]" :label="`Show ${name} in sidebar`" />
    </SRow>
  </SGroup>
</template>
