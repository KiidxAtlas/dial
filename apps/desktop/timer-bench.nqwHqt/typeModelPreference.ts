import { shallowRef, watch } from "vue";
import { devicePreference } from "./devicePreference";
import type { ModelOption } from "./types";

type TypeModel = Pick<ModelOption, "provider" | "modelId">;
const preference = devicePreference("dial.types-model", (raw): TypeModel | null => {
  try {
    const value = JSON.parse(raw ?? "null");
    if (typeof value?.provider === "string" && value.provider && typeof value.modelId === "string" && value.modelId) {
      return { provider: value.provider, modelId: value.modelId };
    }
  } catch { /* An invalid preference falls back to the normal chat default. */ }
  return null;
});

export const typeModel = shallowRef(preference.read());
watch(typeModel, (model) => preference.write(model), { flush: "sync" });

export function matchesTypeModel(model: { provider?: string | null; modelId: string } | null | undefined, choice: TypeModel) {
  return model?.provider === choice.provider && model.modelId === choice.modelId;
}
