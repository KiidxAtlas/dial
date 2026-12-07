// "Flowline Library": a dense wall of books drawn with fine horizontal rules over still colored
// currents. Pages turn in an open book, and two short runs of books pull their rules into an
// object and back. Every movement repeats after `PERIOD` seconds.

import type { Painter } from "./types";

type Ctx = CanvasRenderingContext2D;

const TAU = 2 * Math.PI;
const PERIOD = 40;
/** Logical height. The width follows the pane, so books keep their proportions. */
const H = 900;
const PITCH = 104;
const BOARD = 9;
const POST = 15;
const TOP = 14;
/** Spacing of the rules that draw every book. */
const STEP = 2.6;
const GILT = "#e7c27e";
const PAPER = "#eedfc2";
/** Book cloth: a dark fill and the lighter rules drawn over it. */
const CLOTH: readonly (readonly [fill: string, rule: string])[] = [
  ["#15302f", "#62c3b1"],
  ["#331a25", "#de8197"],
  ["#33271a", "#e6ae69"],
  ["#18223e", "#89a9ee"],
  ["#291c38", "#bd9de6"],
  ["#222c19", "#adc57c"],
  ["#361e18", "#e78d66"],
  ["#1a2a34", "#82b9d0"],
  ["#2e2a1d", "#d6c38a"],
];
const CURRENT = ["#2f9188", "#4a67ba", "#8b60b8", "#c26b82", "#cc9853"];

const mix = (a: number, b: number, f: number) => a + (b - a) * f;
const ease = (x: number) => {
  const f = Math.max(0, Math.min(1, x));
  return f * f * (3 - 2 * f);
};

function random(seed: number) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function stroke(ctx: Ctx, color: string | CanvasGradient, alpha: number, width: number) {
  ctx.strokeStyle = color;
  ctx.globalAlpha = alpha;
  ctx.lineWidth = width;
  ctx.stroke();
}

interface Book { x: number; w: number; h: number; base: number; cloth: number; pattern: number; lean: number }
interface Flat { dx: number; len: number; thick: number; cloth: number }
interface Stack { x: number; base: number; books: Flat[] }
interface Shape { h: number; r: (y: number) => number; detail?: (ctx: Ctx, cx: number, base: number, alpha: number, px: number) => void }
interface Morph { cx: number; base: number; books: Book[]; start: number; shapes: Shape[] }
interface Layout {
  width: number;
  posts: number[];
  boards: number[];
  windowBay: number;
  books: Book[];
  stacks: Stack[];
  morphs: Morph[];
  page: { x: number; base: number; cloth: number };
  window: { cx: number; half: number; top: number; bottom: number; stars: [number, number][] };
}

/** Headbands at both ends of each spine, plus a title band on most books. */
function isBand(y: number, h: number, pattern: number) {
  const fromTop = h - y;
  if (y < 3.5 || (fromTop > 3 && fromTop < 6.5)) return true;
  if (pattern === 1) return Math.abs(y - h * .78) < 2;
  if (pattern === 2) return Math.abs(y - h * .25) < 1.4 || Math.abs(y - h * .75) < 1.4;
  if (pattern === 3) return Math.abs(y - h * .62) < 3.2;
  return false;
}

const pick = (rand: () => number) => Math.floor(rand() * CLOTH.length);

