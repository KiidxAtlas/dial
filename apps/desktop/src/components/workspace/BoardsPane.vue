<script setup lang="ts">
// The Boards panel: every serial device on this computer, named as well as it can be. The
// board bar shows the selected one, with the device list and its details folded under it. Tabs hold its live
// console, its pins and wiring guides, the firmware project, and one-shot captures to compare.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { useDocumentVisible } from '../../documentVisible';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { boardSignals } from '../../boardSignals';
import { BAUDS, boardDetails, boardKey, boardName, cleanLog, ENDINGS, findBoard, hexRows, parseHex, quote, serialSettings, UNTRUSTED, type Board } from '../../boardConsole';
import { boardPrefs } from '../../panelPreferences';
import { resolvedTheme } from '../../appearance';
import { terminalPrefs } from '../../terminalPrefs';
import { addToPrompt, agentBoard } from '../../workspace';
import Icon from '../Icon.vue';
import BoardProject from './BoardProject.vue';
import BoardPins from './BoardPins.vue';
import BoardCrash from './BoardCrash.vue';
import BoardCapture from './BoardCapture.vue';
import BoardJourney from '../board/BoardJourney.vue';
import { boardLive, dismissCrash, followBoardConsole, forgetCrash, type LiveView, type SerialEvent } from '../../boardLive';
import { boardProgress } from '../../boardProgress';
import { snapshot } from '../../bridge';
import BoardSteps from './BoardSteps.vue';
import BoardUsb from './BoardUsb.vue';
import { PROFILES, chipFromLog, detectBoard, profile, type Command } from '../../boardProfiles';

const props = defineProps<{ active: boolean; root: string }>();
const ports = ref<Board[]>([]), target = ref<Board>();
const defaults = serialSettings(null);
const baud = ref(defaults.baud), framing = ref(defaults.framing), ending = ref(defaults.ending);
const command = ref(''), asHex = ref(false);
const busy = ref<'' | 'scan' | 'capture'>(''), error = ref('');
/** What is open under the board bar: the device list, or the selected board's details. */
const drawer = ref<'' | 'devices' | 'details'>(''), bar = ref<HTMLElement | null>(null), moreTools = ref(false);
// Keep the selection through unplug and reset. Never expose a stale path to firmware tools.
// Once two ports have shared a serial, losing one must not redirect the selection to the other.
const ambiguous = new Set<string>();
const board = computed(() => {
  if (!target.value) return;
  const at = findBoard(ports.value, target.value);
  return ambiguous.has(boardKey(target.value)) && at?.path !== target.value.path ? undefined : at;
});
const selected = computed(() => board.value?.path ?? '');
/** Plugged-in USB devices are what people come for; paired headphones and the like stay folded. */
const showAll = ref(false);
watch(() => boardPrefs.allPorts, () => { showAll.value = false; });
const shown = computed(() => {
  const usb = ports.value.filter(p => p.transport === 'usb' || p.path === selected.value);
  return boardPrefs.allPorts || showAll.value || !usb.length ? ports.value : usb;
});
const hidden = computed(() => ports.value.length - shown.value.length);
watch([selected, baud, () => board.value?.usb_id, () => board.value?.product], () => {
  command.value = '';
});

/** With no board chosen the list stays open, unless Dial's work or wiring needs the room. */
const mustPick = computed(() => !target.value && !project.value && !steps.value.length);
const picking = computed(() => mustPick.value || drawer.value === 'devices');
function toggleDrawer(which: 'devices' | 'details') { drawer.value = drawer.value === which ? '' : which; }
function closeDrawer() {
  if (!drawer.value) return;
  drawer.value = '';
  void nextTick(() => bar.value?.querySelector<HTMLElement>('.who')?.focus());
}

