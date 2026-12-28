<script setup lang="ts">
// A board call as the user needs it: wiring to follow one wire at a time, or how new firmware did.
import { computed, ref } from 'vue';
import { profile } from '../../boardProfiles';
import { boardLive, dismissCrash, tellDial, wiresDone } from '../../boardLive';
import { wiredMessage, type BoardEntry } from '../../boardProgress';
import { addToPrompt, showPanel } from '../../workspace';
import Icon from '../Icon.vue';
import BoardCrash from '../workspace/BoardCrash.vue';
import BoardPicture from './BoardPicture.vue';
import BoardReadings from './BoardReadings.vue';

/** `current`: the newest board card, the only one still worth acting on. `panel`: drawn in the Boards panel. */
const props = defineProps<{ entry: BoardEntry; current: boolean; wired: boolean; running: boolean; panel?: boolean }>();
const card = computed(() => props.entry.board);
const plan = computed(() => card.value.kind === 'wiring' ? card.value.plan : null);
const firmware = computed(() => card.value.kind === 'firmware' ? card.value : null);
const spec = computed(() => profile(plan.value?.board));
const total = computed(() => plan.value?.wires.length ?? 0);
const at = computed({ get: () => Math.min(wiresDone.get(props.entry.key) ?? 0, total.value), set: n => { wiresDone.set(props.entry.key, n); } });
const wire = computed(() => plan.value?.wires[at.value] ?? null);
const pin = computed(() => spec.value?.pins.find(p => p.id === wire.value?.pin) ?? null);
const pinName = (id: string) => {
  const p = spec.value?.pins.find(x => x.id === id);
  if (!p) return id;
  if (p.number !== undefined && spec.value?.layout !== 'list') return `${p.label} (pin ${p.number})`;
  // ESP32 boards print only the number, which means little in a sentence.
  return /^\d+$/.test(p.label) ? `${p.id} (marked ${p.label})` : p.label;
};
const listed = ref(false), sending = ref(false), queued = ref(false);
async function send(text: string) {
  if (sending.value) return;
  sending.value = true;
  const waits = props.running;
  try { if (await tellDial(text)) queued.value = waits; } finally { sending.value = false; }
}
function help() {
  const w = wire.value;
  addToPrompt(w ? `I need help wiring “${plan.value!.title}”: connecting ${w.part} to ${pinName(w.pin)}. ` : `Something is not right with the wiring for “${plan.value!.title}”: `);
}
const TONE = { working: 'busy', pending: 'busy', failed: 'bad', crashed: 'bad', unverified: 'warn', uploaded: 'ok', verified: 'ok', running: 'ok' } as const;
const TITLE = { working: 'Uploading to the board', pending: 'The upload had not finished', failed: 'The upload failed', crashed: 'The new firmware crashed', unverified: 'Uploaded, but not confirmed working', uploaded: 'Uploaded', verified: 'It works', running: 'On the board' } as const;
const showsLive = computed(() => props.current && !!firmware.value && !['working', 'failed'].includes(firmware.value.state));
/** The result as it stands now: firmware that passed its check can still crash later. */
const crashedSince = computed(() => showsLive.value && !!boardLive.crash && firmware.value?.state !== 'crashed');
const state = computed(() => crashedSince.value ? 'crashed' : firmware.value?.state ?? 'working');
const title = computed(() => crashedSince.value ? 'It crashed after the upload' : TITLE[state.value]);
const broken = computed(() => ['failed', 'crashed', 'unverified'].includes(state.value));
</script>

