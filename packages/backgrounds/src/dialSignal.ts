import type { Painter, Signal } from "./types";

/**
 * The stations Dial's live background tunes to, in band order. The app picks one from what the
 * agent is doing; colours are the website's flat accents ("ink" follows the theme).
 */
export const DIAL_STATIONS = [
  { id: "standby", label: "Standby", rgb: "ink" },
  { id: "thinking", label: "Thinking", rgb: "181 217 192" },
  { id: "reading", label: "Reading", rgb: "127 181 196" },
  { id: "editing", label: "Editing", rgb: "242 151 107" },
  { id: "running", label: "Running", rgb: "90 165 143" },
  { id: "browsing", label: "Browsing", rgb: "127 160 214" },
  { id: "answering", label: "Answering", rgb: "240 178 122" },
  { id: "waiting", label: "Your turn", rgb: "229 71 42" },
] as const;

export type DialStationId = (typeof DIAL_STATIONS)[number]["id"];

const ROSE = "229 71 42";
const TEAL = "90 165 143";
const SHEETS = {
  dark: { canvas: "13 22 20", paper: "22 35 31", ink: "243 233 218" },
  light: { canvas: "233 220 198", paper: "246 238 223", ink: "16 32 28" },
} as const;

/** What a thumbnail shows: mid-turn, editing. */
export function demoSignal(theme: "light" | "dark" = "dark"): Signal {
  return { theme, station: 3, target: 3, level: 0.7, phase: 2.2, sinceBurst: Infinity, sinceDone: Infinity, fault: 0, readout: "00:42 · 7 CALLS" };
}

const ink = (rgb: string, alpha: number) => `rgb(${rgb} / ${alpha})`;

/** A stable pseudo-random value in [0, 1) for index `i` (well mixed, so neighbours differ). */
function noise(i: number) {
  let x = Math.imul((i | 0) ^ 0x2c1b3c6d, 0x297a2d39);
  x = Math.imul(x ^ (x >>> 15), 0x85ebca6b);
  x = Math.imul(x ^ (x >>> 13), 0xc2b2ae35);
  return ((x ^ (x >>> 16)) >>> 0) / 2 ** 32;
}

function mix(a: string, b: string, t: number) {
  const pa = a.split(" ").map(Number);
  const pb = b.split(" ").map(Number);
  return pa.map((v, i) => Math.round(v + (pb[i] - v) * t)).join(" ");
}

const grains = new Map<string, CanvasImageSource>();
/** Paper grain, tiled: specks of ink, made once per theme. */
function grain(theme: "light" | "dark"): CanvasImageSource | null {
  const cached = grains.get(theme);
  if (cached) return cached;
  if (typeof document === "undefined") return null;
  const tile = document.createElement("canvas");
  tile.width = tile.height = 160;
  const g = tile.getContext("2d");
  if (!g) return null;
  const rgb = SHEETS[theme].ink;
  for (let i = 0; i < 2600; i++) {
    g.fillStyle = ink(rgb, (theme === "dark" ? 0.05 : 0.09) * (0.4 + noise(i * 5 + 3)));
    g.fillRect(Math.floor(noise(i * 5) * 160), Math.floor(noise(i * 5 + 1) * 160), 1, 1);
  }
  grains.set(theme, tile);
  return tile;
}

/**
 * Dial's live faceplate, after the website: a paper sheet with a tuning band under a fixed needle,
 * a signal trace along the bottom and registration marks. The app tunes it to what the agent is
 * doing (`Signal`); a turn's events show as static on the trace, a finished turn as a pulse running
 * along it, and a failure turns the needle rose.
 */
