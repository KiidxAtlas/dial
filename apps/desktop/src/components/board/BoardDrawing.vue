<script setup lang="ts">
// A board with each pin's functions beside it. Wired pins show the part they go to instead.
// The panel lets you click the pins; a wiring card draws the same board one wire at a time.
import { computed } from 'vue';
import type { Pin, Profile, Wire } from '../../boardProfiles';
import { clip, pinLabel, pinTags, pitchFor, placePins, rowY, usbEnd, type Body, type Spot } from '../../boardDrawing';
import BoardBody from './BoardBody.vue';
import { useWidth } from './useWidth';

const props = defineProps<{ board: Profile; wires?: (Omit<Wire, 'via'> & { via?: string | null })[]; /** The wire being placed; earlier ones are done. Omit to show them all. */ at?: number; picked?: string | null; interactive?: boolean }>();
const emit = defineEmits<{ pick: [Pin] }>();
const { width, observe } = useWidth();
const wires = computed(() => props.wires ?? []);
const now = computed(() => props.at === undefined ? undefined : wires.value[props.at]);
/** A card has no use for dozens of unplaced pins; the panel lists them all to click. */
const place = computed(() => placePins(props.board, props.interactive ? undefined : new Set(wires.value.map(w => w.pin))));
const single = computed(() => !place.value.spots.some(s => s.side === 'left'));
const body = computed<Body>(() => {
  const pitch = pitchFor(place.value.rows), w = 108;
  return { x: single.value ? 6 : (width.value - w) / 2, y: props.board.usbTop ? 12 : 4, width: w, height: place.value.rows * pitch + 16, pitch, place: place.value };
});
const height = computed(() => body.value.y + body.value.height + (props.board.usbBottom ? 13 : 4));
/** Space beside the board on one side. */
const room = computed(() => single.value ? width.value - body.value.width - 6 : body.value.x);
const PALETTE = ['var(--teal)', 'var(--accent)', 'var(--info)', 'var(--warning)'];
/** The parts on each pin, in wiring order. */
const parts = computed(() => {
  const out = new Map<string, { name: string; via: string; state: 'done' | 'now' | 'later'; colour: string }>();
  wires.value.forEach((w, i) => {
    const state = props.at === undefined || i < props.at ? 'done' : i === props.at ? 'now' : 'later';
    const old = out.get(w.pin), kind = props.board.pins.find(p => p.id === w.pin)?.kind;
    if (old && state === 'later') return;
    const joined = old && old.state !== 'later' && state !== 'now' ? `${old.name}, ${w.part}` : w.part;
    out.set(w.pin, { name: joined, via: w.via ?? (state === 'now' ? '' : old?.via ?? ''), state, colour: kind === 'power' ? 'var(--danger)' : kind === 'ground' ? 'var(--text-muted)' : PALETTE[i % PALETTE.length] });
  });
  return out;
});
const used = computed(() => new Set([...parts.value].filter(([, p]) => p.state !== 'later').map(([id]) => id)));
/** Pins a short guide leaves out still have to be named. */
const unplaced = computed(() => wires.value.filter(w => !props.board.pins.some(p => p.id === w.pin)));
/** Measures from the board's edge outwards. */
const out = (s: Spot, d: number) => s.side === 'left' ? body.value.x - d : body.value.x + body.value.width + d;
const box = computed(() => Math.min(150, room.value - 42));
const alt = computed(() => {
  const w = now.value;
  if (!w) return `${props.board.name} pins`;
  const pin = props.board.pins.find(p => p.id === w.pin);
  return `${w.part} connects to ${pin ? pinLabel(pin) : w.pin}${w.via ? ` through ${w.via}` : ''}`;
});
</script>

<template>
  <div :ref="observe" class="drawing">
    <svg :width="width" :height="height" :viewBox="`0 0 ${width} ${height}`" :role="interactive ? 'group' : 'img'" :aria-label="alt">
      <template v-for="s in place.spots" :key="s.pin.id">
        <g v-if="used.has(s.pin.id)" :class="parts.get(s.pin.id)!.state" :style="{ '--wire': parts.get(s.pin.id)!.colour }">
          <line class="wire" :x1="out(s, 40)" :x2="out(s, 0)" :y1="rowY(body, s.row)" :y2="rowY(body, s.row)" pathLength="1" />
          <rect v-if="parts.get(s.pin.id)!.via" class="via" :x="out(s, 22) - 8" :y="rowY(body, s.row) - 4" width="16" height="8" rx="2" />
          <rect class="part" :x="s.side === 'left' ? out(s, 40) - box : out(s, 40)" :y="rowY(body, s.row) - body.pitch / 2 + 1" :width="box" :height="body.pitch - 2" rx="5"><title>{{ parts.get(s.pin.id)!.name }}{{ parts.get(s.pin.id)!.via ? ` via ${parts.get(s.pin.id)!.via}` : '' }}</title></rect>
          <text class="name" :x="s.side === 'left' ? out(s, 40) - box / 2 : out(s, 40) + box / 2" :y="rowY(body, s.row) + 3.5" text-anchor="middle">{{ clip(parts.get(s.pin.id)!.name, Math.floor((box - 8) / 5.3)) }}</text>
        </g>
        <text v-else class="tags" :class="{ quiet: wires.length }" :x="out(s, 10)" :y="rowY(body, s.row) + 3.5" :text-anchor="s.side === 'left' ? 'end' : 'start'" aria-hidden="true">{{ pinTags(s.pin, Math.floor((room - 12) / 5.4)) }}</text>
      </template>
      <BoardBody :body="body" :usb="usbEnd(board)" :picked="picked" :used="used" :interactive="interactive" :reach="interactive ? Math.min(room - 2, 140) : 0" @pick="emit('pick', $event)" />
    </svg>
    <small v-if="!place.known">Listed by name, not by position: makers place these pins differently. Match the printed names.</small>
    <small v-for="w in unplaced" :key="w.part + w.pin">{{ w.part }} → <strong>{{ w.pin }}</strong> (not in this drawing)</small>
  </div>
</template>

<style scoped>
.drawing { min-width: 0; display: grid; gap: var(--space-xs); } svg { display: block; max-width: 100%; margin: 0 auto; }
small { font-size: var(--text-xs); line-height: 1.45; color: var(--text-muted); }
.tags { font: 10px var(--font-ui); fill: var(--text-muted); } .tags.quiet { opacity: .55; }
.part { fill: var(--surface); stroke: var(--wire); } .name { font: 10px var(--font-ui); fill: var(--text); }
.wire { stroke: var(--wire); stroke-width: 2.5; } .via { fill: var(--bg); stroke: var(--wire); stroke-width: 1.5; }
.now .part { stroke-width: 2; fill: color-mix(in srgb, var(--wire) 14%, var(--surface)); } .now .name { font-weight: 600; }
.now .wire { stroke-width: 3.5; stroke-dasharray: 1; animation: draw 450ms var(--ease) both; }
@keyframes draw { from { stroke-dashoffset: 1; } to { stroke-dashoffset: 0; } }
@media (prefers-reduced-motion: reduce) { .now .wire { animation: none; } }
</style>
