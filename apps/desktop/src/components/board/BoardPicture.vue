<script setup lang="ts">
// One wire of a project, drawn on the board where it goes. Boards whose pin positions Dial does not
// know get a labelled pin instead of an invented place.
import { computed } from 'vue';
import { dualRows, type Pin, type Profile } from '../../boardProfiles';
import type { BoardWiring } from '../../types';

const props = defineProps<{ board: Profile | null; wires: BoardWiring['wires']; at: number }>();
const W = 340;
const wire = computed(() => props.wires[props.at]);
const pinOf = (id: string) => props.board?.pins.find(p => p.id === id);
type Spot = { pin: Pin; x: number; y: number; side: 'left' | 'right' | 'down' };
/** Every pin whose place on the board is known. */
const spots = computed<Spot[]>(() => {
  const b = props.board;
  if (b?.layout === 'dual') return dualRows(b.pins).flatMap(([l, r], i) => [
    { pin: l, x: 142, y: 30 + i * 11, side: 'left' as const },
    ...(r ? [{ pin: r, x: 198, y: 30 + i * 11, side: 'right' as const }] : []),
  ]);
  if (b?.layout === 'row') return b.pins.map((pin, i) => ({ pin, x: 20 + i * (W - 40) / Math.max(1, b.pins.length - 1), y: 44, side: 'down' as const }));
  return [];
});
const spot = computed(() => spots.value.find(s => s.pin.id === wire.value.pin) ?? null);
const height = computed(() => !spot.value ? 84 : spot.value.side === 'down' ? 136 : 42 + Math.ceil((props.board?.pins.length ?? 0) / 2) * 11);
const used = computed(() => new Set(props.wires.slice(0, props.at).map(w => w.pin)));
const PALETTE = ['var(--teal)', 'var(--accent)', 'var(--warning)', 'var(--info)'];
const colour = computed(() => {
  const kind = pinOf(wire.value.pin)?.kind;
  return kind === 'power' ? 'var(--danger)' : kind === 'ground' ? 'var(--text-muted)' : PALETTE[props.at % PALETTE.length];
});
const clip = (text: string, n: number) => text.length > n ? `${text.slice(0, n - 1)}…` : text;
/** Where the part sits, and the wire from it to the pin. */
const route = computed(() => {
  const s = spot.value, h = height.value;
  if (!s) return { x: 8, y: 26, px: 236, py: 26, path: 'M112 42 H236', mx: 174, my: 42 };
  if (s.side === 'down') {
    const x = Math.min(W - 112, Math.max(8, s.x - 52));
    return { x, y: 96, px: 0, py: 0, path: `M${x + 52} 96 C${x + 52} 74 ${s.x} 78 ${s.x} ${s.y + 4}`, mx: (x + 52 + s.x) / 2, my: 76 };
  }
  const y = Math.min(h - 40, Math.max(6, s.y - 16)), left = s.side === 'left', x = left ? 4 : W - 108;
  const from = left ? 108 : W - 108;
  return { x, y, px: 0, py: 0, path: `M${from} ${y + 16} C${(from + s.x) / 2} ${y + 16} ${(from + s.x) / 2} ${s.y} ${s.x} ${s.y}`, mx: (from + s.x) / 2, my: (y + 16 + s.y) / 2 };
});
const label = computed(() => pinOf(wire.value.pin)?.label ?? wire.value.pin);
const alt = computed(() => `${wire.value.part} connects to ${label.value}${wire.value.via ? ` through ${wire.value.via}` : ''}`);
</script>

<template>
  <svg :viewBox="`0 0 ${W} ${height}`" role="img" :aria-label="alt">
    <template v-if="spot">
      <rect v-if="spot.side !== 'down'" class="pcb" x="136" y="12" width="68" :height="height - 18" rx="6" />
      <rect v-else class="pcb" x="6" y="8" :width="W - 12" height="46" rx="6" />
      <template v-if="spot.side !== 'down'"><rect class="usb" x="156" y="4" width="28" height="14" rx="2" /><text class="tiny" x="170" y="14" text-anchor="middle">USB</text></template>
      <circle v-for="s in spots" :key="s.pin.id" class="pad" :class="{ used: used.has(s.pin.id) }" :cx="s.x" :cy="s.y" r="3" />
      <text v-if="spot.side === 'down'" class="pin" :x="Math.min(W - 24, Math.max(24, spot.x))" y="28" text-anchor="middle">{{ label }}</text>
      <text v-else class="pin" :x="spot.side === 'left' ? 151 : 189" :y="spot.y + 3.5" :text-anchor="spot.side === 'left' ? 'start' : 'end'">{{ label }}</text>
    </template>
    <template v-else>
      <rect class="pcb" x="222" y="8" :width="W - 228" height="68" rx="6" />
      <text class="pin" x="248" y="46">{{ clip(label, 12) }}</text>
    </template>
    <g :key="at" :style="{ '--wire': colour }">
      <path class="wire" :d="route.path" pathLength="1" />
      <rect v-if="wire.via" class="via" :x="route.mx - 9" :y="route.my - 4" width="18" height="8" rx="2" />
      <circle class="target" :cx="spot?.x ?? 236" :cy="spot?.y ?? 42" r="5" />
      <rect class="part" :x="route.x" :y="route.y" width="104" height="32" rx="6" />
      <text class="name" :x="route.x + 52" :y="route.y + 20" text-anchor="middle">{{ clip(wire.part, 17) }}</text>
    </g>
  </svg>
</template>

<style scoped>
svg { display: block; width: 100%; max-width: 420px; max-height: 300px; margin: 0 auto; }
.pcb { fill: color-mix(in srgb, var(--success) 14%, var(--surface)); stroke: color-mix(in srgb, var(--success) 45%, var(--border)); }
.usb { fill: var(--bubble); stroke: var(--border-strong); } .tiny { font: 7px var(--font-ui); fill: var(--text-muted); }
.pad { fill: var(--bg); stroke: var(--text-faint); } .pad.used { fill: var(--success); stroke: var(--success); }
.pin { font: 600 10px var(--font-mono, monospace); fill: var(--text-strong); }
.part { fill: var(--surface); stroke: var(--wire); stroke-width: 1.5; } .name { font: 10px var(--font-ui); fill: var(--text); }
.wire { fill: none; stroke: var(--wire); stroke-width: 3; stroke-linecap: round; stroke-dasharray: 1; animation: draw 450ms var(--ease) both; }
.via { fill: var(--bg); stroke: var(--wire); stroke-width: 1.5; } .target { fill: var(--wire); stroke: var(--bg); stroke-width: 1.5; }
@keyframes draw { from { stroke-dashoffset: 1; } to { stroke-dashoffset: 0; } }
@media (prefers-reduced-motion: reduce) { .wire { animation: none; } }
</style>
