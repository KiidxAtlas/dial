<script setup lang="ts">
// Image generation: which model makes images, whether that route works, and the generation
// settings for that model (the terminal's `/image settings`). Reads `image_settings`; the model is
// the `image` role, and per-model values save as one `image.models.<key>` entry.
import { computed, onMounted, ref } from "vue";
import type { OpenSnapshot } from "../types";
import { engine, showToast } from "../bridge";
import { applySaved, engineCall, engineTooOld, readable } from "../engineTools";
import { assignListedRole, unassignRole } from "../roles";
import { imageModelLabel, matchesImageRoute, type ImageModelsChecked, type RoleModel } from "../imageModels";
import { discoverImageModels } from "../imageModelDiscovery";
import { modelRowName } from "../modelName";
import { readinessLabel, roleOffered, roleSelectable, verifyModelRole, withReadiness } from "../roleInventory";
import ModelReadiness from "./ModelReadiness.vue";
import { ui } from "../ui";
import Icon from "./Icon.vue";
import SPage from "./settings/SPage.vue";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";
import SCombo, { type ComboOption } from "./settings/SCombo.vue";
import SNumber from "./settings/SNumber.vue";
import SSegmented from "./settings/SSegmented.vue";

const props = defineProps<{ snap: OpenSnapshot }>();

interface Lora { path: string; scale?: number }
interface Entry { model: string; size?: string; quality?: string; background?: string; moderation?: string; steps?: number; seed?: number; strength?: number; loras?: Lora[]; [key: string]: unknown }
interface Page {
  ok: boolean;
  error?: string;
  model?: string;
  api?: string;
  settings?: string[];
  edits?: boolean;
  key?: string;
  entry?: Entry;
  role: { provider: string; model: string; base_url?: string | null } | null;
  options: { sizes: string[]; qualities: string[]; backgrounds: string[]; moderations: string[]; max_steps: number; lora_scale_limit: number; loras: string[] };
}

const live = computed(() => props.snap.connection.state === "live");
const page = ref<Page | null>(null);
const models = ref<RoleModel[]>([]);
const loading = ref(false);
const checking = ref(false);
const busy = ref(false);
const error = ref("");
const inventoryNotice = ref("");
const verificationError = ref("");
const verifying = ref("");
const checkedSummary = ref<ImageModelsChecked | null>(null);
let autoChecked = false;

async function load(refresh = false) {
  if (!live.value) return;
  loading.value = true;
  if (refresh) checking.value = true;
  error.value = "";
  try {
    const { route, rows, checked, notice } = await discoverImageModels<Page>(props.snap.workspace.root, refresh);
    inventoryNotice.value = notice;
    if (checked) checkedSummary.value = checked;
    page.value = route;
    models.value = rows;
    if (!refresh && !autoChecked && models.value.length === 0) {
      autoChecked = true;
      await load(true);
      return;
    }
  } catch (e) {
    error.value = engineTooOld(e) || /does not call/i.test(readable(e))
      ? "This Dial engine is too old for image settings. Update the engine, then reopen this page."
      : readable(e);
  } finally {
    loading.value = false;
    if (refresh) checking.value = false;
  }
}
onMounted(() => load(false));
const has = (field: string) => !!page.value?.settings?.includes(field);
const entry = computed<Entry>(() => page.value?.entry ?? { model: page.value?.model ?? "" });

