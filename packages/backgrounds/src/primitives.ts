import type { Painter } from "./types";

/** A seeded random source (mulberry32), so a preset looks the same every time. */
function rng(seed: number): () => number {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** One "pixel" of the design, which was drawn for a 1600-pixel-wide pane. */
const unitOf = (w: number, h: number) => Math.max(w, h) / 1600;
const TAU = Math.PI * 2;

/** Star field: `density` stars per 1600×1000 design pixels, above `maxY`. */
function stars(ctx: CanvasRenderingContext2D, w: number, h: number, rand: () => number, density: number, maxY = h) {
  const u = unitOf(w, h);
  const count = Math.round((density * (w * maxY)) / (u * u * 1_600_000));
  ctx.fillStyle = "#ffffff";
  for (let i = 0; i < count; i++) {
    const big = rand() > 0.96;
    ctx.globalAlpha = (big ? 0.6 : 0.15) + rand() * 0.5;
    ctx.beginPath();
    ctx.arc(rand() * w, rand() * maxY, Math.max(0.35, (big ? 1.1 + rand() * 0.6 : 0.45 + rand() * 0.5) * u), 0, TAU);
    ctx.fill();
  }
  ctx.globalAlpha = 1;
}

function vertical(ctx: CanvasRenderingContext2D, h: number, stops: [number, string][]) {
  const g = ctx.createLinearGradient(0, 0, 0, h);
  for (const [at, color] of stops) g.addColorStop(at, color);
  return g;
}

/** A soft round light, transparent at its edge. */
function glow(ctx: CanvasRenderingContext2D, x: number, y: number, r: number, rgb: string, alpha: number) {
  const g = ctx.createRadialGradient(x, y, 0, x, y, r);
  g.addColorStop(0, `rgb(${rgb} / ${alpha})`);
  g.addColorStop(1, `rgb(${rgb} / 0)`);
  ctx.fillStyle = g;
  ctx.fillRect(x - r, y - r, r * 2, r * 2);
}

/** A filled ridge line: the sum of sines `waves` ([cycles across, phase, share]) around `base`. */
function ridge(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  base: number,
  amp: number,
  waves: [number, number, number][],
  fill: string | CanvasGradient,
) {
  const step = Math.max(1, unitOf(w, h) * 3);
  ctx.beginPath();
  ctx.moveTo(0, h);
  for (let x = 0; x <= w + step; x += step) {
    let y = 0;
    for (const [cycles, phase, share] of waves) y += Math.sin((x / w) * cycles * TAU + phase) * share;
    ctx.lineTo(x, base + y * amp);
  }
  ctx.lineTo(w, h);
  ctx.closePath();
  ctx.fillStyle = fill;
  ctx.fill();
}

/** Light streaks sweeping around a far horizon, under a field of stars. */
export const warp: Painter = (ctx, w, h) => {
  const rand = rng(7);
  const u = unitOf(w, h);
  ctx.fillStyle = "#030308";
  ctx.fillRect(0, 0, w, h);
  stars(ctx, w, h, rand, 420);
  const cx = w * 0.5;
  const cy = h * 0.6;
  ctx.globalCompositeOperation = "lighter";
  glow(ctx, cx, cy + h * 0.06, w * 0.45, "90 120 255", 0.1);
  ctx.lineCap = "round";
  const paths = (count: number, draw: (t: number, rx: number, ry: number, a: number, span: number) => void) => {
    for (let i = 0; i < count; i++) {
      const t = rand();
      const r = (0.16 + t * t * 1.3) * w;
      const a = -0.12 + rand() * (Math.PI + 0.24);
      draw(t, r * 1.2, r * 0.38, a, 0.05 + rand() * 0.8);
    }
  };
  const color = (t: number) => {
    const p = rand();
    if (t < 0.16) return p < 0.7 ? "235 240 255" : "150 185 255";
    if (t < 0.3) return p < 0.75 ? "230 50 62" : "255 140 120";
    if (t < 0.55) return p < 0.6 ? "120 150 235" : "210 220 255";
    return p < 0.7 ? "70 90 190" : "150 120 230";
  };
  paths(1600, (t, rx, ry, a, span) => {
    ctx.strokeStyle = `rgb(${color(t)})`;
    ctx.globalAlpha = (0.06 + rand() * 0.45) * (1 - t * 0.55);
    ctx.lineWidth = (0.4 + rand() * 1.3) * u * (1 + t * 1.5);
    ctx.beginPath();
    ctx.ellipse(cx, cy, rx, ry, -0.05, a, a + span);
    ctx.stroke();
  });
  paths(3200, (t, rx, ry, a) => {
    ctx.fillStyle = `rgb(${color(t)})`;
    ctx.globalAlpha = 0.2 + rand() * 0.7;
    const x = cx + Math.cos(a) * rx;
    const y = cy + Math.sin(a) * ry;
    ctx.beginPath();
    ctx.arc(x, y, (0.5 + rand() * 1.1) * u * (1 + t), 0, TAU);
    ctx.fill();
  });
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = "source-over";
};

/** Desert dunes at dusk, in the clay of Dial's accent. */
export const dune: Painter = (ctx, w, h) => {
  const rand = rng(11);
  ctx.fillStyle = vertical(ctx, h, [
    [0, "#0f0b14"],
    [0.38, "#2c1823"],
    [0.56, "#7e3f35"],
    [0.66, "#d98a63"],
  ]);
  ctx.fillRect(0, 0, w, h);
  stars(ctx, w, h, rand, 260, h * 0.4);
  ctx.globalCompositeOperation = "lighter";
  glow(ctx, w * 0.64, h * 0.62, w * 0.42, "242 150 110", 0.32);
  glow(ctx, w * 0.64, h * 0.62, w * 0.06, "255 214 180", 0.9);
  ctx.globalCompositeOperation = "source-over";
  const layers: [string, string][] = [
    ["#a35540", "#6e3530"],
    ["#7a3a31", "#4a2324"],
    ["#4f2422", "#2e1618"],
    ["#2e1515", "#1a0e0f"],
    ["#160b0b", "#0b0607"],
  ];
  layers.forEach(([top, bottom], k) => {
    const base = h * (0.6 + k * 0.085);
    const g = ctx.createLinearGradient(0, base - h * 0.08, 0, h);
    g.addColorStop(0, top);
    g.addColorStop(1, bottom);
    ridge(
      ctx,
      w,
      h,
      base,
      h * (0.035 + k * 0.012),
      [
        [0.8 + rand() * 0.8, rand() * TAU, 0.6],
        [2 + rand() * 2, rand() * TAU, 0.3],
        [6 + rand() * 4, rand() * TAU, 0.1],
      ],
      g,
    );
  });
};

/** Warm lights drifting and blinking over dark hills at night. */
export const fireflies: Painter = (ctx, w, h, time) => {
  const rand = rng(53);
  const u = unitOf(w, h);
  ctx.fillStyle = vertical(ctx, h, [
    [0, "#04060a"],
    [0.7, "#0a100f"],
    [1, "#0c1210"],
  ]);
  ctx.fillRect(0, 0, w, h);
  stars(ctx, w, h, rand, 160, h * 0.5);
  ridge(ctx, w, h, h * 0.8, h * 0.06, [
    [1.1, 0.6, 0.6],
    [3.4, 2.1, 0.3],
    [9, 1.2, 0.1],
  ], "#060a09");
  ridge(ctx, w, h, h * 0.9, h * 0.05, [
    [0.8, 2.4, 0.6],
    [4.6, 0.9, 0.3],
    [13, 0.2, 0.1],
  ], "#030505");
  ctx.globalCompositeOperation = "lighter";
  for (let i = 0; i < 120; i++) {
    const [bx, by] = [rand(), 0.35 + rand() * 0.6];
    const [fx, fy, fp] = [0.05 + rand() * 0.12, 0.04 + rand() * 0.1, 0.4 + rand() * 0.9];
    const [px, py, pp] = [rand() * TAU, rand() * TAU, rand() * TAU];
    const warm = rand() < 0.7 ? "255 196 110" : "217 119 87";
    const x = w * (bx + 0.05 * Math.sin(time * fx + px) + 0.02 * Math.sin(time * fx * 3.1 + py));
    const y = h * (by + 0.04 * Math.cos(time * fy + py));
    const light = Math.pow(Math.max(0, Math.sin(time * fp + pp)), 3);
    if (light < 0.02) continue;
    const size = (0.6 + by) * u;
    glow(ctx, x, y, 16 * size, warm, 0.35 * light);
    ctx.fillStyle = `rgb(255 236 190 / ${light})`;
    ctx.beginPath();
    ctx.arc(x, y, 1.4 * size, 0, TAU);
    ctx.fill();
  }
  ctx.globalCompositeOperation = "source-over";
};
