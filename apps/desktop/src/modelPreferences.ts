// Favorite model persistence (backed by the engine's `model_favorites` setting) and local
// recent-model history so switching between favorite and recent models takes one click.
import { reactive, ref, watch } from "vue";
import { engine, models, saveSettingRow, settingsPage, showToast } from "./bridge";
import { devicePreference } from "./devicePreference";
import { engineCall, readable } from "./engineTools";
import { saveScope } from "./settingScope";
import {
  DEFAULT_RECENT_LIMIT,
  modelKey,
  recordRecentModel,
  toggleFavoriteSelection,
  type SavedFavoriteEntry,
} from "./modelPicker";
import type { ModelOption, OpenSnapshot } from "./types";

function parseRecents(raw: string | null): string[] {
  try {
    const parsed = JSON.parse(raw ?? "[]");
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is string => typeof item === "string" && item.includes("/"))
      .slice(0, DEFAULT_RECENT_LIMIT);
  } catch {
    return [];
  }
}

const recentsPreference = devicePreference("dial.recentModels", parseRecents);
export const recentModelKeys = ref<string[]>(recentsPreference.read());

export function rememberRecentModel(model: Pick<ModelOption, "provider" | "modelId">) {
  const next = recordRecentModel(recentModelKeys.value, modelKey(model));
  recentModelKeys.value = next;
  recentsPreference.write(next);
}

/** Save `model` as the default for new chats: in this project when the project already sets its own
 * default, otherwise for every project. */
export async function useForNewChats(snap: OpenSnapshot, model: Pick<ModelOption, "provider" | "modelId" | "label">) {
  const row = settingsPage.value?.settings.find((s) => s.key === "model");
  if (!row) return void showToast("The default model could not be read. Try again in a moment.");
  const scope = saveScope(row.source, "global");
  if (await saveSettingRow(snap, row, model.modelId, scope, { provider: model.provider })) {
    showToast(`${model.label} is now the default ${scope === "project" ? "in this project" : "for new chats"}`);
  }
}

/**
 * Optimistic favorite overrides keyed by `provider/modelId`. An override stays after its write is
 * saved until the model list reports the same value: `refreshModels` only queues a rescan, so
 * clearing on save would show the old star until that scan lands.
 */
const favoriteOverrides = reactive(new Map<string, boolean>());
/** Keys whose latest write was saved and now only wait for the model list to catch up. */
const savedFavorites = new Set<string>();
let favoriteQueue: Promise<void> = Promise.resolve();

watch(models, (list) => {
  for (const m of list) {
    const key = modelKey(m);
    if (savedFavorites.has(key) && favoriteOverrides.get(key) === !!m.favorite) {
      favoriteOverrides.delete(key);
      savedFavorites.delete(key);
    }
  }
});

export function isFavoriteModel(model: Pick<ModelOption, "provider" | "modelId" | "favorite">): boolean {
  const key = modelKey(model);
  const override = favoriteOverrides.get(key);
  return override !== undefined ? override : !!model.favorite;
}

function parseSavedFavorites(value: unknown): SavedFavoriteEntry[] {
  if (!Array.isArray(value)) return [];
  return value.filter(
    (entry): entry is SavedFavoriteEntry =>
      !!entry &&
      typeof entry === "object" &&
      typeof (entry as Record<string, unknown>).provider === "string" &&
      typeof (entry as Record<string, unknown>).model === "string",
  );
}

/**
 * Toggle whether a model is saved in the engine's `model_favorites` setting.
 * Updates optimistically and serializes writes so rapid clicks never clobber each other.
 */
export function toggleFavoriteModel(
  snap: OpenSnapshot | null | undefined,
  model: Pick<ModelOption, "provider" | "modelId" | "label" | "favorite">,
): Promise<boolean> {
  if (!snap || snap.connection.state !== "live") return Promise.resolve(false);
  const key = modelKey(model);
  const nextState = !isFavoriteModel(model);
  favoriteOverrides.set(key, nextState);
  savedFavorites.delete(key);
  const root = snap.workspace.root;

  const run = favoriteQueue.then(async () => {
    try {
      const current = await engineCall<{ value?: unknown; scope?: string }>(
        "get_settings",
        { key: "model_favorites" },
        root,
      );
      const existing = parseSavedFavorites(current?.value);
      const scope = current?.scope === "project" ? "project" : "global";
      const updated = toggleFavoriteSelection(existing, model, nextState);
      await engineCall(
        "set_setting",
        { key: "model_favorites", value: updated, scope },
        root,
      );
      await engine.refreshModels(snap);
      // Keep the override until the rescanned model list agrees (see `favoriteOverrides`), unless
      // a newer toggle superseded this one.
      if (favoriteOverrides.get(key) === nextState) {
        if (models.value.some((m) => modelKey(m) === key && !!m.favorite === nextState)) favoriteOverrides.delete(key);
        else savedFavorites.add(key);
      }
      return true;
    } catch (error) {
      if (favoriteOverrides.get(key) === nextState) {
        favoriteOverrides.delete(key);
      }
      showToast(`Couldn't update favorites: ${readable(error)}`);
      return false;
    }
  });
  favoriteQueue = run.then(() => undefined, () => undefined);
  return run;
}