// ── Model ──
const key = (provider: string, model: string) => `${provider}\u0000${model}`;
const groups = computed(() => {
  const by = new Map<string, RoleModel[]>();
  for (const m of models.value.filter((row) => roleOffered(row, "image"))) {
    const name = m.provider_label ?? m.provider;
    by.set(name, [...(by.get(name) ?? []), m]);
  }
  return [...by.entries()].sort(([a], [b]) => a.localeCompare(b));
});
const chosen = computed(() => (page.value?.role ? key(page.value.role.provider, page.value.role.model) : ""));
const offList = computed(() => !!page.value?.role && !groups.value.some(([, list]) => list.some((m) => key(m.provider, m.model_id) === chosen.value)));
/** Image generators folded by provider; an assignment no longer offered stays visible. */
const options = computed<ComboOption[]>(() => [
  ...(offList.value && page.value?.role ? [{ value: chosen.value, label: `${shortModel(page.value.role.model)} · ${page.value.role.provider} (not listed)` }] : []),
  ...groups.value.flatMap(([group, list]) => list.map((m) => {
    const state = readinessLabel(m.role_readiness?.image);
    return {
      value: key(m.provider, m.model_id),
      label: imageModelLabel(m, shortModel(m.model_id)),
      group,
      detail: state === "Unverified" ? "Checks when picked" : state || undefined,
    };
  })),
]);
const shortModel = (id: string) => (id.startsWith("/") ? id.split("/").filter(Boolean).slice(-3).join("/") : id);
/** The listing's name for the route's model, else the tail of its id. */
const routeName = computed(() => {
  const id = page.value?.model ?? "";
  return models.value.find((m) => matchesImageRoute(m, page.value ?? undefined))?.label || shortModel(id);
});
const cacheHint = computed(() => {
  if (!inventoryNotice.value) return "Image generators on your providers and downloads. Unchecked ones are verified when picked. Unassigned follows the conversation model when it can generate images.";
  if (checking.value) return "Checking configured providers and caching capable image models…";
  if (!models.value.length) return "No image generators cached yet. Click Check models to probe configured providers.";
  const verified = models.value.filter((m) => m.image_capability_source === "verified").length;
  const candidates = models.value.filter((m) => m.image_capability === "candidate").length;
  const capable = models.value.length - candidates;
  const parts = [`${capable} capable`];
  if (verified) parts.push(`${verified} verified`);
  if (candidates) parts.push(`${candidates} unverified`);
  const base = `Cached across ${groups.value.length} provider${groups.value.length === 1 ? "" : "s"} (${parts.join(", ")}). Unassigned follows the conversation model when it can generate images.`;
  return checkedSummary.value
    ? `${base} Last checked ${checkedSummary.value.providers} providers.`
    : base;
});

async function pickModel(value: string) {
  if (value === chosen.value) return;
  busy.value = true;
  try {
    if (!value) await unassignRole("image", props.snap.workspace.root);
    else {
      const [provider, model] = value.split("\u0000");
      const found = models.value.find((m) => m.provider === provider && m.model_id === model);
      const row = found && await readyToAssign(found);
      if (row) await assignListedRole("image", row, props.snap.workspace.root);
    }
    await load();
  } finally {
    busy.value = false;
  }
}

/** A compatible model not yet checked on its route is verified when picked. */
async function readyToAssign(row: RoleModel): Promise<RoleModel | null> {
  if (roleSelectable(row, "image")) return row;
  if (row.role_readiness?.image?.state !== "unverified") return null;
  const result = await verify(row, true);
  if (!result) return null;
  if (result.state !== "ready") {
    verificationError.value = `${modelRowName(row)} didn't pass the image check${result.detail ? `: ${result.detail}` : "."}`;
    return null;
  }
  return { ...row, role_readiness: { ...row.role_readiness, image: result } };
}

async function verify(row: RoleModel, picking = false) {
  if (loading.value || (busy.value && !picking) || verifying.value) return null;
  const { workspace, engineId, sessionId } = props.snap;
  const here = () => workspace.root === props.snap.workspace.root && engineId === props.snap.engineId && sessionId === props.snap.sessionId;
  verifying.value = key(row.provider, row.model_id);
  verificationError.value = "";
  try {
    const result = await verifyModelRole('image', row, workspace.root);
    if (!result || !here()) return null;
    models.value = withReadiness(models.value, row, 'image', result);
    return result;
  } catch (e) {
    if (here()) verificationError.value = readable(e);
    return null;
  } finally {
    verifying.value = "";
  }
}

// ── Per-model settings ──
async function saveEntry(next: Entry) {
  const p = page.value;
  if (!p?.key) return;
  busy.value = true;
  try {
    const keys = Object.keys(next).filter((k) => k !== "model" && next[k] !== undefined);
    if (keys.length) await engineCall("set_setting", { key: `image.models.${p.key}`, value: next, scope: "global" });
    else await engineCall("reset_setting", { key: `image.models.${p.key}`, scope: "global" });
    await applySaved();
    await load();
  } catch (e) {
    showToast(`Could not save the image setting: ${readable(e)}`);
  } finally {
    busy.value = false;
  }
}
function set(field: keyof Entry, value: unknown) {
  const next: Entry = { ...entry.value };
  if (value === undefined || value === "") delete next[field];
  else next[field] = value;
  return saveEntry(next);
}

const lora = computed(() => entry.value.loras?.[0]);
function setLora(path: string) {
  const rest = entry.value.loras?.slice(1) ?? [];
  return set("loras", path ? [{ path, scale: lora.value?.scale ?? 1 }, ...rest] : rest.length ? rest : undefined);
}
function setLoraScale(scale: number) {
  if (!lora.value) return;
  return set("loras", [{ ...lora.value, scale }, ...(entry.value.loras?.slice(1) ?? [])]);
}

const sizeLabel = (s: string) => (s === "auto" ? "Automatic" : s.replace("x", " × "));
const word = (s: string) => (s === "auto" ? "Automatic" : s[0].toUpperCase() + s.slice(1));

