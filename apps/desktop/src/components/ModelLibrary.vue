<script lang="ts">
// Helper setup and download dispatch can outlive this settings page. A remounted
// library must stay locked and resume polling when dispatch completes.
import { ref } from 'vue';
import LoadingRows from './LoadingRows.vue';
import Icon from './Icon.vue';
const preparing = ref('');
const setupMessage = ref('');
const failedStart = ref<{ repo: string; bytes: number; file?: string; message: string } | null>(null);
/** The shared tag colour for how a model fits in memory. */
const FIT_TAG = { fits: 'ok', tight: 'warn', wont: 'bad' } as const;
</script>
<script setup lang="ts">
import { computed, onMounted, onBeforeUnmount, watch } from "vue";
import { vRadioGroup } from './settings/radioGroup';
import { ask } from "../confirmation";
import catalog from "../modelLibrary.json";
import { formatModelBytes as size } from "../modelDownloadProgress";
import { transfer as status, progress, pollError, pending, startTransfer, cancelTransfer, cancelError, refreshTransfer } from "../modelTransfer";
import { hubDownloadOptions, weightFit as fitFor } from "../hubSizes";
import {
  engine,
  modelDownloads,
  modelHelper,
  runtimeSetup,
  runtimeProgress,
  openExternal,
  showToast,
  snapshot,
  type CachedModel,
  type CachedModelFile,
  type DownloadStatus,
  type HubFile,
  type HubModel,
  type HubSort,
  models,
} from "../bridge";
import { MODEL_LIBRARY_SECTIONS, ui } from "../ui";
import { capabilitySetup, checkCapabilities } from "../capabilitySetup";
import { engineName, inferenceEngines, sourceBuildEngines } from "../conversationModelChoice";
import { embeddingSetup, discoverEmbeddingModels, embeddingCatalog, isOllamaModelListed, setupEmbeddingModel, type EmbeddingModel } from "../embeddingModels";
import { readable } from "../engineTools";
import { assignDecisionModel, assignListedRole, listDecisionModels, type DecisionModel } from "../roles";
import { libraryRoleOffered } from "../roleInventory";
import { discoverImageModels } from "../imageModelDiscovery";
import { displayModelName, modelRowName } from "../modelName";
import { isCurrentConversationModel } from "../conversationModelChoice";
import { chatForModel, downloadedRow, recommendedModel, recommendedSetup, setUpRecommended, type SuggestedModel } from "../recommendedModel";
import AvailableModels from "./AvailableModels.vue";
import SetupProgress from "./SetupProgress.vue";
const props = defineProps<{ preview: boolean }>();
const query = ref(""),
  format = ref("All"),
  error = ref("");
const retry = computed(
  () =>
    failedStart.value ??
    (status.value?.retryable
      ? {
          repo: status.value.repo,
          bytes: status.value.expectedBytes,
          file: status.value.file ?? undefined,
        }
      : null),
);
const settingUp = computed(() => !!modelHelper.value);
const downloadBusy = computed(() => props.preview || pending.value || settingUp.value || !!status.value?.running);
const helperMeter = computed(() => {
  const event = modelHelper.value;
  if (event?.phase !== 'download') return null;
  const { receivedBytes, totalBytes } = event;
  if (!totalBytes) return { percent: undefined, detail: `${size(receivedBytes)} received` };
  const percent = Math.min(100, Math.floor(receivedBytes * 100 / totalBytes));
  return { percent, detail: `${percent}% · ${size(receivedBytes)} of ${size(totalBytes)} received` };
});
const activity = ref<HTMLElement | null>(null);
// Hub and quant actions can be several screens below the meter.
watch(activity, panel => {
  if (settingUp.value || preparing.value || status.value?.running) panel?.scrollIntoView({ block: 'nearest' });
}, { flush: 'post' });
async function setupDownloads() {
  if (downloadBusy.value) return;
  setupMessage.value = '';
  try {
    if (await modelDownloads.setup()) {
      setupMessage.value = 'Model downloads are ready. Choose a model to download.';
      error.value = '';
    }
  } catch (e) {
    setupMessage.value = `Model helper setup failed. Check your connection and disk space, then try again. ${readable(e)}`;
  }
}
const cached = ref<CachedModel[] | null>(null);
const cacheError = ref("");
let cacheVersion = 0;
const matches = (text: string) =>
  text.toLowerCase().includes(query.value.trim().toLowerCase());
const showGlimmer = computed(() => format.value === 'All' && matches('Muse Glimmer 1.5 Muse Inference muse-glimmer muse-inference'));
const glimmerNotice = ref('');
const glimmerError = ref('');
const glimmerProgress = computed(() => runtimeSetup.value === 'muse-inference' ? 'Setting up Muse Inference…'
  : runtimeSetup.value === 'muse-glimmer' ? 'Downloading Muse Glimmer 1.5…' : '');
async function downloadGlimmer() {
  if (downloadBusy.value || runtimeSetup.value) return;
  glimmerNotice.value = glimmerError.value = '';
  const root = snapshot.value?.workspace?.root;
  const engineId = snapshot.value?.engineId;
  try {
    if (!await engine.setupRuntime('muse-inference')) {
      glimmerNotice.value = 'Muse Inference setup stopped.';
      return;
    }
    if (!mounted || section.value !== 'Language models' || snapshot.value?.workspace?.root !== root || snapshot.value?.engineId !== engineId) return;
    if (!await engine.setupRuntime('muse-glimmer')) {
      glimmerNotice.value = 'Glimmer download stopped. Muse Inference is installed.';
      return;
    }
    inventoryRevision.value++;
    glimmerNotice.value = 'Glimmer is installed. Choose it from the on-device model picker.';
    await engine.refreshModels();
  } catch (e) {
    glimmerError.value = readable(e);
  }
}
const results = computed(() =>
  catalog
    .filter(
      (m) =>
        (snapshot.value?.appleSilicon ||
          !(m.requiresAppleSilicon || m.format === "MLX")) &&
        (format.value === "All" || format.value === m.format) &&
        matches(m.repo + " " + m.description + " " + m.name) &&
        m.repo !== recommended.value?.repo,
    )
    .sort((a, b) => a.bytes - b.bytes),
);
const downloaded = computed(() =>
  (cached.value ?? []).filter(
    (m) => matches(m.repo) || m.files.some((f) => matches(f.path)),
  ),
);
const isCached = (repo: string) => !!cached.value?.some((m) => m.repo === repo);
const suggestedCached = (m: (typeof catalog)[number]) =>
  m.file
    ? [m.file, ...(m.companions ?? [])].every((file) =>
        cached.value?.some(
          (r) =>
            r.repo === m.repo &&
            r.files.some((f) => f.path === file && f.revision === m.revision),
        ),
      )
    : isCached(m.repo);
