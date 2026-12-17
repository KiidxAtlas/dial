/**
 * What the app is doing, for backgrounds that react to it. The app eases the values between
 * frames, so a painter stays a pure function of `time` and its signal.
 */
export interface Signal {
  theme: "light" | "dark";
  /** Position on the tuning band, eased between whole stations. */
  station: number;
  /** The station being tuned to. */
  target: number;
  /** Energy of the trace, 0 (flatline) to 1. */
  level: number;
  /** Accumulated phase of the trace, in radians. */
  phase: number;
  /** Seconds since something happened (a call started, a prompt was sent); `Infinity` if none. */
  sinceBurst: number;
  /** Seconds since a turn finished well; `Infinity` if none. */
  sinceDone: number;
  /** 0 to 1: how far the last turn's failure shows. */
  fault: number;
  /** A short status line printed on the plate. */
  readout: string;
}

/**
 * Paints a whole background onto `ctx`, `w` by `h` device pixels, as it looks `time` seconds in.
 * Deterministic: a moving background is a pure function of the time (and signal), so frames need
 * no state.
 */
export type Painter = (ctx: CanvasRenderingContext2D, w: number, h: number, time: number, signal?: Signal) => void;

export interface Preset {
  id: string;
  name: string;
  paint: Painter;
  prepare?: () => Promise<void>;
  /** Animated; still ones ignore the time. */
  moving?: boolean;
  /** Preserve fine glyphs at display density even during animation. */
  highDpi?: boolean;
  /** Reacts to what the app is doing: the painter reads a `Signal`. */
  reactive?: boolean;
}
