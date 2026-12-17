// When to offer desktop notifications to someone who has not turned them on: at the moment they
// would have helped, and only once. Pure, so it can be tested without the app.

/** A turn running this long is one people leave the window for. */
export const LONG_TURN_MS = 60_000;

export interface OfferState {
  /** Desktop notifications are on. */
  enabled: boolean;
  /** The offer was made before, on this computer. */
  offered: boolean;
  /** How long the turn on screen has run, or `null` when none runs. */
  runningMs: number | null;
  /** An approval or a question arrived while the window was in the background. */
  missedRequest: boolean;
}

/** The sentence to offer notifications with now, or `null` when there is nothing to offer. */
export function notificationOffer(state: OfferState): string | null {
  if (state.enabled || state.offered) return null;
  if (state.missedRequest) return "Dial was waiting for you while you were away. Get a desktop alert next time?";
  if (state.runningMs !== null && state.runningMs >= LONG_TURN_MS) return "This turn is taking a while. Get a desktop alert when Dial finishes or needs you?";
  return null;
}
