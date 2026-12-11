// What the sidebar draws from a snapshot. A streaming answer replaces the snapshot about once a
// frame, but none of these parts change with it; handing the sidebar only these keeps its rows
// from being redrawn for every frame of someone else's text.
import type { OpenSnapshot } from "./types";

const FIELDS = ["sessions", "workspace", "connection", "model", "sessionId", "collabSessionId", "collabChats", "collabSessions", "approvals", "question", "plan"] as const;

export type SidebarView = Pick<OpenSnapshot, (typeof FIELDS)[number]>;

/** The sidebar's parts of `snap`: `previous` itself while every one of them is the same object. */
export function sidebarView(snap: SidebarView, previous?: SidebarView | null): SidebarView {
  if (previous && FIELDS.every((field) => previous[field] === snap[field])) return previous;
  return Object.fromEntries(FIELDS.map((field) => [field, snap[field]])) as SidebarView;
}
