<script setup lang="ts">
// Named model setups from `[model_profiles]`: the terminal's `/profile`.
import { computed, onMounted, ref } from "vue";
import ErrorNotice from "./ErrorNotice.vue";
import LoadingRows from "./LoadingRows.vue";
import { showToast, snapshot } from "../bridge";
import { applySaved, engineCall, readable } from "../engineTools";
import { engineTooOld } from "../integrations";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";

const live = computed(() => snapshot.value?.connection.state === "live");
const tooOld = ref(false);
interface Profile { provider?: string; model?: string; reasoning_effort?: string | null; context_window?: number | null }
const profiles = ref<Record<string, Profile> | null>(null);
const activeProfile = ref<string | null>(null);
const profilesError = ref("");
const profileBusy = ref(false);

async function loadProfiles() {
  profilesError.value = "";
  try {
    const [table, active] = await Promise.all([
      engineCall<{ value?: Record<string, Profile> | null }>("get_settings", { key: "model_profiles" }),
      engineCall<{ value?: string | null }>("get_settings", { key: "model_profile" }),
    ]);
    profiles.value = table.value && typeof table.value === "object" ? table.value : {};
    activeProfile.value = typeof active.value === "string" && active.value ? active.value : null;
  } catch (e) {
    if (engineTooOld(e)) tooOld.value = true;
    else profilesError.value = readable(e);
  }
}

/** Use profile `name` in this project, or with `null` go back to the selected model. */
async function useProfile(name: string | null) {
  if (profileBusy.value) return;
  profileBusy.value = true;
  try {
    if (name) await engineCall("set_setting", { key: "model_profile", value: name, scope: "project" });
    else await engineCall("reset_setting", { key: "model_profile", scope: "project" });
    await applySaved().catch((e) => showToast(`Saved, but the running chat did not reload: ${readable(e)}`));
    showToast(name ? `Using the ${name} profile in this project` : "Profile off: using the selected model");
  } catch (e) {
    profilesError.value = readable(e);
  } finally {
    profileBusy.value = false;
  }
  await loadProfiles();
}

const profileAbout = (p: Profile) =>
  [p.provider && p.model ? `${p.provider}/${p.model}` : p.model, p.reasoning_effort ? `${p.reasoning_effort} reasoning` : "", p.context_window ? `${Math.round(p.context_window / 1000)}k context` : ""]
    .filter(Boolean).join(" · ");

onMounted(() => { if (live.value) void loadProfiles(); });
</script>

<template>
  <SGroup v-if="live && !tooOld" title="Model profiles" description="A profile from your config file replaces the selected model in this project until you turn it off.">
    <ErrorNotice v-if="profilesError" title="Could not load profiles" :error="profilesError" :busy="profileBusy" @retry="loadProfiles" />
    <LoadingRows v-else-if="!profiles" label="Loading profiles" :rows="2" />
    <SRow v-else-if="!Object.keys(profiles).length" label="No profiles" description="Define one under [model_profiles] in config.toml to switch whole model setups at once." />
    <SRow
      v-for="(p, name) in profiles ?? {}"
      :key="name"
      :label="String(name)"
      :description="profileAbout(p)"
      :badge="activeProfile === name ? { label: 'In use', title: 'Active in this project' } : null"
    >
      <button v-if="activeProfile === name" class="btn btn-secondary" :disabled="profileBusy" @click="useProfile(null)">Turn off</button>
      <button v-else class="btn btn-secondary" :disabled="profileBusy" @click="useProfile(String(name))">Use</button>
    </SRow>
  </SGroup>
</template>
