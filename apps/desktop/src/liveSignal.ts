// What the live background ("Dial Live") shows: the station the agent's work tunes it to, and the
// moments worth marking (a call starts, a turn fails or finishes). Pure bookkeeping over snapshots,
// so it can be tested without a canvas; Backdrop feeds it and asks for a signal each frame.

import { DIAL_STATIONS, type DialStationId, type Signal } from "@kiidxatlas/dial-backgrounds";
import type { Entry, ToolActivity } from "./types";

/** The parts of a session snapshot the background follows. */
export interface SignalSource {
  sessionId?: string | null;
  engineId?: number | null;
  turnRunning: boolean;
  entries: Entry[];
  approvals?: unknown[] | null;
  question?: unknown;
}

const TOOL_STATION: Partial<Record<ToolActivity, DialStationId>> = {
  read: "reading", inspect: "reading", search: "reading",
  write: "editing", edit: "editing", image: "editing",
  run: "running", jobs: "running", verify: "running", verifyPlan: "running",
  web: "browsing", webSearch: "browsing",
};

const LEVEL: Record<DialStationId, number> = {
  standby: 0, thinking: 0.45, reading: 0.75, editing: 0.9, running: 1, browsing: 0.8, answering: 0.65, waiting: 0.3,
};

const index = (id: DialStationId) => DIAL_STATIONS.findIndex((s) => s.id === id);

/** The station for what the snapshot shows the agent doing now. */
export function stationOf(snap: SignalSource | null): DialStationId {
  if (!snap) return "standby";
  if (snap.approvals?.length || snap.question) return "waiting";
  if (!snap.turnRunning) return "standby";
  const last = snap.entries[snap.entries.length - 1];
  if (last?.kind === "tool") return last.state === "running" ? (TOOL_STATION[last.activity] ?? "thinking") : "thinking";
  if (last?.kind === "assistant" && last.streaming && last.text.trim()) return "answering";
  return "thinking";
}

function count(entries: Entry[], kind: Entry["kind"]) {
  let n = 0;
  for (const e of entries) if (e.kind === kind) n++;
  return n;
}

/** Calls made since the latest prompt. */
function callsThisTurn(entries: Entry[]) {
  let n = 0;
  for (let i = entries.length - 1; i >= 0 && entries[i].kind !== "user"; i--) if (entries[i].kind === "tool") n++;
  return n;
}

function clock(ms: number) {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${String(Math.floor(s / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`;
}

const calls = (n: number) => `${n} call${n === 1 ? "" : "s"}`;

export class LiveSignal {
  private key: string | null = null;
  private target: DialStationId = "standby";
  private running = false;
  private tools = 0;
  private errors = 0;
  private users = 0;
  private faulted = false;
  private burstAt = -Infinity;
  private doneAt = -Infinity;
  private turnStart: number | null = null;
  private lastTurn: { ms: number; calls: number } | null = null;
  private callsNow = 0;
  // Eased state, advanced by `sample`.
  private station = 0;
  private level = 0;
  private fault = 0;
  private phase = 0;
  private sampledAt: number | null = null;

  /** Note the latest snapshot at `now` (milliseconds, `performance.now()`). */
  observe(snap: SignalSource | null, now: number) {
    const entries = snap?.entries ?? [];
    const key = snap ? `${snap.sessionId ?? ""}:${snap.engineId ?? ""}` : null;
    const tools = count(entries, "tool");
    const errors = count(entries, "error");
    const users = count(entries, "user");
    const running = !!snap?.turnRunning;
    if (key !== this.key) {
      // Another session: take it as it is, without replaying its history as events.
      this.key = key;
      const last = entries[entries.length - 1];
      this.faulted = !running && last?.kind === "error";
      this.turnStart = running ? now : null;
      this.lastTurn = null;
      this.burstAt = this.doneAt = -Infinity;
    } else {
      if (users > this.users) {
        this.burstAt = now;
        this.faulted = false;
      }
      if (tools > this.tools) this.burstAt = now;
      if (errors > this.errors) {
        this.burstAt = now;
        this.faulted = true;
      } else if (errors < this.errors) {
        // The failure left the transcript (an undone turn): nothing to flag any more.
        this.faulted = false;
      }
      if (running && !this.running) {
        this.turnStart = now;
        this.faulted = false;
      }
      if (!running && this.running) {
        if (this.turnStart !== null) this.lastTurn = { ms: now - this.turnStart, calls: callsThisTurn(entries) };
        if (!this.faulted) this.doneAt = now;
        this.turnStart = null;
      }
    }
    this.tools = tools;
    this.errors = errors;
    this.users = users;
    this.running = running;
    this.callsNow = callsThisTurn(entries);
    this.target = stationOf(snap);
  }

  /** A key that changes whenever a still background should repaint. */
  get still(): string {
    return `${this.target}:${this.faulted}:${this.running}:${this.callsNow}`;
  }

  /** The signal to paint at `now`; `still` gives the settled picture without transient effects. */
  sample(now: number, theme: "light" | "dark", still = false): Signal {
    const target = index(this.target);
    const level = LEVEL[this.target];
    const fault = this.faulted ? 1 : 0;
    const dt = this.sampledAt === null ? Infinity : Math.min(0.25, (now - this.sampledAt) / 1000);
    this.sampledAt = now;
    if (still || dt === Infinity) {
      this.station = target;
      this.level = level;
      this.fault = fault;
    } else {
      const ease = (from: number, to: number, tau: number) => from + (to - from) * (1 - Math.exp(-dt / tau));
      this.station = ease(this.station, target, 0.3);
      if (Math.abs(this.station - target) < 0.001) this.station = target;
      this.level = ease(this.level, level, 0.4);
      this.fault = ease(this.fault, fault, 0.35);
      this.phase = (this.phase + dt * 2.6 * (0.3 + this.level)) % (Math.PI * 200);
    }
    return {
      theme,
      station: this.station,
      target,
      level: this.level,
      phase: still ? 0 : this.phase,
      sinceBurst: still ? Infinity : (now - this.burstAt) / 1000,
      sinceDone: still ? Infinity : (now - this.doneAt) / 1000,
      fault: this.fault,
      readout: this.readout(now, still),
    };
  }

  private readout(now: number, still: boolean) {
    if (this.target === "waiting") return "Waiting for you";
    if (this.running && this.turnStart !== null) {
      return still ? calls(this.callsNow) : `${clock(now - this.turnStart)} · ${calls(this.callsNow)}`;
    }
    if (this.faulted) return "Turn failed · see the transcript";
    if (this.lastTurn) return `Last turn ${clock(this.lastTurn.ms)} · ${calls(this.lastTurn.calls)}`;
    return "Ready";
  }
}
