// How the window looks on this computer: light, dark or the system's choice, the zoom level, and
// whether answers draw interactive cards and diagrams. Kept in localStorage like the background,
// not in engine settings.

import { reactive, ref, watch } from "vue";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { invoke, isTauri } from "@tauri-apps/api/core";

import { appearancePreference, resolveTheme, systemThemeQuery, ZOOM_STEPS } from "./appearancePrefs";

export { ZOOM_STEPS, TRANSCRIPT_SIZE, PALETTES, type Theme, type PerformanceProfile } from "./appearancePrefs";

export const appearance = reactive(appearancePreference.read());
const darkQuery = systemThemeQuery();
const systemDark = ref(darkQuery?.matches ?? true);

/** The theme in effect once "system" is resolved. Reactive for canvas-based controls. */
export function resolvedTheme(): "light" | "dark" {
  return resolveTheme(appearance.theme, systemDark.value);
}

function applyTheme(theme: "light" | "dark") {
  document.documentElement.dataset.theme = theme;
}
function applyPalette(palette: string) {
  document.documentElement.dataset.palette = palette;
}

function applyZoom() {
  getCurrentWebview()
    .setZoom(appearance.zoom)
    .catch(() => {
      // Outside Tauri (a browser preview) there is no webview to zoom.
    });
}

/** Tell the app which rich answers to ask the model for; engines it starts get matching guidance. */
function reportAnswerStyle() {
  if (!isTauri()) return;
  invoke("set_answer_style", { cards: appearance.cards, diagrams: appearance.diagrams }).catch((error) =>
    console.warn("could not apply the answer style", error),
  );
}

/** Step the zoom in (+1) or out (-1), or reset it (0). */
export function zoomBy(step: -1 | 0 | 1) {
  if (step === 0) {
    appearance.zoom = 1;
    return;
  }
  const at = ZOOM_STEPS.indexOf(appearance.zoom);
  const next = Math.min(ZOOM_STEPS.length - 1, Math.max(0, (at < 0 ? ZOOM_STEPS.indexOf(1) : at) + step));
  appearance.zoom = ZOOM_STEPS[next];
}

/** Apply the stored appearance and keep the window in step with later changes. */
export function startAppearance() {
  watch(resolvedTheme, applyTheme, { immediate: true, flush: "sync" });
  watch(() => appearance.palette, applyPalette, { immediate: true, flush: "sync" });
  watch(() => appearance.transcriptSize, size => {
    document.documentElement.style.setProperty("--transcript-size", `${size}px`);
  }, { immediate: true });
  if (appearance.zoom !== 1) applyZoom();
  reportAnswerStyle();
  darkQuery?.addEventListener("change", () => { systemDark.value = darkQuery.matches; });
  watch(
    () => ({ ...appearance }),
    (now, before) => {
      if (now.zoom !== before.zoom) applyZoom();
      if (now.cards !== before.cards || now.diagrams !== before.diagrams) reportAnswerStyle();
      appearancePreference.write(now);
    },
  );
}