// ---- What the board is ----------------------------------------------------------------------
type Tab = 'project' | 'console' | 'pins' | 'code' | 'capture';
/** The project first; the tools under Advanced are for looking closer or working by hand. */
const tab = ref<Tab>('project');
const TABS: { id: Tab; label: string }[] = [{ id: 'console', label: 'Console' }, { id: 'pins', label: 'Pins & wiring' }, { id: 'code', label: 'Code' }, { id: 'capture', label: 'Capture' }];
const STORE = 'dial.boards.profiles';
/** Board types the user picked, by device; chips named in a boot log, by device. */
const chosen = ref<Record<string, string>>(readStore()), seen = ref<Record<string, string>>({});
const browse = ref(PROFILES[0].id);
function readStore(): Record<string, string> { try { return JSON.parse(localStorage.getItem(STORE) || '{}'); } catch { return {}; } }
const key = computed(() => board.value ? boardKey(board.value) : '');
const detection = computed(() => detectBoard(board.value));
const profileId = computed(() => board.value ? chosen.value[key.value] ?? seen.value[key.value] ?? detection.value.id : browse.value);
const spec = computed(() => profile(profileId.value));
const reason = computed(() => !board.value ? '' : chosen.value[key.value] ? 'Chosen by you' : seen.value[key.value] ? 'Named in its boot log' : detection.value.reason);
/** Likely board types first, then the rest. */
const choices = computed(() => {
  const first = detection.value.candidates.map(id => profile(id)!).filter(Boolean);
  return [...first, ...PROFILES.filter(p => !first.includes(p))];
});
const choice = computed({
  get: () => board.value ? chosen.value[key.value] ?? '' : browse.value,
  set: (id: string) => {
    if (!board.value) { browse.value = id; return; }
    const next = { ...chosen.value };
    if (id) next[key.value] = id; else delete next[key.value];
    chosen.value = next;
    try { localStorage.setItem(STORE, JSON.stringify(next)); } catch {}
  },
});
const autoLabel = computed(() => {
  const auto = seen.value[key.value] ?? detection.value.id;
  return auto ? `Detected: ${profile(auto)?.name}` : 'Not identified yet';
});
const settingsKey = computed(() => `dial.boards.serial.${key.value}`);
function loadSettings(reset = false) {
  if (!board.value) return;
  let saved = null;
  if (!reset) try { saved = localStorage.getItem(settingsKey.value); } catch {}
  const settings = serialSettings(saved, spec.value ?? boardPrefs);
  baud.value = !reset && isLive.value ? live.value!.baud : settings.baud;
  framing.value = settings.framing;
  ending.value = settings.ending;
}
// Only user edits may write preferences or reopen a console. Browsing a second board never does.
function editSettings(reopen: boolean, reset = false) {
  if (!board.value || locked.value) return;
  if (reset) loadSettings(true);
  try {
    if (reset) localStorage.removeItem(settingsKey.value);
    else localStorage.setItem(settingsKey.value, JSON.stringify({ baud: baud.value, ending: ending.value, framing: framing.value }));
  } catch { /* Settings still apply for this connection. */ }
  if (reopen && isLive.value) void connect();
}
function askIdentify() {
  const b = board.value;
  if (!b) return;
  const facts = [`port ${b.path}`, b.product && `USB name “${b.product}”`, b.manufacturer && `maker “${b.manufacturer}”`, b.usb_id && `USB ID ${b.usb_id}`, b.kind && `looks like ${b.kind}`].filter(Boolean).join(', ');
  const out = isLive.value ? tail(cleanLog(log), 3000).trim() : '';
  addToPrompt(`Help me identify the serial device on ${b.path} (${facts}). Use the board tools to read its console if needed, and tell me what board it is and which pins I can use. ${UNTRUSTED}${out ? `\n\nRecent console output:\n${quote(out)}` : ''}`);
}
/** The board bar's second line: the one place that says what the board is doing. */
const status = computed(() => {
  if (!target.value) return ports.value.length ? mustPick.value ? 'Select a device below' : 'Open the list to choose one' : 'Plug one in to begin';
  if (connecting.value) return 'Connecting…';
  if (!board.value) return 'Unplugged · plug it back in or choose another';
  const port = board.value.path.replace('/dev/', '');
  if (isLive.value) return `Live · ${live.value!.baud} baud · ${port}`;
  if (live.value) return `Console is open on ${live.value.name}`;
  return `${lost.value ? 'Connection lost' : 'Not connected'} · ${port}`;
});
const goalBoard = computed(() => board.value ? { name: spec.value?.name ?? boardName(board.value), port: board.value.path, abilities: spec.value?.abilities ?? [] } : null);

// ---- Devices -------------------------------------------------------------------------------
let scanning = false, poll = 0, disposed = false;
/** List the ports. A `quiet` scan is the background check that notices plugging and unplugging. */
async function scan(quiet = false) {
  if (scanning || busy.value) return;
  scanning = true;
  if (!quiet) { busy.value = 'scan'; error.value = ''; }
  try {
    const next = await invoke<Board[]>('board_ports');
    if (disposed) return;
    if (JSON.stringify(next) !== JSON.stringify(ports.value)) {
      const keys = new Set<string>();
      for (const p of next) {
        const id = boardKey(p);
        if (keys.has(id)) ambiguous.add(id);
        keys.add(id);
      }
      ports.value = next;
    }
    if (locked.value) return;
    if (live.value && !wanted.value) {
      wanted.value = next.find(p => p.path === live.value!.path);
      if (wanted.value) target.value = wanted.value;
    }
    if (!target.value && !live.value) {
      const usb = next.filter(p => p.transport === 'usb');
      target.value = usb.length === 1 ? usb[0] : next.length === 1 ? next[0] : undefined;
    }
    // The device may have disappeared before the console reported its loss.
    if (wanted.value && !ambiguous.has(boardKey(wanted.value))) {
      const back = findBoard(next, wanted.value, true);
      if (!back || back.path !== wanted.value.path) gone = true;
      if (gone && back && !live.value && lost.value && selected.value === back.path) {
        gone = false;
        void connect();
      }
    }
  } catch (e) { if (!quiet) { error.value = String(e); ports.value = []; } }
  finally { scanning = false; if (!quiet) busy.value = ''; }
}
const state = (p: Board) => liveBoard.value === p ? 'live' : lost.value && wanted.value && findBoard(ports.value, wanted.value) === p ? 'lost' : '';
function selectDevice(p: Board) {
  if (locked.value) return;
  target.value = p;
  closeDrawer();
  if (!live.value) { wanted.value = undefined; lost.value = ''; }
}
watch(tab, t => { if (t === 'console') void nextTick(() => { fitTerm(); term?.focus(); }); });

