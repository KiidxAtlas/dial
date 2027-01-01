<script setup lang="ts">
// The Boards panel. Each plugged-in board is one line at the top. The selected one carries the next
// useful action and a menu with the rest. Below: its drawing and latest output, its console, its code.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { useDocumentVisible } from '../../documentVisible';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { SearchAddon } from '@xterm/addon-search';
import '@xterm/xterm/css/xterm.css';
import { boardSignals } from '../../boardSignals';
import { BAUDS, boardDetails, boardKey, boardName, cleanLog, ENDINGS, findBoard, hexRows, lineStamper, parseHex, quote, serialHealth, serialSettings, UNTRUSTED, type Board } from '../../boardConsole';
import { copyText } from '../../sessionActions';
import { boardPrefs } from '../../panelPreferences';
import { resolvedTheme } from '../../appearance';
import { terminalPrefs } from '../../terminalPrefs';
import { addToPrompt, agentBoard } from '../../workspace';
import Icon from '../Icon.vue';
import { starters } from '../../boardFirmware';
import BoardProject from './BoardProject.vue';
import BoardPins from './BoardPins.vue';
import BoardCrash from './BoardCrash.vue';
import { crashPrompt } from '../../boardCrash';
import { openMenu, type MenuItem } from '../../ui';
import BoardCapture from './BoardCapture.vue';
import BoardGoal from './BoardGoal.vue';
import BoardJourney from '../board/BoardJourney.vue';
import BoardReadings from '../board/BoardReadings.vue';
import { boardLive, dismissCrash, followBoardConsole, forgetCrash, wiresDone, type LiveView, type SerialEvent } from '../../boardLive';
import { boardProgress } from '../../boardProgress';
import { snapshot } from '../../bridge';
import BoardSteps from './BoardSteps.vue';
import BoardUsb from './BoardUsb.vue';
import { FIRMWARE_NAME, PROFILES, boardsWith, chipFromLog, detectBoard, families, linkable, profile, type Command } from '../../boardProfiles';

const props = defineProps<{ active: boolean; root: string }>();
const ports = ref<Board[]>([]), target = ref<Board>();
const defaults = serialSettings(null);
const baud = ref(defaults.baud), framing = ref(defaults.framing), ending = ref(defaults.ending);
const command = ref(''), asHex = ref(false);
const busy = ref<'' | 'scan' | 'capture'>(''), error = ref('');
const portSettings = ref(false);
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

/** An unplugged board keeps its place in the list until it returns or another is chosen. */
const rows = computed(() => target.value && !board.value ? [target.value, ...shown.value] : shown.value);