export const dialSignal: Painter = (ctx, w, h, time, given) => {
  const s = given ?? demoSignal();
  const sheet = SHEETS[s.theme];
  const k = Math.min(1.6, Math.max(0.85, w / 1300));
  const colour = (i: number) => {
    const at = DIAL_STATIONS[Math.min(DIAL_STATIONS.length - 1, Math.max(0, i))].rgb;
    return at === "ink" ? sheet.ink : at;
  };
  const lo = Math.floor(s.station);
  let tuned = mix(colour(lo), colour(lo + 1), s.station - lo);
  tuned = mix(tuned, ROSE, s.fault);

  ctx.save();
  ctx.fillStyle = ink(sheet.canvas, 1);
  ctx.fillRect(0, 0, w, h);
  // The printed sheet: lighter toward the middle, and a wash of the tuned colour while busy.
  const sheetGlow = ctx.createRadialGradient(w / 2, h * 0.45, 0, w / 2, h * 0.45, Math.hypot(w, h) * 0.6);
  sheetGlow.addColorStop(0, ink(sheet.paper, 0.9));
  sheetGlow.addColorStop(1, ink(sheet.paper, 0));
  ctx.fillStyle = sheetGlow;
  ctx.fillRect(0, 0, w, h);
  const wash = ctx.createRadialGradient(w / 2, h, 0, w / 2, h, Math.max(w, h) * 0.7);
  wash.addColorStop(0, ink(tuned, (s.theme === "dark" ? 0.1 : 0.12) * (0.3 + s.level * 0.7)));
  wash.addColorStop(1, ink(tuned, 0));
  ctx.fillStyle = wash;
  ctx.fillRect(0, 0, w, h);
  const tile = grain(s.theme);
  const pattern = tile ? ctx.createPattern(tile, "repeat") : null;
  if (pattern) {
    ctx.fillStyle = pattern;
    ctx.fillRect(0, 0, w, h);
  }

  const font = (size: number) => `700 ${size * k}px "Space Mono", ui-monospace, monospace`;
  const spaced = (em: number) => {
    if ("letterSpacing" in ctx) (ctx as { letterSpacing: string }).letterSpacing = `${em * 10 * k}px`;
  };

  // Tuning band: the ruler slides, the needle stays.
  const cx = w / 2;
  const top = Math.round(Math.max(64, h * 0.1));
  const bandH = 46 * k;
  const sp = Math.min(280, Math.max(150, w * 0.2)) * k ** 0.3;
  ctx.fillStyle = ink(sheet.ink, 0.3);
  ctx.fillRect(0, top, w, 1.5);
  ctx.fillRect(0, top + bandH, w, 1.5);
  const first = Math.floor(((-cx - sp) / sp + s.station) * 10);
  const last = Math.ceil(((w - cx + sp) / sp + s.station) * 10);
  for (let t = first; t <= last; t++) {
    const x = Math.round(cx + (t / 10 - s.station) * sp);
    const major = t % 5 === 0;
    ctx.fillStyle = ink(sheet.ink, major ? 0.45 : 0.26);
    ctx.fillRect(x, top, major ? 1.5 : 1, (major ? 12 : 7) * k);
  }
  ctx.font = font(10);
  spaced(0.12);
  ctx.textAlign = "center";
  ctx.textBaseline = "top";
  DIAL_STATIONS.forEach((station, i) => {
    const x = cx + (i - s.station) * sp;
    if (x < -sp || x > w + sp) return;
    const near = Math.max(0, 1 - Math.abs(i - s.station));
    const box = 10 * k;
    const y = top + 15 * k;
    ctx.fillStyle = ink(colour(i), 1);
    ctx.fillRect(x - box / 2, y, box, box);
    ctx.strokeStyle = ink(sheet.ink, 0.8);
    ctx.lineWidth = 1.5;
    ctx.strokeRect(x - box / 2, y, box, box);
    const text = `${String(i).padStart(2, "0")} ${station.label.toUpperCase()}`;
    const ty = y + box + 5 * k;
    if (i === s.target) {
      const tw = ctx.measureText(text).width + 8 * k;
      ctx.fillStyle = ink(s.fault > 0.5 && i === 0 ? ROSE : sheet.ink, 0.35 + near * 0.65);
      ctx.fillRect(x - tw / 2, ty - 2 * k, tw, 14 * k);
      ctx.fillStyle = ink(sheet.paper, 1);
    } else {
      ctx.fillStyle = ink(sheet.ink, 0.35);
    }
    ctx.fillText(s.fault > 0.5 && i === 0 && i === s.target ? "00 FAULT" : text, x, ty);
  });
  // The needle, coloured by the station it sits on; brighter while a turn is busy.
  const glow = ctx.createLinearGradient(cx - 40 * k, 0, cx + 40 * k, 0);
  glow.addColorStop(0, ink(tuned, 0));
  glow.addColorStop(0.5, ink(tuned, 0.18 * s.level + 0.1 * s.fault));
  glow.addColorStop(1, ink(tuned, 0));
  ctx.fillStyle = glow;
  ctx.fillRect(cx - 40 * k, top, 80 * k, bandH);
  ctx.fillStyle = ink(tuned, 1);
  ctx.fillRect(cx - 1.5 * k, top - 6 * k, 3 * k, 30 * k);
  ctx.strokeStyle = ink(s.theme === "dark" ? "3 7 6" : sheet.ink, 0.9);
  ctx.lineWidth = 1;
  ctx.strokeRect(cx - 1.5 * k, top - 6 * k, 3 * k, 30 * k);

  // Signal trace: a flatline on standby, a frequency per station, static after each event and
  // a pulse that runs along it when a turn finishes.
  const traceY = h - 62 * k;
  const amp = 20 * k;
  const freq = 1.4 + s.station * 0.55;
  const frame = Math.floor(time * 30);
  const burst = s.sinceBurst < 0.9 ? (1 - s.sinceBurst / 0.9) ** 2 * 0.9 : 0;
  const static_ = burst + 0.04 + s.fault * 0.12;
  const pulseAt = s.sinceDone < 1.6 ? s.sinceDone / 1.6 : -1;
  const points = 180;
  const path = (lag: number, grainShare: number) => {
    ctx.beginPath();
    for (let i = 0; i <= points; i++) {
      const t = i / points;
      const taper = Math.sin(Math.PI * t) ** 0.6;
      const wave = Math.sin(t * Math.PI * 2 * freq + s.phase - lag) * s.level * 0.62;
      const grit = (noise(i * 131 + frame * 7919) * 2 - 1) * static_ * grainShare;
      const pulse = pulseAt < 0 ? 0 : Math.exp(-(((t - pulseAt) / 0.035) ** 2)) * 0.9 * (1 - pulseAt * 0.6);
      const y = traceY - (wave + grit + pulse) * amp * taper;
      if (i) ctx.lineTo(t * w, y);
      else ctx.moveTo(t * w, y);
    }
  };
  const echoRgb = pulseAt < 0 ? tuned : mix(tuned, TEAL, 1 - pulseAt);
  path(0.35, 0.5);
  ctx.strokeStyle = ink(echoRgb, 0.75);
  ctx.lineWidth = 3;
  ctx.lineJoin = "round";
  ctx.stroke();
  path(0, 1);
  ctx.strokeStyle = ink(sheet.ink, 0.34);
  ctx.lineWidth = 1.5;
  ctx.stroke();

  // Faceplate: registration marks and the engraved plate.
  ctx.strokeStyle = ink(sheet.ink, 0.4);
  ctx.lineWidth = 2;
  const m = 12;
  const r = 16;
  for (const [x, y, dx, dy] of [[m, m, 1, 1], [w - m, m, -1, 1], [m, h - m, 1, -1], [w - m, h - m, -1, -1]]) {
    ctx.beginPath();
    ctx.moveTo(x, y + dy * r);
    ctx.lineTo(x, y);
    ctx.lineTo(x + dx * r, y);
    ctx.stroke();
  }
  ctx.font = font(10);
  spaced(0.18);
  ctx.textBaseline = "alphabetic";
  ctx.fillStyle = ink(sheet.ink, 0.45);
  ctx.textAlign = "left";
  const name = s.fault > 0.5 && s.target === 0 ? "FAULT" : DIAL_STATIONS[s.target]?.label.toUpperCase() ?? "";
  ctx.fillText(`DIAL · ${String(s.target).padStart(2, "0")} ${name}`, 32, h - 20);
  ctx.textAlign = "right";
  ctx.fillText(s.readout.toUpperCase(), w - 32, h - 20);
  spaced(0);
  ctx.restore();
};