// ---- Live console --------------------------------------------------------------------------
const live = ref<{ id: number; path: string; baud: number; name: string } | null>(null);
const connecting = ref(false), consoleOpen = ref(false), lost = ref('');
/** A build or upload is running; an upload borrows the console's port and gives it back. */
const building = ref(false);
const locked = computed(() => building.value || connecting.value || busy.value === 'capture');
const view = ref<'text' | 'hex'>('text'), echo = ref(false), dtr = ref(true), rts = ref(true);
// Freeze a bounded text snapshot without buffering serial input or stopping the live terminal.
const frozen = ref<string | null>(null);
function toggleSnapshot() {
  frozen.value = frozen.value === null ? cleanLog(log) : null;
  if (frozen.value === null) void nextTick(fitTerm);
}
const rx = ref(0), tx = ref(0), logText = ref('');
const host = ref<HTMLElement | null>(null);
/** Keep the identity from when the console opened, not just its recyclable OS port. */
const wanted = ref<Board>();
let gone = false;
const visible = useDocumentVisible();
// Unplug/replug detection must continue for a console, even with the window hidden.
watch(() => props.active && (visible.value || !!live.value || !!wanted.value), active => {
  clearInterval(poll);
  if (!active) return;
  void scan();
  poll = window.setInterval(() => void scan(true), 2000);
  void nextTick(fitTerm);
}, { immediate: true });
const liveBoard = computed(() => {
  if (!live.value || !wanted.value) return;
  const at = findBoard(ports.value, wanted.value);
  return at?.path === live.value.path ? at : undefined;
});
const isLive = computed(() => !!board.value && liveBoard.value === board.value);
watch([key, () => spec.value?.id, isLive, () => live.value?.baud], () => loadSettings());
watch([() => boardPrefs.baud, () => boardPrefs.ending], () => {
  if (!isLive.value && !spec.value) loadSettings();
});
const encoder = new TextEncoder();
let term: Terminal | null = null, fit: FitAddon | null = null, observer: ResizeObserver | undefined;
let decoder = new TextDecoder(), log = '', flush = 0, unlisten = () => {};
// ---- Crashes and Dial's own work --------------------------------------------------------------
/** New firmware is running: go back to its output, if its console was open. */
function uploaded() { if (tab.value === 'code' && wanted.value) tab.value = 'console'; }
const project = computed(() => boardProgress(snapshot.value?.entries ?? []));
const wiring = computed(() => { const card = project.value?.entry.board; return card?.kind === 'wiring' ? card.plan : null; });
/** Dial's wiring names its own board, which may not be the one selected. */
const pinSpec = computed(() => (wiring.value && profile(wiring.value.board)) || spec.value);
const steps = computed(() => agentBoard.steps.filter(s => s.root === props.root));

/** Output that arrived before the console was drawn. */
let early: Uint8Array[] = [];

function css(name: string) { return getComputedStyle(document.documentElement).getPropertyValue(name).trim(); }
function theme() {
  return { background: css('--bg'), foreground: css('--text'), cursor: css('--accent'), selectionBackground: css('--border-strong') };
}
function fitTerm() { if (term && host.value?.offsetWidth) fit?.fit(); }
function openTerm() {
  if (term || !host.value) return;
  // Devices that end lines with a bare LF still start the next line at the left edge.
  term = new Terminal({ fontFamily: css('--font-mono') || 'monospace', fontSize: terminalPrefs.fontSize,
    cursorBlink: true, convertEol: true, scrollback: terminalPrefs.scrollback, theme: theme() });
  fit = new FitAddon();
  term.loadAddon(fit);
  term.open(host.value);
  term.onData(data => send(encoder.encode(data)));
  observer = new ResizeObserver(fitTerm);
  observer.observe(host.value);
  fitTerm();
  for (const bytes of early.splice(0)) show(bytes);
}
watch(resolvedTheme, () => { if (term) term.options.theme = theme(); });
watch(() => terminalPrefs.fontSize, size => { if (term) { term.options.fontSize = size; fitTerm(); } });
function note(text: string) { term?.write(`\r\n\x1b[2m[${text}]\x1b[0m\r\n`); }

