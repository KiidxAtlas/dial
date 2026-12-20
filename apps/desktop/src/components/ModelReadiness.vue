<script setup lang="ts">
import { computed } from "vue";
import type { RoleModel } from "../imageModels";
import { readinessLabel, roleCapabilities, type ModelRole } from "../roleInventory";

const props = defineProps<{ model: RoleModel; role: ModelRole }>();
const readiness = computed(() => props.model.role_readiness?.[props.role]);
const label = computed(() => readinessLabel(readiness.value));
const capabilities = computed(() => readiness.value ? roleCapabilities(readiness.value) : []);
</script>

<template>
  <div v-if="readiness && (label || capabilities.length)" class="model-readiness">
    <div class="readiness-chips">
      <strong v-if="label" class="role-chip" :class="readiness.state">{{ label }}</strong>
      <span v-for="capability in capabilities" :key="capability" class="role-chip">{{ capability }}</span>
    </div>
    <span v-if="readiness.state === 'needs_setup'">{{ readiness.detail || model.setup_hint || 'This route needs additional setup.' }}</span>
  </div>
  <span v-else-if="model.setup_hint">{{ model.setup_hint }}</span>
</template>

<style scoped>
.model-readiness { display: grid; gap: 5px; justify-items: start; margin-top: 5px; color: var(--text-muted); overflow-wrap: anywhere; }
.readiness-chips { display: flex; flex-wrap: wrap; gap: var(--space-xs); }
.role-chip { display: inline-block; border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 1px 5px; font-size: var(--text-xs); }
.role-chip.ready { color: var(--text); }
.role-chip.needs_setup { color: var(--danger); }
</style>
