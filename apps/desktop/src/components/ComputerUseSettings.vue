<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import { ask } from "../confirmation";
import { openExternal, showToast, snapshot } from "../bridge";
import { applySaved, engineCall, readable } from "../engineTools";
import { computerSetting, engineTooOld, retryIntegrationRead } from "../integrations";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";

interface ComputerStatus { enabled: boolean; max_width: number; max_height: number; capabilities: Record<string, unknown> | null; unavailable: string | null }
const props = defineProps<{ root: string }>();
const computer = ref<ComputerStatus | null>(null);
/** The layer the switch saves to; empty until known. */
const savedFor = ref("");
const error = ref("");
const busy = ref(false);
let mounted = true;
/** `pane` must stay listed in `src-tauri/capabilities/default.json`, which allows these exact addresses. */
const MAC_PERMISSIONS = [
  { key: "capturePermission", name: "Screen Recording", reason: "Lets Dial take the screenshots it works from.", pane: "Privacy_ScreenCapture" },
  { key: "inputPermission", name: "Accessibility", reason: "Lets Dial click and type after you approve it.", pane: "Privacy_Accessibility" },
] as const;
const openPane = (pane: string) => openExternal(`x-apple.systempreferences:com.apple.preference.security?${pane}`);
onUnmounted(() => { mounted = false; });
const current = () => mounted && snapshot.value?.workspace?.root === props.root;

async function load() {
  error.value = "";
  computer.value = null;
  try {
    computer.value = await retryIntegrationRead(() => engineCall<ComputerStatus>("computer_status", {}, props.root), current);
    // Only a label: saving reads the layer again, so a failure here must not hide the switch.
    const saved = await engineCall<{ scope?: "global" | "project" }>("get_settings", { key: "integrations" }, props.root).catch(() => null);
    savedFor.value = saved ? ` Saved ${saved.scope === "project" ? "for this project" : "everywhere"}.` : "";
  } catch (e) {
    error.value = engineTooOld(e) ? "Update the engine in Settings → Updates to manage computer use here; until then /computer works in the terminal." : readable(e);
  }
}
onMounted(load);

const denied = computed(() => {
  const caps = computer.value?.capabilities ?? {};
  return MAC_PERMISSIONS.filter(({ key }) => caps[key] === "denied");
});
const onMac = computed(() => computer.value?.capabilities?.backend === "macos");

async function setComputer(on: boolean) {
  if (busy.value || !computer.value || !current()) return;
  busy.value = true;
  try {
    if (on && !(await ask(`Let Dial see the screen and use the mouse and keyboard? Every run and input action asks for approval first; screenshots and window lists do not.${onMac.value && denied.value.length ? ` macOS asks for ${denied.value.map(p => p.name).join(" and ")} the first time Dial needs it.` : ""}`, { title: "Turn on computer use", kind: "warning", okLabel: "Turn on" }))) return;
    const setting = await retryIntegrationRead(() => engineCall<Parameters<typeof computerSetting>[0]>("get_settings", { key: "integrations" }, props.root), current);
    if (!current()) return;
    await engineCall("set_setting", computerSetting(setting, on), props.root);
    if (snapshot.value?.workspace?.root !== props.root) return;
    await applySaved(); // Desktop defers the reload if a turn is in progress.
    showToast(`Computer use preference saved: ${on ? "on" : "off"}`);
    if (current()) await load();
  } catch (e) {
    error.value = readable(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <SGroup title="Computer use" description="Lets Dial see and control an app you name in chat. If it can’t find the window, ask it to list the visible ones.">
    <template v-if="computer && !error && (computer.unavailable || denied.length)" #aside>
      <button class="btn btn-secondary" :disabled="busy" @click="load">Check again</button>
    </template>
    <SRow v-if="error" :label="computer ? 'Could not update computer use' : 'Could not check computer use'" :description="error">
      <button class="btn btn-secondary" :disabled="busy" @click="load">Check again</button>
    </SRow>
    <SRow v-else-if="!computer" label="Checking…" />
    <SRow v-else-if="computer.unavailable && !computer.enabled" label="Not available here" :description="computer.unavailable" />
    <template v-else>
      <SRow :label="computer.enabled ? 'On' : 'Off'"
        :description="(computer.enabled
          ? `Screenshots are scaled to at most ${computer.max_width}×${computer.max_height}. Each run and input action asks first.`
          : 'Allow screenshots and window lists without prompts. Runs and input actions ask first.') + savedFor">
        <button class="btn btn-secondary" :disabled="busy" @click="setComputer(!computer.enabled)">{{ busy ? "Saving…" : computer.enabled ? "Turn off" : "Turn on" }}</button>
      </SRow>
      <SRow v-if="computer.unavailable" label="Not available here" :description="computer.unavailable" />
      <template v-if="computer.enabled">
        <SRow v-for="p in denied" :key="p.key" :label="`${p.name} is off`" :description="`${p.reason} ${onMac ? 'Allow Dial in System Settings → Privacy & Security, then restart Dial.' : 'Allow access in your desktop’s privacy settings, then check again.'}`">
          <button v-if="onMac" class="btn btn-secondary" :aria-label="`Open ${p.name} settings`" @click="openPane(p.pane)">Open settings</button>
        </SRow>
      </template>
    </template>
  </SGroup>
</template>