function show(bytes: Uint8Array) {
  if (term) term.write(view.value === 'hex' ? hexRows(bytes) : bytes);
  else early.push(bytes);
}
function receive(bytes: Uint8Array) {
  rx.value += bytes.length;
  show(bytes);
  const text = decoder.decode(bytes, { stream: true });
  log = (log + text).slice(-65536);
  flush ||= window.setTimeout(() => {
    flush = 0; logText.value = cleanLog(log);
    // A boot log names the chip: remember it for this device.
    const at = liveBoard.value;
    const chip = at && chipFromLog(tail(logText.value, 8000));
    if (at && chip && seen.value[boardKey(at)] !== chip) seen.value = { ...seen.value, [boardKey(at)]: chip };
  }, 400);
}
/** A console opened, by this panel or by Dial: show it. */
function opened(id: number, path: string, rate: number) {
  const found = connecting.value && target.value?.path === path ? target.value : ports.value.find(p => p.path === path);
  // Never attribute an earlier connection's output, chip or crash to this one.
  if (live.value?.id !== id) clearConsole();
  live.value = { id, path, baud: rate, name: found ? boardName(found) : path };
  consoleOpen.value = true; lost.value = ''; error.value = '';
  wanted.value = found; gone = false; dtr.value = rts.value = true;
  if (!building.value && found) target.value = found;
  void nextTick(openTerm);
}
function onSerial(event: SerialEvent) {
  if (disposed) return;
  if (event.kind === 'opened') {
    opened(event.id, event.path, event.baud);
    return note(`Connected to ${live.value!.name} at ${event.baud} baud`);
  }
  if (event.id !== live.value?.id) return;
  if (event.kind === 'data') receive(Uint8Array.from(event.bytes));
  else if (event.kind === 'note') note(event.text);
  else { live.value = null; lost.value = event.reason ?? ''; note(event.reason ?? 'Disconnected'); }
}
onMounted(async () => {
  void followBoardConsole();
  try {
    const stop = await listen<SerialEvent>('board-serial', e => onSerial(e.payload));
    if (disposed) return stop();
    unlisten = stop;
    // A console Dial opened before this panel was first shown.
    const open = await invoke<LiveView | null>('board_live');
    if (!open || disposed || live.value) return;
    opened(open.id, open.path, open.baud);
    receive(Uint8Array.from(open.bytes));
  } catch (e) { error.value = String(e); }
});
async function connect() {
  const path = selected.value;
  if (!path || locked.value) return;
  target.value = board.value;
  connecting.value = true; error.value = ''; lost.value = ''; consoleOpen.value = true;
  try {
    await nextTick();
    if (disposed || building.value || path !== selected.value) return;
    openTerm();
    await invoke<number>('board_connect', { path, baud: baud.value, framing: framing.value });
    term?.focus();
  } catch (e) { error.value = String(e); }
  finally { connecting.value = false; }
}
/** Close the open console, if any, without waiting to hear that it closed. */
async function drop() {
  const open = live.value;
  if (!open) return;
  live.value = null;
  await invoke('board_disconnect', { id: open.id }).catch(() => {});
}
function disconnect() {
  wanted.value = undefined; lost.value = '';
  if (live.value) note('Disconnected');
  void drop();
}

function send(bytes: Uint8Array) {
  const open = live.value;
  if (!open || !bytes.length) return;
  tx.value += bytes.length;
  if (echo.value) term?.write(view.value === 'hex' ? hexRows(bytes) : bytes);
  void invoke('board_write', { id: open.id, data: Array.from(bytes) }).catch(e => { error.value = String(e); });
}
/** Lines typed for the firmware's command line, each with the board's line ending. */
function sendLines(lines: string[]) {
  if (!isLive.value) return;
  send(encoder.encode(lines.map(l => l + ENDINGS[ending.value]).join('')));
}
function quick(c: Command) {
  if (c.raw) send(encoder.encode(c.text));
  else sendLines([c.text]);
  term?.focus();
}
async function control(action: 'board_reset' | 'board_break' | 'board_lines', lines?: { dtr: boolean; rts: boolean }) {
  const open = live.value;
  if (!open) return;
  error.value = '';
  try {
    await invoke(action, { id: open.id, ...lines });
    // A reset leaves DTR asserted and RTS released, which lets ESP32 and Arduino boards run.
    if (action === 'board_reset') lines = { dtr: true, rts: false };
    if (lines) { dtr.value = lines.dtr; rts.value = lines.rts; }
    if (action !== 'board_lines') note(action === 'board_reset' ? 'Reset pulse sent' : 'Break sent');
    term?.focus();
  } catch (e) { error.value = String(e); }
}
function clearConsole() {
  frozen.value = null;
  early.length = 0;
  term?.reset();
  decoder = new TextDecoder(); forgetCrash(); log = ''; logText.value = ''; rx.value = tx.value = 0;
}
/** The end of `text`, starting on a whole line. */
function tail(text: string, size: number) {
  if (text.length <= size) return text;
  const end = text.slice(-size);
  return end.slice(end.indexOf('\n') + 1);
}
function shareConsole() {
  const text = (frozen.value !== null ? tail(frozen.value, 6000) : term?.getSelection().trim() || tail(cleanLog(log), 6000)).replace(/\s+$/, '');
  if (!text) return;
  const from = live.value ? `${live.value.name} (${live.value.path}, ${live.value.baud} baud)` : 'a serial device';
  addToPrompt(`Explain this serial console output from ${from}. ${UNTRUSTED}\n\n${quote(text)}`);
}
const liveSignals = computed(() => boardSignals(tail(logText.value, 6000)));

// ---- Sending a line ---------------------------------------------------
const history: string[] = [];
let recalled = 0;
const payload = computed(() => asHex.value ? parseHex(command.value) : encoder.encode(command.value + ENDINGS[ending.value]));
const canSend = computed(() => !!command.value.trim() && !!payload.value && payload.value.length <= 16384);
function recall(step: number) {
  if (!history.length) return;
  recalled = Math.min(history.length, Math.max(0, recalled + step));
  command.value = history[recalled] ?? '';
}
function sendLine() {
  if (!canSend.value) return;
  send(payload.value!);
  if (history.at(-1) !== command.value) history.push(command.value);
  recalled = history.length;
  command.value = '';
}
onBeforeUnmount(() => {
  disposed = true;
  clearInterval(poll); clearTimeout(flush);
  observer?.disconnect();
  unlisten();
  void drop();
  term?.dispose();
  term = null;
});
</script>

