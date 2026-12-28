// The open serial console as the chat and the Boards panel's project view see it: recent output,
// and the crash in it. The console itself belongs to the app; the panel's terminal draws its bytes.
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { reactive } from 'vue';
import { cleanLog } from './boardConsole';
import { crashIdentity, crashMark, type CrashReport } from './boardCrash';
import { engine, showToast, snapshot } from './bridge';
import { activeIdentityId } from './identities';
import { enqueuePrompt } from './queue';
import { typeIdFor } from './savedTypes';
import type { OpenSnapshot } from './types';

// The console belongs to the app: Dial's board tools open and use it too.
export type SerialEvent = { id: number } & ({ kind: 'opened'; path: string; baud: number } | { kind: 'data'; bytes: number[] } | { kind: 'note'; text: string } | { kind: 'closed'; reason: string | null });
export type LiveView = { id: number; path: string; baud: number; bytes: number[] };

const LIMIT = 65536;
export const boardLive = reactive({
  /** The open console's port, or null. */
  path: null as string | null,
  text: '',
  crash: null as CrashReport | null,
});
/** How far the user got through each wiring card, by call. */
export const wiresDone = reactive(new Map<string, number>());

let id = 0, lastPath = '', raw = '', decoder = new TextDecoder(), timer = 0, started = false;
/** Output of the firmware now on the board: an older crash must not be blamed on it. */
let crashLog = '', explained = '', dismissed = '', explaining = false, replaced = false;

async function checkCrash() {
  const root = snapshot.value?.workspace?.root, text = cleanLog(crashLog), mark = crashMark(text);
  if (!root || !mark || mark === explained || explaining) return;
  explaining = true; explained = mark;
  try {
    const found = await invoke<CrashReport | null>('board_crash', { workspaceRoot: root, text });
    // Skip an answer about firmware that has since been replaced, or a crash already dismissed.
    if (explained === mark && found && crashIdentity(found) !== dismissed) boardLive.crash = found;
  } catch (e) { showToast(`Could not explain the crash: ${e}`); }
  finally { explaining = false; }
  // More of the crash may have arrived meanwhile.
  void checkCrash();
}
export function forgetCrash() { boardLive.crash = null; crashLog = explained = dismissed = ''; }
export function dismissCrash() { if (boardLive.crash) dismissed = crashIdentity(boardLive.crash); boardLive.crash = null; }

function opened(view: Omit<LiveView, 'bytes'>) {
  // A plain reconnect keeps the crash: many boards drop off USB as they crash.
  if (replaced || (lastPath && lastPath !== view.path)) forgetCrash();
  replaced = false;
  id = view.id; lastPath = boardLive.path = view.path;
  raw = boardLive.text = ''; decoder = new TextDecoder();
}
function receive(bytes: number[]) {
  const text = decoder.decode(Uint8Array.from(bytes), { stream: true });
  raw = (raw + text).slice(-LIMIT);
  crashLog = (crashLog + text).slice(-LIMIT);
  timer ||= window.setTimeout(() => { timer = 0; boardLive.text = cleanLog(raw); void checkCrash(); }, 400);
}

/** Start following the console. Called by whatever first shows it; follows until the app closes. */
export async function followBoardConsole() {
  if (started) return;
  started = true;
  try {
    await listen<SerialEvent>('board-serial', ({ payload: e }) => {
      if (e.kind === 'opened') return opened(e);
      if (e.id !== id) return;
      if (e.kind === 'data') receive(e.bytes);
      else if (e.kind === 'closed') { id = 0; boardLive.path = null; }
    });
    await listen<{ kind: string; job?: { action: string } }>('board-job', ({ payload: e }) => {
      if (e.kind === 'started' && e.job?.action === 'upload') replaced = true;
    });
    const open = await invoke<LiveView | null>('board_live');
    if (open && !id) { opened(open); receive(open.bytes); }
  } catch { started = false; /* Outside Tauri there are no boards. */ }
}

/** Send `text` to the open chat, or queue it behind the running turn. False when neither happened. */
export async function tellDial(text: string): Promise<boolean> {
  const snap = snapshot.value as OpenSnapshot | null;
  if (!snap?.workspace) return false;
  if (snap.turnRunning) return enqueuePrompt(snap, text, []);
  const root = snap.workspace.root;
  return engine.send(text, [], { workspaceRoot: root, sessionId: snap.sessionId, engineId: snap.engineId, typeId: typeIdFor(snap.sessionId), identityId: activeIdentityId(root, snap.sessionId) });
}
