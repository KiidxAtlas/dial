/**
 * Paints a whole background onto `ctx`, `w` by `h` device pixels, as it looks `time` seconds in.
 * Deterministic: a moving background is a pure function of the time, so frames need no state.
 */
export type Painter = (ctx: CanvasRenderingContext2D, w: number, h: number, time: number) => void;

export interface Preset {
  id: string;
  name: string;
  paint: Painter;
  prepare?: () => Promise<void>;
  /** Animated; still ones ignore the time. */
  moving?: boolean;
}