// ---- What the board is ----------------------------------------------------------------------
type Tab = 'board' | 'console' | 'code';
const tab = ref<Tab>('board');
const TABS: { id: Tab; label: string }[] = [{ id: 'board', label: 'Board' }, { id: 'console', label: 'Console' }, { id: 'code', label: 'Code' }];
const STORE = 'dial.boards.profiles', LINKS = 'dial.boards.links';
/** Board types the user picked, by device; chips named in a boot log, by device. */
const chosen = ref(readStore(STORE)), seen = ref<Record<string, string>>({});
/** Boards wired to a plugged-in one, by its device: it is their only way to this computer. */
const links = ref(readStore(LINKS));
const browse = ref('');
function readStore(name: string): Record<string, string> { try { return JSON.parse(localStorage.getItem(name) || '{}') ?? {}; } catch { return {}; } }
/** `saved` with this device's entry set, or removed when `id` is empty. */
function remember(name: string, saved: Record<string, string>, id: string) {
  const next = { ...saved };
  if (id) next[key.value] = id; else delete next[key.value];
  try { localStorage.setItem(name, JSON.stringify(next)); } catch { /* Kept until the panel closes. */ }
  return next;
}
// What a board is does not change when it is unplugged, so its pins stay up while it is wired.
const key = computed(() => target.value ? boardKey(target.value) : '');
const detection = computed(() => detectBoard(target.value));
const typeId = (b: Board) => chosen.value[boardKey(b)] ?? seen.value[boardKey(b)] ?? detectBoard(b).id;
const title = (b: Board) => profile(typeId(b))?.name ?? boardName(b);
const profileId = computed(() => target.value ? typeId(target.value) : browse.value);
const spec = computed(() => profile(profileId.value));
const reason = computed(() => !target.value ? '' : chosen.value[key.value] ? 'Chosen by you' : seen.value[key.value] ? 'Named in its boot log' : detection.value.reason);
/** Likely board types first, then the rest. */
const choices = computed(() => {
  const first = detection.value.candidates.map(id => profile(id)!).filter(Boolean);
  return [...first, ...PROFILES.filter(p => !first.includes(p))];
});
const choice = computed({
  get: () => target.value ? chosen.value[key.value] ?? '' : browse.value,
  set: (id: string) => {
    if (!target.value) { browse.value = id; return; }
    chosen.value = remember(STORE, chosen.value, id);
  },
});
const guestOf = (b: Board) => linkable(profile(typeId(b))).find(p => p.id === links.value[boardKey(b)]) ?? null;
const guest = computed(() => target.value && pinSpec.value === spec.value ? guestOf(target.value) : null);
const guests = computed(() => target.value && pinSpec.value === spec.value ? linkable(spec.value) : []);
function link(id: string) { if (target.value) links.value = remember(LINKS, links.value, id); }
const pins = ref<InstanceType<typeof BoardPins> | null>(null);
function showLink(b: Board) {
  selectDevice(b); tab.value = 'board';
  void nextTick(() => pins.value?.showLink());
}
/** Firmware can give a board another board's USB name, so likely mix-ups stay one click away. */
const lookalikes = computed(() => detection.value.reason === FIRMWARE_NAME && !chosen.value[key.value] && !seen.value[key.value] ? detection.value.candidates : []);
/** A chip alone does not say where its pins are. These boards do. */
const drawnBoards = computed(() => pinSpec.value === spec.value && spec.value?.layout === 'list' ? boardsWith(spec.value.id) : []);
const autoLabel = computed(() => {
  const auto = seen.value[key.value] ?? detection.value.id;
  return auto ? `Detected: ${profile(auto)?.name}` : 'Not identified yet';
});
/** Starter projects are listed by chip where any board with it will do. */
const starterId = computed(() => starters.some(s => s.profile === spec.value?.id) ? spec.value?.id : spec.value?.chip ?? spec.value?.id);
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
/** The quiet half of a row: what the selected board is doing, or what another one is. */
function rowText(b: Board) {
  const port = b.path.replace('/dev/', '');
  if (b !== board.value && b !== target.value) return port;
  if (!board.value) return 'Unplugged · plug it back in';
  if (connecting.value) return 'Connecting…';
  if (isLive.value) return `Live · ${live.value!.baud} baud · ${port}`;
  if (live.value) return `Console is open on ${live.value.name}`;
  return `${lost.value ? 'Connection lost' : 'Not connected'} · ${port}`;
}
const code = ref<InstanceType<typeof BoardProject> | null>(null);
/** The one thing most worth doing next with the selected board. An upload would replace the program
 *  that carries serial to a linked board, so it is only suggested for a board on its own. */
const main = computed<{ label: string; act: () => void; quiet?: boolean; off?: boolean } | null>(() => {
  if (connecting.value) return { label: 'Connecting…', act: () => {}, off: true };
  if (isLive.value && boardLive.crash) return { label: 'Fix this crash', act: fixCrash };
  if (!isLive.value) return { label: live.value ? 'Switch console here' : 'Connect', act: () => { if (tab.value === 'code') tab.value = 'console'; void connect(); } };
  return code.value?.hasUpload && !guest.value ? { label: 'Upload', act: upload, off: !code.value.canUpload } : { label: 'Disconnect', act: disconnect, quiet: true };
});
function fixCrash() { if (boardLive.crash) addToPrompt(crashPrompt(boardLive.crash, live.value?.name ?? spec.value?.name ?? '')); }
/** Opens the review in Code; nothing is written until it is confirmed there. */
function upload() { tab.value = 'code'; void nextTick(() => code.value?.askUpload()); }
/** Everything else, built when opened so each item says what it will do now. */
function moreActions(event: MouseEvent) {
  const uploads = !!code.value?.hasUpload, on = !!live.value;
  const groups: MenuItem[][] = [
    [
      ...(uploads && main.value?.label !== 'Upload' ? [{ label: guest.value ? `Upload to the ${spec.value!.name}…` : 'Upload to board…', icon: 'arrowUp', disabled: !code.value?.canUpload || locked.value, run: upload }] : []),
      ...(on ? [{ label: 'Reset board', icon: 'replay', disabled: locked.value, run: () => void control('board_reset') }] : []),
      ...(on && main.value?.label !== 'Disconnect' ? [{ label: 'Disconnect', icon: 'plug', disabled: locked.value, run: disconnect }] : []),
    ],
    [
      { label: 'Board type', icon: 'chip', disabled: locked.value, submenu: [
        { label: autoLabel.value, checked: !choice.value, run: () => { choice.value = ''; } },
        ...choices.value.map(p => ({ label: p.name, checked: choice.value === p.id, run: () => { choice.value = p.id; } })),
      ] },
      ...(board.value ? [
        { label: 'Port settings', icon: 'gear', run: () => { tab.value = 'console'; portSettings.value = true; } },
        { label: 'Ask Dial to identify it', icon: 'help', run: askIdentify },
      ] : []),
    ],
    on || consoleOpen.value ? [
      { label: 'Copy console output', icon: 'copy', disabled: !rx.value, run: copyConsole },
      { label: view.value === 'hex' ? 'Show output as text' : 'Show output as hex', run: () => { view.value = view.value === 'hex' ? 'text' : 'hex'; } },
      { label: stamps.value ? 'Hide line times' : 'Show line times', disabled: view.value === 'hex', run: () => { stamps.value = !stamps.value; } },
      { label: echo.value ? 'Hide what I send' : 'Show what I send', run: () => { echo.value = !echo.value; } },
      { label: 'Signal lines', disabled: !on, submenu: [
        { label: dtr.value ? 'Turn DTR off' : 'Turn DTR on', run: () => void control('board_lines', { dtr: !dtr.value, rts: rts.value }) },
        { label: rts.value ? 'Turn RTS off' : 'Turn RTS on', run: () => void control('board_lines', { dtr: dtr.value, rts: !rts.value }) },
        { label: 'Send break', run: () => void control('board_break') },
      ] },
    ] : [],
  ];
  const items = groups.filter(g => g.length).flatMap((g, i): MenuItem[] => i ? [{ divider: true }, ...g] : g);
  openMenu(event, items, event.currentTarget as HTMLElement);
}
const goalBoard = computed(() => board.value ? { name: spec.value?.name ?? boardName(board.value), port: board.value.path, abilities: spec.value?.abilities ?? [] } : null);