/** Fill a shelf from `a` to `b` with runs of books, matching sets, a few stacks and gaps. */
function fill(rand: () => number, a: number, b: number, base: number, books: Book[], stacks: Stack[]) {
  let x = a + rand() * 3;
  while (b - x > 9) {
    const r = rand(), room = b - x;
    if (r < .06 && room > 50) {
      x += 6 + rand() * 18;
      continue;
    }
    if (r < .13 && room > 76) {
      const len = 46 + rand() * 20, count = 2 + Math.floor(rand() * 3), flats: Flat[] = [];
      for (let i = 0; i < count; i++) flats.push({ dx: rand() * 6, len: len - rand() * 8, thick: 7 + rand() * 5, cloth: pick(rand) });
      stacks.push({ x, base, books: flats });
      x += len + 10;
      continue;
    }
    const set = rand() < .35, count = 3 + Math.floor(rand() * 10);
    const setCloth = pick(rand), setH = 58 + rand() * 24, setW = 9 + rand() * 4, setPattern = Math.floor(rand() * 4);
    let placed = 0;
    for (let i = 0; i < count; i++) {
      const w = set ? setW + rand() * 1.2 : 6.5 + rand() * rand() * 13 + (rand() < .08 ? 6 : 0);
      const h = set ? setH + rand() * 1.5 : 50 + rand() * 34;
      const lean = i === count - 1 && rand() < .3 ? .1 + rand() * .2 : 0;
      const slot = w * Math.cos(lean) + h * Math.sin(lean);
      if (x + slot > b) break;
      books.push({ x, w, h, base, cloth: set ? setCloth : pick(rand), pattern: set ? setPattern : Math.floor(rand() * 4), lean });
      x += slot + .8 + (lean ? 1.5 : 0);
      placed++;
    }
    if (!placed) break;
    if (rand() < .4) x += 2 + rand() * 7;
  }
}

/** Upright books for a morphing run: no leaning, so each spine maps onto a slice of the object. */
function run(rand: () => number, x: number, width: number, base: number) {
  const books: Book[] = [];
  for (let at = x; at < x + width - 7;) {
    const w = Math.min(x + width - at, 8 + rand() * 5);
    if (w < 6) break;
    books.push({ x: at, w, h: 56 + rand() * 26, base, cloth: pick(rand), pattern: Math.floor(rand() * 4), lean: 0 });
    at += w + .8;
  }
  return books;
}

const vase: Shape = {
  h: 74,
  r: y => y < .62 ? 8 + 17 * Math.sin(Math.PI * ease(y / .66)) : mix(10, 5.5, ease((y - .62) / .24)) + 6 * ease((y - .9) / .1),
};
const globe: Shape = {
  h: 82,
  r: y => y < .07 ? 15 : y < .17 ? 2.6 : 34 * Math.sqrt(Math.max(0, 1 - ((y - .585) / .415) ** 2)),
  detail(ctx, cx, base, alpha, px) {
    if (!alpha) return;
    const cy = base - .585 * 82, ry = .415 * 82;
    ctx.beginPath();
    ctx.ellipse(cx, cy, 13, ry, 0, 0, TAU);
    ctx.moveTo(cx - 34, cy); ctx.lineTo(cx + 34, cy);
    stroke(ctx, GILT, alpha * .55, px);
    ctx.beginPath();
    ctx.arc(cx, cy, ry + 4, Math.PI * .62, Math.PI * 1.9);
    stroke(ctx, GILT, alpha * .75, 1.4 * px);
  },
};
const hourglass: Shape = {
  h: 72,
  r: y => y < .07 || y > .93 ? 21 : 2.6 + 15 * Math.pow(Math.abs(y - .5) / .43, .75),
  detail(ctx, cx, base, alpha, px) {
    if (!alpha) return;
    ctx.beginPath();
    ctx.moveTo(cx - 19, base - 5); ctx.lineTo(cx - 19, base - 67);
    ctx.moveTo(cx + 19, base - 5); ctx.lineTo(cx + 19, base - 67);
    stroke(ctx, GILT, alpha * .7, 1.3 * px);
  },
};

