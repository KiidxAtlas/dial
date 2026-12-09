/** A colour theme: its own dark and light sets (palettes.css; "graphite" is the default set).
 *  The swatches draw the picker previews across Desktop and Web. */
export interface PaletteInfo {
  id: string;
  name: string;
  dark: { bg: string; surface: string; accent: string };
  light: { bg: string; surface: string; accent: string };
}

export const PALETTES: PaletteInfo[] = [
  { id: "graphite", name: "Graphite", dark: { bg: "#161616", surface: "#1e1e1e", accent: "#e3b341" }, light: { bg: "#f3f3f1", surface: "#e6e6e2", accent: "#7b5400" } },
  { id: "studio", name: "Studio", dark: { bg: "#151917", surface: "#1c211e", accent: "#5fb08d" }, light: { bg: "#f4f5f2", surface: "#e7e9e4", accent: "#27684c" } },
  { id: "rust", name: "Rust", dark: { bg: "#191615", surface: "#211d1b", accent: "#e08a5c" }, light: { bg: "#f6f4f2", surface: "#e9e5e1", accent: "#954321" } },
  { id: "midnight", name: "Midnight", dark: { bg: "#14161c", surface: "#1b1e25", accent: "#7aa2f7" }, light: { bg: "#f4f5f8", surface: "#e6e8ee", accent: "#2f57b6" } },
  { id: "plum", name: "Plum", dark: { bg: "#18151a", surface: "#201c22", accent: "#c792dd" }, light: { bg: "#f6f4f6", surface: "#e9e5e9", accent: "#7a4597" } },
];
