// "Night Express": looking out a quiet sleeper-train window into a rainy twilight mountain valley.
// Painted landscape artwork sits behind layered deterministic motion: slowly drifting dusk clouds,
// twinkling stars and an occasional shooting star, drifting valley mist, breathing village lights,
// rippling river glints, passing overhead catenary poles with swaying wires, layered scrolling
// trackside evergreens, passing railway signal lamps, slanted exterior rain, and translucent
// rain beads trickling down the glass.

import type { Painter } from "./types";
import artworkUrl from "./assets/night-express.webp";

let print: HTMLImageElement | undefined;
let loading: Promise<void> | undefined;

export function prepareNightExpress() {
  if (!loading) {
    const image = new Image();
    image.src = artworkUrl;
    loading = image.decode().then(() => { print = image; }).catch((error) => {
      loading = undefined;
      throw error;
    });
  }
  return loading;
}

const ART_W = 1672;
const ART_H = 941;
const TAU = Math.PI * 2;

// Inner glass opening of the painted sleeper-car window frame (in artwork pixels).
const GLASS = { x: 40, y: -8, w: 1582, h: 906, r: 72 };

function rng(seed: number) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const wrap = (x: number, period: number) => ((x % period) + period) % period;
const clamp01 = (x: number) => Math.min(1, Math.max(0, x));

// Warm cottage windows located in the painted valley (artwork coordinates).
const VILLAGE_LIGHTS: readonly [number, number, number, number][] = [
  [559, 773, 1.0, 0.4],
  [566, 783, 0.85, 1.7],
  [610, 781, 0.95, 2.9],
  [729, 799, 1.15, 0.9],
  [752, 801, 0.9, 3.8],
  [769, 801, 0.8, 5.1],
  [921, 726, 0.75, 2.2],
  [951, 734, 0.85, 4.4],
  [1278, 727, 0.9, 1.3],
  [1301, 726, 0.75, 3.3],
  [1430, 753, 0.95, 5.6],
];

// River centerline [y, centerX, halfWidth] measured along the painted valley river.
const RIVER_STOPS: readonly [number, number, number][] = [
  [735, 1182, 34],
  [758, 1130, 52],
  [785, 1048, 78],
  [815, 1004, 88],
  [848, 1068, 108],
  [886, 1218, 128],
];

function riverSpan(y: number): [number, number] {
  for (let i = 1; i < RIVER_STOPS.length; i++) {
    const [y0, c0, w0] = RIVER_STOPS[i - 1];
    const [y1, c1, w1] = RIVER_STOPS[i];
    if (y <= y1) {
      const f = clamp01((y - y0) / (y1 - y0));
      return [c0 + (c1 - c0) * f, w0 + (w1 - w0) * f];
    }
  }
  const [, c, w] = RIVER_STOPS[RIVER_STOPS.length - 1];
  return [c, w];
}

// Precomputed deterministic scene elements (no per-frame allocations).
const STARS = (() => {
  const rand = rng(109);
  return Array.from({ length: 28 }, () => ({
    x: 85 + rand() * 1500,
    y: 24 + rand() * 320,
    r: 0.7 + rand() * 1.05,
    speed: 0.55 + rand() * 0.9,
    phase: rand() * TAU,
    warm: rand() < 0.35,
  }));
})();

const DUSK_CLOUDS = [
  { y: 120, rx: 420, ry: 44, speed: 9, offset: 220, rgb: "94 112 146", alpha: 0.11 },
  { y: 195, rx: 520, ry: 52, speed: 12, offset: 960, rgb: "102 118 150", alpha: 0.1 },
  { y: 315, rx: 480, ry: 48, speed: 15, offset: 540, rgb: "148 124 148", alpha: 0.095 },
  { y: 405, rx: 560, ry: 42, speed: 17, offset: 1410, rgb: "178 138 148", alpha: 0.1 },
];

const MIST_BANKS = [
  { y: 585, rx: 410, ry: 54, speed: 24, offset: 120, alpha: 0.12 },
  { y: 638, rx: 480, ry: 66, speed: 32, offset: 740, alpha: 0.13 },
  { y: 692, rx: 380, ry: 52, speed: 28, offset: 1380, alpha: 0.11 },
  { y: 745, rx: 440, ry: 58, speed: 38, offset: 410, alpha: 0.1 },
  { y: 794, rx: 360, ry: 46, speed: 44, offset: 1120, alpha: 0.085 },
];

