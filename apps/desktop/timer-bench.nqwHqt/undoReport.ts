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
    lines.push(`Undo did not finish. The conversation was ${conversationRewound(reply) ? "rewound" : "kept"}.`);
  } else if (warnings.length || errors.length) {
    lines.push("Undo changed nothing; the conversation was kept.");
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
