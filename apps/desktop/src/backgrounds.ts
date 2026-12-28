// Artwork behind the conversation: built-in canvas presets (from @kiidxatlas/dial-backgrounds)
// or the user's own image. The choice is a preference of this computer, kept in local storage.

import { computed, reactive, ref, watch } from "vue";
import { demoSignal, PRESETS, type Painter, type Preset, type Signal } from "@kiidxatlas/dial-backgrounds";
import { files, showToast } from "./bridge";
import { motionReduced } from './autoplay';
import { onBattery } from './power';

export { PRESETS, type Painter, type Preset, type Signal };

/** Supplies a reactive background's signal at a frame time; `still` asks for the settled picture. */
export type SignalFeed = (now: number, still: boolean) => Signal;

/** The light or dark theme on the window now. */
export function windowTheme(): "light" | "dark" {
  return typeof document !== "undefined" && document.documentElement.dataset.theme === "light" ? "light" : "dark";
}

export type Placement = "always" | "empty";

export const CAFE = { id: "rainy-day-cafe", name: "Rainy Day Café" } as const;

export interface BackgroundPrefs {
  /** A built-in background id, `"custom"` for the user's image, or `"none"`. */
  id: string;
  /** The user's image file, kept when another background is chosen. */
  path: string | null;
  /** How much a conversation fades the background toward the theme, 0 to `MAX_DIM`. */
  dim: number;
  /** Artwork blur in CSS pixels during conversations. */
  blur: number;
  /** Behind every session, or only behind an empty one. */
  placement: Placement;
  /** Animated backgrounds move; off keeps them still. */
  motion: boolean;
}

export const MAX_DIM = 0.9;
export const MAX_BLUR = 16;
export const DEFAULT_PREFS: BackgroundPrefs = { id: "none", path: null, dim: 0.62, blur: 3, placement: "empty", motion: true };
const STORAGE_KEY = "dial.background";

/** Saved preferences, with anything missing or unknown replaced by its default. */
export function parsePrefs(text: string | null): BackgroundPrefs {
  let raw: Partial<Record<keyof BackgroundPrefs, unknown>> = {};
  try {
    const parsed = text ? JSON.parse(text) : null;
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) raw = parsed;
  } catch {
    // A damaged value falls back to the defaults.
  }
  const path = typeof raw.path === "string" && raw.path ? raw.path : null;
  if (raw.id === "newsprint") raw.id = "orbital-earth";
  const known = raw.id === "none" || raw.id === CAFE.id || PRESETS.some((p) => p.id === raw.id);
  const id = raw.id === "custom" && path ? "custom" : known ? (raw.id as string) : DEFAULT_PREFS.id;
  const dim = typeof raw.dim === "number" && Number.isFinite(raw.dim) ? Math.min(MAX_DIM, Math.max(0, raw.dim)) : DEFAULT_PREFS.dim;
  const blur = typeof raw.blur === "number" && Number.isFinite(raw.blur) ? Math.min(MAX_BLUR, Math.max(0, Math.round(raw.blur))) : DEFAULT_PREFS.blur;
  const placement = raw.placement === "empty" || raw.placement === "always" ? raw.placement : DEFAULT_PREFS.placement;
  const motion = typeof raw.motion === "boolean" ? raw.motion : DEFAULT_PREFS.motion;
  return { id, path, dim, blur, placement, motion };
}

function stored(): string | null {
  try {
    return localStorage.getItem(STORAGE_KEY);
  } catch {
    return null;
  }
}

const saved = stored();
// Show motion behind the populated idle fixture without saving a preview choice.
const previewIdle = import.meta.env.DEV && typeof location !== 'undefined' &&
  location.pathname === '/dev/ui-preview.html' && new URLSearchParams(location.search).get('state') === 'idle';
export const background = reactive<BackgroundPrefs>(saved === null && previewIdle
  ? { ...DEFAULT_PREFS, id: 'koi-pond', placement: 'always', dim: 0.4, blur: 1 }
  : parsePrefs(saved));
watch(background, (prefs) => {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // Without storage the choice lasts until the app quits.
  }
});

/** The user's image as a `data:` URL, once read. */
export const customUrl = ref<string | null>(null);

/** Only canvas backgrounds have a painter. */
export const preset = computed(() => PRESETS.find((p) => p.id === background.id) ?? null);

