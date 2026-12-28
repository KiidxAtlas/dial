<script setup lang="ts">
import { computed, ref } from "vue";
import { approvalActionFor } from "../approvalText";
import { ask } from "../confirmation";
import { changeSession, engineCall } from "../engineTools";
import SGroup from "./settings/SGroup.vue";
import SSwitch from "./settings/SSwitch.vue";
import SSegmented from "./settings/SSegmented.vue";
import ProjectToolPage from "./ProjectToolPage.vue";
import { usePendingChanges, useProjectPage, type ProjectPageProps } from "./projectPage";

const props = defineProps<ProjectPageProps>();
const { data, load, page, live, current } = useProjectPage(props, async latest => {
  // Reviewed rows say which rules are saved, so a queued removal can name the exact rule.
  const result = await engineCall("list_permission_rules", props.snap.sessionId ? { review_session: props.snap.sessionId } : {});
  if (latest()) data.value = result;
});
const { waitingChanges, undoChange } = usePendingChanges(props);

interface Rule { saved?: boolean; index: number; effect: string; tool: string; command_prefix?: string[]; paths?: string[]; scope?: string }
const rules = computed<Rule[]>(() => data.value?.rules ?? []);
const EFFECTS = [{ value: "allow", label: "Always allow" }, { value: "deny", label: "Never allow" }];
const ruleEffect = ref("allow");
const ruleTool = ref("bash");
const rulePrefix = ref("");
const rulePaths = ref("");
const rulePersist = ref(true);
const ruleBusy = ref(false);
const words = (text: string) => text.split(/\s+/).filter(Boolean);
const commandRule = computed(() => ruleTool.value.trim() === "bash");
const canAddRule = computed(() => !ruleBusy.value && !!ruleTool.value.trim() && (!commandRule.value || !!rulePrefix.value.trim()));
async function addRule() {
  const tool = ruleTool.value.trim();
  if (!canAddRule.value) return;
  ruleBusy.value = true;
  try {
    const params = {
      effect: ruleEffect.value,
      tool,
      command_prefix: commandRule.value ? words(rulePrefix.value) : [],
      paths: rulePaths.value.split(",").map((p) => p.trim()).filter(Boolean),
      persist: rulePersist.value,
    };
    const adding = changeSession(props.snap, "add_permission_rule", params, "Could not add the rule");
    if (props.snap.turnRunning) {
      // It is listed as waiting; the form is free for the next rule.
      rulePrefix.value = rulePaths.value = "";
      void adding.then(added => { if (added) void load(); });
    } else if (await adding) {
      rulePrefix.value = rulePaths.value = "";
      await load();
    }
  } finally {
    ruleBusy.value = false;
  }
}
async function removeRule(rule: Rule) {
  const { workspace: { root }, sessionId, engineId } = props.snap;
  const reach = rule.saved === false ? "It applies only to this chat." : rule.saved ? "It is also removed from this project's saved rules." : "This may also remove a saved project rule.";
  if (!(await ask(`Remove the ${rule.effect} rule “${ruleLabel(rule)}”? ${reach}`, { title: "Remove rule", kind: "warning", okLabel: "Remove" }))) return;
  if (!current(root) || !live.value || props.snap.sessionId !== sessionId
      || props.snap.engineId !== engineId || !rules.value.includes(rule)) return;
  const { index, saved, effect, tool, command_prefix, paths } = rule;
  const params = saved === undefined ? { index, persist: true }
    : { index, persist: saved, expected: { session_id: props.snap.sessionId, saved, rule: { effect, tool, command_prefix, paths } } };
  await changeSession(props.snap, "remove_permission_rule", params, "Could not remove the rule");
  await load();
}
const sameRule = (a: Partial<Rule>, b: Partial<Rule>) => a.effect === b.effect && a.tool === b.tool && ruleText(a as Rule) === ruleText(b as Rule);
const removingRule = (rule: Rule) => waitingChanges.value.find(({ method, params }) => method === "remove_permission_rule" &&
  params.index === rule.index && (!params.expected || (params.expected.saved === rule.saved && sameRule(params.expected.rule, rule))));
const addingRules = computed(() => waitingChanges.value.filter(c => c.method === "add_permission_rule"));
function ruleText(rule: Rule) {
  const prefix = (rule.command_prefix ?? []).join(" ");
  const paths = (rule.paths ?? []).join(", ");
  if (!rule.tool) return rule.scope ?? "";
  return [rule.tool, prefix, paths && `on ${paths}`].filter(Boolean).join(" ") + (!prefix && !paths ? " (every call)" : "");
}
function ruleLabel(rule: Rule) {
  const action = rule.tool && approvalActionFor(rule.tool);
  return action ? `${action} · ${ruleText(rule)}` : ruleText(rule);
}
</script>

<template>
  <ProjectToolPage which="permissions" v-bind="page">
    <SGroup title="Rules">
      <div v-if="!rules.length && !addingRules.length" class="s-empty">No rules. Dial asks according to the approval mode in the composer.</div>
      <div v-for="r in rules" :key="r.index" class="s-row">
        <span class="s-tag" :class="r.effect === 'deny' ? 'bad' : 'ok'">{{ r.effect === "deny" ? "Never" : "Always" }}</span>
        <span class="grow text mono">{{ ruleLabel(r) }}</span>
        <span class="s-tag">{{ r.saved === undefined ? 'Scope unknown' : r.saved ? 'Saved in this project' : 'This chat only' }}</span>
        <button v-if="removingRule(r)" class="s-link" @click="undoChange(removingRule(r)!)">Removes after this turn · Undo</button>
        <button v-else class="s-link danger" :aria-label="`Remove ${r.effect} rule for ${ruleLabel(r)}`" @click="removeRule(r)">Remove</button>
      </div>
      <div v-for="(c, i) in addingRules" :key="`add:${i}`" class="s-row">
        <span class="s-tag" :class="c.params.effect === 'deny' ? 'bad' : 'ok'">{{ c.params.effect === "deny" ? "Never" : "Always" }}</span>
        <span class="grow text mono">{{ ruleLabel(c.params as Rule) }}</span>
        <button class="s-link" @click="undoChange(c)">Adds after this turn · Undo</button>
      </div>
    </SGroup>
    <SGroup title="Add a rule" description="Use the exact engine permission ID, not a model tool name or action selector. For Shell commands use bash and enter a command prefix. Supported path rules accept comma-separated globs.">
      <form class="s-row stacked" @submit.prevent="addRule">
        <div class="inline">
          <SSegmented v-model="ruleEffect" :options="EFFECTS" label="Rule effect" />
          <input v-model="ruleTool" class="s-input narrow mono" aria-label="Engine permission ID" placeholder="Permission ID, e.g. bash" />
          <input v-if="commandRule" v-model="rulePrefix" class="s-input grow mono" aria-label="Command starts with" placeholder="Command starts with, e.g. npm test" required />
        </div>
        <div class="inline">
          <input v-model="rulePaths" class="s-input grow mono" aria-label="Paths (optional)" placeholder="Paths (optional): src/**, docs/*.md" />
          <label class="opt"><SSwitch v-model="rulePersist" label="Save with this project" /> Save with project</label>
          <button class="btn btn-primary" :disabled="!canAddRule">Add rule</button>
        </div>
      </form>
    </SGroup>
  </ProjectToolPage>
</template>

<style scoped src="./projectPage.css"></style>
