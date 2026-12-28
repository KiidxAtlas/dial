<script setup lang="ts">
import { computed, ref, watch } from "vue";
import LoadingRows from "./LoadingRows.vue";
import ErrorNotice from "./ErrorNotice.vue";
import { ask } from "../confirmation";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { showToast } from "../bridge";
import { applySaved, engineCall, loadEngineCommands, readable } from "../engineTools";
import { installedPackages, listedSkills, type SkillPackage } from "../skills";
import SGroup from "./settings/SGroup.vue";
import SSwitch from "./settings/SSwitch.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { useProjectOperation, useProjectPage, type ProjectPageProps } from "./projectPage";

const props = defineProps<ProjectPageProps>();
const { data, load, page, loading, current } = useProjectPage(props, async latest => {
  const result = await Promise.all([engineCall("list_skills"), engineCall("list_skills", { action: "installed" })]);
  if (latest()) [data.value, extra.value] = result;
});
const { operation, releaseOperation } = useProjectOperation("skills", props.snap.workspace.root, load);
const { busy, error: skillError, phase: skillPhase } = operation;

const extra = ref<any>(null);
const skills = computed(() => listedSkills(data.value?.text ?? ""));
const packages = computed(() => installedPackages(extra.value?.text ?? ""));
const skillFilter = ref("");
const shownSkills = computed(() => {
  const q = skillFilter.value.trim().toLowerCase();
  return q ? skills.value.filter((s) => `${s.name} ${s.description}`.toLowerCase().includes(q)) : skills.value;
});
const installSpec = ref("");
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
watch(() => props.snap.workspace.root, () => {
  ++skillCatalogRequest;
  skillError.value = "";
  skillCatalogOpen.value = skillCatalogLoading.value = false;
  skillCatalog.value = null;
  skillCatalogError.value = skillCatalogFilter.value = "";
});
async function browseSkills() {
  skillCatalogOpen.value = true;
  skillCatalogLoading.value = true;
  skillCatalogError.value = "";
  const root = props.snap.workspace.root;
  const request = ++skillCatalogRequest;
  const latest = () => request === skillCatalogRequest && current(root);
  try {
    const { catalog } = await engineCall<{ catalog?: SkillCatalog }>("extension_action", {
      intent: { op: "catalog_browse", tab: "Skills", query: "", page: 1 },
    }, root);
    if (!catalog || catalog.error) throw new Error(catalog?.error || "The engine did not return a skill catalog.");
    if (latest()) skillCatalog.value = catalog;
  } catch (e) {
    if (latest()) skillCatalogError.value = readable(e);
  } finally {
    if (latest()) skillCatalogLoading.value = false;
  }
}
type SkillAction = "install" | "import" | "update" | "remove" | "enable" | "disable";
async function changeSkill(action: SkillAction, target = "", pkg?: SkillPackage, listing?: SkillCatalogRow) {
  if (busy.value || loading.value) return;
  const root = props.snap.workspace.root;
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
    const summary = action === "import" ? `Import skills from ${target} into ${root}?`
      : action === "install" ? listing
        ? `Install “${listing.title}” from ${listing.tags[0]} for this project?\n\nSource: ${target}\nProject: ${root}\n\nInstall scripts are not run.`
        : `Install the skill package ${target} in ${root}?`
      : action === "remove" ? `Remove the ${pkg?.scopes.has("project") ? "project" : "user"}-scope package “${target}”? Its bundled skills will no longer be loaded from this copy.`
      : action === "update" ? `Download updates for “${target}” in ${[...(pkg?.scopes ?? [])].join(" and ")} scope?`
      : "";
    if (summary && !(await ask(summary, { title: `${label} skills`, kind: "warning", okLabel: label }))) return;
    if (!current(root)) return;
    const params = action === "import" ? { path: target, scope: "project" } : action === "install" ? { spec: target, scope: "project" } : { name: target };
    skillPhase.value = action === "install" ? "Installing skill package…" : action === "import" ? "Importing skills…"
      : action === "update" ? `Updating ${target}…` : "Saving skill changes…";
    const done = await engineCall<{ text: string }>("skill_action", { ...params, action, confirm: true }, root);
    if (action === "install" && !listing) installSpec.value = "";
    skillPhase.value = "Refreshing installed skills…";
    showToast(done.text);
    if (current(root)) {
      await applySaved(root).catch(e => showToast(`Skill change saved, but could not reload the running chat: ${readable(e)}`));
      if (!current(root)) return;
      await Promise.all([load(), loadEngineCommands(true)]);
      if (current(root) && skillCatalogOpen.value && ["install", "import", "remove"].includes(action)) await browseSkills();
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
    <SGroup title="Browse skills">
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
    <SGroup title="Add skills">
      <form class="s-row" @submit.prevent="changeSkill('install', installSpec.trim())">
        <input v-model="installSpec" class="s-input grow" :disabled="!!busy" aria-label="Skill package to install" placeholder="Install from a git URL or registry/skill" />
        <button class="btn btn-secondary" :disabled="!installSpec.trim() || !!busy || loading">{{ busy === "install" ? "Installing…" : "Install" }}</button>
        <button type="button" class="btn btn-secondary" :disabled="!!busy || loading" @click="changeSkill('import')">{{ busy === "import" ? "Importing…" : "Import folder…" }}</button>
      </form>
    </SGroup>
    <SGroup title="Installed packages" description="Update affects the whole package. Turn individual skills on or off below.">
      <div v-if="!packages.length" class="s-empty">No skill packages installed. Browse the catalog or add one above.</div>
      <div v-for="pkg in packages" :key="pkg.name" class="s-row">
        <div class="s-row-text">
          <div class="s-label"><b class="mono">{{ pkg.name }}</b><span v-for="scope in pkg.scopes" :key="scope" class="s-tag">{{ scope }}</span></div>
          <p class="s-desc">{{ [...pkg.skills].join(', ') }}</p>
        </div>
        <div class="s-control">
          <button class="s-link" :disabled="!!busy || loading" @click="changeSkill('update', pkg.name, pkg)">{{ busy === `update:${pkg.name}` ? "Updating…" : "Update" }}</button>
          <button class="s-link danger" :disabled="!!busy || loading" @click="changeSkill('remove', pkg.name, pkg)">{{ busy === `remove:${pkg.name}` ? "Removing…" : "Remove" }}</button>
        </div>
      </div>
    </SGroup>
    <SGroup title="Skills in this project" description="Start a chat message with /skill:name followed by your task to request an enabled skill.">
      <template #aside><input v-model="skillFilter" class="s-input filter" aria-label="Filter skills" placeholder="Filter skills" /></template>
      <div v-if="!shownSkills.length" class="s-empty"><template v-if="skillFilter">No skill matches “{{ skillFilter }}”. <button type="button" class="s-link" @click="skillFilter = ''">Clear filter</button></template><template v-else>No skills in this project yet. Install one from the catalog or a git URL above.</template></div>
      <div v-for="s in shownSkills" :key="s.name" class="s-row">
        <div class="s-row-text">
          <div class="s-label"><b class="mono">{{ s.on ? `/skill:${s.name}` : s.name }}</b><span v-if="s.origin" class="s-tag">{{ s.origin }}</span><span v-if="!s.on" class="s-tag">Off</span></div>
          <p class="s-desc">{{ s.description }}</p>
        </div>
        <SSwitch :model-value="s.on" :label="s.name" :disabled="!!busy || loading" :title="s.on ? 'Turn off' : 'Turn on'" @update:model-value="changeSkill(s.on ? 'disable' : 'enable', s.name)" />
      </div>
    </SGroup>
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
<style scoped>
.filter { width: 200px; }
</style>