function layout(width: number): Layout {
  const rand = random(1931);
  const bays = Math.max(2, Math.round(width / 290));
  const span = width / bays;
  const posts = Array.from({ length: bays + 1 }, (_, i) => i * span);
  const boards: number[] = [];
  for (let y = TOP + PITCH; y < H + PITCH; y += PITCH) boards.push(y);
  const windowBay = bays - 1;
  const inside = (bay: number): [number, number] => [posts[bay] + POST / 2 + 3, posts[bay + 1] - POST / 2 - 3];
  const reserved = new Map<string, [number, number]>();
  const reserve = (bay: number, row: number, size: number, at: number) => {
    const [a, b] = inside(bay), x = a + (b - a - size) * at;
    reserved.set(`${bay}:${row}`, [x, x + size]);
    return x;
  };
  // Movement stays in the outer bays; the center only carries the slow currents.
  const vaseX = reserve(0, 3, 84, .3);
  const globeX = reserve(windowBay, 5, 84, .62);
  const pageBay = Math.min(1, bays - 1);
  const pageX = reserve(pageBay, 7, 92, .55);
  const books: Book[] = [], stacks: Stack[] = [];
  for (let bay = 0; bay < bays; bay++) {
    for (let row = 0; row < boards.length; row++) {
      if (bay === windowBay && row < 2) continue;
      const [a, b] = inside(bay), cut = reserved.get(`${bay}:${row}`);
      if (cut) {
        fill(rand, a, cut[0] - 2, boards[row], books, stacks);
        fill(rand, cut[1] + 2, b, boards[row], books, stacks);
      } else {
        fill(rand, a, b, boards[row], books, stacks);
      }
    }
  }
  const morphs: Morph[] = [
    { cx: vaseX + 42, base: boards[3], books: run(rand, vaseX, 84, boards[3]), start: 7, shapes: [vase, hourglass] },
    { cx: globeX + 42, base: boards[5], books: run(rand, globeX, 84, boards[5]), start: 24, shapes: [globe, vase] },
  ];
  const cx = (posts[windowBay] + posts[windowBay + 1]) / 2, half = 46, top = TOP + BOARD + 14, bottom = boards[1] - 6;
  const stars: [number, number][] = [];
  for (let i = 0; i < 14; i++) stars.push([cx - half + rand() * half * 2, top + 6 + rand() * (half + 30)]);
  return {
    width, posts, boards, windowBay, books, stacks, morphs,
    page: { x: pageX + 46, base: boards[7], cloth: 3 },
    window: { cx, half, top, bottom, stars },
  };
}

function board(ctx: Ctx, a: number, b: number, y: number, px: number) {
  ctx.globalAlpha = 1;
  ctx.fillStyle = "#1d1720";
  ctx.fillRect(a, y, b - a, BOARD);
  ctx.beginPath();
  ctx.moveTo(a, y + .5); ctx.lineTo(b, y + .5);
  stroke(ctx, "#c4946c", .5, 1.1 * px);
  ctx.beginPath();
  for (let i = 1; i < 4; i++) {
    for (let x = a; x <= b + 12; x += 12) {
      const v = y + i * 2.2 + .5 * Math.sin(x * .05 + i * 2 + y);
      if (x === a) ctx.moveTo(x, v); else ctx.lineTo(Math.min(x, b), v);
    }
  }
  stroke(ctx, "#7c5a4c", .28, .8 * px);
}

function post(ctx: Ctx, x: number, px: number) {
  const left = x - POST / 2;
  ctx.globalAlpha = 1;
  ctx.fillStyle = "#1a141d";
  ctx.fillRect(left, 0, POST, H);
  ctx.beginPath();
  for (let i = 0; i < 4; i++) {
    for (let y = 0; y <= H + 14; y += 14) {
      const v = left + 2.5 + i * 3.3 + .6 * Math.sin(y * .02 + i * 1.7 + x);
      if (y === 0) ctx.moveTo(v, y); else ctx.lineTo(v, y);
    }
  }
  stroke(ctx, "#6b5062", .3, .8 * px);
  ctx.beginPath();
  ctx.moveTo(left + .5, 0); ctx.lineTo(left + .5, H);
  stroke(ctx, "#a98168", .35, px);
}