const RIVER_GLINTS = (() => {
  const rand = rng(211);
  return Array.from({ length: 28 }, () => {
    const y = 738 + rand() * 148;
    const [cx, hw] = riverSpan(y);
    return {
      y,
      cx,
      hw,
      u: (rand() - 0.5) * 1.45,
      len: 16 + rand() * 40,
      speed: 0.4 + rand() * 0.65,
      phase: rand() * TAU,
    };
  });
})();

const RAIN_STREAKS = (() => {
  const rand = rng(307);
  return Array.from({ length: 84 }, () => ({
    x0: rand() * 1900,
    y0: rand() * 1000,
    len: 28 + rand() * 48,
    speed: 0.85 + rand() * 0.6,
    alpha: 0.06 + rand() * 0.13,
  }));
})();

const TRICKLE_DROPS = (() => {
  const rand = rng(419);
  return Array.from({ length: 16 }, (_, i) => {
    // Concentrate droplets along the left & right margins and lower glass, keeping center calm.
    const band = i % 4;
    const x = band === 0
      ? 58 + rand() * 290
      : band === 1
        ? 1310 + rand() * 295
        : band === 2
          ? 340 + rand() * 240
          : 1080 + rand() * 240;
    return {
      x,
      startY: 50 + rand() * 430,
      travel: 280 + rand() * 420,
      period: 8.5 + rand() * 8,
      phase: rand(),
      radius: 2.2 + rand() * 2.1,
      wobble: 3.5 + rand() * 6,
      wobbleFreq: 7 + rand() * 6,
      stutter: 12 + Math.floor(rand() * 10),
    };
  });
})();

const CLING_DROPS = (() => {
  const rand = rng(523);
  return Array.from({ length: 46 }, (_, i) => {
    const side = i < 20 ? 0 : i < 40 ? 1 : 2;
    const x = side === 0
      ? 48 + rand() * 220
      : side === 1
        ? 1390 + rand() * 225
        : 270 + rand() * 1120;
    const y = side === 2 ? 730 + rand() * 160 : 120 + rand() * 765;
    return { x, y, r: 1.1 + rand() * 2.2, shimmer: rand() * TAU };
  });
})();

const PINE_TILE_W = 960;
const PINE_TILE_H = 140;
let pineTile: HTMLCanvasElement | null = null;

/** Draw one organic tiered spruce tree onto the cached trackside treeline tile. */
function paintSpruce(
  g: CanvasRenderingContext2D,
  cx: number,
  baseY: number,
  height: number,
  width: number,
  rand: () => number,
) {
  // Slender trunk peeking through lower boughs.
  g.fillRect(cx - width * 0.055, baseY - height * 0.92, width * 0.11, height * 0.95);

  const tiers = 5 + Math.floor(rand() * 3);
  for (let i = 0; i < tiers; i++) {
    const f = i / (tiers - 1); // 0 = crown, 1 = base
    const topY = baseY - height * (1 - f * 0.72);
    const botY = topY + height * (0.2 + f * 0.14);
    const half = width * (0.14 + f * 0.44) * (0.86 + rand() * 0.28);
    const droop = height * (0.02 + f * 0.035);
    const jitterL = (rand() - 0.5) * width * 0.08;
    const jitterR = (rand() - 0.5) * width * 0.08;

    g.beginPath();
    g.moveTo(cx, topY);
    g.quadraticCurveTo(cx - half * 0.55, botY - droop * 0.6, cx - half + jitterL, botY + droop);
    g.lineTo(cx - half * 0.48, botY - droop * 0.25);
    g.lineTo(cx - half * 0.24, botY + droop * 0.55);
    g.lineTo(cx, botY - droop * 0.3);
    g.lineTo(cx + half * 0.24, botY + droop * 0.55);
    g.lineTo(cx + half * 0.48, botY - droop * 0.25);
    g.lineTo(cx + half + jitterR, botY + droop);
    g.quadraticCurveTo(cx + half * 0.55, botY - droop * 0.6, cx, topY);
    g.closePath();
    g.fill();
  }
}

