<script setup lang="ts">
// The model new chats start with, chosen without a project. An open project uses the model picker.
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { readable } from "../engineTools";
import { friendlyModelName, providerName } from "../modelName";
import type { ListedReply } from "../providerEndpoint";
import { toolsCall } from "../setupTools";
import SGroup from "./settings/SGroup.vue";
import SRow from "./settings/SRow.vue";

/** `prefer` is the provider just connected; its models come first. `auto` lists them straight away
 *  when nothing is chosen; a custom endpoint alone may still be waiting for its key. */
const props = defineProps<{ prefer: string; auto: boolean; list: () => Promise<ListedReply> }>();
interface Choice { provider: string; id: string; name: string; from: string }
const FIRST = 6;
const saved = ref<{ provider: string; id: string } | null>(null);
const choices = ref<Choice[] | null>(null);
const loading = ref(false), saving = ref(false), error = ref(""), query = ref("");
let mounted = true;
onBeforeUnmount(() => { mounted = false; });

const savedText = computed(() => saved.value?.id ? `${friendlyModelName(saved.value.id)}${saved.value.provider ? ` · ${providerName(saved.value.provider)}` : ""}` : "Not chosen yet.");
const matches = computed(() => {
  const words = query.value.toLowerCase().split(/\s+/).filter(Boolean);
  return (choices.value ?? []).filter(c => words.every(word => `${c.name} ${c.id} ${c.from}`.toLowerCase().includes(word)))
    .sort((a, b) => Number(b.provider === props.prefer) - Number(a.provider === props.prefer));
});

async function browse() {
  if (loading.value) return;
  loading.value = true;
  error.value = "";
  try {
    const reply = await props.list();
    // A row known only from Dial's bundled catalog may need an account the user does not have.
    choices.value = (reply.models ?? []).flatMap(m => m.provider && m.model_id && m.sources?.some(source => source !== "catalog")
      ? [{ provider: m.provider, id: m.model_id, name: friendlyModelName(m.label || m.model_id), from: providerName(m.provider) }] : []);
  } catch (e) { error.value = `Could not list models: ${readable(e)}`; }
  finally { loading.value = false; }
}
async function choose(choice: Choice) {
  if (saving.value) return;
  saving.value = true;
  error.value = "";
  try {
    await toolsCall("set_settings", { values: { provider: choice.provider, model: choice.id }, scope: "global" });
    saved.value = choice;
    choices.value = null;
    query.value = "";
  } catch (e) { error.value = `Could not save the model: ${readable(e)}`; }
  finally { saving.value = false; }
}
onMounted(async () => {
  try {
    const [provider, model] = await Promise.all(["provider", "model"].map(key => toolsCall<{ value?: unknown }>("get_settings", { key })));
    if (!mounted) return;
    const text = (value: unknown) => typeof value === "string" ? value : "";
    saved.value = { provider: text(provider?.value), id: text(model?.value) };
    if (!saved.value.id && props.auto) await browse();
  } catch (e) { if (mounted) error.value = readable(e); }
});
</script>

<template>
  <SGroup title="Model for new chats">
    <SRow label="Default model" :description="loading ? 'Loading the models you can use…' : savedText" :status="saved?.id ? { text: 'Ready', kind: 'ok' } : null">
      <button v-if="choices && saved?.id" class="btn btn-secondary" @click="choices = null">Cancel</button>
      <button v-else-if="!choices" class="btn btn-secondary" :disabled="loading" @click="browse">{{ loading ? "Loading…" : saved?.id ? "Change model" : "Choose a model" }}</button>
    </SRow>
    <template v-if="choices">
      <div v-if="choices.length > FIRST" class="s-card-pad">
        <input v-model="query" type="search" class="s-input search" aria-label="Search models" :placeholder="`Search ${choices.length} models`" autocomplete="off" spellcheck="false" />
      </div>
      <SRow v-for="c in matches.slice(0, FIRST)" :key="`${c.provider}/${c.id}`" :label="c.name" :description="c.from" :hint="`${c.provider}/${c.id}`">
        <button class="btn btn-secondary" :disabled="saving" :aria-label="`Use ${c.name} from ${c.from}`" @click="choose(c)">Use</button>
      </SRow>
      <SRow v-if="!matches.length" :label="choices.length ? 'No model matches' : 'No models found'" :description="choices.length ? 'Try a shorter name.' : 'Check the connection above, then try again.'">
        <button v-if="!choices.length" class="btn btn-secondary" :disabled="loading" @click="browse">Try again</button>
      </SRow>
      <p v-else-if="matches.length > FIRST" class="s-note more">{{ matches.length - FIRST }} more. Search to narrow the list.</p>
    </template>
    <template v-if="error" #after><p role="alert" class="s-note s-note-error">{{ error }}</p></template>
  </SGroup>
</template>

<style scoped>
.search { width: 100%; }
.more { padding: var(--space-sm) var(--space-md); }
</style>