// ── Test ──
const canTest = computed(() => live.value && !!page.value?.ok && !props.snap.turnRunning);
async function test() {
  const accepted = await engine.send(
    "Generate one test image with image_gen: a red lighthouse on a cliff at sunset. Then say where it was saved.",
    [],
    { workspaceRoot: props.snap.workspace.root, sessionId: props.snap.sessionId, engineId: props.snap.engineId },
  );
  if (accepted) ui.settingsOpen = false;
}
</script>

<template>
  <SPage title="Image generation" description="Which model makes images when Dial is asked for one, and how it renders them.">
    <template #actions>
      <button v-if="live" class="btn btn-secondary" :disabled="loading || busy || !!verifying" @click="load(true)">{{ checking ? "Checking…" : "Check models" }}</button>
    </template>

    <div v-if="!live" class="empty">Connect to the Dial engine to change image settings.</div>
    <div v-else-if="error" class="empty bad">{{ error }}</div>
    <template v-else-if="page">
      <SGroup title="Model">
        <div class="status" :class="page.ok ? 'ok' : 'bad'">
          <Icon :name="page.ok ? 'check' : 'cross'" :size="14" />
          <div>
            <b v-if="page.ok">Route configured · {{ page.api }}</b>
            <b v-else>Images can't be made right now</b>
            <p v-if="page.ok" :title="page.model">{{ routeName }}</p>
            <p v-else>{{ page.error }}</p>
          </div>
          <button v-if="page.ok" class="btn btn-secondary" :disabled="!canTest" :title="snap.turnRunning ? 'Wait for the current turn to finish' : 'Ask Dial to make one image in this session'" @click="test">
            Generate a test image
          </button>
        </div>
        <SRow label="Image model" :description="cacheHint">
          <SCombo collapsible :model-value="chosen" :options="options" empty-label="Unassigned" label="Image model"
            :disabled="busy || loading || !!verifying" @update:model-value="pickModel" />
          <template #below-text>
            <p v-if="inventoryNotice" class="s-desc">{{ inventoryNotice }}</p>
            <p v-if="verificationError" class="s-desc bad" role="alert">{{ verificationError }}</p>
            <details v-if="groups.length">
              <summary>Image model status</summary>
              <div v-for="m in groups.flatMap(([, list]) => list)" :key="key(m.provider, m.model_id)" class="s-desc">
                <strong :title="m.model_id">{{ modelRowName(m) }}</strong> · {{ m.provider_label ?? m.provider }}
                <ModelReadiness :model="m" role="image" :disabled="loading || busy || !!verifying"
                  :verifying="verifying === key(m.provider, m.model_id)" @verify="verify(m)" />
              </div>
            </details>
          </template>
        </SRow>
      </SGroup>

      <SGroup v-if="page.ok && page.settings?.length" title="Generation" :description="`Saved for this model only. ${page.api} uses the settings shown; others are kept for other models.`">
        <SRow v-if="has('size')" label="Default size" description="Used when a request doesn't choose a size." :modified="!!entry.size" @reset="set('size', undefined)">
          <select class="s-select" :value="entry.size ?? ''" :disabled="busy" aria-label="Default size" @change="set('size', ($event.target as HTMLSelectElement).value)">
            <option value="">Model default</option>
            <option v-for="s in page.options.sizes" :key="s" :value="s">{{ sizeLabel(s) }}</option>
          </select>
        </SRow>
        <SRow v-if="has('quality')" label="Quality" description="Higher quality costs more and takes longer. gpt-image models take low, medium or high; DALL·E 3 takes standard or HD." :modified="!!entry.quality" @reset="set('quality', undefined)">
          <select class="s-select" :value="entry.quality ?? ''" :disabled="busy" aria-label="Quality" @change="set('quality', ($event.target as HTMLSelectElement).value)">
            <option value="">Model default</option>
            <option v-for="q in page.options.qualities" :key="q" :value="q">{{ word(q) }}</option>
          </select>
        </SRow>
        <SRow v-if="has('background')" label="Background" description="Transparent backgrounds need PNG or WebP output." :modified="!!entry.background" @reset="set('background', undefined)">
          <SSegmented
            :model-value="entry.background ?? 'auto'"
            :options="page.options.backgrounds.map((b) => ({ value: b, label: word(b) }))"
            :label="'Background'"
            @update:model-value="(v: string) => set('background', v === 'auto' ? undefined : v)"
          />
        </SRow>
        <SRow v-if="has('moderation')" label="Moderation" description="How strictly the provider filters content. Its own policy still applies." :modified="!!entry.moderation" @reset="set('moderation', undefined)">
          <SSegmented
            :model-value="entry.moderation ?? 'auto'"
            :options="page.options.moderations.map((m) => ({ value: m, label: word(m) }))"
            :label="'Moderation'"
            @update:model-value="(v: string) => set('moderation', v === 'auto' ? undefined : v)"
          />
        </SRow>
        <SRow v-if="has('steps')" label="Steps" description="Denoising steps per image. Fast and distilled models need few (4–8); more is slower and rarely better for them." :modified="entry.steps != null" @reset="set('steps', undefined)">
          <SSegmented
            :model-value="entry.steps == null ? 'default' : 'set'"
            :options="[{ value: 'default', label: 'Default' }, { value: 'set', label: 'Set' }]"
            label="Steps"
            @update:model-value="(v: string) => set('steps', v === 'set' ? 8 : undefined)"
          />
          <SNumber v-if="entry.steps != null" :model-value="entry.steps" :min="1" :max="page.options.max_steps" integer label="Steps" @update:model-value="(v: number) => set('steps', v)" />
        </SRow>
        <SRow v-if="has('seed')" label="Seed" description="A fixed seed repeats the same image for the same prompt and settings." :modified="entry.seed != null" @reset="set('seed', undefined)">
          <SSegmented
            :model-value="entry.seed == null ? 'random' : 'fixed'"
            :options="[{ value: 'random', label: 'Random' }, { value: 'fixed', label: 'Fixed' }]"
            label="Seed"
            @update:model-value="(v: string) => set('seed', v === 'fixed' ? 42 : undefined)"
          />
          <SNumber v-if="entry.seed != null" :model-value="entry.seed" :min="0" :max="4294967295" integer label="Seed" @update:model-value="(v: number) => set('seed', v)" />
        </SRow>
        <SRow v-if="has('strength') && page.edits" label="Edit strength" description="How far an edit may move from the source image: low stays close, 1.0 repaints freely." :modified="entry.strength != null" @reset="set('strength', undefined)">
          <SNumber :model-value="entry.strength ?? 1" :min="0" :max="1" :step="0.05" label="Edit strength" @update:model-value="(v: number) => set('strength', v)" />
        </SRow>
        <template v-if="has('loras')">
          <SRow label="LoRA" description="An adapter applied to every image, from ~/.mlx-serve/models/loras." :modified="!!lora" @reset="setLora('')">
            <select class="s-select" :value="lora?.path ?? ''" :disabled="busy || (!page.options.loras.length && !lora)" aria-label="LoRA" @change="setLora(($event.target as HTMLSelectElement).value)">
              <option value="">{{ page.options.loras.length || lora ? "None" : "None installed" }}</option>
              <option v-if="lora && !page.options.loras.includes(lora.path)" :value="lora.path">{{ lora.path }}</option>
              <option v-for="l in page.options.loras" :key="l" :value="l">{{ l }}</option>
            </select>
          </SRow>
          <SRow v-if="lora" label="LoRA strength" description="1.0 is full strength.">
            <SNumber :model-value="lora.scale ?? 1" :min="-page.options.lora_scale_limit" :max="page.options.lora_scale_limit" :step="0.05" label="LoRA strength" @update:model-value="setLoraScale" />
          </SRow>
          <p v-if="(entry.loras?.length ?? 0) > 1" class="note">{{ entry.loras!.length - 1 }} more LoRA{{ entry.loras!.length > 2 ? "s are" : " is" }} stacked after this one; edit them in the terminal with /image settings.</p>
        </template>
      </SGroup>
    </template>
    <div v-else-if="loading" class="empty">Loading…</div>
  </SPage>
</template>

<style scoped>
.status {
  display: flex;
  align-items: flex-start;
  gap: var(--space-sm-md);
  padding: var(--space-md) var(--space-md-lg);
  border-bottom: 1px solid var(--border);
}
.status > svg {
  flex: none;
  margin-top: var(--space-xxs);
}
.status > div {
  flex: 1;
  min-width: 0;
}
.status b {
  font-size: var(--text-base);
  font-weight: 600;
}
.status p {
  margin-top: var(--space-xxs);
  font-size: 12px;
  color: var(--text-muted);
  overflow-wrap: anywhere;
}
.status.ok > svg {
  color: var(--success, #2f9e5b);
}
.status.bad > svg,
.status.bad b {
  color: var(--danger);
}
.note {
  padding: var(--space-sm) var(--space-md-lg) var(--space-md);
  font-size: 12px;
  color: var(--text-faint);
}
.empty {
  padding: var(--space-xl) 0;
  color: var(--text-muted);
}
.empty.bad {
  color: var(--danger);
}
</style>
