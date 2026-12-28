// What an engine `undo` reply says happened, in the words the desktop shows. The slash command panel
// and the follow-up actions (edit, regenerate) read it here, so they cannot disagree. The native Undo
// toast is the model's (model.rs), which words the same facts. Pure: no UI or bridge imports.

/** complete: everything undo set out to do happened. partial: something changed, but not all of it.
 * no_change: nothing was restored and no turn was rewound. */
export type UndoStatus = "complete" | "partial" | "no_change";

/** An undo reply as the engine sent it (`outcome` is absent from engines that predate it). */
export type UndoReply = Record<string, any>;

/** A count from a reply field: a list's length, or the number an older engine sent instead. */
function count(value: unknown): number {
  if (Array.isArray(value)) return value.length;
  return typeof value === "number" ? value : 0;
}

/** Whether the undo rewound the conversation. `dropped` counts messages, not turns. */
export function conversationRewound(reply: UndoReply): boolean {
  return count(reply?.dropped) > 0;
}

/** The engine's `outcome`; an engine that predates it is read from the same fields it always sent. */
export function undoStatus(reply: UndoReply): UndoStatus {
  const known = reply?.outcome;
  if (known === "complete" || known === "partial" || known === "no_change") return known;
  const files = reply?.files ?? {};
  const changed = count(files.restored) + count(files.removed) > 0;
  if (!changed && !conversationRewound(reply)) return "no_change";
  const failed = ["rollback_error", "rewind_error", "cleanup_error"].some((key) => !!reply?.[key]);
  return failed || count(files.warnings) + count(files.unrestorable) > 0 ? "partial" : "complete";
}

/** What the engine says an undo would change (`undo_preview`). */
export type UndoPreview = {
  files?: { restored: string[]; removed: string[]; unrestorable: string[]; edited_since: string[] } | null;
  messages: number;
  prompt?: string | null;
  blocked?: string | null;
};

/** List every affected path; quote ambiguous names so they cannot mimic another line. */
const names = (paths: string[]) => paths.map(path => /[,"\r\n\t]/.test(path) ? JSON.stringify(path) : path).join(", ");

export function undoPreviewText(preview: UndoPreview): string {
  const files = preview.files;
  const lines = ([
    ["Restores", files?.restored],
    ["Deletes", files?.removed],
    ["Discards later edits to", files?.edited_since],
    ["Too large to restore", files?.unrestorable],
  ] as const).flatMap(([label, paths]) => (paths?.length ? [`${label}: ${names(paths)}`] : []));
  const chat = preview.messages ? `Removes ${plural(preview.messages, 'message')} from the chat.` : 'No messages removed.';
  const prompt = preview.prompt ? `Starting with: ${JSON.stringify(preview.prompt)}` : '';
  return [chat, prompt, lines.length ? lines.join("\n") : "No files change."].filter(Boolean).join("\n");
}

/**
 * What an undo lets the follow-up actions do. `restore`: the turn left the conversation, so its prompt
 * may go back to the composer (a partial undo that rewound still removed it). `resend`: the undo was
 * complete, so the same prompt may be sent again.
 */
export function undoFollowUp(reply: UndoReply): { restore: boolean; resend: boolean } {
  return { restore: conversationRewound(reply), resend: undoStatus(reply) === "complete" };
}

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

/** The undo reply as the command panel shows it, one line per fact. */
export function undoText(reply: UndoReply): string {
  const status = undoStatus(reply);
  const files = reply?.files ?? {};
  const warnings: unknown[] = Array.isArray(files.warnings) ? files.warnings : [];
  const errors = ["rollback_error", "rewind_error", "cleanup_error"].filter((key) => !!reply?.[key]);
  const lines: string[] = [];
  if (status === "complete") {
    lines.push(`Undid ${plural(Number(reply?.turns ?? 1), "turn")}.`);
  } else if (status === "partial") {
    lines.push(`Undo did not finish. The chat was ${conversationRewound(reply) ? "rewound" : "kept"}.`);
  } else if (warnings.length || errors.length) {
    lines.push("Undo changed nothing; the chat was kept.");
  } else {
    lines.push("Nothing to undo.");
  }
  const restored = count(files.restored) + count(files.removed);
  if (restored) lines.push(`Restored ${plural(restored, "file")}.`);
  for (const warning of warnings) lines.push(String(warning));
  const unrestorable = count(files.unrestorable);
  if (unrestorable) lines.push(`${plural(unrestorable, "file")} could not be restored and keep the turn's content.`);
  for (const key of errors) lines.push(String(reply[key]));
  if (reply?.note) lines.push(String(reply.note));
  return lines.join("\n");
}
