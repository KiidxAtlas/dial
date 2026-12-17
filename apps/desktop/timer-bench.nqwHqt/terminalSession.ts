import type { Terminal } from "@xterm/xterm";

/** Share only the selection or what is on screen, not the tail of scrollback. */
export function terminalExcerpt(term: Pick<Terminal, "getSelection" | "buffer" | "rows">): string {
  const selection = term.getSelection();
  if (selection) return selection.trimEnd();
  const buffer = term.buffer.active;
  const end = Math.min(buffer.length, buffer.viewportY + term.rows);
  const lines: string[] = [];
  for (let i = buffer.viewportY; i < end; i++) {
    lines.push(buffer.getLine(i)?.translateToString(true) ?? "");
  }
  return lines.join("\n").trimEnd();
}

/** One xterm data stream per PTY, including keystrokes and xterm-encoded pastes. */
export function terminalInput(write: (id: number, data: string) => void, overflow: () => void) {
  let id: number | null = null;
  let ended = false;
  let pending: string | null = "";
  return {
    get id() { return id; },
    get ended() { return ended; },
    data(data: string) {
      if (id !== null) return write(id, data);
      if (pending === null) return;
      // Never send a truncated command (or a later Enter) after an oversized paste.
      if (pending.length + data.length > 64 * 1024) {
        pending = null;
        overflow();
      } else pending += data;
    },
    open(opened: number) {
      if (ended) return; // A fast child can exit before open resolves.
      id = opened;
      const data = pending;
      pending = null;
      if (data) write(id, data);
    },
    end() {
      ended = true;
      pending = null;
      id = null;
    },
  };
}
