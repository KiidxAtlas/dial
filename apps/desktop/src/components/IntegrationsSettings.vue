<script setup lang="ts">
// Hooks, SSH, model profiles, computer use and the collaboration relay: the terminal's `/hooks`,
// `/ssh`, `/profile`, `/computer` and `dial relay`. Lists come from the engine's `list_hooks`,
// `ssh_hosts`, `get_settings` and `computer_status`; changes save through `set_setting`/
// `reset_setting` and reload the running session. The relay is a `dial relay` process Desktop owns.
import { computed, onMounted, ref } from "vue";
import LoadingRows from "./LoadingRows.vue";
import ErrorNotice from "./ErrorNotice.vue";
import { ask } from "../confirmation";
import { sessionToolsApi, showToast, snapshot } from "../bridge";
import { applySaved, engineCall, readable } from "../engineTools";
import {
  engineTooOld, hookFromDraft, joinCommand, savedHook, sshFromDraft,
  type Hook, type HookDraft, type SshDraft, type SshHost,
} from "../integrations";
import { paneError } from "../paneErrors";
import Icon from "./Icon.vue";
import ComputerUseSettings from "./ComputerUseSettings.vue";
import BrowserExtensionSettings from "./BrowserExtensionSettings.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";

const preview = computed(() => snapshot.value?.connection.state === "preview");
const live = computed(() => snapshot.value?.connection.state === "live");
const tooOld = ref(false);

/** Plain names for the hook events; unknown events keep their own name. */
const EVENT_LABELS: Record<string, string> = {
  session_start: "Chat starts",
  session_end: "Chat ends",
  user_prompt_submit: "You send a message",
  pre_tool_use: "Before a tool runs",
  post_tool_use: "After a tool runs",
  stop: "A turn finishes",
  before_compact: "Before compacting",
  before_subagent_spawn: "Before a worker starts",
  before_provider_request: "Before a model request",
  context: "Context is assembled",
  assistant_message: "The model answers",
  after_provider_response: "After a model response",
  session_before_branch: "Before branching",
  session_before_switch: "Before switching chats",
};
const eventLabel = (e: string) => EVENT_LABELS[e] ?? e;

// ── Hooks ────────────────────────────────────────────────────────────────────
const hooks = ref<Hook[] | null>(null);
const hookScope = ref<"project" | "global" | null>(null);
const hookLocation = computed(() => hookScope.value === "project" ? "this project" : "all projects");
async function savedScope(key: string, root: string | undefined) {
  const result = await engineCall<{ scope?: "project" | "global" }>("get_settings", { key }, root);
  // Only a successful read with no saved layer means the default. Never guess on failure.
  return result.scope;
}
const events = ref<string[]>([]);
const hooksError = ref("");
const hookBusy = ref(false);
const addingHook = ref(false);
const hookDraft = ref<HookDraft>({ event: "pre_tool_use", matcher: "", command: "", timeout: "", failure: "default" });
const hookError = ref("");

async function loadHooks() {
  hooksError.value = "";
  try {
    const root = snapshot.value?.workspace?.root;
    const r = await engineCall<{ hooks: Hook[]; events: string[] }>("list_hooks", {}, root);
    const where = await savedScope("hooks", root);
    if (root !== snapshot.value?.workspace?.root) return;
    hookScope.value = where ?? "global";
    hooks.value = r.hooks ?? [];
    events.value = r.events ?? [];
  } catch (e) {
    hooks.value = null;
    hookScope.value = null;
    if (engineTooOld(e)) tooOld.value = true;
    else hooksError.value = readable(e);
  }
}

/** Save the whole list where `hooks` is set now (the project layer wins), or for every project. */
async function saveHooks(next: Hook[], restoreEmptyLayer?: "project" | "global") {
  const root = snapshot.value?.workspace?.root;
  // Removing the final hook resets the key. Undo must restore its original layer.
  const where = await savedScope("hooks", root) ?? restoreEmptyLayer ?? "global";
  if (where !== (restoreEmptyLayer ?? hookScope.value) || root !== snapshot.value?.workspace?.root) throw new Error("Hook settings changed. Review them before saving again.");
  if (next.length) await engineCall("set_setting", { key: "hooks", value: next.map(savedHook), scope: where }, root);
  else await engineCall("reset_setting", { key: "hooks", scope: where }, root);
  await applySaved(root).catch((e) => showToast(`Saved, but the running chat did not reload: ${readable(e)}`));
}

