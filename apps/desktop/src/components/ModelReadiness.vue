<script setup lang="ts">
import { computed } from "vue";
import type { RoleModel } from "../imageModels";
import { readinessLabel, roleCapabilities, type ModelRole } from "../roleInventory";
import { modelRowName } from "../modelName";

const props = defineProps<{ model: RoleModel; role: ModelRole; disabled?: boolean; verifying?: boolean }>();
defineEmits<{ verify: [] }>();
const readiness = computed(() => props.model.role_readiness?.[props.role]);
const evidenceLabel = computed(() => readiness.value?.evidence === 'probe' ? 'Verified'
  : ['declared', 'route'].includes(readiness.value?.evidence ?? '') ? 'Declared by provider' : 'Runtime checked');
</script>

<template>
  <div v-if="readiness" class="model-readiness">
    <div class="readiness-chips">
      <strong class="role-chip" :class="readiness.state">{{ readinessLabel(readiness) }}</strong>
      <span v-if="readiness.state === 'ready' && readiness.evidence" class="role-chip">{{ evidenceLabel }}</span>
      <span v-for="capability in roleCapabilities(readiness)" :key="capability" class="role-chip">{{ capability }}</span>
    </div>
    <span v-if="readiness.detail || readiness.state !== 'ready'">{{ readiness.detail || (readiness.state === 'needs_setup' ? 'This route needs additional setup.' : 'Dial has not verified this operation on this route.') }}</span>
    <button v-if="readiness.state === 'unverified'" class="btn btn-secondary" type="button" :disabled="disabled || verifying"
      :aria-label="`Verify ${modelRowName(model)} for the ${role} role`" @click="$emit('verify')">
      {{ verifying ? 'Verifying…' : 'Verify for this role' }}
    </button>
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
