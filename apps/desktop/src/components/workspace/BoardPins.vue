<script setup lang="ts">
// The board as it is laid out, what each pin can do, and the wiring to show on it: Dial's plan, a
// second board, a sensor or display, or a first project.
import { computed, ref, watch } from 'vue';
import { pinCommand, recipeRoles, type Pin, type Profile } from '../../boardProfiles';
import { PARTS, partGroups, partProfile, partWires, wirePart } from '../../boardParts';
import { linkPrompt } from '../../boardConsole';
import { addToPrompt } from '../../workspace';
import type { BoardWiring } from '../../types';
import BoardDrawing from '../board/BoardDrawing.vue';
import BoardLink from '../board/BoardLink.vue';

const props = defineProps<{ profile: Profile; guest: Profile | null; /** Boards that can be wired to this one. */ guests: Profile[]; device: string; port: string; live: boolean; reply: string; wiring?: BoardWiring | null; /** The wire of `wiring` being placed. */ at?: number }>();
const emit = defineEmits<{ send: [lines: string[]]; link: [id: string] }>();
const picked = ref<{ board: Profile; pin: Pin } | null>(null);
/** What was last sent from here; the board's answer shows under it. */
const sent = ref('');
/** The wiring the user asked for; null follows what is going on. */
const asked = ref<string | null>(null);
watch([() => props.profile.id, () => props.guest?.id, () => props.wiring], ([, now], [, old]) => { picked.value = null; asked.value = now && now !== old ? 'link' : null; sent.value = ''; });
watch(() => props.live, on => { if (!on) sent.value = ''; });
const view = computed({ get: () => asked.value ?? (props.wiring ? 'plan' : props.guest ? 'link' : 'pins'), set: v => {
  if (v.startsWith('board:')) { emit('link', v.slice(6)); v = 'link'; }
  asked.value = v; picked.value = null;
} });
defineExpose({ showLink: () => { view.value = 'link'; } });
const parts = computed(() => partGroups(props.profile));
/** The part being wired, with the pins this board gives it. */
const part = computed(() => {
  const found = PARTS.find(p => `part:${p.id}` === view.value), wiring = found && wirePart(props.profile, found);
  return wiring ? { board: partProfile(found, props.profile), recipe: wiring, wires: partWires(found, wiring) } : null;
});
const recipe = computed(() => part.value?.recipe ?? props.profile.recipes.find(r => `recipe:${r.id}` === view.value) ?? null);
const wires = computed(() => view.value === 'plan' ? props.wiring?.wires : recipe.value?.wires);
const roles = computed(() => recipeRoles(wires.value ? { wires: wires.value.map(w => ({ part: w.part, pin: w.pin })) } : null));
const answer = computed(() => sent.value ? props.reply.split('\n').map(l => l.trimEnd()).filter(Boolean).slice(-5).join('\n') : '');
function transmit(lines: string[]) { sent.value = lines.join(' · '); emit('send', lines); }

const byId = (id: string) => props.profile.pins.find(p => p.id === id);
const KIND = { power: 'Power', ground: 'Ground', io: 'Free to use', caution: 'Use with care', reserved: 'Taken by the board' } as const;
const canDrive = computed(() => !!props.profile.pinCommands && props.live && picked.value?.board === props.profile && ['io', 'caution'].includes(picked.value.pin.kind));
const boardLabel = computed(() => props.device && props.device !== props.profile.name ? `${props.profile.name} (${props.device})` : props.profile.name);

function pick(board: Profile, pin: Pin) { picked.value = picked.value?.board === board && picked.value.pin.id === pin.id ? null : { board, pin }; }
function drive(template: string) { if (picked.value) transmit(pinCommand(template, picked.value.pin)); }
const pinName = (pin: Pin, board: Profile) => pin.number !== undefined && board.layout !== 'list' ? `${pin.label} (pin ${pin.number})` : pin.label === pin.id || /^\d+$/.test(pin.label) ? pin.id : `${pin.label} · ${pin.id}`;
const wirePin = (id: string) => { const p = byId(id); return p ? pinName(p, props.profile) : id; };
function askPin() {
  const p = picked.value;
  if (p) addToPrompt(`On my ${p.board === props.profile ? boardLabel.value : p.board.name}, what can I connect to ${pinName(p.pin, p.board)} (${p.pin.functions.join(', ')}) and how? Logic level: ${p.board.logic}.`);
}
function askRecipe() {
  const r = recipe.value;
  if (!r) return;
  const wiring = r.wires.map(w => `- ${w.part} → ${wirePin(w.pin)}${w.via ? ` through ${w.via}` : ''}`).join('\n');
  addToPrompt(`Write code for my ${boardLabel.value} to ${r.goal}. It is wired like this:\n${wiring}\nThen build it, put it on the board with the board tools, and check the console.`);
}
</script>