<template>
  <article v-if="!current" class="past">
    <Icon :name="plan ? 'check' : TONE[firmware!.state] === 'bad' ? 'cross' : 'check'" :size="13" />
    <span>{{ plan ? `Wiring: ${plan.title}` : firmware!.text }}</span>
    <button v-if="plan" class="link" :aria-expanded="listed" @click="listed = !listed">{{ listed ? 'Hide' : `${total} ${total === 1 ? 'wire' : 'wires'}` }}</button>
    <ul v-if="plan && listed"><li v-for="(w, i) in plan.wires" :key="i">{{ w.part }} → {{ pinName(w.pin) }}<template v-if="w.via"> via {{ w.via }}</template></li></ul>
  </article>

  <article v-else-if="plan" class="card" :aria-label="`Wiring: ${plan.title}`">
    <header><strong>{{ plan.title }}</strong><small role="status">{{ wired ? 'Connected' : wire ? `Wire ${at + 1} of ${total}` : 'All wires placed' }}</small></header>
    <template v-if="!wired">
      <progress :value="at" :max="total" aria-hidden="true" />
      <p v-if="at === 0" class="first">Unplug the board before you start.</p>
      <ul v-if="plan.warnings.length" class="warnings" aria-label="Before you connect"><li v-for="w in plan.warnings" :key="w">{{ w }}</li></ul>
      <template v-if="wire">
        <BoardPicture :board="spec" :wires="plan.wires" :at="at" />
        <p class="do">Connect <strong>{{ wire.part }}</strong> to <strong>{{ pinName(wire.pin) }}</strong><template v-if="wire.via"> through a <strong>{{ wire.via }}</strong></template></p>
        <small v-if="spec && spec.layout === 'list'">Look for {{ pin?.label ?? wire.pin }} printed on your {{ spec.name }}; its position differs between makers.</small>
      </template>
      <p v-else class="do">Check each wire once more, then plug the board back in.</p>
      <ul v-if="plan.steps.length" class="notes"><li v-for="s in plan.steps" :key="s">{{ s }}</li></ul>
      <div class="actions">
        <button v-if="wire" class="primary" @click="at++">{{ at + 1 === total ? 'Connected' : 'Connected, next wire' }}</button>
        <button v-else class="primary" :disabled="sending || queued" @click="send(wiredMessage(plan))">{{ queued ? 'Dial continues after this turn' : 'It’s plugged in, carry on' }}</button>
        <button v-if="at > 0" @click="at--">Back</button>
        <button class="link" @click="help">I’m stuck</button>
      </div>
    </template>
    <button class="link all" :aria-expanded="listed" @click="listed = !listed">{{ listed ? 'Hide all wires' : 'Show all wires' }}</button>
    <ol v-if="listed" class="all-wires"><li v-for="(w, i) in plan.wires" :key="i" :class="{ done: wired || i < at }"><span>{{ w.part }}<template v-if="w.via"> via {{ w.via }}</template></span><code>{{ pinName(w.pin) }}</code></li></ol>
  </article>

  <article v-else-if="firmware" class="card" :class="TONE[state]" aria-label="Board firmware">
    <header>
      <strong role="status"><i v-if="TONE[state] === 'busy'" class="pulse" aria-hidden="true" /><Icon v-else :name="TONE[state] === 'ok' ? 'check' : 'cross'" :size="14" />{{ title }}</strong>
      <button v-if="!panel" class="link" @click="showPanel('boards')">Open Boards</button>
    </header>
    <p v-if="!firmware.text.startsWith(title)">{{ firmware.text }}</p>
    <template v-if="showsLive">
      <BoardCrash v-if="boardLive.crash && !panel" :report="boardLive.crash" device="" @dismiss="dismissCrash" />
      <BoardReadings />
    </template>
    <div v-if="broken && !running && !boardLive.crash" class="actions">
      <button class="primary" :disabled="sending" @click="send('The last upload to the board did not work. Find out why, fix it, then upload and check it again.')">Have Dial fix it</button>
    </div>
  </article>
</template>

<style scoped>
.card { --tone: var(--border-strong); display: grid; gap: var(--space-sm-md); min-width: 0; padding: var(--space-md-lg); border: 1px solid color-mix(in srgb, var(--tone) 55%, var(--border)); border-radius: var(--radius-md); background: var(--surface); }
.ok { --tone: var(--success); } .bad { --tone: var(--danger); } .warn { --tone: var(--warning); }
header { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); }
header strong { display: flex; align-items: center; gap: var(--space-sm); font-size: var(--text-base); color: var(--text-strong); overflow-wrap: anywhere; } header strong > :first-child:is(svg, i) { flex: none; color: var(--tone); }
p, small { margin: 0; font-size: 12px; line-height: 1.45; color: var(--text-muted); overflow-wrap: anywhere; } header small { flex: none; }
.do { font-size: var(--text-base); color: var(--text); text-align: center; } .first { font-weight: 600; color: var(--text); } .do ~ small { text-align: center; }
progress { appearance: none; width: 100%; height: 4px; border: 0; border-radius: 2px; overflow: hidden; background: var(--bubble); } progress::-webkit-progress-bar { background: var(--bubble); } progress::-webkit-progress-value { background: var(--accent); transition: width var(--dur-slow) var(--ease); }
.warnings { margin: 0; padding: var(--space-sm) var(--space-sm) var(--space-sm) 24px; border-radius: var(--radius-sm); background: color-mix(in srgb, var(--warning) 12%, transparent); font-size: 12px; line-height: 1.45; }
.notes { margin: 0; padding-left: 18px; font-size: 12px; line-height: 1.45; color: var(--text-muted); }
.actions { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm); }
button { font: inherit; font-size: var(--text-sm); color: var(--text); background: var(--bg); border: 1px solid var(--border-strong); border-radius: var(--radius-sm); padding: 6px 12px; cursor: pointer; } button:disabled { opacity: .6; cursor: default; } button:not(:disabled):hover { background: var(--hover); }
button.primary { background: var(--accent); border-color: var(--accent); color: var(--on-accent); } button.primary:not(:disabled):hover { background: var(--accent-hover); }
button.link { flex: none; padding: 2px 4px; border-color: transparent; background: transparent; color: var(--text-muted); font-size: 12px; } button.link:hover { color: var(--text); } .all { justify-self: start; }
.all-wires { margin: 0; padding: 0; list-style: none; font-size: 12px; } .all-wires li { display: flex; justify-content: space-between; gap: var(--space-sm); padding: 5px 0; border-top: 1px solid var(--border); } .all-wires .done span { color: var(--text-faint); text-decoration: line-through; }
code { font-family: var(--font-mono, monospace); }
.past { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-xs) var(--space-sm); font-size: var(--text-sm); color: var(--text-muted); } .past span { min-width: 0; overflow-wrap: anywhere; } .past ul { flex-basis: 100%; margin: 0; padding-left: 32px; font-size: 12px; }
.pulse { width: 8px; height: 8px; border-radius: 50%; background: var(--accent); animation: pulse 1.4s ease-in-out infinite; }
@keyframes pulse { 50% { opacity: .35; } }
@media (prefers-reduced-motion: reduce) { .pulse { animation: none; } progress::-webkit-progress-value { transition: none; } }
</style>
