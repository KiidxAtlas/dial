<script setup lang="ts">
import { vRadioGroup } from './radioGroup';
// A few mutually exclusive choices, all visible.
defineProps<{ modelValue: string; options: { value: string; label: string }[]; label: string; disabled?: boolean }>();
const emit = defineEmits<{ "update:modelValue": [value: string] }>();
</script>

<template>
  <div v-radio-group class="s-seg segmented" role="radiogroup" :aria-label="label">
    <button
      v-for="o in options"
      :key="o.value"
      type="button"
      role="radio"
      :disabled="disabled"
      :aria-checked="modelValue === o.value"
      :class="{ on: modelValue === o.value }"
      @click="emit('update:modelValue', o.value)"
    >
      {{ o.label }}
    </button>
  </div>
</template>