async function addHook() {
  if (hookBusy.value || !hooks.value) return;
  hookError.value = "";
  let hook: Hook;
  try {
    hook = hookFromDraft(hookDraft.value, events.value);
  } catch (e) {
    hookError.value = readable(e);
    return;
  }
  hookBusy.value = true;
  try {
    await saveHooks([...hooks.value, hook]);
    addingHook.value = false;
    hookDraft.value = { ...hookDraft.value, matcher: "", command: "", timeout: "" };
    showToast("Hook added");
  } catch (e) {
    hookError.value = readable(e);
  } finally {
    hookBusy.value = false;
  }
  await loadHooks();
}

async function removeHook(index: number) {
  const list = hooks.value;
  const scope = hookScope.value;
  if (hookBusy.value || !list || !scope) return;
  const hook = list[index];
  const root = snapshot.value?.workspace?.root;
  const rest = list.filter((_, i) => i !== index);
  hookBusy.value = true;
  let failed = "";
  try {
    await saveHooks(rest);
    showToast(`Removed the hook that runs “${joinCommand(hook.command)}”`, { action: { label: "Undo", run: () => void restoreHook(hook, index, rest, root, scope) } });
  } catch (e) {
    failed = readable(e);
  } finally {
    hookBusy.value = false;
  }
  await loadHooks();
  if (failed) showToast(`Could not remove the hook: ${failed}`);
}

/** Put a removed hook back in its place, unless the list or project changed since. */
async function restoreHook(hook: Hook, index: number, rest: Hook[], root: string | undefined, scope: "project" | "global") {
  if (hookBusy.value) return showToast("Hooks are being saved. Add the hook again when that finishes.");
  hookBusy.value = true;
  try {
    const current = (await engineCall<{ hooks: Hook[] }>("list_hooks")).hooks ?? [];
    if (snapshot.value?.workspace?.root !== root || (rest.length && scope !== hookScope.value) || JSON.stringify(current.map(savedHook)) !== JSON.stringify(rest.map(savedHook))) {
      showToast("Hooks changed since, so the removed one was not put back.");
      return;
    }
    await saveHooks([...rest.slice(0, index), hook, ...rest.slice(index)], rest.length ? undefined : scope);
  } catch (e) {
    showToast(`Could not restore the hook: ${readable(e)}`);
  } finally {
    hookBusy.value = false;
  }
  await loadHooks();
}

const hookAbout = (h: Hook) =>
  [
    h.matcher ? `tools matching ${h.matcher}` : "",
    h.timeout_secs === 0 ? "no time limit" : `stops after ${h.timeout_secs}s`,
    h.fails_closed ? "a failure blocks the action" : "the action continues on failure",
  ].filter(Boolean).join(" · ");

// ── SSH hosts ────────────────────────────────────────────────────────────────
const hosts = ref<SshHost[] | null>(null);
const hostsError = ref("");
const sshBusy = ref("");
const addingHost = ref(false);
const sshDraft = ref<SshDraft>({ name: "", host: "", user: "", port: "", key: "" });
const sshError = ref("");

async function loadHosts() {
  hostsError.value = "";
  try {
    hosts.value = (await engineCall<{ hosts: SshHost[] }>("ssh_hosts")).hosts ?? [];
  } catch (e) {
    if (engineTooOld(e)) tooOld.value = true;
    else hostsError.value = readable(e);
  }
}

async function addHost() {
  if (sshBusy.value || !hosts.value) return;
  sshError.value = "";
  let entry: { name: string; value: Record<string, unknown> };
  try {
    entry = sshFromDraft(sshDraft.value, hosts.value.filter((h) => h.origin === "dial").map((h) => h.name));
  } catch (e) {
    sshError.value = readable(e);
    return;
  }
  sshBusy.value = entry.name;
  try {
    await engineCall("set_setting", { key: `ssh_hosts.${entry.name}`, value: entry.value, scope: "global" });
    await applySaved().catch((e) => showToast(`Saved, but the running chat did not reload: ${readable(e)}`));
    addingHost.value = false;
    sshDraft.value = { name: "", host: "", user: "", port: "", key: "" };
    showToast(`Added ${entry.name}`);
  } catch (e) {
    sshError.value = readable(e);
  } finally {
    sshBusy.value = "";
  }
  await loadHosts();
}