/** Pre-render a seamless trackside pine & brush silhouette strip once so each frame is two blits. */
function getPineTile(): HTMLCanvasElement | null {
  if (pineTile) return pineTile;
  if (typeof document === "undefined") return null;
  const tile = document.createElement("canvas");
  tile.width = PINE_TILE_W;
  tile.height = PINE_TILE_H;
  const g = tile.getContext("2d");
  if (!g) return null;

  const drawWrapped = (fn: (ox: number) => void) => {
    fn(-PINE_TILE_W);
    fn(0);
    fn(PINE_TILE_W);
  };

  // Back misty evergreen ridge (softer indigo-pine tone).
  const randFar = rng(701);
  g.fillStyle = "rgba(21, 34, 46, 0.52)";
  for (let x = 10; x < PINE_TILE_W; x += 26 + randFar() * 34) {
    const h = 44 + randFar() * 54;
    const w = 28 + randFar() * 24;
    const treeSeed = Math.floor(randFar() * 10000);
    drawWrapped((ox) => paintSpruce(g, x + ox, PINE_TILE_H + 8, h, w, rng(treeSeed)));
  }

  // Rolling dark trackside embankment scrub along the very bottom sill.
  g.fillStyle = "rgba(12, 20, 29, 0.82)";
  g.beginPath();
  g.moveTo(0, PINE_TILE_H);
  for (let x = 0; x <= PINE_TILE_W; x += 8) {
    const a = (x / PINE_TILE_W) * TAU;
    const bush = 18 + Math.sin(a * 3) * 5 + Math.sin(a * 9 + 1.1) * 4 + Math.sin(a * 19 + 2.4) * 2.5;
    g.lineTo(x, PINE_TILE_H - bush);
  }
  g.lineTo(PINE_TILE_W, PINE_TILE_H);
  g.closePath();
  g.fill();

  // Foreground dark evergreen spires spaced naturally with occasional open glimpses of the river.
  const randNear = rng(733);
  g.fillStyle = "rgba(11, 18, 27, 0.88)";
  for (let x = 18; x < PINE_TILE_W; x += 38 + randNear() * 68) {
    // Leave occasional low clearings so the valley houses and silver river stay visible.
    if (randNear() < 0.25) continue;
    const h = 36 + randNear() * 64;
    const w = 24 + randNear() * 26;
    const treeSeed = Math.floor(randNear() * 10000);
    drawWrapped((ox) => paintSpruce(g, x + ox, PINE_TILE_H + 6, h, w, rng(treeSeed)));
  }

  pineTile = tile;
  return tile;
}

const POLE_SPACING = 1220;
const POLE_SPEED = 360;
const SIGNAL_PERIOD = 7.4;
const SIGNAL_SPEED = 470;

function clipGlass(ctx: CanvasRenderingContext2D) {
  const { x, y, w, h, r } = GLASS;
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.lineTo(x + w - r, y);
  ctx.quadraticCurveTo(x + w, y, x + w, y + r);
  ctx.lineTo(x + w, y + h - r);
  ctx.quadraticCurveTo(x + w, y + h, x + w - r, y + h);
  ctx.lineTo(x + r, y + h);
  ctx.quadraticCurveTo(x, y + h, x, y + h - r);
  ctx.lineTo(x, y + r);
  ctx.quadraticCurveTo(x, y, x + r, y);
  ctx.closePath();
  ctx.clip();
}