// ---- Devices -------------------------------------------------------------------------------
const LAST = 'dial.boards.last';
let scanning = false, scanned = false, poll = 0, disposed = false;
/** List the ports. A `quiet` scan is the background check that notices plugging and unplugging. */
async function scan(quiet = false) {
  if (scanning || busy.value) return;
  scanning = true;
  if (!quiet) { busy.value = 'scan'; error.value = ''; }
  try {
    const next = await invoke<Board[]>('board_ports');
    if (disposed) return;
    const before = new Set(ports.value.map(boardKey)), first = !scanned;
    scanned = true;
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
    // Follow what was just plugged in, unless a board in use or awaiting its console would lose its place.
    if (!board.value && !live.value && !wanted.value) {
      const usb = next.filter(p => p.transport === 'usb');
      const arrived = first ? [] : usb.filter(p => !before.has(boardKey(p)) && !ambiguous.has(boardKey(p)));
      if (arrived.length === 1) target.value = arrived[0];
      else if (!target.value) {
        const last = usb.filter(p => boardKey(p) === lastUsed());
        target.value = last.length === 1 ? last[0] : usb.length === 1 ? usb[0] : next.length === 1 ? next[0] : undefined;
      }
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
function lastUsed() { try { return localStorage.getItem(LAST); } catch { return null; } }
function selectDevice(p: Board) {
  if (locked.value || (p === target.value && !board.value)) return;
  target.value = p;
  try { localStorage.setItem(LAST, boardKey(p)); } catch { /* Only the next visit forgets it. */ }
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
let term: Terminal | null = null, fit: FitAddon | null = null, search: SearchAddon | null = null, observer: ResizeObserver | undefined;
let decoder = new TextDecoder(), log = '', flush = 0, unlisten = () => {};
// ---- What the connection looks like ----------------------------------------------------------
/** Whether this connection has ever received a byte; clearing the console does not change it. */
const heard = ref(false), waited = ref(0), rawTail = ref('');
let openedAt = 0;
watch(() => !!live.value && !heard.value, (waiting, _, cleanup) => {
  if (!waiting) return;
  const timer = window.setInterval(() => { waited.value = (Date.now() - openedAt) / 1000; }, 1000);
  cleanup(() => clearInterval(timer));
});
const health = computed(() => isLive.value ? serialHealth({ heard: heard.value, seconds: waited.value, raw: rawTail.value, hex: view.value === 'hex' }) : null);
const otherBauds = computed(() => [115200, 9600, 74880].filter(rate => rate !== baud.value));
function tryBaud(rate: number) { baud.value = rate; editSettings(true); }
const stamps = ref(false), stamp = lineStamper();
const finding = ref(false), query = ref(''), missed = ref(false), findBox = ref<HTMLInputElement | null>(null);
function toggleFind() {
  finding.value = !finding.value; missed.value = false;
  if (finding.value) void nextTick(() => findBox.value?.focus());
  else { search?.clearDecorations(); term?.focus(); }
}
function find(back = false) {
  if (query.value) missed.value = !(back ? search?.findPrevious(query.value) : search?.findNext(query.value));
}
function copyConsole() {
  void copyText(frozen.value ?? (term?.getSelection() || cleanLog(log)), 'Console text copied');
}
// ---- Crashes and Dial's own work --------------------------------------------------------------
/** New firmware is running: go back to its output, if its console was open. */
function uploaded() { if (tab.value === 'code' && wanted.value) tab.value = 'console'; }
const project = computed(() => boardProgress(snapshot.value?.entries ?? []));
/** The wire being placed, as the wiring card counts it. */
const placing = computed(() => project.value && !project.value.wired ? wiresDone.get(project.value.entry.key) ?? 0 : undefined);
const wiring = computed(() => { const card = project.value?.entry.board; return card?.kind === 'wiring' ? card.plan : null; });
/** Dial's wiring names its own board, which may not be the one selected. */
const pinSpec = computed(() => (wiring.value && profile(wiring.value.board)) || spec.value);
const steps = computed(() => agentBoard.steps.filter(s => s.root === props.root));

/** Output that arrived before the console was drawn. */
let early: Uint8Array[] = [];

function css(name: string) { return getComputedStyle(document.documentElement).getPropertyValue(name).trim(); }
function theme() {
  const accent = css('--accent');
  // Find selects its match while the search box has focus, so an unfocused selection must stand out.
  return { background: css('--bg'), foreground: css('--text'), cursor: accent, selectionBackground: css('--border-strong'),
    selectionInactiveBackground: /^#[0-9a-f]{6}$/i.test(accent) ? `${accent}66` : css('--border-strong') };
}
function fitTerm() { if (term && host.value?.offsetWidth) fit?.fit(); }
function openTerm() {
  if (term || !host.value) return;
  // Devices that end lines with a bare LF still start the next line at the left edge.
  term = new Terminal({ fontFamily: css('--font-mono') || 'monospace', fontSize: terminalPrefs.fontSize,
    cursorBlink: true, convertEol: true, scrollback: terminalPrefs.scrollback, theme: theme() });
  fit = new FitAddon();
  term.loadAddon(fit);
  search = new SearchAddon();
  term.loadAddon(search);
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
  if (!term) { early.push(bytes); return; }
  // Follow line starts even while times are hidden, so turning them on never marks the middle of a line.
  const stamped = stamp(bytes, new Date());
  term.write(view.value === 'hex' ? hexRows(bytes) : stamps.value ? stamped : bytes);
}
function receive(bytes: Uint8Array) {
  if (!bytes.length) return;
  heard.value = true;
  rx.value += bytes.length;
  show(bytes);
  const text = decoder.decode(bytes, { stream: true });
  log = (log + text).slice(-65536);
  flush ||= window.setTimeout(() => {
    flush = 0; logText.value = cleanLog(log); rawTail.value = log.slice(-2000);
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
  if (live.value?.id !== id) { clearConsole(); heard.value = false; waited.value = 0; openedAt = Date.now(); }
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
  decoder = new TextDecoder(); forgetCrash(); log = ''; logText.value = rawTail.value = ''; rx.value = tx.value = 0;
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
  <section class="boards" aria-label="Boards">
    <div v-if="rows.length" class="devices" role="group" aria-label="Serial devices">
      <div v-for="p in rows" :key="ports.includes(p) ? p.path : 'unplugged'" class="row" :class="{ on: p === board || p === target }">
        <button class="device" :disabled="locked" :aria-pressed="p === board || p === target" @click="selectDevice(p)">
          <i class="dot" :class="state(p)" aria-hidden="true" />
          <strong>{{ title(p) }}</strong><small :role="p === board || p === target ? 'status' : undefined" :title="p.path">{{ rowText(p) }}</small>
        </button>
        <button v-if="p === board && main" :class="main.quiet ? 'btn btn-secondary' : 'primary'" :disabled="locked || main.off" @click="main.act">{{ main.label }}</button>
        <button v-if="p === board || p === target" class="icon" title="More for this board" aria-label="More for this board" aria-haspopup="menu" @click="moreActions"><Icon name="more" :size="14" /></button>
        <button v-if="guestOf(p)" class="guest" :disabled="locked" @click="showLink(p)"><Icon name="link" :size="12" /><strong>{{ guestOf(p)!.name }}</strong><small>wired to it</small></button>
      </div>
    </div>
    <div v-else-if="!error" class="empty">
      <strong>{{ busy === 'scan' ? 'Looking for boards…' : 'Plug in a board' }}</strong>
      <p>It appears here by itself. If it does not, try another cable: some only carry power.</p>
    </div>
    <button v-if="hidden" class="more" @click="showAll = true">Show {{ hidden }} more (Bluetooth, built-in)</button>
    <p class="error" v-if="error" role="alert">{{ error }}</p>

    <BoardSteps v-if="steps.length" :steps="steps" @clear="agentBoard.steps = []" />
    <BoardCrash v-if="boardLive.crash" :report="boardLive.crash" :device="live?.name ?? spec?.name ?? ''" :bare="isLive" @dismiss="dismissCrash" />

    <div class="tabs">
      <nav role="tablist" aria-label="Board tools">
        <button v-for="t in TABS" :key="t.id" role="tab" :aria-selected="tab === t.id" :class="{ on: tab === t.id }" @click="tab = t.id">
          {{ t.label }}<i v-if="t.id === 'console' && live" class="dot live" aria-label="live" /><i v-if="t.id === 'code' && building" class="dot live" aria-label="working" />
        </button>
      </nav>
      <button class="icon" :disabled="!!busy" title="Refresh serial devices" aria-label="Refresh serial devices" @click="scan()"><Icon name="refresh" :size="13" /></button>
    </div>
    <section v-if="tab === 'board'" class="pane" role="tabpanel" aria-label="Board">
      <div v-if="target && !spec && !wiring" class="empty">
        <strong>Which board is this?</strong>
        <p>{{ reason || target.hint || 'Dial could not tell from the USB details.' }}</p>
        <div class="actions" role="group" aria-label="Likely boards">
          <button v-for="id in detection.candidates" :key="id" class="btn btn-secondary" :disabled="locked" @click="choice = id">{{ profile(id)?.name }}</button>
        </div>
        <div class="other">
          <select v-model="choice" class="s-select" aria-label="Board type" :disabled="locked"><option value="">Another board…</option><optgroup v-for="[family, list] in families(PROFILES)" :key="family" :label="family"><option v-for="p in list" :key="p.id" :value="p.id">{{ p.name }}</option></optgroup></select>
          <button v-if="board" class="btn btn-secondary" @click="askIdentify">Ask Dial to identify it</button>
        </div>
      </div>
      <div v-if="target && pinSpec === spec && lookalikes.length" class="lookalike">
        <small>{{ reason }}</small>
        <button v-for="id in lookalikes" :key="id" class="btn btn-secondary" :disabled="locked" @click="choice = id">It’s a {{ profile(id)?.name }}</button>
      </div>
      <div v-if="drawnBoards.length" class="lookalike">
        <small>These are the {{ spec!.name }}’s pins by name. Choose your board to see them in place.</small>
        <button v-for="b in drawnBoards" :key="b.id" class="btn btn-secondary" :disabled="locked" @click="choice = b.id">{{ b.name }}</button>
      </div>
      <small v-if="target && pinSpec && pinSpec !== spec">This is the {{ pinSpec.name }} from Dial’s wiring.</small>
      <BoardGoal v-if="!target && !project" :board="null" />
      <label v-if="!target && !wiring" class="kind">Look up a board
        <select v-model="choice" class="s-select"><option value="">Choose…</option><optgroup v-for="[family, list] in families(PROFILES)" :key="family" :label="family"><option v-for="p in list" :key="p.id" :value="p.id">{{ p.name }}</option></optgroup></select>
      </label>
      <BoardPins v-if="pinSpec" ref="pins" :profile="pinSpec" :guest="guest" :guests="guests" :port="selected" :wiring="wiring" :at="placing" :device="board && pinSpec === spec ? boardName(board) : ''" :live="isLive && pinSpec === spec" :reply="isLive ? tail(logText, 600) : ''" @send="sendLines" @link="link">
        <section v-if="project" class="project" aria-label="Board project"><BoardJourney /></section>
        <BoardReadings v-else><button class="more" @click="tab = 'console'">{{ health ? `${health.title} · see why` : 'Open console' }}</button></BoardReadings>
      </BoardPins>
      <template v-else>
        <section v-if="project" class="project" aria-label="Board project"><BoardJourney /></section>
        <BoardReadings v-else><button class="more" @click="tab = 'console'">{{ health ? `${health.title} · see why` : 'Open console' }}</button></BoardReadings>
      </template>
      <BoardGoal v-if="target && !project" :board="goalBoard" />

      <section v-if="target" class="about" aria-label="About this board">
        <template v-if="spec">
          <p>{{ spec.summary }}</p>
          <ul class="abilities" aria-label="What it can do"><li v-for="a in spec.abilities" :key="a">{{ a }}</li></ul>
        </template>
        <small>{{ [boardName(target), boardDetails(target) || target.path].join(' · ') }}{{ rx || tx ? ` · ${rx} bytes in, ${tx} out` : '' }}</small>
      </section>
      <BoardUsb />
    </section>

    <section v-show="tab === 'console'" class="pane fill" role="tabpanel" aria-label="Console">
      <div v-if="live && !isLive" class="banner">
        <span>The console is open on <strong>{{ live.name }}</strong>.</span>
        <button v-if="liveBoard" :disabled="locked" @click="selectDevice(liveBoard)">Show it</button>
      </div>
      <div v-if="board || consoleOpen" class="speed">
        <label v-if="board" class="kind"><span class="sr">Baud rate</span>
          <select v-model.number="baud" :disabled="locked" @change="editSettings(true)"><option v-for="rate in BAUDS" :key="rate" :value="rate">{{ rate }} baud</option></select>
        </label>
        <div v-if="consoleOpen || live" class="tools" role="toolbar" aria-label="Console tools">
          <button class="btn btn-secondary" :disabled="!rx" :aria-pressed="frozen !== null" title="Hold the latest text while the device keeps sending" @click="toggleSnapshot">{{ frozen === null ? 'Freeze text' : 'Resume live' }}</button>
          <button class="btn btn-secondary" :disabled="frozen !== null" :aria-expanded="finding" title="Find text in the console" @click="toggleFind">Find</button>
          <button title="Clear the console" @click="clearConsole">Clear</button>
          <button :disabled="!rx" :title="frozen === null ? 'Add the selection or latest output to the chat draft' : 'Add the end of the frozen text to the chat draft'" @click="shareConsole"><Icon name="chat" :size="13" /> Ask Dial</button>
        </div>
      </div>
      <section v-if="board && portSettings" class="settings" aria-label="Port settings">
        <div class="grid">
          <label>Data bits<select v-model.number="framing.dataBits" :disabled="locked" @change="editSettings(true)"><option v-for="n in [8, 7, 6, 5]" :key="n">{{ n }}</option></select></label>
          <label>Parity<select v-model="framing.parity" :disabled="locked" @change="editSettings(true)"><option value="none">None</option><option value="even">Even</option><option value="odd">Odd</option></select></label>
          <label>Stop bits<select v-model.number="framing.stopBits" :disabled="locked" @change="editSettings(true)"><option>1</option><option>2</option></select></label>
          <label>Flow control<select v-model="framing.flow" :disabled="locked" @change="editSettings(true)"><option value="none">None</option><option value="hardware">RTS/CTS</option><option value="software">XON/XOFF</option></select></label>
          <label>Line ending<select v-model="ending" :disabled="locked" @change="editSettings(false)"><option value="lf">LF (newline)</option><option value="crlf">CR + LF</option><option value="cr">CR</option><option value="none">None</option></select></label>
        </div>
        <small>Settings are remembered on this computer for this {{ board.serial_number ? 'device' : 'port' }}.</small>
        <div class="actions"><button :disabled="locked" @click="editSettings(true, true)">Restore serial defaults</button><button class="btn btn-secondary" @click="portSettings = false">Close</button></div>
        <small>Nearly every board uses 8 data bits, no parity, 1 stop bit and no flow control. Captures always use that default.</small>
      </section>
      <div v-if="!live && !consoleOpen" class="empty">
        <strong>{{ board ? 'Connect to see what it is doing' : 'No board selected' }}</strong>
        <p>{{ board ? 'A live console shows its output and lets you type back. Connecting opens the port, which resets some boards.' : 'Plug one in, or choose one above.' }}</p>
      </div>
      <template v-if="consoleOpen || live">
        <div v-if="!live && !connecting" class="status">
          <small v-if="lost" class="error" role="status">Connection lost: {{ lost }}. {{ wanted && ambiguous.has(boardKey(wanted)) ? 'Multiple ports shared this identity. Choose the correct port and connect manually.' : 'Reconnect manually or replug the same device.' }}</small>
          <small v-else>Not connected. Earlier output is below.</small>
        </div>
        <div v-if="isLive && spec?.commands.length" class="quick" aria-label="Quick commands">
          <button v-for="c in spec.commands" :key="c.label" :title="(c.raw ? '' : c.text) + (c.note ? (c.raw ? '' : ' — ') + c.note : '')" @click="quick(c)">{{ c.label }}</button>
        </div>
        <form v-if="finding && frozen === null" class="line" role="search" @submit.prevent="find()" @keydown.esc.prevent="toggleFind">
          <input ref="findBox" v-model="query" type="text" aria-label="Find in console" placeholder="Find in console" autocomplete="off" spellcheck="false" @input="missed = false" />
          <button type="button" class="btn btn-secondary" :disabled="!query" @click="find(true)">Previous</button>
          <button type="submit" class="btn btn-secondary" :disabled="!query">Next</button>
        </form>
        <small v-if="finding && missed" role="status">No matches</small>
        <div v-if="health && frozen === null" class="health" role="status">
          <strong>{{ health.title }}</strong>
          <p>{{ health.help }}</p>
          <div v-if="health.kind === 'silent'" class="actions">
            <button class="btn btn-secondary" :disabled="locked" @click="control('board_reset')">Reset board</button>
            <button class="btn btn-secondary" :disabled="locked" @click="send(encoder.encode('\r'))">Send Enter</button>
          </div>
          <div v-else-if="health.kind === 'garbled'" class="actions">
            <button v-for="rate in otherBauds" :key="rate" class="btn btn-secondary" :disabled="locked" @click="tryBaud(rate)">Try {{ rate }}</button>
          </div>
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
        <input v-model="command" type="text" :aria-label="asHex ? 'Bytes to send' : 'Line to send'" :placeholder="asHex ? 'DE AD BE EF' : 'Type to the board'" title="Press ↑ for earlier lines" maxlength="4096" autocomplete="off" spellcheck="false" @keydown.up.prevent="recall(-1)" @keydown.down.prevent="recall(1)" />
        <label class="check" title="Send as hex bytes"><input v-model="asHex" type="checkbox" /> Hex</label>
        <button type="submit" :disabled="!canSend"><Icon name="send" :size="13" /> Send</button>
      </form>
      <small v-if="isLive && command.trim() && !canSend">{{ asHex ? 'Write whole bytes as hex, such as 0D 0A or 0x1B.' : 'Line exceeds the size limit.' }}</small>
      <ul v-if="board && spec?.tips.length && !isLive" class="tips">
        <li v-for="t in spec.tips" :key="t">{{ t }}</li>
      </ul>
      <details v-show="board && !isLive" class="captures"><summary>Capture and compare output</summary>
        <BoardCapture :board="board" :baud="baud" :ending="ending" :live="isLive" :locked="locked" @busy="busy = $event ? 'capture' : ''" @disconnect="disconnect" />
      </details>
    </section>

    <section v-show="tab === 'code'" class="pane fill" role="tabpanel" aria-label="Code">
      <BoardProject ref="code" :root="root" :active="active && tab === 'code'" :port="selected" :device="board ? spec?.name ?? boardName(board) : ''" :profile-id="board ? starterId : undefined" :live="live" @running="building = $event" @uploaded="uploaded" @console="tab = 'console'" />
    </section>
  </section>
</template>

<style scoped src="./boardBase.css"></style>
<style scoped>
/* The inspector already insets its panels; only a small top gap here, so Boards lines up with the rest. */
.boards { padding: var(--space-xs) 0 var(--space-md); overflow: auto; display: flex; flex-direction: column; gap: var(--space-sm-md); height: 100%; box-sizing: border-box; }
.dot { flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--text-faint); display: inline-block; }
.dot.live { background: var(--success); box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 22%, transparent); } .dot.lost { background: var(--warning); }

.devices { flex: none; display: grid; gap: var(--space-xxs); max-height: 220px; overflow: auto; }
.row { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-xs-sm); padding-right: var(--space-xs-sm); border-radius: var(--radius-md); } .row:hover { background: var(--hover); }
.row.on { background: var(--surface); box-shadow: inset 0 0 0 1px var(--border-strong); } .row > button:not(.device, .guest) { flex: none; margin-block: 3px; padding-block: var(--space-xs); } .row .icon { border-color: transparent; background: transparent; color: var(--text-muted); } .row .icon:hover { color: var(--text); }
.device, .device[aria-pressed="true"] { flex: 1 1 0; min-width: 0; justify-content: flex-start; gap: var(--space-sm-md); text-align: left; padding: var(--space-xs-sm) var(--space-sm-md); border-color: transparent; background: transparent; }
.device strong, .device small, .guest strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; } .device strong { font-size: var(--text-base); flex: 0 1 auto; max-width: 70%; }
.device small { font-size: var(--text-xs); flex: 1 1 0; }
.guest { flex: 1 0 100%; justify-content: flex-start; gap: var(--space-sm); padding: var(--space-xs) var(--space-sm-md) var(--space-xs-sm) var(--space-lg); border-color: transparent; background: transparent; color: var(--text-muted); } .guest strong { font-weight: 500; color: var(--text); } .guest:hover strong { color: var(--text-strong); }
.lookalike { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-xs-sm) var(--space-sm); } .lookalike small { flex: 1 1 180px; }
.more { flex: none; align-self: flex-start; margin-top: calc(-1 * var(--space-xs-sm)); border-color: transparent; background: transparent; font-size: var(--text-xs); color: var(--text-muted); padding: var(--space-xs) var(--space-sm-md); } .more:hover { color: var(--text); }

.kind { grid-template-columns: auto minmax(0, 1fr); align-items: center; gap: var(--space-sm); }
.other { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); width: 100%; } .other select { flex: 1 1 140px; width: auto; }
.about { display: grid; gap: var(--space-sm); padding-top: var(--space-sm-md); border-top: 1px solid var(--border); }
.abilities { display: flex; flex-wrap: wrap; gap: var(--space-xs); margin: 0; padding: 0; list-style: none; }
.abilities li { font-size: var(--text-xs); padding: var(--space-xxs) var(--space-sm); border-radius: 999px; background: color-mix(in srgb, var(--teal) 14%, transparent); color: var(--text); }
.settings { display: grid; gap: var(--space-sm); padding: var(--space-sm-md); border: 1px solid var(--border); border-radius: var(--radius-md); }
.grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--space-sm); }
.captures summary { cursor: pointer; font-size: var(--text-sm); color: var(--text-muted); } .captures[open] summary { margin-bottom: var(--space-sm); }