async function removeHost(h: SshHost) {
  if (sshBusy.value) return;
  const root = snapshot.value?.workspace?.root;
  sshBusy.value = h.name;
  try {
    const where = await savedScope(`ssh_hosts.${h.name}`, root);
    if (!where) throw new Error("Host settings changed. Refresh the host list before removing it.");
    if (root !== snapshot.value?.workspace?.root) return;
    await engineCall("reset_setting", { key: `ssh_hosts.${h.name}`, scope: where }, root);
    await applySaved(root).catch((e) => showToast(`Removed, but the running chat did not reload: ${readable(e)}`));
    showToast(`Removed ${h.name}`, { action: { label: "Undo", run: () => void restoreHost(h, where, root) } });
  } catch (e) {
    showToast(`Could not remove ${h.name}: ${readable(e)}`);
    return;
  } finally {
    sshBusy.value = "";
  }
  await loadHosts();
}

/** Put a removed host back where it was saved, unless the project changed or the name was added again. */
async function restoreHost(h: SshHost, scope: "project" | "global", root: string | undefined) {
  if (sshBusy.value) return showToast("Hosts are being saved. Add the host again when that finishes.");
  sshBusy.value = h.name;
  try {
    const current = (await engineCall<{ hosts: SshHost[] }>("ssh_hosts")).hosts ?? [];
    if (snapshot.value?.workspace?.root !== root || current.some((x) => x.name === h.name && x.origin === "dial")) {
      showToast(`Hosts changed since, so ${h.name} was not put back.`);
      return;
    }
    const value = Object.fromEntries((["host", "user", "port", "key"] as const).flatMap((k) => h[k] ? [[k, h[k]]] : []));
    await engineCall("set_setting", { key: `ssh_hosts.${h.name}`, value, scope });
    await applySaved().catch((e) => showToast(`Restored, but the running chat did not reload: ${readable(e)}`));
  } catch (e) {
    showToast(`Could not restore ${h.name}: ${readable(e)}`);
  } finally {
    sshBusy.value = "";
  }
  await loadHosts();
}

const hostTarget = (h: SshHost) => `${h.user ? `${h.user}@` : ""}${h.host}${h.port ? `:${h.port}` : ""}`;

// ── Model profiles (`/profile`) ──────────────────────────────────────────────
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
    profilesError.value = readable(e);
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

// ── Collaboration relay (`dial relay`) ───────────────────────────────────────
const relayBind = ref<string | null>(null);
const relayAddress = ref("127.0.0.1:7331");
const relayBusy = ref(false);
const relayError = ref("");

/** When the chosen port is taken, the same address on the next port. */
const nextRelayAddress = computed(() => {
  const at = /^(.*):(\d+)$/.exec(relayAddress.value.trim());
  return at && Number(at[2]) < 65535 && paneError(relayError.value).title === "That port is already in use" ? `${at[1]}:${Number(at[2]) + 1}` : "";
});
function useNextRelayPort() {
  relayAddress.value = nextRelayAddress.value;
  void relay("start");
}

async function relay(action: "status" | "start" | "stop") {
  if (relayBusy.value) return;
  relayError.value = "";
  const address = relayAddress.value.trim();
  if (action === "start" && !/^(?:127(?:\.\d{1,3}){3}|localhost|\[::1\]):\d+$/.test(address)
    && !(await ask(`Listen on ${address}? Other machines on that network can then reach the relay; rooms still need their invite.`, { title: "Start relay", kind: "warning", okLabel: "Start" }))) return;
  relayBusy.value = true;
  try {
    relayBind.value = (await sessionToolsApi.relay(action, action === "start" ? address : undefined)).bind;
  } catch (e) {
    relayError.value = readable(e);
  } finally {
    relayBusy.value = false;
  }
}

async function load() {
  void relay("status");
  if (!live.value) return;
  // Profiles needs two reads; don't launch both alongside hooks, hosts and computer status.
  const root = snapshot.value?.workspace?.root;
  await Promise.all([loadHooks(), loadHosts()]);
  if (live.value && snapshot.value?.workspace?.root === root && !tooOld.value) await loadProfiles();
}
onMounted(load);
</script>