function drawSkyAndClouds(ctx: CanvasRenderingContext2D, t: number) {
  // Subtle high twilight cloud veils drifting lazily across the upper sky.
  const span = GLASS.w + 1080;
  for (const c of DUSK_CLOUDS) {
    const x = GLASS.x - 540 + wrap(c.offset - t * c.speed, span);
    ctx.save();
    ctx.translate(x, c.y);
    ctx.scale(1, c.ry / c.rx);
    const g = ctx.createRadialGradient(0, 0, 0, 0, 0, c.rx);
    g.addColorStop(0, `rgb(${c.rgb} / ${c.alpha})`);
    g.addColorStop(0.55, `rgb(${c.rgb} / ${c.alpha * 0.45})`);
    g.addColorStop(1, `rgb(${c.rgb} / 0)`);
    ctx.fillStyle = g;
    ctx.beginPath();
    ctx.arc(0, 0, c.rx, 0, TAU);
    ctx.fill();
    ctx.restore();
  }

  // Softly twinkling twilight stars.
  for (const s of STARS) {
    const glint = (1 + Math.sin(t * s.speed + s.phase)) * 0.5;
    ctx.globalAlpha = 0.08 + 0.52 * glint ** 3;
    ctx.fillStyle = s.warm ? "#fff1d4" : "#e3ecff";
    ctx.beginPath();
    ctx.arc(s.x, s.y, s.r * (0.75 + 0.35 * glint), 0, TAU);
    ctx.fill();
  }
  ctx.globalAlpha = 1;

  // Quiet shooting star drifting across the high dusk sky every 14 seconds.
  const cycle = Math.floor(t / 14);
  const local = wrap(t, 14);
  if (local < 1.15) {
    const p = local / 1.15;
    const ease = 1 - (1 - p) ** 2;
    const startX = 280 + wrap(cycle * 397, 940);
    const startY = 56 + wrap(cycle * 83, 120);
    const dx = 230;
    const dy = 74;
    const hx = startX + dx * ease;
    const hy = startY + dy * ease;
    const tx = hx - dx * 0.35;
    const ty = hy - dy * 0.35;
    const g = ctx.createLinearGradient(hx, hy, tx, ty);
    g.addColorStop(0, "rgba(246, 250, 255, 0.88)");
    g.addColorStop(1, "rgba(246, 250, 255, 0)");
    ctx.globalAlpha = Math.sin(Math.PI * p) ** 1.3 * 0.78;
    ctx.strokeStyle = g;
    ctx.lineWidth = 1.6;
    ctx.lineCap = "round";
    ctx.beginPath();
    ctx.moveTo(tx, ty);
    ctx.lineTo(hx, hy);
    ctx.stroke();
    ctx.globalAlpha = 1;
  }
}

function drawMist(ctx: CanvasRenderingContext2D, t: number) {
  const span = GLASS.w + 920;
  for (const m of MIST_BANKS) {
    const x = GLASS.x - 460 + wrap(m.offset - t * m.speed, span);
    const breath = 0.76 + 0.24 * Math.sin(t * 0.4 + m.offset);
    ctx.save();
    ctx.translate(x, m.y);
    ctx.scale(1, m.ry / m.rx);
    const g = ctx.createRadialGradient(0, 0, 0, 0, 0, m.rx);
    g.addColorStop(0, `rgba(182, 200, 224, ${m.alpha * breath})`);
    g.addColorStop(0.55, `rgba(154, 176, 204, ${m.alpha * 0.45 * breath})`);
    g.addColorStop(1, "rgba(154, 176, 204, 0)");
    ctx.fillStyle = g;
    ctx.beginPath();
    ctx.arc(0, 0, m.rx, 0, TAU);
    ctx.fill();
    ctx.restore();
  }
}

function drawVillageAndRiver(ctx: CanvasRenderingContext2D, t: number) {
  ctx.save();
  ctx.globalCompositeOperation = "lighter";

  // Cozy breathing cottage windows.
  for (const [x, y, strength, phase] of VILLAGE_LIGHTS) {
    const flicker = 0.56 + 0.27 * Math.sin(t * 1.45 + phase) + 0.17 * Math.sin(t * 3.1 + phase * 2);
    const r = 18 * strength;
    const g = ctx.createRadialGradient(x, y, 0, x, y, r);
    g.addColorStop(0, `rgba(255, 226, 158, ${0.62 * flicker})`);
    g.addColorStop(0.35, `rgba(255, 174, 88, ${0.28 * flicker})`);
    g.addColorStop(1, "rgba(255, 160, 74, 0)");
    ctx.fillStyle = g;
    ctx.fillRect(x - r, y - r, r * 2, r * 2);
  }

  // Gently drifting shimmer streaks along the winding valley river.
  ctx.lineCap = "round";
  for (const r of RIVER_GLINTS) {
    const wave = (1 + Math.sin(t * r.speed + r.phase)) * 0.5;
    const drift = Math.sin(t * 0.55 + r.phase) * 16;
    const x = r.cx + r.u * r.hw * 0.72 + drift;
    const half = r.len * (0.45 + 0.55 * wave) * 0.5;
    ctx.strokeStyle = `rgba(248, 214, 166, ${0.07 + 0.23 * wave ** 2})`;
    ctx.lineWidth = 1.7;
    ctx.beginPath();
    ctx.moveTo(x - half, r.y);
    ctx.lineTo(x + half, r.y);
    ctx.stroke();
  }
  ctx.restore();
}