async function loadCached() {
  if (props.preview) return;
  const id = ++cacheVersion;
  try {
    const list = await modelDownloads.cached();
    if (mounted && id === cacheVersion) {
      cached.value = list;
      cacheError.value = "";
    }
  } catch (e) {
    if (mounted && id === cacheVersion) {
      cached.value = null;
      cacheError.value = String(e);
    }
  }
}
const elapsed = (s: number) =>
  s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`;
const count = (n: number) =>
  n >= 1e6
    ? `${(n / 1e6).toFixed(1)}M`
    : n >= 1e3
      ? `${Math.round(n / 1e3)}k`
      : String(n);
// The engine reports RAM once a local model is active; until then ask the host directly.
const hostRam = ref<number | null>(null);
const systemRam = computed(
  () => snapshot.value?.model?.systemMemoryBytes ?? hostRam.value,
);
const weightFit = (bytes: number) => fitFor(bytes, systemRam.value);
/** Shown until the user searches; the list below then includes it as an ordinary match. */
const recommended = computed(() => query.value.trim() || format.value !== "All" ? null
  : recommendedModel(catalog as SuggestedModel[], !!snapshot.value?.appleSilicon, systemRam.value));
const recommendedCached = computed(() => !!recommended.value && suggestedCached(recommended.value as (typeof catalog)[number]));
const recommendedInUse = computed(() => {
  const row = recommended.value && downloadedRow(recommended.value, models.value);
  return !!row && isCurrentConversationModel(row, chatForModel()?.model);
});
const recommendedAction = computed(() => {
  const phase = recommendedSetup.repo === recommended.value?.repo ? recommendedSetup.phase : '';
  if (phase) return phase === "download" ? "Downloading…" : "Setting up…";
  if (recommendedCached.value) return "Use in this chat";
  return chatForModel() ? "Download & use" : "Download";
});
const chatSetupBusy = computed(() => downloadBusy.value || !!runtimeSetup.value || !!recommendedSetup.phase);
const canUseChat = computed(() => !props.preview && section.value === 'Language models' && !!chatForModel());
function setUp(model: SuggestedModel, cached = false) {
  const useIt = !!chatForModel();
  void setUpRecommended(model, cached ? null
    : () => downloadHub(model.repo, model.bytes, model.file ?? undefined, undefined, useIt ? 'chat' : ''));
}
function canUseHub(repo: string, file?: string) {
  // Hub updates do not identify the new snapshot revision. Never switch to an older cached copy.
  return canUseChat.value && cached.value && !cached.value.some(m =>
    m.repo === repo && (!file || m.files.some(f => f.path === file)));
}
function setUpHub(repo: string, bytes: number, file?: string) {
  if (!canUseHub(repo, file)) return;
  const pinned = catalog.find(m => m.repo === repo && m.file === (file ?? null));
  const model = { name: file || repo, repo, file: file ?? null, revision: pinned?.revision };
  void setUpRecommended(model, () => downloadHub(repo, bytes, file, undefined, 'chat'));
}
// The shared library query also searches the Hub while browsing language models.
const hubFormat = ref<"MLX" | "GGUF">(
    snapshot.value?.appleSilicon ? "MLX" : "GGUF",
  );
const hubSort = ref<HubSort>("downloads");
const SORTS: { value: HubSort; label: string }[] = [
  { value: "downloads", label: "Most downloaded" },
  { value: "trending", label: "Trending" },
  { value: "likes", label: "Most liked" },
  { value: "recent", label: "Recently updated" },
];
const section = computed(() => ui.modelLibrarySection);
/** Most people need only these; the rest sit under More. */
const COMMON_SECTIONS = MODEL_LIBRARY_SECTIONS.slice(0, 2);
const EXPERT_SECTIONS = MODEL_LIBRARY_SECTIONS.slice(2);
const expert = computed(() => EXPERT_SECTIONS.includes(section.value));
const sectionLabel = (s: string) => s === "Language models" ? "Chat models" : s;
const images = computed(() => section.value === "Image models");
const embeddings = computed(() => section.value === "Embedding models");
const decisions = computed(() => section.value === "Decision models");
const modelRoleRoot = computed(() =>
  !props.preview && snapshot.value?.connection.state === "live" ? snapshot.value.workspace?.root : undefined,
);
const embeddingRoot = modelRoleRoot;
const roleEngineId = computed(() => snapshot.value?.engineId);
const roleSessionId = computed(() => snapshot.value?.sessionId);
const engines = computed(() => section.value === 'Inference engines');
const engineNotice = ref('');
const engineError = ref('');
const engineBusy = computed(() => downloadBusy.value || !!runtimeSetup.value || capabilitySetup.loading || !!capabilitySetup.installing);
const engineRows = computed(() => inferenceEngines.map(({ id, recipe = id, detail }) => {
  const name = engineName(id);
  const capability = capabilitySetup.report?.capabilities.find(c => c.id === recipe);
  const build = sourceBuildEngines.has(id);
  // Desktop builds these two itself, even when doctor only offers manual setup.
  const blocker = build ? (id === 'atomic' && !snapshot.value?.appleSilicon ||
    id === 'ik-llama' && snapshot.value?.platform === 'windows' ? 'Not available on this computer.' : '')
    : capability?.setupBlocker;
  return { id, name, detail, installed: capability?.installed, blocker, action: build ? 'Build' : 'Download' };
}).filter(row => matches(`${row.name} ${row.id} ${row.detail}`)));

watch([engines, roleEngineId], ([shown]) => {
  engineNotice.value = engineError.value = '';
  if (shown && !props.preview) void checkCapabilities(true);
}, { immediate: true });

async function installEngine(id: string) {
  if (engineBusy.value) return;
  engineNotice.value = engineError.value = '';
  const initial = snapshot.value;
  const current = () => mounted && engines.value && roleEngineId.value === initial?.engineId;
  try {
    if (!await engine.setupRuntime(id)) {
      if (current()) engineNotice.value = `${engineName(id)} setup stopped.`;
      return;
    }
    await checkCapabilities(true);
    if (!current()) return;
    engineNotice.value = `${engineName(id)} setup finished. Your model hasn’t changed.`;
    if (initial?.connection.state === 'live' && initial.workspace && initial.workspace.root === modelRoleRoot.value && initial.sessionId === roleSessionId.value) {
      await engine.refreshModels({ ...initial, workspace: initial.workspace });
    }
  } catch (e) {
    if (current()) engineError.value = readable(e);
  }
}
const decisionRows = ref<DecisionModel[]>([]);
const decisionLoading = ref(false);
const decisionError = ref("");
const decisionNotice = ref("");
const decisionBusy = ref(false);
const embeddingNotice = ref('');
let decisionVersion = 0;
const availableDecisions = computed(() => decisionRows.value.filter(model => libraryRoleOffered(model, 'decision')));
const decisionPicked = computed(() => decisionRows.value.some(m => m.current));
const visibleDecisions = computed(() => {
  return availableDecisions.value.filter(m => matches(`${m.label} ${m.model_id} ${m.provider_label ?? m.provider}`))
    .sort((a, b) => Number(!!b.decision_service) - Number(!!a.decision_service));
});
async function loadDecisions(refresh = false) {
  const root = modelRoleRoot.value;
  if (!root) return;
  const request = ++decisionVersion;
  const here = () => mounted && request === decisionVersion && modelRoleRoot.value === root;
  decisionLoading.value = true;
  decisionError.value = "";
  try {
    const { rows, notice } = await listDecisionModels(refresh, root);
    if (here()) {
      decisionRows.value = rows;
      decisionNotice.value = notice;
    }
  } catch (e) {
    if (here()) decisionError.value = readable(e);
  } finally {
    if (here()) decisionLoading.value = false;
  }
}
async function useDecision(model: DecisionModel) {
  const root = modelRoleRoot.value;
  if (!root || decisionBusy.value) return;
  const version = decisionVersion;
  const here = () => mounted && modelRoleRoot.value === root && version === decisionVersion;
  decisionBusy.value = true;
  decisionError.value = '';
  try {
    if (libraryRoleOffered(model, 'decision') && await assignDecisionModel(model, null, root) && here()) await loadDecisions();
  } catch (e) {
    if (here()) decisionError.value = readable(e);
  } finally {
    decisionBusy.value = false;
  }
}
const embeddingRows = ref<EmbeddingModel[]>([]);
const embeddingLoading = ref(false);
const embeddingError = ref("");
const embeddingBusy = ref("");
const embeddingResult = ref("");
let embeddingVersion = 0;
const offeredEmbeddings = computed(() => embeddingRows.value.filter(model => libraryRoleOffered(model, 'embedding')));
const availableEmbeddings = computed(() => offeredEmbeddings.value.filter((m) => matches(`${m.model_id} ${m.label} ${m.provider_label}`)));
const suggestedEmbeddings = computed(() => embeddingCatalog.filter((m) =>
  matches(`${m.name} ${m.description} Ollama`) && !isOllamaModelListed(m.name, embeddingRows.value),
));
async function loadEmbeddings(refresh = false) {
  const root = embeddingRoot.value;
  if (!root) return;
  const request = ++embeddingVersion;
  embeddingLoading.value = true;
  embeddingError.value = "";
  try {
    const { rows, notice } = await discoverEmbeddingModels(refresh, root);
    if (mounted && request === embeddingVersion) {
      embeddingRows.value = rows;
      embeddingNotice.value = notice;
    }
  } catch (e) {
    if (mounted && request === embeddingVersion) embeddingError.value = readable(e);
  } finally {
    if (request === embeddingVersion) embeddingLoading.value = false;
  }
}
const embeddingKey = (m: EmbeddingModel) => `${m.provider}/${m.model_id}`;
async function embeddingAction(key: string, run: (root: string, here: () => boolean) => Promise<void>) {
  const root = embeddingRoot.value;
  const { sessionId, engineId } = snapshot.value ?? {};
  const here = () => mounted && embeddingRoot.value === root && roleSessionId.value === sessionId && roleEngineId.value === engineId;
  if (!root || embeddingBusy.value || embeddingSetup.name) return;
  embeddingBusy.value = key;
  embeddingResult.value = "";
  embeddingError.value = "";
  try {
    await run(root, here);
  } catch (e) {
    if (here()) embeddingError.value = readable(e);
  } finally {
    embeddingBusy.value = "";
  }
}
function downloadEmbedding(name: string) {
  return embeddingAction(name, async (root, here) => {
    const result = await setupEmbeddingModel(name, root);
    if (!result || !here()) return;
    embeddingResult.value = result;
    await loadEmbeddings(true);
  });
}
function useEmbedding(model: EmbeddingModel) {
  return embeddingAction(embeddingKey(model), async (root, here) => {
    const version = embeddingVersion;
    const stillCurrent = () => here() && version === embeddingVersion;
    if (libraryRoleOffered(model, 'embedding') && await assignListedRole('embedding', model, root) && stillCurrent()) await loadEmbeddings();
  });
}
// Offer the SDXL repository with the Diffusers safetensors layout the engine can load.
const imagePicks = ["stabilityai/sdxl-turbo"];
interface ImageInstall {
  repo: string;
  root: string;
  ready: boolean;
  activating: boolean;
}
const imageInstall = ref<ImageInstall | null>(null);
const suggestedImages = computed(() => imagePicks.filter(matches));
const imageInstallResult = ref('');
const imageTurnRunning = computed(() => !!snapshot.value?.turnRunning);
watch([images, modelRoleRoot, roleEngineId, roleSessionId], () => {
  // A transfer can continue globally, but approval to use it belongs to this view and chat.
  imageInstall.value = null;
  imageInstallResult.value = '';
}, { flush: 'sync' });
watch(imageTurnRunning, running => {
  if (!running && imageInstall.value?.ready) void activateImage(imageInstall.value);
});
async function installImage(repo: string, cached = false) {
  const root = modelRoleRoot.value;
  if (!root || downloadBusy.value || runtimeSetup.value || imageInstall.value) return;
  imageInstallResult.value = '';
  error.value = '';
  imageInstall.value = { repo, root, ready: false, activating: false };
  const install = imageInstall.value;
  if (!cached) { await downloadHub(repo, 0, undefined, install); return; }
  if (!await ask(`Use ${repo} for the image role? Any required runtime installation asks separately.`, { title: 'Use downloaded image model?', okLabel: 'Use model' })) {
    if (imageInstall.value === install) imageInstall.value = null;
    return;
  }
  await activateImage(install);
}

function finishImageDownload(install: ImageInstall, done: DownloadStatus) {
  if (imageInstall.value !== install) return;
  if (done.repo !== install.repo || !done.completed) imageInstall.value = null;
  else void activateImage(install);
}

async function activateImage(install: ImageInstall) {
  const stillHere = () => mounted && imageInstall.value === install;
  if (!stillHere() || install.activating) return;
  install.ready = true;
  if (imageTurnRunning.value) return;
  install.activating = true;
  let retryWhenIdle = false;
  try {
    if (!await engine.setupRuntime('sd-cpp') || !stillHere()) return;
    if (imageTurnRunning.value) { retryWhenIdle = true; return; }
    const { repo, root } = install;
    const { rows, warning } = await discoverImageModels(root, true);
    if (!stillHere()) return;
    if (imageTurnRunning.value) { retryWhenIdle = true; return; }
    const model = rows.find(row => row.provider === 'mlx' && row.label === repo && row.sources?.includes('local') && libraryRoleOffered(row, 'image'));
    if (!model) throw new Error(warning || 'The downloaded checkpoint is not usable by this engine.');
    if (await assignListedRole('image', model, root) && stillHere()) {
      imageInstallResult.value = `${repo} is now assigned to the image role.`;
    }
  } catch (e) {
    if (stillHere()) error.value = `Could not use ${install.repo}: ${readable(e)}`;
  } finally {
    install.activating = false;
    if (stillHere() && !retryWhenIdle) imageInstall.value = null;
    inventoryRevision.value++;
  }
}

const hubShown = computed(() => online.value && !hubError.value);
const hubRows = computed(() => hubShown.value ? hub.value : null);
// File lists (and so download sizes) per repo, fetched a few at a time after each search. A lookup
// that failed is marked so its row can say so, and is tried again whenever its repo is listed again.
const sizes = ref<Record<string, HubFile[] | "error">>({});
let sizeQueue: string[] = [],
  sizeWorkers = 0;
function queueSizes(ids: string[]) {
  sizeQueue = ids.filter((id) => !Array.isArray(sizes.value[id]));
  for (const id of sizeQueue) delete sizes.value[id];
  while (sizeWorkers < 4 && sizeWorkers < sizeQueue.length) void sizeWorker();
}
async function sizeWorker() {
  sizeWorkers++;
  try {
    for (let id = sizeQueue.shift(); id && mounted; id = sizeQueue.shift()) {
      if (Array.isArray(sizes.value[id])) continue;
      try {
        const files = await modelDownloads.files(id);
        if (mounted) sizes.value[id] = files;
      } catch {
        // A file list opened by hand meanwhile wins over this failure.
        if (mounted && !Array.isArray(sizes.value[id])) sizes.value[id] = "error";
      }
    }
  } finally {
    sizeWorkers--;
  }
}
const ggufMode = computed(() => hubFormat.value === "GGUF");
const hubViewRows = computed(() =>
  (hubRows.value ?? []).map((model) => {
    const files = sizes.value[model.id];
    const options = Array.isArray(files)
      ? hubDownloadOptions(files, ggufMode.value, systemRam.value)
      : null;
    return {
      model,
      pick: options?.pick ?? null,
      fit: options?.fit ?? null,
      quantCount: options?.quantCount ?? 0,
      summary:
        options?.summary ??
        (files === "error"
          ? "Couldn’t load the size. Open Files to try again."
          : hubShown.value
            ? "Checking size…"
            : null),
    };
  }),
);
const params = (n: number) =>
  n >= 1e9
    ? `${(n / 1e9).toFixed(n < 1e10 ? 1 : 0)}B params`
    : `${Math.round(n / 1e6)}M params`;
const updatedOn = (iso: string) => {
  const d = new Date(iso);
  return isNaN(+d)
    ? ""
    : `updated ${d.toLocaleDateString(undefined, { year: "numeric", month: "short" })}`;
};
function rowFacts(m: HubModel) {
  return [
    hubShown.value
      ? `${count(m.downloads)} downloads · ${count(m.likes)} likes`
      : "",
    m.params ? params(m.params) : "",
    m.contextLength ? `${count(m.contextLength)} context` : "",
    m.lastModified ? updatedOn(m.lastModified) : "",
    m.pipeline_tag ?? "",
    isCached(m.id) ? "in your cache" : "",
  ]
    .filter(Boolean)
    .join(" · ");
}
watch(section, (next, previous) => {
  if (next === previous) return;
  online.value = false;
  ++hubVersion;
  clearTimeout(typing);
  // Sizes still queued belong to the results being left.
  sizeQueue = [];
  query.value = "";
  hub.value = null;
  opened.value = null;
  hubError.value = "";
  hubBusy.value = false;
  if (!props.preview && next === "Language models") void searchHub();
}, { flush: "sync" });
const hub = ref<HubModel[] | null>(null),
  hubBusy = ref(false),
  hubError = ref("");
const online = ref(false);
const opened = ref<{
  repo: string;
  files: HubFile[] | null;
  error: string;
} | null>(null);
let hubVersion = 0;
async function searchHub() {
  if (props.preview) return;
  clearTimeout(typing);
  online.value = true;
  const id = ++hubVersion;
  hubBusy.value = true;
  hubError.value = "";
  hub.value = null;
  opened.value = null;
  sizeQueue = [];
  try {
    const found = await modelDownloads.search(
      query.value,
      hubFormat.value,
      hubSort.value,
    );
    if (mounted && id === hubVersion) {
      hub.value = found;
      queueSizes(found.map((m) => m.id));
    }
  } catch (e) {
    if (mounted && id === hubVersion) {
      hubError.value = String(e);
      hub.value = null;
    }
  } finally {
    if (id === hubVersion) hubBusy.value = false;
  }
}
async function openRepo(repo: string) {
  if (opened.value?.repo === repo) {
    opened.value = null;
    return;
  }
  opened.value = { repo, files: null, error: "" };
  const request = opened.value;
  const known = sizes.value[repo];
  if (Array.isArray(known)) {
    opened.value = { repo, files: known, error: "" };
    return;
  }
  try {
    const files = await modelDownloads.files(repo);
    sizes.value[repo] = files;
    if (opened.value === request) opened.value = { repo, files, error: "" };
  } catch (e) {
    if (opened.value === request)
      opened.value = { repo, files: null, error: String(e) };
  }
}
/** GGUF: each weight file is its own download. MLX: the whole repo is one. */
const openedOptions = computed(() =>
  hubDownloadOptions(opened.value?.files ?? [], ggufMode.value, systemRam.value),
);
const repoBytes = computed(() => openedOptions.value.pick?.bytes ?? 0);
/** Whether the download began. */
async function downloadHub(repo: string, bytes: number, file?: string, install?: ImageInstall, useFor: '' | 'image' | 'chat' = install ? 'image' : ''): Promise<boolean> {
  if (downloadBusy.value) return false;
  preparing.value = file || repo;
  setupMessage.value = "";
  let started = false;
  error.value = "";
  try {
    const next = await startTransfer(
      repo,
      bytes ? size(bytes) : "unknown size",
      bytes,
      file,
      useFor,
    );
    if (next) {
      started = true;
      failedStart.value = null;
      if (!next.running && mounted) finishDownload(next);
    }
  } catch (e) {
    failedStart.value = { repo, bytes, file, message: readable(e) };
  } finally {
    preparing.value = "";
    if (install && !started && imageInstall.value === install) imageInstall.value = null;
  }
  return started;
}
watch([hubFormat, hubSort], () => {
  if (online.value) void searchHub();
});
let typing: ReturnType<typeof setTimeout> | undefined;
// Invalidate old Hub responses as soon as the shared search changes.
watch(
  query,
  () => {
    if (!online.value) return;
    ++hubVersion;
    hub.value = null;
    opened.value = null;
    hubError.value = "";
    hubBusy.value = true;
    sizeQueue = [];
    clearTimeout(typing);
    typing = setTimeout(() => void searchHub(), 400);
  },
  { flush: "sync" },
);
const inventoryRevision = ref(0);
const removing = ref("");
async function removeCached(m: CachedModel, file?: CachedModelFile) {
  if (removing.value) return;
  removing.value = m.repo;
  try {
    const removed = file
      ? await modelDownloads.removeFile(m.repo, file)
      : (await modelDownloads.remove(m.repo, size(m.bytes))) !== null;
    if (removed) {
      showToast(`Removed ${file ? file.path : m.repo}`);
      await loadCached();
      inventoryRevision.value++;
      if (snapshot.value?.connection.state === "live")
        void engine.refreshModels();
    }
  } catch (e) {
    error.value = String(e);
  } finally {
    removing.value = "";
  }
}
const cachedTotal = computed(() =>
  (cached.value ?? []).reduce((sum, m) => sum + m.bytes, 0),
);
let mounted = true;
watch(status, (next, previous) => {
  if (next && !next.running && previous?.running) finishDownload(next);
});
function finishDownload(next: DownloadStatus) {
  void loadCached();
  if (imageInstall.value && !imageInstall.value.ready) finishImageDownload(imageInstall.value, next);
  inventoryRevision.value++;
  if (snapshot.value?.connection.state === 'live' && !recommendedSetup.phase) void engine.refreshModels();
}
onMounted(() => {
  if (!props.preview) void refreshTransfer();
  void loadCached();
  // Show what's available straight away; the search box narrows it.
  if (embeddings.value) void loadEmbeddings();
  else if (decisions.value) void loadDecisions();
  else if (!props.preview && section.value === 'Language models') void searchHub();
  if (!props.preview)
    modelDownloads.hostMemory().then(
      (n) => {
        if (mounted) hostRam.value = n;
      },
      () => {},
    );
});
watch([embeddings, embeddingRoot, roleEngineId, roleSessionId], ([shown, root, engineId, sessionId], [wasShown, oldRoot, oldEngineId, oldSessionId]) => {
  const changed = root !== oldRoot || engineId !== oldEngineId || sessionId !== oldSessionId;
  if (changed) {
    ++embeddingVersion;
    embeddingRows.value = [];
    embeddingLoading.value = false;
    embeddingError.value = "";
    embeddingNotice.value = "";
    embeddingResult.value = "";
  }
  if (shown && (!wasShown || changed)) void loadEmbeddings();
});
watch([decisions, modelRoleRoot, roleEngineId, roleSessionId], ([shown, root, engineId, sessionId], [wasShown, oldRoot, oldEngineId, oldSessionId]) => {
  const changed = root !== oldRoot || engineId !== oldEngineId || sessionId !== oldSessionId;
  if (changed) {
    ++decisionVersion;
    decisionRows.value = [];
    decisionLoading.value = false;
    decisionError.value = "";
    decisionNotice.value = "";
  }
  if (shown && (!wasShown || changed)) void loadDecisions();
});
onBeforeUnmount(() => {
  mounted = false;
  clearTimeout(typing);
});
</script>
<template>
  <section class="library">
    <h2>Local models</h2>
    <div
      class="segmented library-sections"
      role="group"
      aria-label="Model library category"
    >
      <button v-for="s in COMMON_SECTIONS" :key="s" :aria-pressed="section === s" :class="{ on: section === s }"
        @click="ui.modelLibrarySection = s">{{ sectionLabel(s) }}</button>
      <button :aria-pressed="expert" :class="{ on: expert }" @click="expert || (ui.modelLibrarySection = 'Embedding models')">More</button>
    </div>
    <div v-if="expert" class="expert">
      <div class="segmented library-sections" role="group" aria-label="More kinds of models">
        <button v-for="s in EXPERT_SECTIONS" :key="s" :aria-pressed="section === s" :class="{ on: section === s }"
          @click="ui.modelLibrarySection = s">{{ sectionLabel(s) }}</button>
      </div>
    </div>
    <div class="filters">
      <input v-if="engines" type="search" v-model="query" aria-label="Search inference engines" placeholder="Search engines or formats, e.g. Muse or GGUF…" />
      <input v-else type="search" v-model="query" aria-label="Search models" placeholder="Search models…" />
    </div>
    <p v-if="engines" class="note">Engines are the programs that run local models. Dial offers to set one up when a model needs it, so install one here only if you want a particular one.</p>
    <p v-else-if="images" class="note">
      Choose the model Dial uses to make images. Your chat model stays the same.
    </p>
    <p v-else-if="embeddings" class="note">
      These let Dial search code and memories by meaning, not just matching words.
      Choosing one doesn’t change your chat model.
    </p>
    <p v-else-if="decisions" class="note">
      Dial can use a separate model for its own quick choices. This is optional, and your chat model stays the same.
    </p>
    <template v-else>
      <p class="note">
        These run on this computer and work offline once downloaded.
        “Download &amp; use” also switches this chat to that model.
      </p>
      <button
        v-if="
          snapshot?.workspace &&
          snapshot.connection.state === 'live' &&
          (!ui.typeOpen || ui.typeMode === 'chat')
        "
        class="btn btn-secondary choose-local"
        @click="
          ui.modelPickerFilter = 'on-device';
          ui.settingsOpen = false;
          ui.modelPickerOpen = true;
        "
      >
        Use a model you already have…
      </button>
    </template>
    <template v-if="(!decisions && !engines) || pending || settingUp || status?.running">
    <p v-if="preview">
      Preview only. Open Desktop normally to download models.
    </p>
    <aside v-if="settingUp || preparing" ref="activity" role="status">
      <strong v-if="preparing">{{ preparing }}</strong>
      <p v-if="helperMeter">Downloading the model helper installer… {{ helperMeter.detail }}</p>
      <p v-else-if="modelHelper?.phase === 'verify'">Verifying the model helper installer…</p>
      <p v-else-if="modelHelper?.phase === 'install'">Installing private Python and the Hugging Face helper… This can take a few minutes.</p>
      <p v-else-if="settingUp">Preparing the Hugging Face helper…</p>
      <p v-else>Preparing your download…</p>
      <progress :aria-label="settingUp ? 'Model helper setup' : 'Preparing model download'" :value="helperMeter?.percent" max="100" />
    </aside>
    <aside v-else-if="failedStart && !status?.running" role="alert">Could not start {{ failedStart.file || failedStart.repo }}. {{ failedStart.message }}</aside>
    <aside v-else-if="status?.message" ref="activity">
      <strong>{{ status.repo }}</strong
      ><span v-if="status.file"> / {{ status.file }}</span>
      <p role="status">{{ pending && status.running ? 'Stopping download…' : status.completed && imagePicks.includes(status.repo) ? 'Download complete.' : status.message }}</p>
      <template v-if="status.running">
        <template v-if="progress">
          <progress
            :aria-label="progress.label"
            :aria-valuetext="progress.detail"
            :max="progress.max"
            :value="progress.value"
          ></progress>
          <p class="progress-detail">{{ progress.detail }}</p>
          <p>
            {{ elapsed(status.elapsedSecs) }} elapsed<span
              v-if="status.expectedBytes && status.totalBytes == null"
            >
              · Selection about {{ size(status.expectedBytes) }}</span
            >
          </p>
        </template>
        <button class="btn btn-secondary" :disabled="pending" @click="cancelTransfer">
          Stop download
        </button>
      </template>
    </aside>
    <aside v-if="pollError" role="alert">
      Download status unavailable. {{ pollError }}
      <button class="btn btn-secondary" @click="refreshTransfer">Retry status</button>
    </aside>
    <aside v-if="cancelError" role="alert">{{ cancelError }}</aside>
    <aside v-if="error" role="alert">{{ error }}</aside>
    <button
      v-if="retry && !status?.running && !images && !imagePicks.includes(retry.repo)"
      class="btn btn-secondary"
      :disabled="pending || settingUp"
      @click="downloadHub(retry.repo, retry.bytes, retry.file)"
    >
      Retry download · {{ retry.file || retry.repo }}
    </button>
    <div
      v-if="
        !preview &&
        !pending && (failedStart || status?.retryable || settingUp || setupMessage)
      "
    >
      <button
        class="btn btn-secondary"
        :disabled="settingUp || pending || status?.running"
        @click="setupDownloads"
      >
        {{
          settingUp ? "Setting up model downloads…" : "Set up model downloads"
        }}
      </button>
      <p class="note" role="status">
        {{
          setupMessage ||
          (settingUp
            ? "This can take a few minutes."
            : "Use this if the Hugging Face helper is missing or incompatible. No terminal or administrator access needed.")
        }}
      </p>
    </div>
    </template>
    <template v-if="engines">
      <p v-if="preview">Preview only. Open Desktop normally to install engines.</p>
      <SetupProgress v-else-if="runtimeSetup" :id="runtimeSetup" :name="engineName(runtimeSetup)" :line="runtimeProgress" label="Runtime setup" />
      <p v-else-if="capabilitySetup.loading" role="status">Checking installed engines…</p>
      <aside v-else-if="capabilitySetup.error" role="alert">
        Couldn’t check installed engines. {{ capabilitySetup.error }}
        <button class="s-link" @click="checkCapabilities(true)">Retry</button>
      </aside>
      <p v-if="engineNotice" role="status">{{ engineNotice }}</p>
      <aside v-if="engineError" role="alert">{{ engineError }}</aside>
      <article v-for="row in engineRows" :key="row.id">
        <div>
          <strong>{{ row.name }}</strong>
          <p>{{ row.detail }}</p>
          <small v-if="!row.installed && row.blocker">{{ row.blocker }}</small>
        </div>
        <small v-if="row.installed">Installed</small>
        <button v-else-if="!row.blocker" class="btn btn-secondary" :disabled="engineBusy"
          :aria-label="`${row.action} ${row.name}`" @click="installEngine(row.id)">{{ row.action }}</button>
      </article>
      <p v-if="!engineRows.length" role="status">No matching engines. Try a name or format.</p>
    </template>
    <template v-else-if="embeddings">
      <p v-if="!preview && !embeddingRoot" class="note">Open a project with a connected Dial engine to find, download, or select embedding models.</p>
      <h3>
        Available embedding models
        <button v-if="embeddingRoot" class="s-link" :disabled="embeddingLoading || !!embeddingBusy || !!embeddingSetup.name" @click="loadEmbeddings(true)"><Icon name="refresh" :size="13" /> Refresh</button>
      </h3>
      <aside v-if="embeddingError" role="alert">{{ embeddingError }}</aside>
      <p v-if="embeddingNotice" class="note">{{ embeddingNotice }}</p>
      <LoadingRows v-if="embeddingLoading" label="Loading embedding models" />
      <p v-else-if="embeddingRoot && !embeddingError && !offeredEmbeddings.length">No embedding models available. Download a suggested model below.</p>
      <p v-else-if="offeredEmbeddings.length && !availableEmbeddings.length">No available embedding models match.</p>
      <article v-for="model in availableEmbeddings" :key="embeddingKey(model)">
        <div>
          <strong :title="model.model_id">{{ modelRowName(model) }}</strong>
          <p>{{ model.provider_label }}<template v-if="displayModelName(model.model_id) !== modelRowName(model)"> · {{ displayModelName(model.model_id) }}</template></p>
        </div>
        <button class="btn btn-secondary" :disabled="model.current || embeddingLoading || !!embeddingBusy || !!embeddingSetup.name"
          :aria-label="model.current ? 'Current embedding model' : `Use ${model.label} for embeddings`" @click="useEmbedding(model)">
          {{ model.current ? "In use" : "Use for embeddings" }}
        </button>
      </article>
      <h3>Suggested Ollama models</h3>
      <p class="note">Downloads through Ollama, setting it up if needed, then saves the default embedding model for every project. A running chat picks up the change between turns.</p>
      <SetupProgress v-if="embeddingSetup.name" :id="`embeddings:${embeddingSetup.name}`" :name="embeddingSetup.name" :line="embeddingSetup.phase" label="Embedding model setup" />
      <aside v-if="embeddingResult" class="embedding-result" role="status">{{ embeddingResult }}</aside>
      <article v-for="model in suggestedEmbeddings" :key="model.name">
        <div>
          <strong>{{ model.name }}</strong>
          <p>{{ model.description }} · {{ model.dims }} dimensions · About {{ size(model.sizeMb * 1e6) }}</p>
        </div>
        <button class="btn btn-secondary" :disabled="!embeddingRoot || embeddingLoading || !!embeddingBusy || !!embeddingSetup.name"
          :aria-label="`Download and use ${model.name}`" @click="downloadEmbedding(model.name)">
          {{ embeddingSetup.name === model.name || embeddingBusy === model.name ? "Setting up…" : "Download & use" }}
        </button>
      </article>
      <p v-if="!suggestedEmbeddings.length">{{ query.trim() ? "No suggested models match." : "All suggested models are already available." }}</p>
    </template>
    <template v-else-if="decisions">
      <p v-if="!modelRoleRoot" class="note">Open a project with a connected Dial engine to discover and select decision models.</p>
      <h3>
        Available decision models
        <button v-if="modelRoleRoot" class="s-link" :disabled="decisionLoading || decisionBusy" @click="loadDecisions(true)"><Icon name="refresh" :size="13" /> Refresh</button>
      </h3>
      <aside v-if="decisionError" role="alert">{{ decisionError }}</aside>
      <p v-if="decisionNotice" class="note">{{ decisionNotice }}</p>
      <LoadingRows v-if="decisionLoading" label="Loading decision models" />
      <p v-else-if="modelRoleRoot && !decisionError && !availableDecisions.length">No decision models are available from your connected providers.</p>
      <p v-else-if="availableDecisions.length && !visibleDecisions.length">No decision models match.</p>
      <article v-for="model in visibleDecisions" :key="`${model.provider}/${model.model_id}`">
        <div>
          <strong>{{ model.label }}</strong>
          <p>{{ model.provider_label ?? model.provider }} · {{ model.decision_service ? 'Dedicated decision service' : 'Chat model' }}</p>
          <p v-if="model.role_readiness?.decision?.capabilities?.active_message_steering === false || model.provider === 'typesafe'">Supports shared judgments, not active-message steering.</p>
        </div>
        <button class="btn btn-secondary"
          :disabled="model.current || decisionLoading || decisionBusy"
          :aria-label="model.current ? `Current decision model: ${model.label}` : `Use ${model.label} for decisions`"
          @click="useDecision(model)">
          {{ model.current ? "In use" : "Use for decisions" }}
        </button>
      </article>
      <p v-if="modelRoleRoot && !decisionPicked && !decisionLoading && !decisionError" class="note">To review or clear your assignment, open Roles &amp; presets. Without an assignment Dial uses the Small model, then the chat model.</p>
    </template>
    <template v-else-if="images">
      <h3>Suggested image models</h3>
      <p class="note">Download a checkpoint any time. When your chat is idle, Dial sets it up for images. Dial asks before installing local tools. Automatic setup isn't available on every system.</p>
      <p v-if="!modelRoleRoot" class="note">Connect a project engine to download and use a local image generator.</p>
      <p v-if="imageInstall?.ready && !runtimeSetup" role="status">{{ imageTurnRunning && !imageInstall.activating ? 'Downloaded. Waiting for this turn to finish before setting up the image generator…' : 'Setting up the downloaded image generator…' }}</p>
      <SetupProgress v-if="runtimeSetup" :id="runtimeSetup" :name="runtimeSetup === 'sd-cpp' ? 'stable-diffusion.cpp' : engineName(runtimeSetup)" :line="runtimeProgress" label="Runtime setup" />
      <p v-else-if="imageInstall?.activating"><progress aria-label="Setting up image model" /></p>
      <p v-if="imageInstallResult" role="status">{{ imageInstallResult }}</p>
      <article v-for="repo in suggestedImages" :key="repo">
        <div><strong>{{ repo }}</strong><p v-if="isCached(repo)">Downloaded</p></div>
        <button v-if="!isCached(repo) || (status?.repo === repo && status.retryable)" class="btn btn-secondary"
          :aria-label="`Download and use ${repo}`" :disabled="!modelRoleRoot || downloadBusy || !!runtimeSetup || !!imageInstall"
          @click="installImage(repo)">Download &amp; use</button>
        <button v-else-if="!imageInstallResult" class="btn btn-secondary" :disabled="!modelRoleRoot || downloadBusy || !!runtimeSetup || !!imageInstall"
          @click="installImage(repo, true)">Set up &amp; use cached model</button>
      </article>
      <p v-if="!suggestedImages.length">No suggested image models match.</p>
      <AvailableModels v-if="!preview" kind="image" :query="query" :inventory-revision="inventoryRevision" />
    </template>
    <template v-else>
      <SetupProgress v-if="recommendedSetup.phase === 'select' && runtimeSetup" :id="runtimeSetup" :name="engineName(runtimeSetup)" :line="runtimeProgress" label="Runtime setup" />
      <p v-else-if="recommendedSetup.phase === 'select'" role="status">Preparing {{ recommendedSetup.repo }} for this chat…</p>
      <p v-if="recommendedSetup.notice" role="status">{{ recommendedSetup.notice }}</p>
      <p v-if="recommendedSetup.error" role="alert">{{ recommendedSetup.error }}</p>
      <section v-if="recommended" class="recommended" aria-label="Recommended model">
        <h3>Recommended for this computer</h3>
        <article>
          <div>
            <strong>{{ recommended.name }} <span class="s-tag ok" :title="weightFit(recommended.bytes)!.tip">Fits RAM</span></strong>
            <p>{{ recommended.description }} · {{ size(recommended.bytes) }}<template v-if="recommendedCached"> · Downloaded</template></p>
          </div>
          <small v-if="recommendedInUse">In use</small>
          <div v-else class="s-actions row-actions">
            <button v-if="canUseChat && !recommendedCached" class="btn btn-secondary" :disabled="chatSetupBusy"
              @click="downloadHub(recommended.repo, recommended.bytes)">Download only</button>
            <button class="btn btn-primary" :aria-label="`${recommendedAction} ${recommended.name}`"
              :disabled="chatSetupBusy || (recommendedCached && !chatForModel())" @click="setUp(recommended, recommendedCached)">{{ recommendedAction }}</button>
          </div>
        </article>
      </section>
      <h3>
        Suggested
        <span v-if="systemRam" class="s-actions head-tools"
          ><span
            >{{ Math.round(systemRam / 1024 ** 3) }} GB RAM detected</span
          ></span
        >
      </h3>
      <p class="note">
        Smallest first. Running a model needs more memory than its download size.
      </p>
      <div v-if="snapshot?.appleSilicon" class="filters">
        <select aria-label="Suggested model format" v-model="format">
          <option value="All">Any format</option>
          <option value="MLX">MLX (Apple silicon)</option>
          <option value="GGUF">GGUF (any computer)</option>
        </select>
      </div>
      <article v-for="m in results" :key="m.repo">
        <div>
          <strong
            >{{ m.name }}
            <span
              v-if="weightFit(m.bytes)"
              class="s-tag"
              :class="FIT_TAG[weightFit(m.bytes)!.tone]"
              :title="weightFit(m.bytes)!.tip"
              >{{ weightFit(m.bytes)!.label }}</span
            ></strong
          >
          <p>{{ m.description }} · {{ m.format }} · {{ size(m.bytes) }}<template v-if="suggestedCached(m)"> · Downloaded</template></p>
          <small>{{ m.repo }}</small>
        </div>
        <div class="s-actions row-actions">
          <button
            :class="canUseChat && !m.companions?.length ? 's-link' : 'btn btn-secondary'"
            :aria-label="`Download ${m.name} (${m.format})`"
            :disabled="downloadBusy"
            @click="downloadHub(m.repo, m.bytes)"
          >
            {{ status?.running && status.repo === m.repo && (!status.file || status.file === m.file)
              ? 'Downloading…' : suggestedCached(m) ? 'Update' : canUseChat && !m.companions?.length ? 'Download only' : 'Download' }}
          </button>
          <button v-if="canUseChat && !m.companions?.length" class="btn btn-secondary" :disabled="chatSetupBusy"
            :aria-label="`${suggestedCached(m) ? 'Use in this chat' : 'Download & use'} ${m.name} (${m.format})`"
            @click="setUp(m, suggestedCached(m))">{{ suggestedCached(m) ? 'Use in this chat' : 'Download & use' }}</button>
        </div>
      </article>
      <article v-if="showGlimmer">
        <div>
          <strong>Muse Glimmer 1.5</strong>
          <p>16–18 GB · Uses Muse Inference on Apple silicon (macOS 26.2+) or Linux x86_64 with NVIDIA. On other systems, connect to an external Muse server.</p>
          <SetupProgress v-if="glimmerProgress" :id="runtimeSetup" :name="runtimeSetup === 'muse-glimmer' ? 'Muse Glimmer 1.5' : 'Muse Inference'" :line="runtimeProgress || glimmerProgress" label="Muse Glimmer download" />
          <p v-else-if="glimmerNotice" role="status">{{ glimmerNotice }}</p>
          <p v-if="glimmerError" role="alert">{{ glimmerError }}</p>
        </div>
        <button class="btn btn-secondary" aria-label="Download Muse Glimmer 1.5"
          :disabled="downloadBusy || !!runtimeSetup" @click="downloadGlimmer">Download</button>
      </article>
      <p v-if="!results.length && !showGlimmer">No matches. Try another name or format.</p>
    <AvailableModels v-if="!preview" kind="chat" :query="query" :inventory-revision="inventoryRevision" />
    <aside v-if="cacheError" role="alert">
      Couldn’t read the local cache. {{ cacheError }}
      <button class="s-link" @click="loadCached">Retry cache scan</button>
    </aside>
    <template v-if="cached !== null">
      <h3>
        Downloaded
        <span class="s-actions head-tools">
          <span v-if="cached.length">{{ cached.length }} · {{ size(cachedTotal) }}</span>
          <button class="s-link" title="Check the Hugging Face cache again" @click="loadCached">Reload</button>
        </span>
      </h3>
      <p v-if="!cached.length">Nothing in your Hugging Face cache yet.</p>
      <p v-else-if="!downloaded.length">No downloaded model matches.</p>
      <article v-for="m in downloaded" :key="'cached-' + m.repo" class="hub-row">
        <div class="hub-head">
          <div>
            <strong>{{ m.repo }}</strong>
            <p>{{ size(m.bytes) }} · Downloaded</p>
          </div>
          <div class="s-actions row-actions">
            <button class="s-link" @click="openExternal(`https://huggingface.co/${m.repo}`)">Model card ↗</button>
            <button class="btn btn-danger" :disabled="!!removing || (status?.running && status.repo === m.repo)" @click="removeCached(m)">
              Delete entire repo
            </button>
          </div>
        </div>
        <details v-if="m.files.length">
          <summary>{{ m.files.length }} cached GGUF {{ m.files.length === 1 ? "file" : "files" }}</summary>
          <div v-for="f in m.files" :key="f.revision + '/' + f.path" class="file">
            <div>
              {{ f.path }} · {{ size(f.bytes) }}
              <p :title="f.revision">Revision {{ f.revision.slice(0, 12) }}</p>
            </div>
            <button class="btn btn-danger" :aria-label="`Remove ${f.path} at ${f.revision}`"
              :disabled="!!removing || (status?.running && status.repo === m.repo)" @click="removeCached(m, f)">
              Remove file
            </button>
          </div>
        </details>
      </article>
    </template>
    <h3>Browse Hugging Face</h3>
    <p v-if="online && ggufMode" class="note">
      Download gets the version that best fits your memory. Open Other sizes
      to pick a smaller or larger one.
    </p>
    <form class="filters" @submit.prevent="searchHub">
      <div
        v-if="snapshot?.appleSilicon"
        v-radio-group
        class="segmented"
        role="radiogroup"
        aria-label="Model format"
      >
        <button
          v-for="f in ['MLX', 'GGUF'] as const"
          :key="f"
          type="button"
          role="radio"
          :aria-checked="hubFormat === f"
          :class="{ on: hubFormat === f }"
          :disabled="preview"
          @click="hubFormat = f"
        >
          {{ f }}
        </button>
      </div>
      <select
        v-if="online"
        aria-label="Sort Hugging Face results"
        v-model="hubSort"
        :disabled="preview"
      >
        <option v-for="s in SORTS" :key="s.value" :value="s.value">
          {{ s.label }}
        </option>
      </select>
      <button
        v-if="!online"
        class="btn btn-secondary"
        type="submit"
        :disabled="preview || hubBusy"
      >
        Show models
      </button>
    </form>
    <p v-if="!query.trim() && hub?.length" class="note">
      {{ SORTS.find((s) => s.value === hubSort)!.label }}
      {{ hubFormat }} models{{
        hubFormat === "MLX" ? " (Apple silicon)" : ""
      }}<template v-if="systemRam"
        >, sized against your {{ Math.round(systemRam / 1024 ** 3) }} GB
        RAM</template
      >.
    </p>
    <LoadingRows v-if="hubBusy && !hub" label="Loading models" :rows="4" />
    <aside v-if="hubError && hubError !== error" role="alert">
      {{ hubError }}
      <button class="s-link" :disabled="hubBusy" @click="searchHub">Retry Hugging Face search</button>
    </aside>
    <p v-if="hub && !hub.length">
      No {{ hubFormat }} models match “{{
        query
      }}”.
    </p>
    <div v-if="hubViewRows.length" class="hub">
      <article
        v-for="{ model: m, summary, fit, pick, quantCount } in hubViewRows"
        :key="m.id"
        class="hub-row"
      >
        <div class="hub-head">
          <div>
            <strong>{{ m.id }}</strong>
            <p>{{ rowFacts(m) }}<template v-if="isCached(m.id)"> · {{ ggufMode ? "Some files downloaded" : "Downloaded" }}</template></p>
            <p v-if="summary" class="size-line">
              <span>{{ summary }}</span>
              <span v-if="fit" class="s-tag" :class="FIT_TAG[fit.tone]" :title="fit.tip"
                >{{ fit.label }}</span
              >
            </p>
          </div>
          <div class="s-actions row-actions">
            <button
              v-if="pick"
              :class="canUseHub(m.id, pick.file) ? 's-link' : 'btn btn-secondary'"
              :aria-label="`Download ${m.id} ${pick.label}`"
              :disabled="downloadBusy"
              @click="downloadHub(m.id, pick.bytes, pick.file)"
            >
              {{
                status?.running && status.repo === m.id && (status.file ?? undefined) === pick.file
                  ? "Downloading…"
                  : isCached(m.id) &&
                      (!pick.file ||
                        cached?.some(
                          (r) =>
                            r.repo === m.id &&
                            r.files.some((c) => c.path === pick.file),
                        ))
                    ? "Update"
                    : "Download"
              }}
              {{ pick.label }}
            </button>
            <button v-if="pick && canUseHub(m.id, pick.file)" class="btn btn-secondary" :disabled="chatSetupBusy"
              :aria-label="`Download & use ${m.id} ${pick.label}`" @click="setUpHub(m.id, pick.bytes, pick.file)">Download &amp; use</button>
            <button
              class="btn btn-secondary"
              :disabled="preview"
              :aria-expanded="opened?.repo === m.id"
              @click="openRepo(m.id)"
            >
              {{
                opened?.repo === m.id
                  ? "Hide"
                  : quantCount > 1
                    ? `Other sizes (${quantCount})`
                    : "Files"
              }}
            </button>
          </div>
        </div>
        <div v-if="opened?.repo === m.id" class="files">
          <p v-if="opened.error" role="alert">{{ opened.error }}</p>
          <LoadingRows v-else-if="!opened.files" label="Loading files" :rows="2" />
          <template v-else-if="ggufMode">
            <p v-if="!openedOptions.quants.length">
              No .gguf files in this repo.
            </p>
            <div
              v-for="f in openedOptions.quants"
              :key="f.path"
              class="file"
              :class="{ best: f.choice === 'largest' }"
            >
              <span :title="f.path">
                <strong>{{ f.label }}</strong> · {{ f.downloadSize }}
                <template v-if="f.choice && f.fit">
                  download · {{ f.fit.estimatedMemory }} estimated RAM
                  <span class="s-tag" :class="FIT_TAG[f.fit.tone]" :title="f.fit.tip">
                    {{ f.choice === "largest"
                      ? "Largest that fits (rough RAM estimate)"
                      : "Smaller alternative" }}
                  </span>
                </template>
                <span
                  v-else-if="f.fit"
                  class="s-tag"
                  :class="FIT_TAG[f.fit.tone]"
                  :title="f.fit.tip"
                  >{{ f.fit.label }}</span
                >
                <template v-if="cached?.some((r) => r.repo === m.id && r.files.some((c) => c.path === f.path))"> · Downloaded</template>
                <small v-if="f.label !== f.path">{{ f.path }}</small>
              </span>
              <span v-if="f.split" class="note"
                >Split model · not supported</span
              >
              <div v-else class="s-actions row-actions">
                <button
                  class="btn btn-secondary"
                  :disabled="downloadBusy"
                  @click="downloadHub(m.id, f.size, f.path)"
                >
                  {{ status?.running && status.repo === m.id && status.file === f.path
                    ? 'Downloading…'
                    : cached?.some(r => r.repo === m.id && r.files.some(c => c.path === f.path)) ? 'Update' : 'Download' }}
                </button>
                <button v-if="canUseHub(m.id, f.path)" class="btn btn-primary" :disabled="chatSetupBusy"
                  :aria-label="`Download & use ${m.id} ${f.path}`" @click="setUpHub(m.id, f.size, f.path)">Download &amp; use</button>
              </div>
            </div>
          </template>
          <div v-else class="file">
            <span
              >Whole repository · {{ opened.files.length }} files ·
              {{ openedOptions.summary
              }}<span
                v-if="openedOptions.fit"
                class="s-tag"
                :class="FIT_TAG[openedOptions.fit.tone]"
                :title="openedOptions.fit.tip"
                >{{ openedOptions.fit.label }}</span
              ></span
            >
            <button
              class="btn btn-secondary"
              :disabled="downloadBusy"
              @click="downloadHub(m.id, repoBytes)"
            >
              {{
                status?.running && status.repo === m.id && !status.file
                  ? "Downloading…"
                  : isCached(m.id)
                    ? "Update"
                    : "Download"
              }}
            </button>
          </div>
          <button
            class="s-link"
            @click="openExternal(`https://huggingface.co/${m.id}`)"
          >
            Model card ↗
          </button>
        </div>
      </article>
    </div>
    <p>Downloads use your Hugging Face cache.</p>
    </template>
  </section>
