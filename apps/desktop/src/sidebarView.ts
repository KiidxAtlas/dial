// What the sidebar draws from a snapshot. A streaming answer replaces the snapshot about once a
// frame, but none of these parts change with it; handing the sidebar only these keeps its rows
// from being redrawn for every frame of someone else's text.
import type { OpenSnapshot, Session } from "./types";

const FIELDS = ["sessions", "workspace", "connection", "model", "sessionId", "collabSessionId", "collabChats", "collabSessions", "approvals", "question", "plan"] as const;

export type SidebarView = Pick<OpenSnapshot, (typeof FIELDS)[number]>;

/** The sidebar's parts of `snap`: `previous` itself while every one of them is the same object. */
export function sidebarView(snap: SidebarView, previous?: SidebarView | null): SidebarView {
  if (previous && FIELDS.every((field) => previous[field] === snap[field])) return previous;
  return Object.fromEntries(FIELDS.map((field) => [field, snap[field]])) as SidebarView;
}

/** Page only the unfiled history, preserving the order shared with session shortcuts. */
export function historyPage<T extends { sessions: Session[]; folder?: unknown }>(
  groups: T[], limit: number, keep: (s: Session) => boolean,
) {
  let count = 0, remaining = 0;
  const visible = groups.flatMap(group => {
    if (group.folder) return [group];
    const sessions = group.sessions.filter(s => {
      if (s.running || s.waiting || s.pinned || count++ < limit || s.selected || s.empty ||
          (s.activity && s.activity !== 'idle' && s.activity !== 'done') || keep(s)) return true;
      remaining++;
      return false;
    });
    return sessions.length ? [{ ...group, sessions }] : [];
  });
  return { visible, remaining };
}

/** Only shorten the visible label. Search, rename and assistive text use the original. */
export function sidebarTitle(title: string): string {
  title = title.trim().replace(/\s+/g, ' ');
  if (title.length <= 36) return title;
  const link = title.match(/^https?:\/\/\S+/i)?.[0];
  if (link) {
    try {
      const url = new URL(link);
      const host = url.host.replace(/^www\./, "");
      const prompt = title.slice(link.length).trim();
      if (prompt) return `${prompt} · ${host}`;
      const page = url.pathname.split("/").filter(Boolean).pop();
      if (!page) return host;
      let label = page;
      try { label = decodeURIComponent(page); } catch { /* A clipped URL can end mid-escape. */ }
      return `${host} · ${label.replace(/[-_]+/g, ' ')}`;
    } catch {
      return title;
    }
  }
  // Native summaries clip the first message mid-word. Prefer a whole-word excerpt.
  if (title.endsWith('…') && [80, 81].includes(Array.from(title).length)) {
    const excerpt = title.replace(/^(?:can|could|would) you (?:please )?|^please /i, '');
    const end = excerpt.lastIndexOf(' ', 52);
    if (end >= 32) return `${excerpt.slice(0, end)}…`;
  }
  return title;
}