function drawExteriorRain(ctx: CanvasRenderingContext2D, t: number) {
  ctx.save();
  ctx.lineCap = "round";
  ctx.lineWidth = 1.1;
  const vx = -185;
  const vy = 540;
  for (const drop of RAIN_STREAKS) {
    const x = GLASS.x - 120 + wrap(drop.x0 + t * vx * drop.speed, GLASS.w + 240);
    const y = GLASS.y - 60 + wrap(drop.y0 + t * vy * drop.speed, GLASS.h + 120);
    const dx = -drop.len * 0.32;
    const dy = drop.len;
    ctx.strokeStyle = `rgba(198, 214, 236, ${drop.alpha})`;
    ctx.beginPath();
    ctx.moveTo(x, y);
    ctx.lineTo(x + dx, y + dy);
    ctx.stroke();
  }
  ctx.restore();
}

function drawCatenary(ctx: CanvasRenderingContext2D, t: number) {
  const shift = wrap(t * POLE_SPEED, POLE_SPACING);
  const poles: number[] = [];
  for (let x = GLASS.x + GLASS.w + POLE_SPACING - shift; x >= GLASS.x - POLE_SPACING; x -= POLE_SPACING) {
    poles.push(x);
  }
  poles.reverse();

  // Gentle vertical rail-cadence bounce on the overhead catenary cables.
  const sway = Math.sin(t * 2.4) * 3.5;

  ctx.save();
  // Messenger cable (upper, deeper sag) and contact wire (lower, taut).
  const cables = [
    { y: 218, sag: 54, alpha: 0.44, width: 1.7 },
    { y: 274, sag: 12, alpha: 0.34, width: 1.3 },
  ];
  for (const cable of cables) {
    ctx.strokeStyle = `rgba(18, 25, 38, ${cable.alpha})`;
    ctx.lineWidth = cable.width;
    ctx.beginPath();
    for (let i = 0; i < poles.length - 1; i++) {
      const x0 = poles[i];
      const x1 = poles[i + 1];
      const midX = (x0 + x1) * 0.5;
      if (i === 0) ctx.moveTo(x0, cable.y + sway);
      ctx.quadraticCurveTo(midX, cable.y + cable.sag + sway * 1.35, x1, cable.y + sway);
    }
    ctx.stroke();
  }

  // Vertical catenary dropper hangers connecting the sagging messenger wire to the contact wire.
  ctx.strokeStyle = "rgba(18, 25, 38, 0.24)";
  ctx.lineWidth = 1;
  ctx.beginPath();
  for (let i = 0; i < poles.length - 1; i++) {
    const x0 = poles[i];
    const x1 = poles[i + 1];
    for (let k = 1; k <= 5; k++) {
      const u = k / 6;
      const hx = x0 + (x1 - x0) * u;
      if (hx < GLASS.x - 10 || hx > GLASS.x + GLASS.w + 10) continue;
      // Quadratic Bezier y at parameter u: y0 + 2*u*(1-u)*sag
      const par = 2 * u * (1 - u);
      const topY = 218 + sway + par * (54 + sway * 0.35);
      const botY = 274 + sway + par * (12 + sway * 0.35);
      ctx.moveTo(hx, topY);
      ctx.lineTo(hx, botY);
    }
  }
  ctx.stroke();

  // Passing silhouetted railway catenary masts with diagonal cantilever bracket.
  for (const px of poles) {
    if (px < GLASS.x - 90 || px > GLASS.x + GLASS.w + 90) continue;

    // Motion-softened shadow trail behind the passing mast.
    ctx.fillStyle = "rgba(14, 20, 31, 0.16)";
    ctx.fillRect(px - 11, GLASS.y, 28, GLASS.h);

    // Main tapered steel mast.
    ctx.fillStyle = "rgba(16, 22, 34, 0.68)";
    ctx.beginPath();
    ctx.moveTo(px - 4, GLASS.y);
    ctx.lineTo(px + 4, GLASS.y);
    ctx.lineTo(px + 8, GLASS.y + GLASS.h);
    ctx.lineTo(px - 8, GLASS.y + GLASS.h);
    ctx.closePath();
    ctx.fill();

    // Faint twilight rim catchlight along the leading edge.
    ctx.fillStyle = "rgba(176, 186, 212, 0.14)";
    ctx.fillRect(px - 4.5, GLASS.y, 1.8, GLASS.h);

    // Cantilever bracket & angled stay arm.
    ctx.strokeStyle = "rgba(16, 22, 34, 0.72)";
    ctx.lineWidth = 4.2;
    ctx.beginPath();
    ctx.moveTo(px - 34, 218 + sway);
    ctx.lineTo(px + 38, 218 + sway);
    ctx.moveTo(px - 24, 274 + sway);
    ctx.lineTo(px + 28, 274 + sway);
    ctx.stroke();

    ctx.lineWidth = 2.4;
    ctx.beginPath();
    ctx.moveTo(px, 184 + sway);
    ctx.lineTo(px + 34, 218 + sway);
    ctx.moveTo(px, 244 + sway);
    ctx.lineTo(px - 30, 218 + sway);
    ctx.stroke();

    // Ceramic insulator bells.
    ctx.fillStyle = "rgba(16, 22, 34, 0.76)";
    ctx.fillRect(px - 34, 220 + sway, 5, 7);
    ctx.fillRect(px + 31, 220 + sway, 5, 7);
    ctx.fillRect(px - 24, 276 + sway, 4, 6);
    ctx.fillRect(px + 22, 276 + sway, 4, 6);
  }
  ctx.restore();
}