/** Whether there is anything to show. */
export const hasBackground = computed(() =>
  background.id === CAFE.id || preset.value !== null || (background.id === "custom" && customUrl.value !== null),
);

/** Use the image at `path`; throws a readable message when it cannot be read. */
export async function useImage(path: string) {
  const image = await files.readImage(path);
  customUrl.value = image.url;
  background.path = path;
  background.id = "custom";
}

/** Forget the user's image; its background falls back to the default artwork. */
export function forgetImage() {
  if (background.id === "custom") background.id = DEFAULT_PREFS.id;
  background.path = null;
  customUrl.value = null;
}

/** Read the saved image again at start-up. */
export async function restoreImage() {
  if (!background.path) return;
  try {
    customUrl.value = (await files.readImage(background.path)).url;
  } catch (error) {
    if (background.id === "custom") showToast(`Background image unavailable: ${error}`);
  }
}

/** A moving background shows this moment when it is held still. */
const STILL_TIME = 40;
/** Animation frame budget: about 30 frames a second is smooth for slow motion. */
const FRAME_MS = 1000 / 30;

/** Whether moving backgrounds may move: the user's switch, the system's "reduce motion" and mains power. */
export function motionAllowed() {
  return background.motion && !motionChanged.value;
}

/**
 * Paint `p` onto `canvas` at its displayed size, as at `time`. Moving backgrounds render at one
 * pixel per point unless fine detail needs display density; still ones at full sharpness. A
 * reactive background without a signal shows a sample one (thumbnails).
 */
export function paintCanvas(canvas: HTMLCanvasElement, p: Preset, time = STILL_TIME, signal?: Signal) {
  const scale = p.moving && !p.highDpi ? 1 : Math.min(window.devicePixelRatio || 1, 2);
  const w = Math.round(canvas.clientWidth * scale);
  const h = Math.round(canvas.clientHeight * scale);
  if (!w || !h) return;
  // Resizing clears the canvas, so only when the size changed.
  if (canvas.width !== w) canvas.width = w;
  if (canvas.height !== h) canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (ctx) p.paint(ctx, w, h, time, p.reactive ? (signal ?? demoSignal(windowTheme())) : undefined);
}

/**
 * Keep `canvas` showing `p`: animated at about 30 frames a second when it moves and motion is
 * allowed, else painted once and again after resizing. `still` holds a moving background still.
 * `feed` gives a reactive background its signal each frame. Nothing is scheduled while the
 * window is hidden; while `paused` answers true the picture freezes and later moves on from there.
 * Returns the function that stops it.
 */
export function show(canvas: HTMLCanvasElement, p: Preset, still = false, feed?: SignalFeed, paused?: () => boolean): () => void {
  const ready = p.prepare?.().catch(() => { /* Keep the printed layout if an asset cannot load. */ });
  if (p.moving && !still && motionAllowed()) {
    let start = performance.now() - STILL_TIME * 1000;
    let wake: ReturnType<typeof setTimeout> | undefined;
    let last = -Infinity;
    let frame = 0;
    const tick = (now: number) => {
      if (paused?.() && last > 0) {
        const since = performance.now();
        wake = setTimeout(() => {
          start += performance.now() - since;
          frame = requestAnimationFrame(tick);
        }, 250);
        return;
      }
      frame = requestAnimationFrame(tick);
      if (now - last < FRAME_MS) return;
      last = now;
      paintCanvas(canvas, p, (now - start) / 1000, feed?.(now, false));
    };
    const run = () => {
      cancelAnimationFrame(frame);
      clearTimeout(wake);
      frame = document.hidden ? 0 : requestAnimationFrame(tick);
    };
    document.addEventListener("visibilitychange", run);
    run();
    return () => {
      document.removeEventListener("visibilitychange", run);
      cancelAnimationFrame(frame);
      clearTimeout(wake);
    };
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const repaint = () => paintCanvas(canvas, p, STILL_TIME, feed?.(performance.now(), true));
  // While resizing the old picture stretches; it is repainted once resizing pauses.
  const observer = new ResizeObserver(() => {
    clearTimeout(timer);
    timer = setTimeout(repaint, 140);
  });
  observer.observe(canvas);
  repaint();
  let active = true;
  ready?.then(() => { if (active) repaint(); });
  return () => {
    active = false;
    observer.disconnect();
    clearTimeout(timer);
  };
}

/** Something other than the user's switch holds backgrounds still. */
export const motionChanged = computed(() => motionReduced.value || onBattery.value);