function book(ctx: Ctx, b: Book, px: number) {
  const [fill, rule] = CLOTH[b.cloth];
  ctx.save();
  // A leaning book rests on its lower-left corner, its top against the neighbor.
  ctx.translate(b.x + b.h * Math.sin(b.lean), b.base);
  ctx.rotate(-b.lean);
  ctx.globalAlpha = 1;
  ctx.fillStyle = fill;
  ctx.fillRect(0, -b.h, b.w, b.h);
  const rules = new Path2D(), bands = new Path2D();
  for (let y = 1.3; y < b.h - .6; y += STEP) {
    const path = isBand(y, b.h, b.pattern) ? bands : rules;
    path.moveTo(.7, -y);
    path.quadraticCurveTo(b.w / 2, -y - .8, b.w - .7, -y);
  }
  ctx.strokeStyle = rule; ctx.lineWidth = .85 * px; ctx.globalAlpha = .34;
  ctx.stroke(rules);
  ctx.strokeStyle = b.pattern === 3 ? GILT : rule; ctx.lineWidth = 1.05 * px; ctx.globalAlpha = .85;
  ctx.stroke(bands);
  ctx.restore();
}

function stack(ctx: Ctx, s: Stack, px: number) {
  let y = s.base;
  for (const f of s.books) {
    const [fill, rule] = CLOTH[f.cloth], x = s.x + f.dx;
    ctx.globalAlpha = 1;
    ctx.fillStyle = fill;
    ctx.fillRect(x, y - f.thick, f.len, f.thick);
    ctx.beginPath();
    for (let yy = y - 2.6; yy > y - f.thick + 1.5; yy -= 2.2) { ctx.moveTo(x + .8, yy); ctx.lineTo(x + f.len - .8, yy); }
    stroke(ctx, rule, .34, .85 * px);
    ctx.beginPath();
    ctx.moveTo(x + .5, y - .7); ctx.lineTo(x + f.len - .5, y - .7);
    ctx.moveTo(x + .5, y - f.thick + .7); ctx.lineTo(x + f.len - .5, y - f.thick + .7);
    stroke(ctx, rule, .8, px);
    y -= f.thick + .5;
  }
}

function arch(ctx: Ctx, cx: number, half: number, top: number, bottom: number) {
  ctx.beginPath();
  ctx.moveTo(cx - half, bottom);
  ctx.lineTo(cx - half, top + half);
  ctx.arc(cx, top + half, half, Math.PI, 0);
  ctx.lineTo(cx + half, bottom);
  ctx.closePath();
}

function frame(ctx: Ctx, lay: Layout, px: number) {
  const { cx, half, top, bottom } = lay.window;
  ["#6f86bb", "#b98b62", "#9a7fc2"].forEach((color, i) => {
    arch(ctx, cx, half + 2 + i * 3, top - 2 - i * 3, bottom);
    stroke(ctx, color, .6 - i * .12, (i === 1 ? 1.6 : 1) * px);
  });
  const split = top + half + (bottom - top - half) * .38;
  ctx.beginPath();
  ctx.moveTo(cx, top); ctx.lineTo(cx, bottom);
  ctx.moveTo(cx - half, split); ctx.lineTo(cx + half, split);
  stroke(ctx, "#b98b62", .7, 2.2);
}

/** The cabinet and every book that never moves. */
function front(ctx: Ctx, lay: Layout, px: number) {
  const { posts, boards, windowBay } = lay;
  for (const y of [TOP, ...boards]) {
    for (let bay = 0; bay + 1 < posts.length; bay++) {
      if (bay === windowBay && y === boards[0]) continue;
      board(ctx, posts[bay] + POST / 2, posts[bay + 1] - POST / 2, y, px);
    }
  }
  posts.forEach(x => post(ctx, x, px));
  lay.books.forEach(b => book(ctx, b, px));
  lay.stacks.forEach(s => stack(ctx, s, px));
  frame(ctx, lay, px);
}

