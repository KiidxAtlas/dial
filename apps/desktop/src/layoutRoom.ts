// How the window's width is shared between the sidebar, the conversation and the inspector.
// Pure, so it can be tested without the app.

/** Narrowest the inspector gets. */
export const MIN_WIDTH = 260;
/** Narrowest a wide panel (terminal, browser, app, an open file or diff) is worth showing at:
 *  below it the sidebar steps aside rather than squeezing the panel. */
export const WIDE_MIN = 420;
/** Room the conversation keeps beside the inspector (and the sidebar's, while it shows). */
export const CONVERSATION_MIN = 540;
export const SIDEBAR_MIN = 180;
export const SIDEBAR_MAX = 480;
const SIDEBAR_DEFAULT = 260;
const SIDEBAR_RESERVE = 20;

/** Whether the sidebar fits beside an open inspector in a window `width` CSS pixels wide, the
 *  inspector showing a wide panel when `wide`. When it does not, the sidebar steps aside while
 *  the inspector is open. */
export function sidebarFits(width: number, inspectorOpen: boolean, wide = false): boolean {
  return !inspectorOpen || width >= SIDEBAR_DEFAULT + SIDEBAR_RESERVE + CONVERSATION_MIN + (wide ? WIDE_MIN : MIN_WIDTH);
}

/** Narrow the displayed sidebar without overwriting the user's preferred width. */
export function maxSidebarWidth(width: number, inspectorOpen: boolean, wide: boolean): number {
  const room = inspectorOpen && sidebarFits(width, true, wide)
    ? width - CONVERSATION_MIN - SIDEBAR_RESERVE - (wide ? WIDE_MIN : MIN_WIDTH)
    : width - 320;
  return Math.max(SIDEBAR_MIN, Math.min(SIDEBAR_MAX, room));
}

export function clampSidebarWidth(width: number, max = SIDEBAR_MAX): number {
  return Math.round(Math.max(SIDEBAR_MIN, Math.min(max, width)));
}

export function defaultSidebarWidth(width: number): number {
  return width < 800 ? 208 : SIDEBAR_DEFAULT;
}

/** The widest the inspector may get, leaving the conversation (and a shown sidebar) their room. */
export function maxInspectorWidth(width: number, sidebarWidth = 0): number {
  return Math.max(MIN_WIDTH, width - CONVERSATION_MIN - (sidebarWidth ? sidebarWidth + SIDEBAR_RESERVE : 0));
}
