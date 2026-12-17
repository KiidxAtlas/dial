import type { Painter } from "./types";

const { sin, cos, PI } = Math;
const tau = 2 * PI;
const ink = "#051b23";

// Indexed noise keeps every branch in place across resizes and time jumps.
function noise(i: number) {
  const n = sin(i * 78.233 + 17) * 43758.5453;
  return n - Math.floor(n);
}

// Work in a fixed-height print. Keep the clearing open in narrow panes, and
// bound the amount of foliage independently of the backing store resolution.
export const moonlitBamboo: Painter = (ctx, w, h, t) => {
  if (!w || !h) return;
  const width = 800 * w / h;
  const unit = Math.min(1, width / 900);
  const mx = width * 0.68;
  const my = 187;
  ctx.save();
  ctx.scale(h / 800, h / 800);
  ctx.font = '9px ui-monospace, Menlo, monospace';
  const sky = ctx.createLinearGradient(0, 0, 0, 800);
  for (const [stop, color] of [[0, "#051326"], [0.45, "#154150"], [0.78, "#498078"], [1, ink]] as const) {
    sky.addColorStop(stop, color);
  }
  ctx.fillStyle = sky;
  ctx.fillRect(0, 0, width, 800);
  function glow(x: number, y: number, radius: number, color: string) {
    const light = ctx.createRadialGradient(x, y, 0, x, y, radius);
    light.addColorStop(0, color);
    light.addColorStop(1, "transparent");
    ctx.fillStyle = light;
    ctx.fillRect(x - radius, y - radius, radius * 2, radius * 2);
  }
  ctx.fillStyle = "#c4e1d788";
  for (let i = 0; i < 260; i++) ctx.fillText(i % 19 ? "." : "+", width * noise(i), 421 * noise(i + 271));
  ctx.save();
  ctx.translate(mx, my);
  ctx.scale(unit, unit);
  glow(0, 0, 420, "#92eddf57");
  glow(0, 0, 144, "#ffefb98a");
  ctx.fillStyle = "#fff4ce";
  ctx.beginPath();
  ctx.arc(0, 0, 76, 0, tau);
  ctx.fill();
  ctx.clip();
  ctx.fillStyle = "#86afa78a";
  for (let j = -9; j <= 9; j++) {
    let row = "";
    for (let i = -15; i <= 15; i++) {
      const shade = sin(i * 0.42 + j * 0.6) + cos(j + sin(i)) + noise(i + 43 * j);
      row += shade > 2 ? "#" : shade > 1 ? ":" : shade > 0 ? "." : " ";
    }
    ctx.fillText(row, -83, j * 9);
  }
  ctx.restore();

  // Backlit ridgelines below the moon.
  for (let layer = 0; layer < 3; layer++) {
    ctx.fillStyle = ["#22505a", "#19434b", "#12363e"][layer];
    ctx.beginPath();
    ctx.moveTo(0, 800);
    for (let i = 0; i <= 360; i++) {
      const x = i / 360;
      const ridge = 48 * sin(12 * x + layer * 4) + 17 * sin(37 * x + layer) + 8 * noise(i);
      ctx.lineTo(x * width, 430 + 76 * layer + ridge);
    }
    ctx.lineTo(width, 800);
    ctx.fill();
  }

  const leaf = new Path2D("M0 0 Q29 -19 68 15 Q40 1 0 0");
  function stalk(id: number, x: number, depth: number) {
    const sway = sin(t * 0.73 - x * 0.005);
    const r = (4 + 14 * depth) * unit;
    const segment = 83 + 55 * depth;
    const dark = depth < 0.3 ? "#173f48" : depth < 0.7 ? "#0a3036" : "#031920";
    const edge = depth < 0.7 ? "#407d70" : "#216055";
    ctx.save();
    ctx.translate(x, 800);
    ctx.rotate(unit * ((noise(id) - 0.5) * 0.42 + 0.012 * sway));
    if (x > mx) ctx.scale(-1, 1);
    for (let j = 0; j < 11; j++) {
      const y = -j * segment + 78 * noise(id + 5);
      if (y < -900) break;
      const radius = r * (1 - 0.025 * j);
      ctx.fillStyle = dark;
      ctx.fillRect(-radius, y - segment, radius * 2, segment + 1);
      ctx.fillStyle = edge;
      ctx.fillRect(radius * 0.69, y - segment, radius * 0.24, segment - 3);
      ctx.fillRect(-radius * 1.1, y - 3, radius * 2.2, 2);
      if (depth > 0.3) {
        ctx.fillText("=::=", -radius, y - 4, radius * 2);
        for (let k = 1; k <= 7; k++) ctx.fillText(k % 3 ? "|" : ":", radius * 0.22, y - k * 15);
      }
      const seed = id * 31 + j;
      if (noise(seed) < 0.46) continue;
      ctx.save();
      ctx.translate(0, y);
      ctx.scale((noise(seed + 98) > 0.5 ? 1 : -1) * unit, unit);
      ctx.rotate(-0.16 - noise(seed + 61) * 0.81 + sway * 0.05);
      const length = 95 + 120 * noise(seed + 67);
      ctx.strokeStyle = dark;
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(0, 0);
      ctx.quadraticCurveTo(length / 2, -23, length, 0);
      ctx.stroke();
      for (let k = 1; k <= 10; k++) {
        const u = k / 10;
        ctx.save();
        ctx.translate(u * length, -46 * u * (1 - u));
        ctx.rotate((k % 2 ? 1 : -1) * noise(seed + k) * 1.4 + 0.12 * sin(t * 1.3 + u - x * 0.008));
        const size = (0.46 + noise(seed - k) * 0.74) * (0.65 + depth * 0.48);
        ctx.scale(size, size);
        ctx.fillStyle = dark;
        ctx.fill(leaf);
        if (depth > 0.3) {
          ctx.fillStyle = edge;
          ctx.fillText("-:::--", 8, 0);
        }
        ctx.restore();
      }
      ctx.restore();
    }
    ctx.restore();
  }

  for (let i = 0; i < 26; i++) {
    const x = noise(i + 32) * width;
    if (Math.abs(x - mx) > 210 * unit) stalk(i, x, 0.1);
  }
  ctx.save();
  ctx.scale(1, 0.25);
  for (let i = 0; i < 6; i++) glow(width * (i + 0.5) / 6 + 80 * sin(t * 0.12 + i), 2310 + 200 * sin(i), 570, "#95ddc74a");
  ctx.restore();
  for (const [i, fraction] of [0.29, 0.89, 0.12, 0.38, 0.18, 0.97, 0.055, 0.84, 0.23, 0.93, 0.01].entries()) {
    stalk(50 + i, width * fraction, 0.35 + i * 0.065);
  }
  for (let i = 0; i < 17; i++) {
    const y = (noise(i) * 890 + t * (12 + i / 2)) % 890 - 50;
    ctx.save();
    ctx.translate(noise(i + 37) * width + 42 * sin(t * 0.6 + i), y);
    ctx.rotate(t * 0.75 + i);
    ctx.scale(unit * 0.4, unit * 0.4 * cos(i + t));
    ctx.fillStyle = "#67a88a";
    ctx.fill(leaf);
    ctx.restore();
  }
  for (let i = 0; i <= 370; i++) {
    const x = i * width / 370;
    const y = 705 + 12 * sin(i * 0.057) + 4 * cos(i * 0.12);
    ctx.fillStyle = ink;
    ctx.fillRect(x, y, width / 370 + 1, 112);
    ctx.fillStyle = i % 3 ? "#246056" : "#4c8974";
    ctx.fillText(i % 2 ? "//" : "|", x, y + 4 - noise(i) * 7);
    ctx.fillText(".:/", x, y + noise(i + 5) * 42);
  }
  for (let i = 0; i < 46; i++) {
    const x = width * noise(i + 153) + 28 * sin(i + t * 0.39);
    const y = 382 + 338 * noise(i + 71) + 14 * cos(i + t * 0.77);
    ctx.globalAlpha = 0.55 + 0.45 * sin(i + t * (0.7 + noise(i)));
    glow(x, y, 17, "#ffda5d88");
    ctx.fillStyle = "#ffed92";
    ctx.fillText(i % 3 ? "*" : "+", x - 3, y + 3);
  }
  ctx.restore();
};