/** Shelf shadows, a vignette, and a quieter middle for the conversation. */
function shade(ctx: Ctx, lay: Layout) {
  const { posts, boards, width } = lay;
  ctx.globalAlpha = 1;
  for (let bay = 0; bay + 1 < posts.length; bay++) {
    const a = posts[bay] + POST / 2, b = posts[bay + 1] - POST / 2;
    for (const y of [TOP, ...boards]) {
      const g = ctx.createLinearGradient(0, y + BOARD, 0, y + BOARD + 24);
      g.addColorStop(0, "rgba(3,4,10,.62)"); g.addColorStop(1, "rgba(3,4,10,0)");
      ctx.fillStyle = g;
      ctx.fillRect(a, y + BOARD, b - a, 24);
    }
    for (const [edge, dir] of [[a, 1], [b, -1]] as const) {
      const g = ctx.createLinearGradient(edge, 0, edge + dir * 16, 0);
      g.addColorStop(0, "rgba(3,4,10,.45)"); g.addColorStop(1, "rgba(3,4,10,0)");
      ctx.fillStyle = g;
      ctx.fillRect(Math.min(edge, edge + dir * 16), 0, 16, H);
    }
  }
  const cx = width / 2;
  const vignette = ctx.createRadialGradient(cx, H / 2, Math.min(width, H) * .35, cx, H / 2, Math.hypot(cx, H / 2));
  vignette.addColorStop(0, "rgba(4,5,12,0)"); vignette.addColorStop(1, "rgba(4,5,12,.6)");
  ctx.fillStyle = vignette;
  ctx.fillRect(0, 0, width, H);
  const quiet = ctx.createRadialGradient(cx, H * .45, 0, cx, H * .45, Math.min(width * .36, 480));
  quiet.addColorStop(0, "rgba(9,11,20,.5)"); quiet.addColorStop(.6, "rgba(9,11,20,.32)"); quiet.addColorStop(1, "rgba(9,11,20,0)");
  ctx.fillStyle = quiet;
  ctx.fillRect(0, 0, width, H);
}

/** Colored currents behind the books: visible above each row and through the gaps. */
function currents(ctx: Ctx, width: number, t: number, px: number) {
  const color = ctx.createLinearGradient(0, 0, width, 0);
  CURRENT.forEach((c, i) => color.addColorStop(i / (CURRENT.length - 1), c));
  const p = TAU * t / PERIOD;
  ctx.beginPath();
  for (let y = 3; y < H; y += 5.2) {
    for (let x = -10; x <= width + 14; x += 14) {
      const v = y + 2.4 * Math.sin(x * .011 + y * .07 + p) + 1.3 * Math.sin(x * .027 - 2 * p + y * .13);
      if (x < 0) ctx.moveTo(x, v); else ctx.lineTo(x, v);
    }
  }
  stroke(ctx, color, .26, .9 * px);
}

function sky(ctx: Ctx, lay: Layout, t: number, px: number) {
  const { cx, half, top, bottom, stars } = lay.window, p = TAU * t / PERIOD;
  ctx.save();
  arch(ctx, cx, half, top, bottom);
  ctx.clip();
  const g = ctx.createLinearGradient(0, top, 0, bottom);
  g.addColorStop(0, "#111a36"); g.addColorStop(.6, "#2a2850"); g.addColorStop(1, "#40304c");
  ctx.globalAlpha = 1;
  ctx.fillStyle = g;
  ctx.fillRect(cx - half, top, half * 2, bottom - top);
  ctx.fillStyle = "#f4e6c4";
  stars.forEach(([x, y], i) => {
    ctx.globalAlpha = .45 + .35 * Math.sin(3 * p + i * 1.7);
    ctx.fillRect(x, y, 1.3, 1.3);
  });
  const mx = cx + half * .38, my = top + half * .62;
  const halo = ctx.createRadialGradient(mx, my, 4, mx, my, 26);
  halo.addColorStop(0, "rgba(243,220,170,.28)"); halo.addColorStop(1, "rgba(243,220,170,0)");
  ctx.globalAlpha = 1;
  ctx.fillStyle = halo;
  ctx.fillRect(mx - 26, my - 26, 52, 52);
  ctx.beginPath(); ctx.arc(mx, my, 7.5, 0, TAU);
  ctx.globalAlpha = .85; ctx.fillStyle = "#f1d9a8"; ctx.fill();
  for (const [shift, color] of [[0, "#bd9de6"], [1, "#62c3b1"]] as const) {
    ctx.beginPath();
    for (let i = shift; i < 9; i += 2) {
      const y0 = top + half * .9 + i * 12;
      for (let x = cx - half; x <= cx + half + 4; x += 4) {
        const v = y0 + 2.6 * Math.sin(x * .07 - 4 * p + i);
        if (x === cx - half) ctx.moveTo(x, v); else ctx.lineTo(x, v);
      }
    }
    stroke(ctx, color, .32, .9 * px);
  }
  ctx.restore();
}