<template>
  <section class="boards" aria-label="Boards workbench">
    <header ref="bar" class="bar">
      <button class="who" :aria-expanded="picking" :disabled="mustPick" title="Choose a device" @click="toggleDrawer('devices')">
        <i v-if="target" class="dot" :class="board && state(board)" aria-hidden="true" />
        <span>
          <strong>{{ board ? spec?.name ?? boardName(board) : target ? boardName(target) : 'Choose a board' }}</strong>
          <small role="status">{{ status }}</small>
        </span>
        <Icon v-if="!mustPick" name="chevronDown" :size="14" />
      </button>
      <template v-if="board">
        <button v-if="isLive" :disabled="locked" @click="disconnect">Disconnect</button>
        <button v-else class="primary" :disabled="locked" @click="connect(); if (tab !== 'project') tab = 'console'">{{ connecting ? 'Connecting…' : live ? 'Switch console here' : 'Connect' }}</button>
        <button class="icon" :aria-expanded="drawer === 'details'" title="Board details and settings" aria-label="Board details and settings" @click="toggleDrawer('details')"><Icon name="gear" :size="15" /></button>
      </template>
    </header>
    <p class="error" v-if="error" role="alert">{{ error }}</p>
    <section v-if="picking" class="drawer" aria-label="Choose a device" @keydown.esc="closeDrawer">
      <p v-if="!ports.length && busy === 'scan'" role="status">Looking for serial devices…</p>
      <div v-else-if="!ports.length && !error" class="empty">
        <strong>No serial devices</strong>
        <p>Plug a board in with a data cable (some USB cables only carry power) and it appears here by itself.</p>
      </div>

      <div v-if="shown.length" class="devices" role="listbox" aria-label="Serial devices">
        <button v-for="p in shown" :key="p.path" role="option" class="device" :disabled="locked" :class="{ on: p.path === selected }" :aria-selected="p.path === selected" @click="selectDevice(p)">
          <i class="dot" :class="state(p)" aria-hidden="true" />
          <span><strong>{{ boardName(p) }}</strong><small>{{ p.kind && p.kind !== boardName(p) ? p.kind + ' · ' : '' }}{{ p.path.replace('/dev/', '') }}</small></span>
          <span v-if="state(p) === 'live'" class="badge">Live</span>
        </button>
        <button v-if="hidden" class="more" @click="showAll = true">Show {{ hidden }} more (Bluetooth, built-in)</button>
      </div>
      <button class="refresh" :disabled="!!busy" @click="scan()"><Icon name="refresh" :size="13" /> Refresh serial devices</button>
      <BoardUsb />
    </section>

    <section v-if="board && drawer === 'details'" class="drawer identity" aria-label="Selected board" @keydown.esc="closeDrawer">
      <small>{{ [boardName(board), boardDetails(board) || board.path].join(' · ') }}</small>
      <label class="kind">Board type
        <select v-model="choice" :disabled="locked">
          <option value="">{{ autoLabel }}</option>
          <option v-for="p in choices" :key="p.id" :value="p.id">{{ p.name }}</option>
        </select>
      </label>
      <small v-if="reason" class="reason">{{ reason }}</small>
      <template v-if="spec">
        <p>{{ spec.summary }}</p>
        <ul class="abilities" aria-label="What it can do"><li v-for="a in spec.abilities" :key="a">{{ a }}</li></ul>
      </template>
      <template v-else>
        <p>{{ board.hint ?? 'Dial does not recognise this device yet.' }}</p>
        <ol class="identify">
          <li>Connect and watch what it prints. Press Reset if nothing appears.</li>
          <li>Garbled text means the wrong baud rate: try 115200, 9600, then 74880.</li>
          <li>Press Enter: a prompt (<code>></code>, <code>>>></code>, <code>$</code>) means it takes commands.</li>
          <li>Then choose its type here to see its pins and wiring guides.</li>
        </ol>
      </template>
      <label class="kind">Baud rate
        <select v-model.number="baud" :disabled="locked" @change="editSettings(true)"><option v-for="rate in BAUDS" :key="rate" :value="rate">{{ rate }} baud</option></select>
      </label>
      <details class="settings"><summary>Port settings</summary>
        <div class="grid">
          <label>Data bits<select v-model.number="framing.dataBits" :disabled="locked" @change="editSettings(true)"><option v-for="n in [8, 7, 6, 5]" :key="n">{{ n }}</option></select></label>
          <label>Parity<select v-model="framing.parity" :disabled="locked" @change="editSettings(true)"><option value="none">None</option><option value="even">Even</option><option value="odd">Odd</option></select></label>
          <label>Stop bits<select v-model.number="framing.stopBits" :disabled="locked" @change="editSettings(true)"><option>1</option><option>2</option></select></label>
          <label>Flow control<select v-model="framing.flow" :disabled="locked" @change="editSettings(true)"><option value="none">None</option><option value="hardware">RTS/CTS</option><option value="software">XON/XOFF</option></select></label>
          <label>Line ending<select v-model="ending" :disabled="locked" @change="editSettings(false)"><option value="lf">LF (newline)</option><option value="crlf">CR + LF</option><option value="cr">CR</option><option value="none">None</option></select></label>
        </div>
        <small>Settings are remembered on this computer for this {{ board.serial_number ? 'device' : 'port' }}.</small>
        <button :disabled="locked" @click="editSettings(true, true)">Restore serial defaults</button>
        <small>Nearly every board uses 8 data bits, no parity, 1 stop bit and no flow control. Captures always use that default.</small>
      </details>
      <button v-if="!spec" class="start" @click="askIdentify">Ask Dial to identify it</button>
    </section>

    <BoardSteps v-if="steps.length" :steps="steps" @clear="agentBoard.steps = []" />
    <BoardCrash v-if="boardLive.crash" :report="boardLive.crash" :device="live?.name ?? spec?.name ?? ''" @dismiss="dismissCrash" />

    <section v-if="tab === 'project'" class="pane project" aria-label="Board project">
      <BoardJourney :board="goalBoard" />
      <button class="advanced" @click="tab = 'console'">Advanced: console, pins, code and capture <Icon name="chevronRight" :size="13" /></button>
    </section>
    <template v-else>
      <button class="advanced back" @click="tab = 'project'"><Icon name="chevronLeft" :size="13" /> Back to the project</button>
      <nav class="tabs" role="tablist" aria-label="Board tools">
        <button v-for="t in TABS" :key="t.id" role="tab" :aria-selected="tab === t.id" :class="{ on: tab === t.id }" @click="tab = t.id">
          {{ t.label }}<i v-if="t.id === 'console' && live" class="dot live" aria-label="live" /><i v-if="t.id === 'code' && building" class="dot live" aria-label="working" />
        </button>
      </nav>
    </template>

    <section v-show="tab === 'console'" class="pane fill" role="tabpanel" aria-label="Console">
      <div v-if="live && !isLive" class="banner">
        <span>The console is open on <strong>{{ live.name }}</strong>.</span>
        <button v-if="liveBoard" :disabled="locked" @click="selectDevice(liveBoard)">Show it</button>
      </div>
      <div v-if="!live && !consoleOpen" class="empty">
        <template v-if="board">
          <strong>{{ spec ? 'Connect to see what it is doing' : 'Find out what this is' }}</strong>
          <p>A live console shows its output and lets you type back. Connecting opens the port, which resets some boards.</p>
          <button v-if="!spec" @click="askIdentify">Ask Dial to identify it</button>
        </template>
        <template v-else>
          <strong>No board needed to start</strong>
          <p>Plan the wiring or write the firmware now, then choose a board to run it.</p>
          <div class="actions"><button @click="tab = 'pins'">Browse pins</button><button @click="tab = 'code'">Open code</button></div>
        </template>
      </div>
      <template v-if="consoleOpen || live">
        <div v-if="!live && !connecting" class="status">
          <small v-if="lost" class="error" role="status">Connection lost: {{ lost }}. {{ wanted && ambiguous.has(boardKey(wanted)) ? 'Multiple ports shared this identity. Choose the correct port and connect manually.' : 'Reconnect manually or replug the same device.' }}</small>
          <small v-else>Not connected. Earlier output is below.</small>
        </div>
        <div class="tools" role="toolbar" aria-label="Console tools">
          <button :disabled="!live" title="Pulse the reset lines (works on most ESP32 and Arduino boards)" @click="control('board_reset')">Reset</button>
          <button class="btn btn-secondary" :disabled="!rx" :aria-pressed="frozen !== null" title="Hold the latest text while the device keeps sending" @click="toggleSnapshot">{{ frozen === null ? 'Freeze text' : 'Resume live' }}</button>
          <button title="Clear the console" @click="clearConsole">Clear</button>
          <button :aria-expanded="moreTools" title="Signal lines, hex view and echo" @click="moreTools = !moreTools">Signals &amp; view</button>
          <button :disabled="!rx" :title="frozen === null ? 'Add the selection or latest output to the chat draft' : 'Add the end of the frozen text to the chat draft'" @click="shareConsole"><Icon name="chat" :size="13" /> Ask Dial</button>
        </div>
        <div v-if="moreTools" class="tools" role="toolbar" aria-label="Signals and view">
          <span class="group">
            <button :disabled="!live" title="Hold the data line low for a quarter second" @click="control('board_break')">Break</button>
            <button :disabled="!live" :aria-pressed="dtr" title="Data Terminal Ready line" @click="control('board_lines', { dtr: !dtr, rts })">DTR</button>
            <button :disabled="!live" :aria-pressed="rts" title="Request To Send line" @click="control('board_lines', { dtr, rts: !rts })">RTS</button>
          </span>
          <span class="group">
            <button :aria-pressed="view === 'hex'" title="Show incoming bytes as hex" @click="view = view === 'hex' ? 'text' : 'hex'">Hex</button>
            <button :aria-pressed="echo" title="Also show what you send, for devices that do not echo" @click="echo = !echo">Echo</button>
          </span>
          <small>{{ rx }} bytes in · {{ tx }} out</small>
        </div>
        <div v-if="isLive && spec?.commands.length" class="quick" aria-label="Quick commands">
          <button v-for="c in spec.commands" :key="c.label" :title="(c.raw ? '' : c.text) + (c.note ? (c.raw ? '' : ' — ') + c.note : '')" @click="quick(c)">{{ c.label }}</button>
        </div>
      </template>
      <div v-if="frozen === null && liveSignals.length" class="signals" aria-label="Live readings">
        <figure v-for="s in liveSignals" :key="s.name"><figcaption :title="`${s.count} samples`">{{ s.name }} <strong>{{ s.last }}</strong> <small>{{ s.min }}–{{ s.max }}</small></figcaption><svg viewBox="0 0 100 30" preserveAspectRatio="none" aria-hidden="true"><polyline :points="s.points" /></svg></figure>
      </div>
      <template v-if="frozen !== null">
        <small role="status">Text snapshot · {{ live ? 'Still receiving in the background' : 'Disconnected' }}</small>
        <textarea class="console mono" readonly aria-label="Frozen console text" :value="frozen" />
      </template>
      <div v-show="frozen === null && (consoleOpen || live)" ref="host" class="console" />
      <form v-if="isLive" class="line" @submit.prevent="sendLine">
        <input v-model="command" type="text" :aria-label="asHex ? 'Bytes to send' : 'Line to send'" :placeholder="asHex ? 'DE AD BE EF' : 'Type a line for the firmware · ↑ recalls'" maxlength="4096" autocomplete="off" spellcheck="false" @keydown.up.prevent="recall(-1)" @keydown.down.prevent="recall(1)" />
        <label class="check" title="Send as hex bytes"><input v-model="asHex" type="checkbox" /> Hex</label>
        <button type="submit" :disabled="!canSend"><Icon name="send" :size="13" /> Send</button>
      </form>
      <small v-if="isLive && command.trim() && !canSend">{{ asHex ? 'Write whole bytes as hex, such as 0D 0A or 0x1B.' : 'Line exceeds the size limit.' }}</small>
      <ul v-if="board && spec?.tips.length && (!isLive || !rx)" class="tips">
        <li v-for="t in spec.tips" :key="t">{{ t }}</li>
      </ul>
    </section>

    <section v-if="tab === 'pins'" class="pane" role="tabpanel" aria-label="Pins and wiring">
      <label v-if="!board && !wiring" class="kind">Show pins for<select v-model="choice"><option v-for="p in PROFILES" :key="p.id" :value="p.id">{{ p.name }}</option></select></label>
      <BoardPins v-if="pinSpec" :profile="pinSpec" :wiring="wiring" :device="board && pinSpec === spec ? boardName(board) : ''" :live="isLive && pinSpec === spec" :reply="isLive ? tail(logText, 600) : ''" @send="sendLines" />
      <div v-else class="empty">
        <strong>Which board is this?</strong>
        <p>{{ reason || 'Dial could not tell from the USB details.' }} Choose its type to see its pins, what each can do and how to wire common parts.</p>
        <label class="kind">Board type<select v-model="choice"><option value="">Choose…</option><option v-for="p in choices" :key="p.id" :value="p.id">{{ p.name }}</option></select></label>
        <button @click="askIdentify">Ask Dial to identify it</button>
      </div>
    </section>

    <section v-show="tab === 'code'" class="pane fill" role="tabpanel" aria-label="Code">
      <BoardProject :root="root" :active="active && tab === 'code'" :port="selected" :device="board ? spec?.name ?? boardName(board) : ''" :profile-id="board ? spec?.id : undefined" :live="live" @running="building = $event" @uploaded="uploaded" @console="tab = 'console'" />
    </section>

    <section v-show="tab === 'capture'" class="pane" role="tabpanel" aria-label="Capture">
      <BoardCapture :board="board" :baud="baud" :ending="ending" :live="isLive" :locked="locked" @busy="busy = $event ? 'capture' : ''" @disconnect="disconnect" />
    </section>
  </section>
