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
const SIDEBAR_COMPACT = 208;
export const SIDEBAR_DOCK_MIN = CONVERSATION_MIN + SIDEBAR_COMPACT;
const SIDEBAR_RESERVE = 20;

/** Whether the sidebar fits beside an open inspector in a window `width` CSS pixels wide, the
 *  inspector showing a wide panel when `wide`. When it does not, the sidebar steps aside while
 *  the inspector is open. */
export function sidebarFits(width: number, inspectorOpen: boolean, wide = false): boolean {
  return !inspectorOpen || width >= SIDEBAR_COMPACT + SIDEBAR_RESERVE + CONVERSATION_MIN + (wide ? WIDE_MIN : MIN_WIDTH);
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

/** Give the requested panel its room before growing an automatic sidebar back to full size.
 *  An explicitly resized sidebar instead keeps its chosen width up to maxSidebarWidth. */
export function defaultSidebarWidth(width: number, panelWidth = 0): number {
  if (width < 800) return SIDEBAR_COMPACT;
  if (!panelWidth) return SIDEBAR_DEFAULT;
  return Math.max(SIDEBAR_COMPACT, Math.min(SIDEBAR_DEFAULT, width - CONVERSATION_MIN - SIDEBAR_RESERVE - panelWidth));
}

/** Leave room for the conversation and sidebar. A hidden sidebar takes 0, an automatic
 *  sidebar (null) can give up space down to compact size during an inspector resize. */
export function maxInspectorWidth(width: number, sidebarWidth: number | null = 0): number {
  const sidebar = sidebarWidth ?? SIDEBAR_COMPACT;
  return Math.max(MIN_WIDTH, width - CONVERSATION_MIN - (sidebar ? sidebar + SIDEBAR_RESERVE : 0));
}
