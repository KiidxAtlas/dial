// Favorite model persistence (backed by the engine's `model_favorites` setting) and local
// recent-model history so switching between favorite and recent models takes one click.
import { reactive, ref } from "vue";
import { engine, showToast } from "./bridge";
import { devicePreference } from "./devicePreference";
import { engineCall, readable } from "./engineTools";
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

/** Optimistic favorite overrides keyed by `provider/modelId` while an engine write is in flight. */
const favoriteOverrides = reactive(new Map<string, boolean>());
let favoriteQueue: Promise<void> = Promise.resolve();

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
      // Clear the override only if no newer toggle superseded this one.
      if (favoriteOverrides.get(key) === nextState) {
        favoriteOverrides.delete(key);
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
