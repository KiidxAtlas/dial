// The App panel's live input: pointer, wheel and key events on the guest's screen, queued and sent
// to the run in order at the newest frame. It keeps track of what it holds down in the guest, so
// leaving the screen can let go of it.
import {
  appButton,
  appRunnerApi,
  appRunnerMessage,
  framePoint,
  type AppFrame,
  type AppInput,
  type AppRunInfo,
} from "./appRunner";

type Read<T> = { readonly value: T };

export function useGuestInput(pane: {
  /** Whether the panel is the one on screen; a hidden panel sends nothing. */
  active: () => boolean;
  root: () => string;
  /** The pane's current scope: input queued under an older one is dropped. */
  scope: () => number;
  run: Read<AppRunInfo | null>;
  frame: Read<AppFrame | null>;
  running: Read<boolean>;
  canvas: Read<HTMLCanvasElement | null>;
  screen: Read<HTMLElement | null>;
  error: { value: string | null };
  /** Esc on a window-filling screen leaves it instead of reaching the guest; says whether it did. */
  takeEscape: () => boolean;
}) {
  const { run, frame, running, canvas, screen, error } = pane;

  /** Live input waiting to be sent, oldest first. Moves (same buttons) and wheel turns collapse into the newest. */
  let queue: { event: AppInput; seq: number }[] = [];
  let sending = false;
  /** What this pane holds down in the guest, so leaving the screen lets go of it. */
  const heldKeys = new Set<string>();
  let heldButtons = 0;
  /** Wheel travel in CSS pixels not yet sent as a notch. */
  let wheelTravel = 0;

  /** Queue one input at the newest frame on screen. Sent in order; a move only ever waits for the newest move. */
  function send(event: AppInput) {
    const r = run.value;
    const f = frame.value;
    if (!pane.active() || !r || r.status !== "running" || r.workspaceRoot !== pane.root() || !f) return;
    const last = queue[queue.length - 1]?.event;
    if (event.kind === "pointer" && last?.kind === "pointer" && last.buttons === event.buttons) queue.pop();
    else if (event.kind === "wheel" && last?.kind === "wheel") {
      queue.pop();
      event = { ...event, dy: Math.max(-10, Math.min(10, last.dy + event.dy)) };
    }
    queue.push({ event, seq: f.seq });
    if (!sending) void drain(pane.scope(), r.runId, pane.root());
  }

  async function drain(mine: number, runId: string, root: string) {
    sending = true;
    try {
      while (queue.length) {
        if (mine !== pane.scope() || run.value?.runId !== runId || !running.value) {
          queue = [];
          return;
        }
        const { event, seq } = queue.shift()!;
        try {
          await appRunnerApi.input(runId, root, seq, event);
        } catch (e) {
          if (mine !== pane.scope() || run.value?.runId !== runId || !running.value) return;
          error.value = appRunnerMessage(e);
        }
      }
    } finally {
      sending = false;
    }
  }

  /** Let go of every key and button this pane holds in the guest. */
  function releaseAll() {
    wheelTravel = 0;
    if (!heldKeys.size && !heldButtons) return;
    heldKeys.clear();
    heldButtons = 0;
    send({ kind: "release" });
  }

  /** Drop queued input and held state for a run that is gone (its guest let go when it closed). */
  function forgetInput() {
    queue = [];
    heldKeys.clear();
    heldButtons = 0;
    wheelTravel = 0;
  }

  /** Frame pixel under the pointer. Outside the picture, `null`, unless `pin` keeps a drag at the edge. */
  function pointIn(e: { clientX: number; clientY: number }, pin = false): { x: number; y: number } | null {
    const f = frame.value;
    const el = canvas.value;
    if (!f || !el) return null;
    const box = el.getBoundingClientRect();
    const exact = framePoint(e.clientX, e.clientY, box, f);
    if (exact || !pin || box.width <= 0 || box.height <= 0) return exact;
    const clamp = (v: number, max: number) => Math.max(0, Math.min(max - 1, Math.floor(v)));
    return {
      x: clamp(((e.clientX - box.left) / box.width) * f.width, f.width),
      y: clamp(((e.clientY - box.top) / box.height) * f.height, f.height),
    };
  }

  /** The DOM `buttons` Dial passes on: left, right and middle. */
  function buttonsOf(e: PointerEvent): number {
    return e.buttons & 7;
  }

  function onPointerDown(e: PointerEvent) {
    if (!pane.active() || !frame.value || !appButton(e.button)) return;
    const p = pointIn(e);
    if (!p) return;
    screen.value?.focus();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    heldButtons = buttonsOf(e);
    send({ kind: "pointer", x: p.x, y: p.y, buttons: heldButtons });
  }

  function onPointerMove(e: PointerEvent) {
    const p = pointIn(e, heldButtons !== 0);
    if (!p) return;
    heldButtons = buttonsOf(e);
    send({ kind: "pointer", x: p.x, y: p.y, buttons: heldButtons });
  }

  function onPointerUp(e: PointerEvent) {
    const p = pointIn(e, true);
    const before = heldButtons;
    heldButtons = e.type === "pointercancel" ? 0 : buttonsOf(e);
    if (p && before !== heldButtons) send({ kind: "pointer", x: p.x, y: p.y, buttons: heldButtons });
    else if (!p && before) releaseAll();
  }

  /** Wheel travel to notches: a mouse wheel's click is about 100px; a trackpad's small deltas add up. */
  function onWheel(e: WheelEvent) {
    const p = pointIn(e);
    if (!p) return;
    const scale = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? 800 : 1;
    wheelTravel += e.deltaY * scale;
    const notches = Math.trunc(wheelTravel / 50);
    if (!notches) return;
    wheelTravel -= notches * 50;
    send({ kind: "wheel", x: p.x, y: p.y, dy: Math.max(-10, Math.min(10, notches)) });
  }

  function onKeyDown(e: KeyboardEvent) {
    if (e.code === "Escape" && !e.repeat && pane.takeEscape()) {
      // Esc left the window-filling screen; Send keys → Esc reaches the guest.
      e.preventDefault();
      return;
    }
    // Keys aimed at the guest never reach Dial's own shortcuts (the template stops propagation).
    e.preventDefault();
    if (e.isComposing || !e.code || !pane.active() || !frame.value) return;
    // The guest repeats a held key itself.
    if (heldKeys.has(e.code)) return;
    heldKeys.add(e.code);
    send({ kind: "key", code: e.code, down: true });
  }

  function onKeyUp(e: KeyboardEvent) {
    e.preventDefault();
    if (!e.code) return;
    if (heldKeys.delete(e.code)) send({ kind: "key", code: e.code, down: false });
    // While ⌘ is down, WebKit sends no keyup for the other keys: let go of them with ⌘.
    if (e.code === "MetaLeft" || e.code === "MetaRight") {
      for (const code of [...heldKeys]) {
        heldKeys.delete(code);
        send({ kind: "key", code, down: false });
      }
    }
  }

  return { send, releaseAll, forgetInput, onPointerDown, onPointerMove, onPointerUp, onWheel, onKeyDown, onKeyUp };
}