</template>
<style scoped>
.library {
  max-width: 760px;
}
p,
small {
  color: var(--text-muted);
  line-height: 1.5;
  margin: var(--space-xs) 0;
}
/* Not the browser's `smaller`, which lands between steps of the type scale. */
small { font-size: var(--text-sm); }
.filters,
article {
  display: flex;
  align-items: center;
  gap: var(--space-md);
}
.filters {
  margin: var(--space-lg) 0;
  flex-wrap: wrap;
}
input {
  background: var(--surface);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-sm);
  padding: 7px 10px;
  color: var(--text);
}
input {
  min-width: 0;
  flex: 1;
}
article {
  padding: var(--space-lg) 0;
  border-bottom: 1px solid var(--border);
  justify-content: space-between;
}
article div,
aside {
  overflow-wrap: anywhere;
  min-width: 0;
}
article button {
  flex: none;
}
aside {
  padding: var(--space-sm-md);
  background: var(--raised);
  border-radius: var(--radius-sm);
}
.embedding-result {
  white-space: pre-wrap;
}
.hub-row {
  flex-direction: column;
  align-items: stretch;
}
.hub-head,
.file {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-md);
}
.files {
  display: flex;
  flex-direction: column;
  gap: var(--space-xs-sm);
  padding: var(--space-xs) 0 0 var(--space-md);
  border-left: 2px solid var(--border);
}
.file span {
  color: var(--text-muted);
  overflow-wrap: anywhere;
  min-width: 0;
}
.file small {
  display: block;
}
.file button {
  flex: none;
}
.library h2 {
  margin: 0;
  font-family: var(--font-display);
  font-size: var(--text-title);
  font-weight: 600;
  letter-spacing: -0.02em;
}
.library .note {
  margin: var(--space-sm-md) 0 var(--space-xs);
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.library h3 {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-md);
  margin: 28px 0 4px;
  padding-bottom: var(--space-sm);
  border-bottom: 1px solid var(--border);
  font-size: var(--text-base);
  font-weight: 600;
  color: var(--text);
}
.head-tools {
  color: var(--text-faint);
  font-size: var(--text-sm);
  font-weight: 400;
}
.row-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  justify-content: flex-end;
  max-width: 55%;
  gap: var(--space-md);
  flex: 0 1 auto;
}
.library summary {
  cursor: pointer;
  color: var(--text-muted);
}
details .file {
  margin-top: var(--space-sm);
}
progress {
  width: 100%;
  accent-color: var(--accent);
}
.progress-detail {
  color: var(--text);
  font-variant-numeric: tabular-nums;
}
.size-line {
  color: var(--text);
  font-variant-numeric: tabular-nums;
}
.size-line .s-tag {
  margin-left: var(--space-xs-sm);
}
.file.best > span:first-child {
  color: var(--text);
  font-weight: 500;
}
.library-sections {
  margin-top: var(--space-md);
  flex-wrap: wrap;
  max-width: 100%;
}
.s-tag {
  margin-left: var(--space-xs-sm);
}
.choose-local { max-width: 100%; white-space: normal; height: auto; min-height: 32px; justify-self: start; margin-block: var(--space-xs) var(--space-md); }
@media (max-width: 540px) {
  article:has(> .row-actions), .hub-head { flex-wrap: wrap; }
  .row-actions { max-width: 100%; justify-content: flex-start; }
}
</style>