<template>
  <section class="pins" aria-label="Pins and wiring">
    <label class="show"><span>Show</span>
      <select v-model="view" class="s-select" aria-label="Wiring to show">
        <option value="pins">All pins</option>
        <option v-if="wiring" value="plan">Dial’s wiring: {{ wiring.title }}</option>
        <option v-if="guest" value="link">Wiring to the {{ guest.name }}</option>
        <optgroup v-if="profile.recipes.length" label="First projects">
          <option v-for="r in profile.recipes" :key="r.id" :value="`recipe:${r.id}`">{{ r.title }}</option>
        </optgroup>
        <optgroup v-for="[group, list] in parts" :key="group" :label="group">
          <option v-for="p in list" :key="p.id" :value="`part:${p.id}`">{{ p.name }}</option>
        </optgroup>
        <optgroup v-if="guests.length" label="Wire another board to it">
          <option v-for="g in guests.filter(x => x !== guest)" :key="g.id" :value="`board:${g.id}`">{{ g.name }}</option>
        </optgroup>
      </select>
    </label>

    <BoardLink v-if="view === 'link' && guest" :host="profile" :guest="guest" :picked="picked" @pick="pick" />
    <BoardLink v-else-if="part" :key="part.board.id" :host="profile" :guest="part.board" :part="part.wires" :picked="picked" @pick="pick" />
    <BoardDrawing v-else :board="profile" :wires="wires" :at="view === 'plan' ? at : undefined" :picked="picked?.pin.id" interactive @pick="pick(profile, $event)" />
    <div v-if="view !== 'plan'" class="legend" aria-hidden="true"><span v-for="(label, kind) in KIND" :key="kind" :class="kind"><i />{{ label }}</span></div>
    <slot />

    <article v-if="picked" class="detail" aria-live="polite">
      <header><strong>{{ view === 'link' || picked.board !== profile ? `${picked.board.name}: ` : '' }}{{ pinName(picked.pin, picked.board) }}</strong><span class="tag" :class="picked.pin.kind">{{ KIND[picked.pin.kind] }}</span></header>
      <ul class="chips"><li v-for="f in picked.pin.functions" :key="f">{{ f }}</li></ul>
      <p v-if="picked.pin.note">{{ picked.pin.note }}</p>
      <p v-if="view !== 'link' && picked.board === profile && roles.has(picked.pin.id)">Goes to: <strong>{{ roles.get(picked.pin.id) }}</strong></p>
      <div class="actions">
        <template v-if="canDrive && profile.pinCommands">
          <button @click="drive(profile.pinCommands.read)">Read level</button>
          <button @click="drive(profile.pinCommands.high)">Set high</button>
          <button @click="drive(profile.pinCommands.low)">Set low</button>
        </template>
        <button v-if="picked.board === profile || view === 'link'" @click="askPin">Ask Dial about this pin</button>
      </div>
      <small v-if="profile.pinCommands && picked.board === profile && !live">Connect to read and set this pin from here.</small>
    </article>
    <div v-if="answer" class="reply" aria-live="polite"><small>Sent <code>{{ sent }}</code> · the board answered:</small><pre>{{ answer }}</pre></div>

    <div v-if="view === 'link' && guest" class="steps">
      <p>Unplug the USB cable before changing wires. If the {{ guest.name }} has its own power, leave the 5 V wire off.</p>
      <div class="actions"><button class="btn btn-primary" @click="addToPrompt(linkPrompt(profile, guest, port))">Ask Dial to program the {{ guest.name }}</button><button class="btn btn-secondary" @click="emit('link', '')">Not wired to it</button></div>
    </div>
    <div v-else-if="recipe" class="steps">
      <strong>You need: {{ recipe.parts }}</strong>
      <ul v-if="!part" class="wires" aria-label="Wires"><li v-for="w in recipe.wires" :key="w.part + w.pin"><span>{{ w.part }}<template v-if="w.via"> via {{ w.via }}</template></span><code>{{ wirePin(w.pin) }}</code></li></ul>
      <ol><li v-for="s in recipe.steps" :key="s">{{ s }}</li></ol>
      <div class="actions">
        <template v-if="recipe.try">
          <button v-for="(t, i) in recipe.try" :key="t" :disabled="!live" :title="live ? t.replace(/\r/g, ' · ') : 'Connect the console first'" @click="transmit(t.split('\r'))">{{ i ? 'Undo' : 'Try it' }}</button>
        </template>
        <button class="primary" @click="askRecipe">Ask Dial to write it</button>
      </div>
    </div>
    <p v-if="part" class="note">Unplug the board before wiring. Dial cannot tell what is connected: check each printed name, because modules differ in pin order.</p>
    <p class="note">{{ profile.pinNote }} Logic level: <strong>{{ profile.logic }}</strong>.</p>
  </section>
