<script setup lang="ts">
import { localComparison } from "./rowComparison";
import { PAGE_SAVES } from "../../settingScope";
import { SIDEBAR_DEFAULTS, sidebarSections, type SidebarSection } from "../../sidebarSections";
import SGroup from "./SGroup.vue";
import SRow from "./SRow.vue";
import SSwitch from "./SSwitch.vue";

defineProps<{ section: SidebarSection; name: string }>();
</script>

<template>
  <SGroup title="Sidebar">
    <SRow :label="`Show ${name} in sidebar`"
      v-bind="localComparison(sidebarSections[section], SIDEBAR_DEFAULTS[section], v => sidebarSections[section] = v)"
      :badge="PAGE_SAVES.computer" description="Hiding it doesn’t change your data or settings.">
      <SSwitch v-model="sidebarSections[section]" :label="`Show ${name} in sidebar`" />
    </SRow>
  </SGroup>
</template>
