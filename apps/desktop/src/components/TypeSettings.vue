<script setup lang="ts">
import { localComparison } from "./settings/rowComparison";
// Defaults for new Type conversations and where to save new Types.
import { computed } from "vue";
import { engine } from "../bridge";
import { displayModelName } from "../modelName";
import { chatRoleLabel, usableModels, type RolePickerOption } from "../modelPicker";
import { setTypeLocation, typeLocation, type TypeScope } from "../savedTypes";
import { matchesTypeModel, typeModel } from "../typeModelPreference";
import type { OpenSnapshot } from "../types";
import ModelPicker from "./ModelPicker.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SSegmented from "./settings/SSegmented.vue";

const props = defineProps<{ snap: OpenSnapshot }>();
const options = computed(() => usableModels(props.snap.models, (model) =>
  model.provider === props.snap.model?.provider && model.modelId === props.snap.model.modelId));
const selected = computed(() => {
  const choice = typeModel.value;
  return choice ? options.value.find((model) => matchesTypeModel(model, choice)) : undefined;
});
const savedLabel = computed(() => {
  const choice = typeModel.value;
  return choice ? chatRoleLabel({ ...choice, label: selected.value?.label ?? displayModelName(choice.modelId) }) : undefined;
});
async function chooseModel(option: RolePickerOption | null) {
  typeModel.value = option ? { provider: option.provider, modelId: option.modelId } : null;
}

const PLACES: { value: TypeScope; label: string }[] = [
  { value: "app", label: "In the app" },
  { value: "project", label: "In this project" },
];

const note = computed(() => {
  if (typeLocation.saveIn === "app") return "New types are saved in the app and show up in every project.";
  if (typeLocation.project) return `New types are saved in ${typeLocation.project} and show up only in this project. Commit the folder to share them.`;
  return "No project is open, so new types are saved in the app until you open one.";
});
</script>

<template>
  <SGroup title="Chat">
    <SRow label="Default Types model"
      v-bind="localComparison(typeModel, null, () => chooseModel(null), 'Dial’s default')"
      description="Used for new Type chats on this computer. Existing chats keep their model. The fallback uses Dial’s normal default.">
      <ModelPicker :snap="snap" :role="{ label: 'Default Types model', options, selected, savedLabel,
        disabled: snap.connection.state !== 'live' && snap.connection.state !== 'preview', choose: chooseModel }"
        @refresh="engine.refreshModels(snap)" />
    </SRow>
  </SGroup>
  <SGroup title="Save new types">
    <SRow label="Where"
      v-bind="localComparison(typeLocation.saveIn, 'app', setTypeLocation, 'In the app')"
      description="Types you already have stay where they are; both places are always listed.">
      <SSegmented
        :model-value="typeLocation.saveIn"
        :options="PLACES"
        label="Where new types are saved"
        @update:model-value="setTypeLocation($event as TypeScope)"
      />
    </SRow>
  </SGroup>
  <p class="s-note">{{ note }}</p>
</template>
