// Device preferences shared by the main webview, Companion, and the UI preview.
import { PALETTES, type PaletteInfo } from "@kiidxatlas/dial-design-system";
import { devicePreference } from "./devicePreference.ts";

export { PALETTES, type PaletteInfo };
export const ZOOM_STEPS = [0.8, 0.9, 1, 1.1, 1.2, 1.35, 1.5];
export const TRANSCRIPT_SIZE = { min: 12, max: 24, default: 15 } as const;
export type Theme = "system" | "light" | "dark";

export interface AppearancePrefs {
  theme: Theme;
  /** Colour theme id from PALETTES. */
  palette: string;
  /** Webview zoom; 1 is 100%. */
  zoom: number;
  /** Message text size in CSS pixels before webview zoom. */
  transcriptSize: number;
  /** Draw `dial-app` blocks as interactive cards; off shows their JSON. */
  cards: boolean;
  /** Draw `mermaid` blocks as diagrams and charts; off shows their source. */
  diagrams: boolean;
  companionCafe: 'off' | 'still' | 'animated';
}

const DEFAULTS: AppearancePrefs = {
  theme: 'system', palette: 'graphite', zoom: 1, transcriptSize: TRANSCRIPT_SIZE.default,
  cards: true, diagrams: true, companionCafe: 'off',
};

function parseAppearance(raw: string | null): AppearancePrefs {
  try {
    const value = raw ? JSON.parse(raw) : null;
    const theme = value?.theme;
    return {
      theme: theme === 'light' || theme === 'dark' ? theme : DEFAULTS.theme,
      palette: PALETTES.some(p => p.id === value?.palette) ? value.palette : DEFAULTS.palette,
      zoom: ZOOM_STEPS.includes(value?.zoom) ? value.zoom : DEFAULTS.zoom,
      transcriptSize: Number.isInteger(value?.transcriptSize) && value.transcriptSize >= TRANSCRIPT_SIZE.min && value.transcriptSize <= TRANSCRIPT_SIZE.max
        ? value.transcriptSize : DEFAULTS.transcriptSize,
      cards: typeof value?.cards === 'boolean' ? value.cards : DEFAULTS.cards,
      diagrams: typeof value?.diagrams === 'boolean' ? value.diagrams : DEFAULTS.diagrams,
      companionCafe: value?.companionCafe === 'animated' || value?.companionCafe === 'still' ? value.companionCafe : 'off',
    };
  } catch {
    return { ...DEFAULTS };
  }
}

export const appearancePreference = devicePreference('dial.appearance', parseAppearance);

export function systemThemeQuery(): MediaQueryList | null {
  return typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)') : null;
}

export function resolveTheme(theme: Theme, systemDark: boolean): 'light' | 'dark' {
  return theme === 'system' ? (systemDark ? 'dark' : 'light') : theme;
}

/** Put the stored theme and colour theme on <html>, where the stylesheets read them. */
export function applyAppearanceTo(root: HTMLElement, prefs: Pick<AppearancePrefs, 'theme' | 'palette'>, systemDark: boolean) {
  root.dataset.theme = resolveTheme(prefs.theme, systemDark);
  root.dataset.palette = prefs.palette;
}
