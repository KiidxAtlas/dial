// How much Dial may do without asking: one set of names for the composer's menu and Settings.
import type { ApprovalMode } from "./types";

export const APPROVAL_MODES: { mode: ApprovalMode; label: string; detail: string }[] = [
  { mode: "readonly", label: "Read-only", detail: "Reads and searches; never changes anything" },
  { mode: "ask", label: "Ask first", detail: "Asks before edits and commands" },
  { mode: "write", label: "Auto-edit", detail: "Edits files freely; asks before risky commands" },
  { mode: "auto", label: "Full auto", detail: "Runs without asking" },
];
