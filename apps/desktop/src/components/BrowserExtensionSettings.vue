<script setup lang="ts">
// The Dial Chrome extension: switch it on, write its folder, load it in Chrome, check the link.
// The switch saves `browser.relay` (and `browser.allow_attach`, which it needs); the rest runs
// `dial browser-relay`.
import { computed, onMounted, onUnmounted, ref } from "vue";
import { ask } from "../confirmation";
import { browserExtensionApi, files, showToast, snapshot } from "../bridge";
import { applySaved, engineCall, readable } from "../engineTools";
import { relayPort, retryIntegrationRead } from "../integrations";
import CopyButton from "./CopyButton.vue";
import ErrorNotice from "./ErrorNotice.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SSwitch from "./settings/SSwitch.vue";

type Saved = { value?: unknown; scope?: "project" | "global" };
const props = defineProps<{ root: string }>();
const relay = ref<Saved | null>(null);
const attach = ref<Saved | null>(null);
const port = ref<number | null>(null);
const link = ref<{ connected: boolean; message: string } | null>(null);
const folder = ref("");
const busy = ref<"" | "switch" | "install" | "check">("");
const error = ref("");
let mounted = true;
onUnmounted(() => { mounted = false; });
const current = () => mounted && snapshot.value?.workspace?.root === props.root;
const on = computed(() => relay.value?.value === true && attach.value?.value === true);
/** Where `save` writes the switch. */
const savedFor = computed(() => relay.value ? ` Saved ${relay.value.scope === "project" ? "for this project" : "everywhere"}.` : "");

async function run(kind: typeof busy.value, work: () => Promise<void>) {
  if (busy.value) return;
  busy.value = kind;
  error.value = "";
  try { await work(); } catch (e) { if (current()) error.value = readable(e); } finally { busy.value = ""; }
}

async function read() {
  const get = (key: string) => retryIntegrationRead(() => engineCall<Saved>("get_settings", { key }, props.root), current);
  const saved = await get("browser.relay");
  const allowed = await get("browser.allow_attach");
  port.value = relayPort((await get("browser.relay_url")).value);
  relay.value = saved;
  attach.value = allowed;
}
async function checkLink() {
  if (port.value === null) await read();
  link.value = await browserExtensionApi.status(port.value!);
}
const load = () => run("check", async () => { await read(); if (on.value) await checkLink(); });
const check = () => run("check", checkLink);
onMounted(load);

const save = (key: string, saved: Saved | null, value: boolean) =>
  engineCall("set_setting", { key, value, scope: saved?.scope ?? "global" }, props.root);

const toggle = (next: boolean) => run("switch", async () => {
  if (next && !(await ask("Let Dial use the tabs open in your Chrome? It acts with the accounts you are signed in to there. Browser actions still ask for approval as usual.", { title: "Use my Chrome tabs", kind: "warning", okLabel: "Turn on" }))) return;
  if (!current()) return;
  const granted = next && attach.value?.value !== true;
  if (granted) await save("browser.allow_attach", attach.value, true);
  try {
    await save("browser.relay", relay.value, next);
  } catch (e) {
    // Leave no wider access behind than before.
    if (granted) await save("browser.allow_attach", attach.value, false);
    throw e;
  }
  await applySaved().catch((e) => showToast(`Saved, but the running chat did not reload: ${readable(e)}`));
  await read();
  if (next) await checkLink(); else link.value = null;
});

const install = () => run("install", async () => {
  if (port.value === null) await read();
  folder.value = await browserExtensionApi.install(port.value!);
});
</script>

<template>
  <SGroup title="Chrome extension" description="Use Desktop’s Browser pane for project previews or standalone Chromium for a separate session. Neither needs this extension.">
    <SRow label="Use my Chrome tabs" :description="`The local relay lets Dial act as you in signed-in tabs. Turning it off disables the relay, not other browser attachments.${savedFor}`">
      <SSwitch :model-value="on" label="Use my Chrome tabs" :disabled="!!busy || !relay" @update:model-value="toggle" />
    </SRow>
    <SRow label="Extension files" description="Write them once, and again after updating Dial.">
      <button type="button" class="btn btn-secondary" :disabled="!!busy" @click="install">{{ busy === "install" ? "Writing…" : folder ? "Write again" : "Set up extension" }}</button>
    </SRow>
    <div v-if="folder" class="s-row stacked">
      <ol class="steps">
        <li>In Chrome, open <code>chrome://extensions</code> <CopyButton class="icon-btn" text="chrome://extensions" label="Copy the address" /></li>
        <li>Turn on <b>Developer mode</b>.</li>
        <li>Choose <b>Load unpacked</b> and select <code>{{ folder }}</code> <CopyButton class="icon-btn" :text="folder" label="Copy the folder path" />
          <button type="button" class="s-link" @click="files.reveal(folder)">Show folder</button></li>
      </ol>
    </div>
    <SRow v-if="on || link" label="Connection" :status="link ? { text: link.connected ? 'Connected' : 'Not connected', kind: link.connected ? 'ok' : 'warn' } : null"
      :description="link && !link.connected ? `Dial connects when it first uses your browser. ${link.message.charAt(0).toUpperCase()}${link.message.slice(1)}` : undefined">
      <button type="button" class="btn btn-secondary" :disabled="!!busy" @click="check">{{ busy === "check" ? "Checking…" : "Check again" }}</button>
    </SRow>
    <ErrorNotice v-if="error" title="The Chrome extension needs attention" :error="error" :busy="!!busy" retry-label="Check again" @retry="load" />
  </SGroup>
</template>

<style scoped>
.steps { display: flex; flex-direction: column; gap: var(--space-sm); margin: 0; padding-left: var(--space-lg-xl); font-size: var(--text-ui); color: var(--text-muted); overflow-wrap: anywhere; }
.steps :deep(.icon-btn) { display: inline-flex; vertical-align: middle; }
code { font-family: var(--font-mono); font-size: var(--text-mono); color: var(--text); user-select: text; -webkit-user-select: text; }
</style>
