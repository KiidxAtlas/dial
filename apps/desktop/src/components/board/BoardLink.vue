<script setup lang="ts">
// The plugged-in board wired to something beside it: a second board it programs, or a part.
import { computed } from 'vue';
import { linkWires, type LinkWire, type Pin, type Profile } from '../../boardProfiles';
import { linkLayout, pinLabel, roundedPath, rowY, usbEnd } from '../../boardDrawing';
import BoardBody from './BoardBody.vue';
import { useWidth } from './useWidth';

const props = defineProps<{ host: Profile; guest: Profile; /** The wires of a part; two boards work out their own. */ part?: LinkWire[]; picked: { board: Profile; pin: Pin } | null }>();
const emit = defineEmits<{ pick: [board: Profile, pin: Pin] }>();
const { width, observe } = useWidth();
const wires = computed(() => props.part ?? linkWires(props.host, props.guest));
const layout = computed(() => linkLayout(props.host, props.guest, wires.value, width.value));
const from = computed(() => new Set(wires.value.map(w => w.from))), to = computed(() => new Set(wires.value.map(w => w.to)));
const label = (board: Profile, id: string) => pinLabel(board.pins.find(p => p.id === id)!);
const DATA = ['var(--teal)', 'var(--info)', 'var(--accent)', 'var(--success)'];
const colour = (i: number) => ({ power: 'var(--danger)', ground: 'var(--text-muted)', data: DATA[i % DATA.length] })[wires.value[i].kind];
const jumper = computed(() => {
  const g = layout.value.guest, ends = props.guest.guest?.jumper?.map(id => g.place.spots.find(s => s.pin.id === id));
  if (!ends?.[0] || !ends[1]) return '';
  const x = ends[0].side === 'left' ? g.x : g.x + g.width, dx = ends[0].side === 'left' ? -12 : 12, [a, b] = ends.map(s => rowY(g, s!.row));
  return `M${x} ${a} C${x + dx} ${a} ${x + dx} ${b} ${x} ${b}`;
});
</script>

<template>
  <figure :ref="observe" class="wiring">
    <svg :width="width" :height="layout.height" :viewBox="`0 0 ${width} ${layout.height}`" role="group" :aria-label="`${host.name} wired to ${guest.name}`">
      <BoardBody :body="layout.host" :usb="usbEnd(host)" :name="host.name" :used="from" :picked="picked?.board === host ? picked.pin.id : null" interactive role="group" :aria-label="host.name" @pick="emit('pick', host, $event)" />
      <BoardBody :body="layout.guest" :usb="usbEnd(guest)" :name="guest.name" :used="to" :picked="picked?.board === guest ? picked.pin.id : null" interactive role="group" :aria-label="guest.name" @pick="emit('pick', guest, $event)" />
      <path v-for="(r, i) in layout.routes" :key="i" class="wire" :d="roundedPath(r.points)" :style="{ '--wire': colour(i) }" />
      <path v-if="jumper" class="wire jumper" :d="jumper" />
    </svg>
    <ul :aria-label="part ? 'Wires' : 'Wires between the boards'">
      <li v-for="(w, i) in wires" :key="w.to"><i :style="{ background: colour(i) }" aria-hidden="true" /><code>{{ label(host, w.from) }} → {{ label(guest, w.to) }}</code><small>{{ w.note }}<template v-if="w.via"> · <strong>{{ w.via }}</strong></template></small></li>
      <li v-if="guest.guest?.jumper"><i class="dashed" aria-hidden="true" /><code>{{ guest.guest.jumper.map(id => label(guest, id)).join(' – ') }}</code><small>Only while uploading; press RST after joining or removing it</small></li>
    </ul>
    <small v-if="!part && !host.host?.power">Power the {{ guest.name }} separately, and set the adapter to 3.3 V signals.</small>
  </figure>
</template>

<style scoped>
.wiring { margin: 0; min-width: 0; display: grid; gap: var(--space-sm); } svg { display: block; max-width: 100%; margin: 0 auto; }
.wire { fill: none; stroke: var(--wire); stroke-width: 2.5; stroke-linecap: round; pointer-events: none; } .jumper { --wire: var(--warning); stroke-dasharray: 3 4; }
ul { margin: 0; padding: 0; list-style: none; display: grid; gap: var(--space-xs); }
li { display: grid; grid-template-columns: 14px minmax(96px, auto) minmax(0, 1fr); gap: var(--space-sm); align-items: center; } li i { height: 3px; border-radius: 2px; } li .dashed { height: 0; border-top: 3px dotted var(--warning); border-radius: 0; }
code { font: 600 var(--text-xs) var(--font-mono, monospace); color: var(--text); } small { font-size: var(--text-xs); line-height: 1.4; color: var(--text-muted); }
</style>