</template>

<style scoped src="./boardBase.css"></style>
<style scoped>
/* The inspector already insets its panels; only a small top gap here, so Boards lines up with the rest. */
.boards { padding: var(--space-xs) 0 var(--space-md); overflow: auto; display: flex; flex-direction: column; gap: var(--space-sm-md); height: 100%; box-sizing: border-box; }
.dot { flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--text-faint); display: inline-block; }
.dot.live { background: var(--success); box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 22%, transparent); } .dot.lost { background: var(--warning); }

.bar { flex: none; display: flex; align-items: center; gap: var(--space-xs-sm); }
.bar .who { flex: 1 1 0; min-width: 0; justify-content: flex-start; gap: 10px; text-align: left; padding: var(--space-xs-sm) var(--space-sm); border-color: transparent; background: transparent; }
.bar .who:not(:disabled):is(:hover, [aria-expanded="true"]) { background: var(--hover); } .bar .who:disabled { opacity: 1; padding-left: 0; }
.bar .who > span { display: grid; min-width: 0; } .bar .who strong { font-size: var(--text-base); }
.bar .who strong, .bar .who small { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.bar .icon { border-color: transparent; background: transparent; } .bar .icon:hover, .bar .icon[aria-expanded="true"] { background: var(--hover); }
.drawer { flex: 0 1 auto; min-height: 120px; max-height: 60%; overflow: auto; display: grid; align-content: start; gap: var(--space-sm); }
.refresh { justify-self: start; border-color: transparent; background: transparent; color: var(--text-muted); }
.devices { display: grid; gap: var(--space-xxs); padding: 3px; border: 1px solid var(--border); border-radius: var(--radius-md); }
.device { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; gap: 9px; width: 100%; text-align: left; justify-content: stretch; padding: var(--space-xs-sm) var(--space-sm); border: 0; background: transparent; }
.device:hover { background: var(--hover); } .device.on { background: var(--active); }
.device span:nth-child(2) { display: grid; min-width: 0; } .device strong { font-size: var(--text-sm); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.device small { font-size: var(--text-xs); overflow-wrap: anywhere; white-space: normal; }
.more { justify-self: start; border: 0; background: transparent; font-size: var(--text-xs); color: var(--text-muted); padding: var(--space-xs) var(--space-sm); }
.badge { font-size: var(--text-xs); color: var(--success); }

.identity { display: grid; gap: var(--space-sm); padding: var(--space-md); border: 1px solid var(--border-strong); border-radius: var(--radius-md); background: var(--surface); }
.identity button, .identity select { background: var(--bg); } .identity .primary { background: var(--accent); }
.kind { grid-template-columns: auto minmax(0, 1fr); align-items: center; gap: var(--space-sm); }
.reason { margin-top: -4px; font-size: var(--text-xs); color: var(--text-faint); }
.abilities { display: flex; flex-wrap: wrap; gap: var(--space-xs); margin: 0; padding: 0; list-style: none; }
.abilities li { font-size: var(--text-xs); padding: var(--space-xxs) var(--space-sm); border-radius: 999px; background: color-mix(in srgb, var(--teal) 14%, transparent); color: var(--text); }
.identify { margin: 0; padding-left: 18px; display: grid; gap: 3px; font-size: 12px; color: var(--text-muted); }
.settings { display: grid; gap: var(--space-xs-sm); } .grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--space-sm); }
.identity .start { justify-self: start; }

