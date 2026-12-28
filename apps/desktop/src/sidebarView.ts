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
  // A burst of background work shouldn't mount every chat or consume the recents page.
  let count = 0, running = 0, remaining = 0;
  const visible = groups.flatMap(group => {
    if (group.folder) return [group];
    const sessions = group.sessions.filter(s => {
      if (s.waiting || s.pinned) return true;
      if (s.running ? running++ < limit : count++ < limit) return true;
      if (s.selected || s.empty || keep(s)) return true;
      if (!s.running && s.activity && s.activity !== 'idle' && s.activity !== 'done') return true;
      remaining++;
      return false;
    });
    return sessions.length ? [{ ...group, sessions }] : [];
  });
  return { visible, remaining };
}

/** How a request opens before it says what it wants. A name someone chose would not start this way. */
const OPENER = /^(?:(?:hey|hi|ok|okay|so),? )?(?:(?:can|could|would|will) you (?:please )?|please |i(?:['’]d| would)? (?:want|need|like) you to |help me (?:to )?)(?:really |just )?/i;
const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** A chat's visible name: one wording for a chat without a title, wherever it is shown. */
export function chatName(title: string, empty = false): string {
  if (!title || title === 'Untitled session') return empty ? 'New chat' : 'Untitled chat';
  return sidebarTitle(title);
}

/** Only shorten the visible label. Search, rename and assistive text use the original. */
export function sidebarTitle(title: string): string {
  title = title.trim().replace(/\s+/g, ' ');
  const link = title.length > 36 && title.match(/^https?:\/\/\S+/i)?.[0];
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
  const request = title.replace(OPENER, '');
  const name = request === title ? title : sentence(request);
  // Native summaries clip the first message mid-word. Prefer its first clause, then whole words.
  if (title.endsWith('…') && [80, 81].includes(Array.from(title).length)) {
    const clause = /^(.{12,48}?)(?:[.!?;,:]\s|\s[—–-]\s)/.exec(name)?.[1];
    if (clause) return sentence(clause);
    const end = name.lastIndexOf(' ', 52);
    if (end >= 32) return `${sentence(name.slice(0, end))}…`;
  }
  return name;
}