</template>

<style scoped>
/* A column, not a grid: a sticky grid item could not leave its own row. */
.pins { display: flex; flex-direction: column; gap: var(--space-sm-md); min-width: 0; }
p { margin: 0; } p, small { color: var(--text-muted); font-size: var(--text-xs); line-height: 1.45; overflow-wrap: anywhere; }
.show { display: flex; align-items: center; gap: var(--space-sm); font-size: var(--text-xs); color: var(--text-muted); } .show select { flex: 1; min-width: 0; }
button { background: var(--surface); border: 1px solid var(--border-strong); border-radius: var(--radius-sm); color: var(--text); padding: var(--space-xs) var(--space-sm-md); font: inherit; font-size: var(--text-xs); cursor: pointer; }
button:not(:disabled):hover { background: var(--hover); } button:disabled { opacity: var(--disabled); cursor: default; } .primary { background: var(--primary); border-color: transparent; color: var(--bg); font-weight: 500; } .primary:not(:disabled):hover { background: var(--primary-hover); }
.legend { display: flex; flex-wrap: wrap; gap: var(--space-xs) var(--space-sm-md); font-size: var(--text-xs); color: var(--text-muted); }
.legend span { display: inline-flex; align-items: center; gap: var(--space-xs); } .legend i { width: 8px; height: 8px; border-radius: 50%; background: var(--k); }
.power { --k: var(--danger); } .ground { --k: var(--text-muted); } .io { --k: var(--teal); } .caution { --k: var(--warning); } .reserved { --k: var(--text-faint); } .legend .reserved i { background: none; box-shadow: inset 0 0 0 1.5px var(--k); }
/* Stays in view beside the picked pin, however tall the board is. */
.detail { position: sticky; bottom: 0; z-index: 1; display: grid; gap: var(--space-xs-sm); padding: var(--space-sm-md); border: 1px solid var(--border-strong); border-radius: var(--radius-sm); background: var(--surface); }
.detail header { display: flex; justify-content: space-between; align-items: center; gap: var(--space-sm); } .detail strong { font-size: var(--text-base); }
.tag { flex: none; font-size: var(--text-xs); color: var(--text-muted); display: inline-flex; align-items: center; gap: var(--space-xs); } .tag::before { content: ''; width: 8px; height: 8px; border-radius: 50%; background: var(--k); }
.chips { display: flex; flex-wrap: wrap; gap: var(--space-xs); list-style: none; margin: 0; padding: 0; }
.chips li { font-size: var(--text-xs); padding: var(--space-xxs) var(--space-sm); border-radius: 999px; background: var(--bubble); color: var(--text-muted); }
.actions { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); }
.steps { display: grid; gap: var(--space-sm); font-size: var(--text-sm); }
.wires { margin: 0; padding: 0; list-style: none; font-size: var(--text-xs); } .wires li { display: flex; justify-content: space-between; gap: var(--space-sm); padding: var(--space-xs) 0; border-top: 1px solid var(--border); } code { font-family: var(--font-mono, monospace); }
ol { margin: 0; padding-left: var(--space-lg); font-size: var(--text-xs); color: var(--text-muted); display: grid; gap: var(--space-xxs); line-height: 1.45; }
.reply { display: grid; gap: var(--space-xs); }
.reply pre { margin: 0; padding: var(--space-sm); border-radius: var(--radius-sm); background: var(--bubble); font: var(--text-xs)/1.45 var(--font-mono, monospace); white-space: pre-wrap; overflow-wrap: anywhere; max-height: 120px; overflow: auto; }
</style>