/* Keep every tool visible without sideways scrolling in a narrow panel. */
.tabs { display: flex; flex-wrap: wrap; gap: var(--space-xxs); border-bottom: 1px solid var(--border); position: sticky; top: -4px; background: var(--sidebar); z-index: 1; padding-top: var(--space-xs); flex: none; }
.tabs button { flex: 1 1 6em; border: 0; border-radius: 6px 6px 0 0; background: transparent; color: var(--text-muted); padding: 7px 9px; border-bottom: 2px solid transparent; margin-bottom: -1px; white-space: nowrap; }
.tabs button:hover { color: var(--text); } .tabs button.on { color: var(--text-strong); border-bottom-color: var(--accent); }
.tabs .dot { width: 6px; height: 6px; box-shadow: none; }
.pane { flex: 1 1 0; min-height: 220px; overflow: auto; display: grid; gap: var(--space-sm); min-width: 0; align-content: start; }
.pane.fill { display: flex; flex-direction: column; } .pane.fill > * { flex: none; }
.project { align-content: start; gap: var(--space-md); }
.advanced { justify-self: start; align-self: flex-start; flex: none; border-color: transparent; background: transparent; color: var(--text-muted); font-size: 12px; padding: 4px 2px; } .advanced:hover { color: var(--text); }
.signals { display: grid; grid-template-columns: repeat(auto-fit, minmax(110px, 1fr)); gap: var(--space-xs-sm); }
.banner { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); padding: var(--space-sm) var(--space-sm-md); border-radius: var(--radius-md); background: color-mix(in srgb, var(--info) 14%, transparent); font-size: 12px; }
.status { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); } .status small { display: inline-flex; align-items: center; gap: 7px; }
.tools { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); } .tools .group { display: inline-flex; } .tools button { padding: 3px 8px; font-size: 12px; }
.tools .group button { border-radius: 0; margin-left: -1px; } .tools .group button:first-child { border-radius: 6px 0 0 6px; margin-left: 0; } .tools .group button:last-child { border-radius: 0 6px 6px 0; }
.tools > button:last-child, .tools > small { margin-left: auto; align-self: center; }
.quick { display: flex; flex-wrap: wrap; gap: var(--space-xs); } .quick button { font: var(--text-xs) var(--font-mono, monospace); padding: var(--space-xxs) var(--space-sm); border-radius: 999px; border-color: var(--border); }
.pane.fill > .console { flex: 1 0 140px; height: 0; }
textarea.console { overflow: auto; color: var(--text); }
.console { box-sizing: border-box; padding: var(--space-xs-sm) 0 0 var(--space-sm); border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--bg); overflow: hidden; }
.console :deep(.xterm) { height: 100%; } .console :deep(.xterm-viewport) { background-color: transparent !important; }
.tips { margin: 0; padding-left: var(--space-lg); display: grid; gap: 3px; font-size: var(--text-xs); color: var(--text-faint); line-height: 1.45; }
</style>