/**
 * Each rule of each spine slides to its share of the object's width at the same height, so the
 * books' own lines become the object. Rules with no counterpart fade in or out.
 */
function morph(ctx: Ctx, m: Morph, amount: number, shape: Shape, t: number, px: number) {
  const total = m.books.reduce((sum, b) => sum + b.w, 0);
  const top = Math.max(shape.h, ...m.books.map(b => b.h));
  const swirl = Math.sin(Math.PI * amount);
  let before = 0;
  for (const b of m.books) {
    const [fill, rule] = CLOTH[b.cloth];
    const f0 = before / total, f1 = (before + b.w) / total, mid = b.x + b.w / 2;
    before += b.w;
    for (let y = 1.3; y < top; y += STEP) {
      const own = y < b.h - .6 ? 1 : 0;
      const yn = y / shape.h, r = yn < 1 ? shape.r(yn) : 0, held = r > .4 ? 1 : 0;
      const alpha = mix(own, held, amount);
      if (alpha < .02) continue;
      const drift = swirl * 5 * Math.sin(y * .09 + t * 1.1);
      const v = m.base - y + swirl * 1.8 * Math.sin(y * .23 + t * 1.6);
      const x0 = mix(own ? b.x + .7 : mid, held ? m.cx - r + 2 * r * f0 : m.cx, amount) + drift;
      const x1 = mix(own ? b.x + b.w - .7 : mid, held ? m.cx - r + 2 * r * f1 : m.cx, amount) + drift;
      ctx.lineCap = "butt";
      ctx.beginPath(); ctx.moveTo(x0 - .7, v); ctx.lineTo(x1 + .7, v);
      stroke(ctx, fill, alpha, STEP + .35);
      ctx.lineCap = "round";
      ctx.beginPath(); ctx.moveTo(x0, v); ctx.quadraticCurveTo((x0 + x1) / 2, v - .8, x1, v);
      const band = own && isBand(y, b.h, b.pattern);
      stroke(ctx, band && b.pattern === 3 ? GILT : rule, alpha * (band ? .85 : .34), (band ? 1.05 : .85) * px);
    }
  }
  shape.detail?.(ctx, m.cx, m.base, ease((amount - .7) / .3), px);
}

function leaf(ctx: Ctx, angle: number, px: number) {
  const tipX = 34 * Math.cos(angle), lift = Math.sin(angle);
  const tipY = -12 - 22 * lift, lower = tipY + 3 + 9 * lift, bend = 6 * lift;
  ctx.beginPath();
  ctx.moveTo(0, -4);
  ctx.quadraticCurveTo(tipX * .45 + bend, tipY - 2, tipX, tipY);
  ctx.lineTo(tipX, lower);
  ctx.quadraticCurveTo(tipX * .46 + bend, lower + 1, 0, -1);
  ctx.closePath();
  ctx.globalAlpha = Math.min(1, .3 + 3 * lift);
  ctx.fillStyle = "#3a3039";
  ctx.fill();
  stroke(ctx, PAPER, .85, px);
  ctx.beginPath();
  for (let i = 1; i < 5; i++) {
    const f = i / 5, y = mix(tipY, lower, f);
    ctx.moveTo(0, mix(-4, -1, f));
    ctx.quadraticCurveTo(tipX * .45 + bend, y - 1.5, tipX * .92, y);
  }
  stroke(ctx, PAPER, .32, .8 * px);
}

