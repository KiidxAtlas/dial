<script setup lang="ts">
import { computed, ref, watch } from "vue";
import LoadingRows from "./LoadingRows.vue";
import ErrorNotice from "./ErrorNotice.vue";
import { ask } from "../confirmation";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { showToast } from "../bridge";
import { applySaved, loadEngineCommands, readable } from "../engineTools";
import { installedPackages, listedSkills, type SkillPackage } from "../skills";
import SGroup from "./settings/SGroup.vue";
import SNumber from "./settings/SNumber.vue";
import SRow from "./settings/SRow.vue";
import SSwitch from "./settings/SSwitch.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { useProjectOperation, useProjectPage, setupCall, type SetupPageProps } from "./projectPage";

const DEFAULT_MAX_HINTS = 3;
const props = defineProps<SetupPageProps>();
/** `null` with no project open: everything here is then for every project. */
const root = computed(() => props.snap.workspace?.root ?? null);
const { data, load, page, loading, current } = useProjectPage(props, async latest => {
  const result = await Promise.all([
    setupCall(root.value, "list_skills"),
    setupCall(root.value, "list_skills", { action: "installed" }),
    setupCall<{ value?: unknown; scope?: string }>(root.value, "get_settings", { key: "skills.max_hints" }),
  ]);
  if (latest()) {
    [data.value, extra.value] = result;
    const saved = result[2];
    maxHints.value = typeof saved?.value === "number" && Number.isInteger(saved.value) ? saved.value : DEFAULT_MAX_HINTS;
    maxHintsScope.value = saved?.scope === "project" || saved?.scope === "global" ? saved.scope : null;
  }
});
const { operation, releaseOperation } = useProjectOperation("skills", root.value, load);
const { busy, error: skillError, phase: skillPhase } = operation;

