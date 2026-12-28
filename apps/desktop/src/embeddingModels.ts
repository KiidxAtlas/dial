import { reactive } from "vue";
import { ask } from "./confirmation";
import { SETUP_CANCELLED, setupApi, snapshot } from "./bridge";
import { applySaved, engineCall, readable } from "./engineTools";
import type { RoleModel } from "./imageModels";
import { inventoryRows, legacyInventoryNotice, requestInventory } from "./roleInventory";

// Mirrors the suggested Ollama models in dial-tools' setup/embeddings.rs. The engine
// owns the actual installation, endpoint resolution and configuration write.
export const embeddingCatalog = [
  { name: "embeddinggemma", dims: 768, sizeMb: 622, description: "Recommended for multilingual retrieval and finding code by description." },
  { name: "nomic-embed-text", dims: 768, sizeMb: 274, description: "Smaller English embedder with an 8K context." },
  { name: "all-minilm", dims: 384, sizeMb: 46, description: "Small, fast English model for short text." },
  { name: "mxbai-embed-large", dims: 1024, sizeMb: 670, description: "Larger English embedder for retrieval." },
  { name: "bge-m3", dims: 1024, sizeMb: 1200, description: "Multilingual retrieval with long inputs." },
  { name: "snowflake-arctic-embed2", dims: 1024, sizeMb: 1200, description: "Multilingual retrieval, including non-English text." },
] as const;

export interface EmbeddingModel extends RoleModel { sources?: string[] }

export async function discoverEmbeddingModels(refresh = false, root?: string) {
  const reply = await requestInventory<EmbeddingModel>(root, "embedding", refresh);
  if (reply?.inventory_version === 1) return { rows: inventoryRows(reply.models, "embedding"), notice: "" };
  return { rows: await listLegacyEmbeddingModels(refresh, root, reply?.models), notice: legacyInventoryNotice };
}

export async function listLegacyEmbeddingModels(refresh = false, root?: string, cached?: EmbeddingModel[]): Promise<EmbeddingModel[]> {
  const models = cached ?? (await engineCall<{ models: EmbeddingModel[] }>(
    "list_models", { purpose: "embedding", ...(refresh ? { refresh: true } : {}) }, root,
  )).models;
  // Older engines ignore purpose and send their chat catalog instead.
  if (models.some((m) => typeof m.provider_label !== "string")) {
    throw new Error("Update the Dial engine to discover embedding models.");
  }
  return models;
}

export function isOllamaModelListed(name: string, rows: EmbeddingModel[]) {
  // Only the untagged name and its :latest variant are equivalent. Other quantizations
  // or model sizes aren't evidence that this specific suggestion is installed.
  const untag = (id: string) => id.replace(/:latest$/, "");
  return rows.some((m) => m.provider === "ollama" && untag(m.model_id) === untag(name));
}

export const embeddingSetup = reactive({ name: "", phase: "" });
export async function setupEmbeddingModel(name: string, root = snapshot.value?.workspace?.root): Promise<string | null> {
  if (!root) throw new Error("Open a folder first");
  if (embeddingSetup.name) throw new Error("Another embedding model setup is already running.");
  embeddingSetup.name = name;
  embeddingSetup.phase = "Reviewing Ollama setup…";
  const origin = snapshot.value;
  const scope = { sessionId: origin?.sessionId ?? null, engineId: origin?.engineId };
  const stillHere = () => {
    const current = snapshot.value;
    return current?.workspace?.root === root && current.sessionId === scope.sessionId &&
      current.engineId === scope.engineId && current.connection.state === 'live';
  };
  try {
    const id = `embeddings:${name}`;
    const plan = await setupApi.fix(id, false, root);
    if (!await ask(plan, { title: `Download and use ${name}?`, okLabel: "Download and use", cancelLabel: "Cancel" }) || !stillHere()) return null;
    embeddingSetup.phase = "Setting up the Ollama model…";
    const result = await setupApi.fix(id, true, root, line => { embeddingSetup.phase = line; });
    // The pull and saved default survive navigation. Only queue a live reload for the original
    // chat; the native settings queue applies it at a turn boundary.
    if (!stillHere()) return result;
    try {
      embeddingSetup.phase = "Applying embedding settings…";
      await applySaved(root, scope);
    } catch (error) {
      return `${result}\nSaved, but couldn't reload the chat settings: ${readable(error)}`;
    }
    return result;
  } catch (error) {
    if (String(error) === SETUP_CANCELLED) return null;
    throw error;
  } finally {
    embeddingSetup.name = embeddingSetup.phase = "";
  }
}