interface PassingSignal {
  active: boolean;
  x: number;
  y: number;
  emerald: boolean;
  visibility: number;
}

function signalState(t: number): PassingSignal {
  const cycle = Math.floor(t / SIGNAL_PERIOD);
  const local = wrap(t, SIGNAL_PERIOD);
  const startX = GLASS.x + GLASS.w + 180;
  const x = startX - local * SIGNAL_SPEED;
  const active = x > GLASS.x - 220 && x < GLASS.x + GLASS.w + 220;
  const norm = clamp01((x - GLASS.x) / GLASS.w);
  const visibility = active ? Math.sin(Math.PI * norm) : 0;
  return { active, x, y: 786, emerald: cycle % 3 === 1, visibility };
}

function drawTracksidePinesAndSignal(ctx: CanvasRenderingContext2D, t: number, sig: PassingSignal) {
  const baseY = GLASS.y + GLASS.h + 4;
  const tile = getPineTile();

  ctx.save();
  // Seamless multi-layer organic evergreen treeline scrolling smoothly along the lower embankment.
  if (tile) {
    const scroll = wrap(t * 195, PINE_TILE_W);
    const drawY = baseY - PINE_TILE_H;
    for (let x = GLASS.x - scroll; x < GLASS.x + GLASS.w; x += PINE_TILE_W) {
      ctx.drawImage(tile, x, drawY);
    }
  }

  // Occasional passing trackside railway block signal lamp.
  if (sig.active) {
    ctx.fillStyle = "rgba(11, 16, 24, 0.88)";
    ctx.fillRect(sig.x - 2.6, sig.y - 10, 5.2, baseY - sig.y + 10);
    // Hooded signal head silhouette.
    ctx.beginPath();
    ctx.roundRect(sig.x - 8, sig.y - 16, 16, 28, 6);
    ctx.fill();

    // Luminous bloom in the misty dusk air + crisp lens core.
    const rgb = sig.emerald ? "88 232 184" : "255 182 96";
    const core = sig.emerald ? "#dcfff2" : "#fff2d0";
    ctx.globalCompositeOperation = "lighter";
    const r = 155;
    const glow = ctx.createRadialGradient(sig.x, sig.y, 0, sig.x, sig.y, r);
    glow.addColorStop(0, `rgb(${rgb} / 0.78)`);
    glow.addColorStop(0.2, `rgb(${rgb} / 0.3)`);
    glow.addColorStop(0.55, `rgb(${rgb} / 0.08)`);
    glow.addColorStop(1, `rgb(${rgb} / 0)`);
    ctx.fillStyle = glow;
    ctx.fillRect(sig.x - r, sig.y - r, r * 2, r * 2);

    ctx.fillStyle = core;
    ctx.beginPath();
    ctx.arc(sig.x, sig.y, 4.1, 0, TAU);
    ctx.fill();
  }
  ctx.restore();
}