const extra = ref<any>(null);
const maxHints = ref(DEFAULT_MAX_HINTS);
const maxHintsScope = ref<"project" | "global" | null>(null);
const maxHintsStatus = ref<{ text: string; kind?: "ok" | "warn" | "bad" } | null>(null);
async function saveMaxHints(value: number) {
  if (busy.value || loading.value) return;
  const from = root.value;
  const scope = from === null ? "global" : "project";
  busy.value = "max_hints";
  skillError.value = "";
  maxHintsStatus.value = { text: "Saving…" };
  try {
    await setupCall(from, "set_setting", { key: "skills.max_hints", value, scope });
    if (!current(from)) return;
    maxHints.value = value;
    maxHintsScope.value = scope;
    if (from !== null) await applySaved(from).catch(e => showToast(`Saved, but could not reload the running chat: ${readable(e)}`));
    if (current(from)) maxHintsStatus.value = { text: "Saved", kind: "ok" };
  } catch (e) {
    if (current(from)) {
      maxHintsStatus.value = { text: "Could not save", kind: "bad" };
      skillError.value = `Could not save max skill hints: ${readable(e)}`;
    }
  } finally {
    busy.value = "";
    releaseOperation();
  }
}
async function resetMaxHints() {
  if (busy.value || loading.value || !maxHintsScope.value) return;
  const from = root.value;
  const where = maxHintsScope.value;
  busy.value = "max_hints";
  skillError.value = "";
  maxHintsStatus.value = { text: "Resetting…" };
  try {
    await setupCall(from, "reset_setting", { key: "skills.max_hints", scope: where });
    if (!current(from)) return;
    const saved = await setupCall<{ value?: unknown; scope?: string }>(from, "get_settings", { key: "skills.max_hints" });
    if (!current(from)) return;
    maxHints.value = typeof saved?.value === "number" && Number.isInteger(saved.value) ? saved.value : DEFAULT_MAX_HINTS;
    maxHintsScope.value = saved?.scope === "project" || saved?.scope === "global" ? saved.scope : null;
    if (from !== null) await applySaved(from).catch(e => showToast(`Reset, but could not reload the running chat: ${readable(e)}`));
    if (current(from)) maxHintsStatus.value = { text: "Reset", kind: "ok" };
  } catch (e) {
    if (current(from)) {
      maxHintsStatus.value = { text: "Could not reset", kind: "bad" };
      skillError.value = `Could not reset max skill hints: ${readable(e)}`;
    }
  } finally {
    busy.value = "";
    releaseOperation();
  }
}
const skills = computed(() => listedSkills(data.value?.text ?? ""));
const packages = computed(() => installedPackages(extra.value?.text ?? ""));
const skillFilter = ref("");
const shownSkills = computed(() => {
  const q = skillFilter.value.trim().toLowerCase();
  return q ? skills.value.filter((s) => `${s.name} ${s.description}`.toLowerCase().includes(q)) : skills.value;
});
const installSpec = ref("");
const installDisabled = ref(true);
interface SkillCatalogRow { id: string; title: string; summary: string; tags: string[] }
interface SkillCatalog { rows: SkillCatalogRow[]; message?: string; error?: string | null }
const skillCatalogOpen = ref(false);
const skillCatalog = ref<SkillCatalog | null>(null);
const skillCatalogLoading = ref(false);
const skillCatalogError = ref("");
const skillCatalogFilter = ref("");
const shownCatalogSkills = computed(() => {
  const q = skillCatalogFilter.value.trim().toLowerCase();
  return (skillCatalog.value?.rows ?? []).filter(row =>
    [row.title, row.summary, ...row.tags].some(text => text.toLowerCase().includes(q)));
});
let skillCatalogRequest = 0;
watch(root, () => {
  ++skillCatalogRequest;
  skillError.value = "";
  maxHintsStatus.value = null;
  skillCatalogOpen.value = skillCatalogLoading.value = false;
  skillCatalog.value = null;
  skillCatalogError.value = skillCatalogFilter.value = "";
});
async function browseSkills() {
  skillCatalogOpen.value = true;
  skillCatalogLoading.value = true;
  skillCatalogError.value = "";
  const from = root.value;
  const request = ++skillCatalogRequest;
  const latest = () => request === skillCatalogRequest && current(from);
  try {
    const { catalog } = await setupCall<{ catalog?: SkillCatalog }>(from, "extension_action", {
      intent: { op: "catalog_browse", tab: "Skills", query: "", page: 1 },
    });
    if (!catalog || catalog.error) throw new Error(catalog?.error || "The engine did not return a skill catalog.");
    if (latest()) skillCatalog.value = catalog;
  } catch (e) {
    if (latest()) skillCatalogError.value = readable(e);
  } finally {
    if (latest()) skillCatalogLoading.value = false;
  }
}
/** Where a skill comes from; other origins are names already. */
const originLabel = (origin: string) => origin === "bundled" ? "Comes with Dial" : origin === "project" || origin === "user" ? `For ${scopeLabel(origin)}` : origin;
/** The engine calls the two places a skill can live `project` and `user`. */
const scopeLabel = (scope: string) => scope === "project" ? "this project" : "every project";
type SkillAction = "install" | "import" | "update" | "remove" | "enable" | "disable";
async function changeSkill(action: SkillAction, target = "", pkg?: SkillPackage, listing?: SkillCatalogRow, disabled = false) {
  if (busy.value || loading.value) return;
  const from = root.value, scope = from === null ? "user" : "project";
  const where = from ?? "every project";
  busy.value = listing ? `skill:${listing.id}` : pkg ? `${action}:${pkg.name}` : action;
  skillError.value = "";
  try {
    if (action === "import") {
      const path = await openDialog({ directory: true, multiple: false, title: "Choose a folder of skills to import" });
      if (typeof path !== "string") return;
      target = path;
    }
    if (!target) return;
    const label = action[0].toUpperCase() + action.slice(1);
    const summary = action === "import" ? `Import skills from ${target} into ${where}?`
      : action === "install" ? listing
        ? `Install “${listing.title}” from ${listing.tags[0]} for ${from === null ? "every project" : "this project"}?\n\nSource: ${target}${from === null ? "" : `\nProject: ${from}`}\n\nInstall scripts are not run.`
        : `Install the skill package ${target} ${from === null ? "for" : "in"} ${where}?${disabled ? "\n\nIts skills will be added turned off so you can browse and turn on the ones you want." : ""}`
      : action === "remove" ? `Remove the package “${target}” from ${pkg?.scopes.has("project") ? "this project" : "every project"}? Its bundled skills will no longer be loaded from this copy.`
      : action === "update" ? `Download updates for “${target}” for ${[...(pkg?.scopes ?? [])].map(scopeLabel).join(" and ")}?`
      : "";
    if (summary && !(await ask(summary, { title: `${label} skills`, kind: "warning", okLabel: label }))) return;
    if (!current(from)) return;
    const params = action === "import"
      ? { path: target, scope }
      : action === "install"
        ? { spec: target, scope, ...(disabled ? { disabled: true } : {}) }
        : { name: target };
    skillPhase.value = action === "install" ? "Installing skill package…" : action === "import" ? "Importing skills…"
      : action === "update" ? `Updating ${target}…` : "Saving skill changes…";
    const done = await setupCall<{ text: string }>(from, "skill_action", { ...params, action, confirm: true });
    if (action === "install" && !listing) installSpec.value = "";
    skillPhase.value = "Refreshing installed skills…";
    showToast(done.text);
    if (current(from)) {
      if (from !== null) await applySaved(from).catch(e => showToast(`Skill change saved, but could not reload the running chat: ${readable(e)}`));
      if (!current(from)) return;
      await Promise.all([load(), from !== null && loadEngineCommands(true)]);
      if (current(from) && skillCatalogOpen.value && ["install", "import", "remove"].includes(action)) await browseSkills();
    }
  } catch (e) {
    skillError.value = `Could not ${action} skills: ${readable(e)}`;
    showToast(skillError.value);
  }
  finally { busy.value = skillPhase.value = ""; releaseOperation(); }
}
</script>

