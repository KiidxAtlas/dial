// Assistant text can propose a move, never perform one. Only a completed, trailing block is actionable.
export function chatMoveProposal(text: string): { path: string; chat?: string; before: string } | null {
  const match = /(?:^|\n\n)```dial-move-chat[ \t]*\r?\n([^\r\n]{1,4096})\r?\n```[ \t]*(?:\r?\n\s*)?$/.exec(text);
  if (!match) return null;
  try {
    const { path, chat, ...extra } = JSON.parse(match[1]);
    if (Object.keys(extra).length || typeof path !== 'string' || !path.trim() || /[\x00-\x1f]/.test(path) ||
      (chat !== undefined && (typeof chat !== 'string' || !chat.trim()))) return null;
    return { path: path.trim(), chat: chat?.trim(), before: text.slice(0, match.index).trimEnd() };
  } catch { return null; }
}