function drawWindowGlass(ctx: CanvasRenderingContext2D, t: number, sig: PassingSignal) {
  ctx.save();

  // Passing trackside signal sheen gliding softly across the wet glass pane.
  if (sig.active && sig.visibility > 0.01) {
    const rgb = sig.emerald ? "110 236 192" : "255 186 112";
    const sheen = ctx.createRadialGradient(sig.x, sig.y - 80, 0, sig.x, sig.y - 80, 500);
    sheen.addColorStop(0, `rgb(${rgb} / ${0.11 * sig.visibility})`);
    sheen.addColorStop(1, `rgb(${rgb} / 0)`);
    ctx.globalCompositeOperation = "lighter";
    ctx.fillStyle = sheen;
    ctx.fillRect(GLASS.x, GLASS.y, GLASS.w, GLASS.h);
    ctx.globalCompositeOperation = "source-over";
  }

  // Stationary translucent micro-droplets clinging near the corners and lower sill.
  for (const d of CLING_DROPS) {
    const dist = sig.active ? Math.hypot(d.x - sig.x, d.y - sig.y) : 9999;
    const hit = Math.max(0, 1 - dist / 460) * sig.visibility;
    const glint = 0.55 + 0.45 * Math.sin(t * 0.9 + d.shimmer);

    // Subtle dark refraction lip + translucent glass rim (matches painted corner droplets).
    ctx.fillStyle = "rgba(10, 15, 24, 0.24)";
    ctx.beginPath();
    ctx.arc(d.x + 0.5, d.y + 0.9, d.r * 1.04, 0, TAU);
    ctx.fill();

    ctx.strokeStyle = hit > 0.05
      ? sig.emerald
        ? `rgba(176, 255, 226, ${0.28 + 0.45 * hit})`
        : `rgba(255, 220, 162, ${0.28 + 0.45 * hit})`
      : `rgba(218, 228, 244, ${0.16 + 0.14 * glint})`;
    ctx.lineWidth = 0.85;
    ctx.beginPath();
    ctx.arc(d.x, d.y, d.r, 0, TAU);
    ctx.stroke();

    // Crisp pinpoint specular highlight on the upper-left rim.
    ctx.fillStyle = hit > 0.05
      ? sig.emerald
        ? `rgba(204, 255, 236, ${0.45 + 0.45 * hit})`
        : `rgba(255, 232, 186, ${0.45 + 0.45 * hit})`
      : `rgba(232, 240, 255, ${0.24 + 0.22 * glint})`;
    ctx.beginPath();
    ctx.arc(d.x - d.r * 0.3, d.y - d.r * 0.3, Math.max(0.55, d.r * 0.3), 0, TAU);
    ctx.fill();
  }

  // Animated trickling rain beads with realistic stop-start surface-tension motion.
  for (const drop of TRICKLE_DROPS) {
    const cycle = wrap(t / drop.period + drop.phase, 1);
    let fade = 1;
    let progress = 0;
    let size = drop.radius;
    if (cycle < 0.16) {
      const f = cycle / 0.16;
      fade = f;
      size = drop.radius * (0.55 + 0.45 * f);
    } else if (cycle < 0.9) {
      const u = (cycle - 0.16) / 0.74;
      progress = clamp01(u - Math.sin(u * drop.stutter * TAU) / (drop.stutter * TAU * 1.45));
    } else {
      progress = 1;
      fade = 1 - (cycle - 0.9) / 0.1;
    }

    const y = drop.startY + progress * drop.travel;
    if (y > GLASS.y + GLASS.h - 4) continue;
    const x = drop.x + Math.sin(progress * drop.wobbleFreq) * drop.wobble;

    // Whisper-faint wet condensation trail behind the sliding drop.
    if (progress > 0.01) {
      const tailLen = Math.min(115, progress * drop.travel);
      const topY = y - tailLen;
      const trail = ctx.createLinearGradient(x, topY, x, y);
      trail.addColorStop(0, "rgba(196, 212, 234, 0)");
      trail.addColorStop(1, `rgba(196, 212, 234, ${0.12 * fade})`);
      ctx.strokeStyle = trail;
      ctx.lineWidth = Math.max(0.75, size * 0.32);
      ctx.lineCap = "round";
      ctx.beginPath();
      const steps = 6;
      for (let s = 0; s <= steps; s++) {
        const py = topY + (tailLen * s) / steps;
        const p = clamp01((py - drop.startY) / drop.travel);
        const px = drop.x + Math.sin(p * drop.wobbleFreq) * drop.wobble;
        if (s === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      }
      ctx.stroke();
    }

    // Translucent glass bead: delicate refractive shadow, fine glass rim, tiny crescent glint.
    const dist = sig.active ? Math.hypot(x - sig.x, y - sig.y) : 9999;
    const hit = Math.max(0, 1 - dist / 480) * sig.visibility;

    ctx.globalAlpha = fade;
    ctx.fillStyle = "rgba(10, 15, 24, 0.28)";
    ctx.beginPath();
    ctx.ellipse(x + 0.6, y + 1.2, size * 0.92, size * 1.32, 0, 0, TAU);
    ctx.fill();

    ctx.fillStyle = "rgba(164, 184, 212, 0.14)";
    ctx.beginPath();
    ctx.ellipse(x, y, size * 0.86, size * 1.24, 0, 0, TAU);
    ctx.fill();

    ctx.strokeStyle = hit > 0.05
      ? sig.emerald
        ? `rgba(182, 255, 228, ${0.34 + 0.45 * hit})`
        : `rgba(255, 224, 168, ${0.34 + 0.45 * hit})`
      : "rgba(218, 228, 245, 0.28)";
    ctx.lineWidth = 0.85;
    ctx.stroke();

    // Small bright specular catchlight on the upper-left edge + warm bottom refraction glint.
    ctx.fillStyle = hit > 0.05
      ? sig.emerald
        ? `rgba(212, 255, 238, ${0.52 + 0.42 * hit})`
        : `rgba(255, 236, 192, ${0.52 + 0.42 * hit})`
      : "rgba(238, 244, 255, 0.46)";
    ctx.beginPath();
    ctx.arc(x - size * 0.24, y - size * 0.36, Math.max(0.65, size * 0.28), 0, TAU);
    ctx.fill();

    ctx.fillStyle = "rgba(255, 214, 156, 0.22)";
    ctx.beginPath();
    ctx.arc(x + size * 0.1, y + size * 0.56, Math.max(0.55, size * 0.22), 0, TAU);
    ctx.fill();
    ctx.globalAlpha = 1;
  }

  // Whisper-quiet warm sleeper-cabin interior reflection along the lower corners.
  const railBreath = 0.72 + 0.28 * Math.sin(t * 2.2) * Math.cos(t * 0.85);
  ctx.globalCompositeOperation = "lighter";
  for (const cx of [GLASS.x + 120, GLASS.x + GLASS.w - 120]) {
    const g = ctx.createRadialGradient(cx, GLASS.y + GLASS.h + 20, 0, cx, GLASS.y + GLASS.h + 20, 320);
    g.addColorStop(0, `rgba(246, 182, 114, ${0.08 * railBreath})`);
    g.addColorStop(1, "rgba(246, 182, 114, 0)");
    ctx.fillStyle = g;
    ctx.fillRect(cx - 320, GLASS.y + GLASS.h - 300, 640, 320);
  }
  ctx.restore();
}

export const nightExpress: Painter = (ctx, w, h, elapsedSeconds) => {
  if (!print) {
    ctx.fillStyle = "#192334";
    ctx.fillRect(0, 0, w, h);
    return;
  }

  // Cover the pane; bias vertically so both the quiet dusk sky and valley/sill stay visible.
  const scale = Math.max(w / print.naturalWidth, h / print.naturalHeight);
  ctx.save();
  ctx.translate((w - print.naturalWidth * scale) * 0.5, (h - print.naturalHeight * scale) * 0.64);
  ctx.scale(scale, scale);
  ctx.drawImage(print, 0, 0);

  // Clip all exterior and window-pane motion strictly inside the painted train window frame.
  ctx.save();
  clipGlass(ctx);

  const t = elapsedSeconds * 0.5; // Run every layer at half speed so the scenery and reflections stay in sync.
  const sig = signalState(t);
  drawSkyAndClouds(ctx, t);
  drawMist(ctx, t);
  drawVillageAndRiver(ctx, t);
  drawExteriorRain(ctx, t);
  drawCatenary(ctx, t);
  drawTracksidePinesAndSignal(ctx, t, sig);
  drawWindowGlass(ctx, t, sig);

  ctx.restore();
  ctx.restore();
};

export const NIGHT_EXPRESS_DIMENSIONS = { width: ART_W, height: ART_H };