<template>
  <ProjectToolPage which="skills" v-bind="page" :busy="busy" :phase="skillPhase">
    <p v-if="skillError" class="bad small" role="alert">{{ skillError }}</p>
    <SGroup title="Browse skills" :description="root === null ? 'No project is open, so skills you add work in every project.' : undefined">
      <div v-if="!skillCatalogOpen" class="s-row">
        <p class="s-desc grow">Find skills from Anthropic, OpenAI, Vercel, and your configured registries.</p>
        <button class="btn btn-secondary" :disabled="!!busy" @click="browseSkills">Browse catalog</button>
      </div>
      <template v-else>
        <div class="s-row">
          <input v-model="skillCatalogFilter" class="s-input grow" aria-label="Search the skill catalog" placeholder="Search by skill, publisher, or task" />
          <button v-if="!skillCatalogError" class="btn btn-secondary" :disabled="skillCatalogLoading || !!busy" @click="browseSkills">Refresh catalog</button>
        </div>
        <LoadingRows v-if="skillCatalogLoading && !shownCatalogSkills.length" label="Loading skill catalog" />
        <ErrorNotice v-if="skillCatalogError" title="Could not load the skill catalog" :error="skillCatalogError" safe="Installed skills are unchanged." :busy="skillCatalogLoading || !!busy" @retry="browseSkills" />
        <p v-if="skillCatalog?.message" class="s-card-pad s-desc">{{ skillCatalog.message }}</p>
        <p v-if="skillCatalog && !shownCatalogSkills.length && !skillCatalogLoading && !skillCatalogError" class="s-empty"><span>No matching skills.</span> <button v-if="skillCatalogFilter" type="button" class="s-link" @click="skillCatalogFilter = ''">Clear search</button></p>
        <div v-for="row in shownCatalogSkills" :key="row.id + ':' + row.title" class="s-row">
          <div class="s-row-text">
            <div class="s-label"><b>{{ row.title }}</b><span class="s-tag">{{ row.tags[0] }}</span></div>
            <p class="s-desc">{{ row.summary }}</p>
          </div>
          <button class="btn btn-secondary" :aria-label="`Install ${row.title}`" :disabled="!!busy || loading || skillCatalogLoading || !!skillCatalogError" @click="changeSkill('install', row.id, undefined, row)">{{ busy === `skill:${row.id}` ? 'Installing…' : 'Install' }}</button>
        </div>
      </template>
    </SGroup>
    <SGroup title="Your skills" description="Dial picks one when it fits your task. To ask for one yourself, start a message with /skill: and its name.">
      <template #aside><input v-model="skillFilter" class="s-input filter" aria-label="Filter skills" placeholder="Filter skills" /></template>
      <div v-if="!shownSkills.length" class="s-empty"><template v-if="skillFilter">No skill matches “{{ skillFilter }}”. <button type="button" class="s-link" @click="skillFilter = ''">Clear filter</button></template><template v-else>No skills yet. Add one from the catalog above.</template></div>
      <div v-for="s in shownSkills" :key="s.name" class="s-row">
        <div class="s-row-text">
          <div class="s-label"><b :title="s.on ? `/skill:${s.name}` : undefined">{{ s.name }}</b><span v-if="s.origin" class="s-tag">{{ originLabel(s.origin) }}</span><span v-if="!s.on" class="s-tag">Off</span></div>
          <p class="s-desc">{{ s.description }}</p>
        </div>
        <SSwitch :model-value="s.on" :label="s.name" :disabled="!!busy || loading" :title="s.on ? 'Turn off' : 'Turn on'" @update:model-value="changeSkill(s.on ? 'disable' : 'enable', s.name)" />
      </div>
    </SGroup>
    <SGroup v-if="packages.length" title="Added packages" description="One package can hold several skills. Updating or removing it affects all of them.">
      <div v-for="pkg in packages" :key="pkg.name" class="s-row">
        <div class="s-row-text">
          <div class="s-label"><b>{{ pkg.name }}</b><span v-for="scope in pkg.scopes" :key="scope" class="s-tag">{{ scopeLabel(scope) }}</span></div>
          <p v-if="[...pkg.skills].join() !== pkg.name" class="s-desc">{{ [...pkg.skills].join(', ') }}</p>
        </div>
        <div class="s-control">
          <button class="s-link" :disabled="!!busy || loading" @click="changeSkill('update', pkg.name, pkg)">{{ busy === `update:${pkg.name}` ? "Updating…" : "Update" }}</button>
          <button class="s-link danger" :disabled="!!busy || loading" @click="changeSkill('remove', pkg.name, pkg)">{{ busy === `remove:${pkg.name}` ? "Removing…" : "Remove" }}</button>
        </div>
      </div>
    </SGroup>
    <SGroup title="Add from a link or folder">
      <form class="s-row" @submit.prevent="changeSkill('install', installSpec.trim(), undefined, undefined, installDisabled)">
        <input v-model="installSpec" class="s-input grow" :disabled="!!busy" aria-label="Skill package to install" placeholder="Paste a git link, or type registry/skill" />
        <button class="btn btn-secondary" :disabled="!installSpec.trim() || !!busy || loading">{{ busy === "install" ? "Installing…" : "Install" }}</button>
        <button type="button" class="btn btn-secondary" :disabled="!!busy || loading" @click="changeSkill('import')">{{ busy === "import" ? "Importing…" : "Import folder…" }}</button>
      </form>
      <div class="s-row">
        <label class="check-row">
          <input v-model="installDisabled" type="checkbox" :disabled="!!busy || loading" />
          <span>Add skills turned off (browse and enable individually)</span>
        </label>
      </div>
    </SGroup>
    <SGroup title="Skill hints">
      <SRow
        label="Max skill hints"
        description="Most enabled skills named in the Skill hint line added to a user message. Set to 0 to disable skill hints."
        hint="skills.max_hints (default 3)"
        :modified="maxHints !== DEFAULT_MAX_HINTS"
        :badge="maxHintsScope ? { label: maxHintsScope === 'project' ? 'This project' : 'Every project' } : null"
        :reset-title="maxHintsScope ? `Reset ${maxHintsScope === 'project' ? 'project' : 'global'} value` : undefined"
        :status="maxHintsStatus"
        @reset="resetMaxHints"
      >
        <SNumber
          :model-value="maxHints"
          label="Max skill hints"
          :min="0"
          :max="10"
          :step="1"
          :integer="true"
          @update:model-value="saveMaxHints"
        />
      </SRow>
    </SGroup>
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
<style scoped>
.filter { width: 200px; }
.check-row { display: inline-flex; align-items: center; gap: 8px; color: var(--fg-2); font-size: var(--fs-sm); cursor: pointer; }
</style>