/* Keep every tool visible without sideways scrolling in a narrow panel. */
.tabs { display: flex; align-items: center; gap: var(--space-xs); padding-bottom: var(--space-xs); position: sticky; top: -4px; background: var(--sidebar); z-index: 1; padding-top: var(--space-xs); flex: none; }
.tabs nav { flex: 1; display: flex; flex-wrap: wrap; gap: var(--space-xxs); min-width: 0; padding: var(--space-xxs); border-radius: var(--radius-sm); background: var(--active); } .tabs .icon { border-color: transparent; background: transparent; color: var(--text-muted); } .tabs .icon:hover { color: var(--text); }
.tabs nav button { flex: 1 1 auto; min-height: 26px; border: 0; border-radius: var(--radius-xs); background: transparent; color: var(--text-muted); padding: 0 var(--space-xs-sm); white-space: nowrap; }
.tabs nav button:hover { color: var(--text); } .tabs nav button.on { background: var(--raised); color: var(--text); box-shadow: var(--shadow-lift); }
.tabs .dot { width: 6px; height: 6px; box-shadow: none; }
.pane { flex: 1 1 0; min-height: 220px; overflow: auto; display: grid; gap: var(--space-sm); min-width: 0; align-content: start; }
.pane.fill { display: flex; flex-direction: column; } .pane.fill > * { flex: none; }
.project { display: grid; gap: var(--space-md); }
.speed { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-xs-sm); } .speed .kind { flex: 1 1 110px; min-width: 0; } .sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
.health { display: grid; gap: var(--space-xs-sm); padding: var(--space-sm) var(--space-sm-md); border-radius: var(--radius-md); background: color-mix(in srgb, var(--warning) 12%, transparent); font-size: var(--text-sm); }
.signals { display: grid; grid-template-columns: repeat(auto-fit, minmax(110px, 1fr)); gap: var(--space-xs-sm); }
.banner { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); padding: var(--space-sm) var(--space-sm-md); border-radius: var(--radius-md); background: color-mix(in srgb, var(--info) 14%, transparent); font-size: 12px; }
.status { display: flex; align-items: center; justify-content: space-between; gap: var(--space-sm); } .status small { display: inline-flex; align-items: center; gap: 7px; }
.tools { display: flex; flex-wrap: wrap; gap: var(--space-xs-sm); } .tools button { padding: 3px 8px; font-size: 12px; }
.quick { display: flex; flex-wrap: wrap; gap: var(--space-xs); } .quick button { font: var(--text-xs) var(--font-mono, monospace); padding: var(--space-xxs) var(--space-sm); border-radius: 999px; border-color: var(--border); }
.pane.fill > .console { flex: 1 0 140px; height: 0; }
textarea.console { overflow: auto; color: var(--text); }
.console { box-sizing: border-box; padding: var(--space-xs-sm) 0 0 var(--space-sm); border: 1px solid var(--border); border-radius: var(--radius-md); background: var(--bg); overflow: hidden; }
.console :deep(.xterm) { height: 100%; } .console :deep(.xterm-viewport) { background-color: transparent !important; }
.tips { margin: 0; padding-left: var(--space-lg); display: grid; gap: 3px; font-size: var(--text-xs); color: var(--text-faint); line-height: 1.45; }
</style>