/** An open book lying on a shelf; every so often a few leaves turn in quick succession. */
function openBook(ctx: Ctx, page: Layout["page"], t: number, px: number) {
  const rule = CLOTH[page.cloth][1];
  ctx.save();
  ctx.translate(page.x, page.base);
  ctx.beginPath();
  ctx.moveTo(-41, -1); ctx.quadraticCurveTo(0, 2.5, 41, -1);
  stroke(ctx, rule, .8, 2);
  for (const side of [-1, 1]) {
    ctx.beginPath();
    ctx.moveTo(0, -3.8);
    ctx.bezierCurveTo(side * 9, -11.9, side * 21, -14, side * 34.4, -12);
    ctx.lineTo(side * 38, -2); ctx.lineTo(0, -1); ctx.closePath();
    ctx.globalAlpha = 1; ctx.fillStyle = "#2a2430"; ctx.fill();
    for (let i = 0; i < 9; i++) {
      ctx.beginPath();
      ctx.moveTo(0, -1 - i * .35);
      ctx.bezierCurveTo(side * 9, -3.5 - i * 1.05, side * 21, -2 - i * 1.5, side * (38 - i * .45), -2 - i * 1.25);
      stroke(ctx, PAPER, i === 8 ? .75 : .26 + i * .03, .85 * px);
    }
  }
  for (const burst of [3, 21]) {
    for (let j = 0; j < 3; j++) {
      const f = (t - burst - j * .8) / 1.7;
      if (f > 0 && f < 1) leaf(ctx, Math.PI * ease(f), px);
    }
  }
  ctx.restore();
}

const morphAt = (t: number, start: number) => ease((t - start) / 3.5) * (1 - ease((t - start - 8) / 3.5));

interface Cache { w: number; h: number; layout: Layout; front: HTMLCanvasElement; shade: HTMLCanvasElement }
const caches = new WeakMap<Ctx, Cache>();

function layer(w: number, h: number, scale: number, draw: (ctx: Ctx) => void) {
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d")!;
  ctx.scale(scale, scale);
  ctx.lineJoin = ctx.lineCap = "round";
  draw(ctx);
  return canvas;
}

/** The wall and its resting currents sit behind the books and never move. */
function back(ctx: Ctx, lay: Layout, px: number) {
  const wall = ctx.createLinearGradient(0, 0, lay.width, H);
  wall.addColorStop(0, "#0a1120"); wall.addColorStop(.5, "#120e20"); wall.addColorStop(1, "#1a1124");
  ctx.globalAlpha = 1;
  ctx.fillStyle = wall;
  ctx.fillRect(0, 0, lay.width, H);
  currents(ctx, lay.width, 0, px);
}

export const flowlineLibrary: Painter = (ctx, w, h, time) => {
  const scale = h / H, px = 1 / scale;
  let cache = caches.get(ctx);
  if (!cache || cache.w !== w || cache.h !== h) {
    const lay = layout(w / scale);
    const front_ = layer(w, h, scale, c => { back(c, lay, px); front(c, lay, px); });
    cache = { w, h, layout: lay, front: front_, shade: layer(w, h, scale, c => shade(c, lay)) };
    caches.set(ctx, cache);
  }
  const lay = cache.layout;
  // Desktop's still frame (40 s) is the resting composition: no page or object in motion.
  const t = ((time % PERIOD) + PERIOD) % PERIOD, cycle = Math.floor(time / PERIOD);
  ctx.globalAlpha = 1;
  ctx.drawImage(cache.front, 0, 0);
  ctx.save();
  ctx.scale(scale, scale);
  ctx.lineJoin = ctx.lineCap = "round";
  sky(ctx, lay, t, px);
  frame(ctx, lay, px);
  for (const m of lay.morphs) {
    const shape = m.shapes[((cycle % m.shapes.length) + m.shapes.length) % m.shapes.length];
    morph(ctx, m, morphAt(t, m.start), shape, t, px);
  }
  openBook(ctx, lay.page, t, px);
  ctx.restore();
  ctx.globalAlpha = 1;
  ctx.drawImage(cache.shade, 0, 0);
};
