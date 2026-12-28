// How much Dial may do without asking: one set of names for the composer's menu and Settings.
import type { ApprovalMode, OpenSnapshot } from "./types";

export const APPROVAL_MODES: { mode: ApprovalMode; label: string; detail: string }[] = [
  { mode: "readonly", label: "Read-only", detail: "Read-only tools only" },
  { mode: "ask", label: "Ask first", detail: "Asks before every edit and command" },
  { mode: "write", label: "Edit freely", detail: "Edits and safe commands run; destructive or outside-the-project actions ask" },
  { mode: "auto", label: "Full auto", detail: "Runs ordinary tools; calls recovered from text still ask" },
];

/** Chosen only in the terminal or config. Shown here so a chat in this mode is named and can leave it. */
const YOLO = { mode: "yolo", label: "YOLO", detail: "Also runs tool calls recovered from text without asking; examples can become actions" } as const;

export function approvalMode(mode: OpenSnapshot["approval"]) {
  return mode === "yolo" ? YOLO : APPROVAL_MODES.find((m) => m.mode === mode) ?? null;
}