<template>
  <p v-if="preview" class="s-note">The design preview has no engine, so there is nothing to show.</p>
  <p v-else-if="!live" class="s-note">These load once Dial is connected.</p>
  <SGroup v-else-if="tooOld" title="Update the engine">
    <SRow label="This engine cannot list hooks or SSH hosts" description="Update Dial in Settings → Updates to manage them here. Until then, /hooks and /ssh work in the terminal." />
  </SGroup>
  <template v-else>
    <SGroup title="Lifecycle hooks" description="These programs run outside the sandbox and receive event JSON on standard input. Test a trusted command with sample input before saving.">
      <template #aside>
        <button class="btn btn-secondary" :disabled="hookBusy" @click="loadHooks"><Icon name="refresh" :size="14" /> Refresh</button>
      </template>
      <ErrorNotice v-if="hooksError" title="Could not load hooks" :error="hooksError" :busy="hookBusy" @retry="loadHooks" />
      <LoadingRows v-else-if="!hooks" label="Loading hooks" :rows="2" />
      <SRow v-else-if="!hooks.length && !addingHook" label="No hooks" description="Add one to check a command before it runs, log every tool call, or notify you when a turn ends." />
      <SRow
        v-for="(h, i) in hooks ?? []"
        :key="i"
        :label="eventLabel(h.event)"
        :description="hookAbout(h)"
        :hint="h.event"
        :badge="{ label: hookLocation, title: `hooks[${i}]` }"
      >
        <code class="cmd" :title="joinCommand(h.command)">{{ joinCommand(h.command) }}</code>
        <button class="btn btn-secondary" :disabled="hookBusy" @click="removeHook(i)">Remove</button>
      </SRow>
      <SRow v-if="hooks && !addingHook" :label="hooks.length ? 'Add another hook' : 'Add a hook'">
        <button class="btn btn-secondary" :disabled="hookBusy || !events.length" @click="addingHook = true; hookError = ''">Add hook</button>
      </SRow>
      <SRow v-else-if="hooks" label="Add a hook" stacked>
        <form class="grid" novalidate @submit.prevent="addHook">
          <label>When
            <select v-model="hookDraft.event" class="s-select"><option v-for="e in events" :key="e" :value="e">{{ eventLabel(e) }}</option></select>
          </label>
          <label>Only for tools matching (optional)
            <input v-model="hookDraft.matcher" class="s-input mono" placeholder="bash|edit" autocomplete="off" spellcheck="false" />
          </label>
          <label class="wide">Program and arguments
            <input v-model="hookDraft.command" class="s-input mono" placeholder="./scripts/guard.sh --strict" autocomplete="off" spellcheck="false" />
          </label>
          <label>Time limit in seconds
            <input v-model="hookDraft.timeout" class="s-input" inputmode="numeric" placeholder="30 (0 for none)" autocomplete="off" />
          </label>
          <label>If the hook fails
            <select v-model="hookDraft.failure" class="s-select">
              <option value="default">{{ hookDraft.event === "pre_tool_use" ? "Block the action (default)" : "Carry on (default)" }}</option>
              <option value="closed">Block the action</option>
              <option value="open">Carry on</option>
            </select>
          </label>
          <p class="s-note wide">Applies to {{ hookLocation }}. Quotes group words; nothing is expanded by a shell.</p>
          <p v-if="hookError" role="alert" class="s-note bad wide">{{ hookError }}</p>
          <div class="actions wide">
            <button class="btn btn-secondary" type="button" :disabled="hookBusy" @click="addingHook = false">Cancel</button>
            <button class="btn btn-primary" type="submit" :disabled="hookBusy">{{ hookBusy ? "Saving…" : "Save hook" }}</button>
          </div>
        </form>
      </SRow>
    </SGroup>

    <SGroup title="SSH hosts" description="Saving a host doesn’t connect. Dial accepts new host keys by default. Verify the fingerprint and add the key to known_hosts first for stricter trust.">
      <template #aside>
        <button class="btn btn-secondary" :disabled="!!sshBusy" @click="loadHosts"><Icon name="refresh" :size="14" /> Refresh</button>
      </template>
      <ErrorNotice v-if="hostsError" title="Could not load hosts" :error="hostsError" :busy="!!sshBusy" @retry="loadHosts" />
      <LoadingRows v-else-if="!hosts" label="Loading hosts" :rows="2" />
      <SRow v-else-if="!hosts.length && !addingHost" label="No hosts" description="Nothing in ~/.ssh/config, and none added to Dial yet." />
      <SRow
        v-for="h in hosts ?? []"
        :key="h.name"
        :label="h.name"
        :description="[hostTarget(h), h.key ? `key ${h.key}` : ''].filter(Boolean).join(' · ')"
        :badge="{ label: h.origin === 'dial' ? 'Dial' : 'ssh config', title: h.source ?? 'Saved in Dial’s settings' }"
      >
        <button v-if="h.origin === 'dial'" class="btn btn-secondary" :disabled="!!sshBusy" @click="removeHost(h)">{{ sshBusy === h.name ? "Removing…" : "Remove" }}</button>
      </SRow>
      <SRow v-if="hosts?.length" label="Remote files" description="Use ssh://name/path in chat. Each operation needs approval. Remote commands run outside the workspace sandbox." />
      <SRow v-if="hosts && !addingHost" label="Add a host">
        <button class="btn btn-secondary" :disabled="!!sshBusy" @click="addingHost = true; sshError = ''">Add host</button>
      </SRow>
      <SRow v-else-if="hosts" label="Add a host" stacked>
        <form class="grid" novalidate @submit.prevent="addHost">
          <label>Name
            <input v-model="sshDraft.name" class="s-input mono" placeholder="build-box" autocomplete="off" spellcheck="false" />
          </label>
          <label>Host name or address
            <input v-model="sshDraft.host" class="s-input mono" placeholder="10.0.0.9" autocomplete="off" spellcheck="false" />
          </label>
          <label>User (optional)
            <input v-model="sshDraft.user" class="s-input mono" placeholder="ubuntu" autocomplete="off" spellcheck="false" />
          </label>
          <label>Port (optional)
            <input v-model="sshDraft.port" class="s-input" inputmode="numeric" placeholder="22" autocomplete="off" />
          </label>
          <label class="wide">Key file (optional)
            <input v-model="sshDraft.key" class="s-input mono" placeholder="~/.ssh/id_ed25519" autocomplete="off" spellcheck="false" />
          </label>
          <p class="s-note wide">Saved for all projects. A Dial host overrides the same name in ~/.ssh/config.</p>
          <p v-if="sshError" role="alert" class="s-note bad wide">{{ sshError }}</p>
          <div class="actions wide">
            <button class="btn btn-secondary" type="button" :disabled="!!sshBusy" @click="addingHost = false">Cancel</button>
            <button class="btn btn-primary" type="submit" :disabled="!!sshBusy">{{ sshBusy ? "Saving…" : "Save host" }}</button>
          </div>
        </form>
      </SRow>
    </SGroup>

    <SGroup title="Model profiles" description="Named model setups from [model_profiles] in your settings. A profile replaces the selected model in this project until you turn it off.">
      <template #aside>
        <button class="btn btn-secondary" :disabled="profileBusy" @click="loadProfiles"><Icon name="refresh" :size="14" /> Refresh</button>
      </template>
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
  <ComputerUseSettings v-if="live && snapshot?.workspace" :key="snapshot.workspace.root" :root="snapshot.workspace.root" />
  <BrowserExtensionSettings v-if="live && snapshot?.workspace" :key="`chrome:${snapshot.workspace.root}`" :root="snapshot.workspace.root" />

  <SGroup title="Collaboration relay" description="Starting the relay doesn’t share a chat. It forwards encrypted rooms until you stop it or quit Dial.">
    <SRow v-if="relayBind" label="Running" :description="`Listening on ${relayBind}`">
      <button class="btn btn-secondary" :disabled="relayBusy" @click="relay('stop')">{{ relayBusy ? "Stopping…" : "Stop" }}</button>
    </SRow>
    <SRow v-else label="Stopped" description="Address to listen on; 127.0.0.1 keeps it on this machine.">
      <input v-model="relayAddress" class="s-input mono" aria-label="Relay address" autocomplete="off" spellcheck="false" />
      <button class="btn btn-secondary" :disabled="relayBusy || !relayAddress.trim()" @click="relay('start')">{{ relayBusy ? "Starting…" : "Start" }}</button>
    </SRow>
    <SRow v-if="relayBind" label="Share from the terminal" description="Set collab.relay_url on the host. Use /collab view for read-only or /collab to allow prompts. Hosts close with /collab stop; guests use /leave." />
    <ErrorNotice v-if="relayError" title="The relay did not respond as expected" :error="relayError" :busy="relayBusy" retry-label="Check again" @retry="relay('status')">
      <button v-if="nextRelayAddress" type="button" class="btn btn-primary" :disabled="relayBusy" @click="useNextRelayPort">Use port {{ nextRelayAddress.split(":").pop() }}</button>
    </ErrorNotice>
  </SGroup>
</template>

<style scoped>
.grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); align-items: start; gap: var(--space-sm-md) var(--space-md); width: 100%; }
.grid label { display: flex; flex-direction: column; gap: var(--space-xs); font-size: var(--text-sm); color: var(--text-muted); }
.grid .wide { grid-column: 1 / -1; }
.grid .actions { display: flex; justify-content: flex-end; gap: var(--space-sm); }
.grid .s-input, .grid .s-select { width: 100%; max-width: 100%; }
.mono { font-family: var(--font-mono); }
.cmd {
  max-width: 260px;
  overflow: hidden;
  font: var(--text-xs) / 1.5 var(--font-mono);
  color: var(--text-muted);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.bad { color: var(--danger); }
</style>
