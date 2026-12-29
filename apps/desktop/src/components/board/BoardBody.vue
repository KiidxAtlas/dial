<script setup lang="ts">
// One board inside a drawing: its outline and its pins. The drawing around it adds wires and text.
import type { Pin } from '../../boardProfiles';
import { clip, pinLabel, rowY, type Body, type Spot } from '../../boardDrawing';

const props = defineProps<{ body: Body; usb?: 'top' | 'bottom'; name?: string; picked?: string | null; used?: ReadonlySet<string>; interactive?: boolean; /** How far a pin's click area extends past the board. */ reach?: number }>();
const emit = defineEmits<{ pick: [Pin] }>();
const edge = (s: Spot) => s.side === 'left' ? props.body.x : props.body.x + props.body.width;
const single = () => !props.body.place.spots.some(s => s.side === 'left') || !props.body.place.spots.some(s => s.side === 'right');
const hit = (s: Spot) => {
  const inner = single() ? props.body.width : props.body.width / 2, reach = props.reach ?? 6;
  return { x: s.side === 'left' ? props.body.x - reach : props.body.x + props.body.width - inner, width: inner + reach };
};
</script>

<template>
  <g>
    <rect v-if="usb" class="usb" :x="body.x + body.width / 2 - 15" :y="usb === 'top' ? body.y - 11 : body.y + body.height - 5" width="30" height="16" rx="3" />
    <text v-if="usb" class="tiny" :x="body.x + body.width / 2" :y="usb === 'top' ? body.y - 2.5 : body.y + body.height + 8.5" text-anchor="middle">USB</text>
    <rect class="pcb" :class="{ loose: !body.place.known }" :x="body.x" :y="body.y" :width="body.width" :height="body.height" rx="7" />
    <text v-if="name" class="name" :x="body.x + body.width / 2" :y="body.y + body.height - 8" text-anchor="middle">{{ clip(name, Math.floor(body.width / 5.8)) }}</text>
    <g v-for="s in body.place.spots" :key="s.pin.id" class="pin" :class="[s.pin.kind, { on: picked === s.pin.id, used: used?.has(s.pin.id), live: interactive }]"
      :role="interactive ? 'button' : undefined" :tabindex="interactive ? 0 : undefined" :aria-label="interactive ? pinLabel(s.pin) : undefined" :aria-pressed="interactive ? picked === s.pin.id : undefined"
      @click="interactive && emit('pick', s.pin)" @keydown.enter.prevent="interactive && emit('pick', s.pin)" @keydown.space.prevent="interactive && emit('pick', s.pin)">
      <title v-if="interactive">{{ s.pin.functions.join(', ') }}</title>
      <rect v-if="used?.has(s.pin.id)" class="mark" :x="s.side === 'left' ? body.x : hit(s).x" :width="hit(s).width - (reach ?? 6)" :y="rowY(body, s.row) - body.pitch / 2 + .5" :height="body.pitch - 1" />
      <rect class="hit" v-bind="hit(s)" :y="rowY(body, s.row) - body.pitch / 2 + .5" :height="body.pitch - 1" rx="4" />
      <circle class="pad" :cx="edge(s)" :cy="rowY(body, s.row)" r="4.5" />
      <text class="label" :x="edge(s) + (s.side === 'left' ? 9 : -9)" :y="rowY(body, s.row) + 3.5" :text-anchor="s.side === 'left' ? 'start' : 'end'">{{ pinLabel(s.pin) }}</text>
    </g>
  </g>
</template>

<style scoped>
.pcb { fill: color-mix(in srgb, var(--success) 14%, var(--surface)); stroke: color-mix(in srgb, var(--success) 45%, var(--border)); }
.pcb.loose { fill: var(--surface); stroke: var(--border-strong); stroke-dasharray: 4 3; }
.usb { fill: var(--bubble); stroke: var(--border-strong); } .tiny { font: 8px var(--font-ui); fill: var(--text-muted); }
.name { font: 600 10px var(--font-ui); fill: var(--text-muted); }
.power { --k: var(--danger); } .ground { --k: var(--text-muted); } .io { --k: var(--teal); } .caution { --k: var(--warning); } .reserved { --k: var(--text-faint); }
.pad { fill: var(--k); stroke: var(--bg); stroke-width: 1.5; } .reserved .pad { fill: var(--bg); stroke: var(--k); }
.label { font: 600 10px var(--font-mono, monospace); fill: var(--text-strong); } .reserved .label { fill: var(--text-muted); }
.hit { fill: transparent; } .live { cursor: pointer; outline: none; } .live:hover .hit { fill: color-mix(in srgb, var(--k) 14%, transparent); }
.mark { fill: color-mix(in srgb, var(--k) 16%, transparent); }
.on .hit { fill: color-mix(in srgb, var(--accent) 22%, transparent); stroke: var(--accent); } .live:focus-visible .hit { stroke: var(--accent); stroke-width: 2; }
</style>
