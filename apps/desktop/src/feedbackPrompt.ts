// One-time post-update feedback prompt for existing Dial Desktop users.
// Brand-new installs are skipped and recorded so they are not prompted later in the same campaign.

import { reactive } from "vue";
import { showToast } from "./bridge";

export const DISCORD_INVITE_URL = "https://discord.gg/t5eNPAugBa";
export const FEEDBACK_CAMPAIGN = "v0.4.16";
export const FEEDBACK_MIN_VERSION = "0.4.16";
export const FEEDBACK_SEEN_PREFIX = "dial.feedbackPrompt.seen.";
export const FEEDBACK_SEEN_KEY = `${FEEDBACK_SEEN_PREFIX}${FEEDBACK_CAMPAIGN}`;

export const SENTIMENT_OPTIONS = [
  { id: "loving_it", label: "Loving it" },
  { id: "pretty_good", label: "Pretty good" },
  { id: "needs_work", label: "Needs work" },
  { id: "frustrating", label: "Frustrating" },
] as const;

export const FOCUS_AREA_OPTIONS = [
  { id: "speed_reliability", label: "Speed & reliability" },
  { id: "models_local_ai", label: "Models & local AI" },
  { id: "ui_workflow", label: "UI & workflow" },
  { id: "tools_editing", label: "Tools & editing" },
  { id: "identities_companion", label: "Identities & Companion" },
  { id: "setup_updates", label: "Setup & updates" },
] as const;

export interface FeedbackStorage {
  length: number;
  key(index: number): string | null;
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export type FeedbackPromptDecision = "wait" | "already-handled" | "skip-new-install" | "show";

export interface FeedbackEligibilityInput {
  appVersion: string;
  isPreview: boolean;
  hasOpenWorkspace: boolean;
  recentProjectCount: number;
  storage: FeedbackStorage | null;
}

export const feedbackPrompt = reactive({
  open: false,
  /** True when opened from Settings rather than the post-update notice. */
  manual: false,
});

function parseSemver(version: string): [number, number, number] | null {
  const match = /^v?(\d+)\.(\d+)\.(\d+)/.exec(version.trim());
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

/** Compare two semantic versions (`-1`, `0`, `1`), or `null` if either is unparseable. */
export function compareVersions(a: string, b: string): number | null {
  const pa = parseSemver(a);
  const pb = parseSemver(b);
  if (!pa || !pb) return null;
  for (let i = 0; i < 3; i += 1) {
    if (pa[i] !== pb[i]) return pa[i] < pb[i] ? -1 : 1;
  }
  return 0;
}

/** True when localStorage already holds persisted Dial state from an earlier session. */
export function hasPriorDialStorage(storage: FeedbackStorage): boolean {
  for (let i = 0; i < storage.length; i += 1) {
    const k = storage.key(i);
    if (!k) continue;
    if (k.startsWith("dial.") && !k.startsWith("dial.feedbackPrompt.")) return true;
  }
  return false;
}

/** Decide whether to show the one-time upgrade prompt on this load. */
export function evaluateFeedbackPrompt(input: FeedbackEligibilityInput): FeedbackPromptDecision {
  if (input.isPreview || !input.storage) return "wait";
  const cmp = compareVersions(input.appVersion, FEEDBACK_MIN_VERSION);
  if (cmp === null || cmp < 0) return "wait";

  try {
    if (input.storage.getItem(FEEDBACK_SEEN_KEY)) return "already-handled";
  } catch {
    return "wait";
  }

  const isExistingUser =
    input.hasOpenWorkspace ||
    input.recentProjectCount > 0 ||
    hasPriorDialStorage(input.storage);

  if (!isExistingUser) {
    try {
      input.storage.setItem(FEEDBACK_SEEN_KEY, "skipped-new");
    } catch {
      // Storage may be disabled; still skip showing.
    }
    return "skip-new-install";
  }

  return "show";
}

function browserStorage(): FeedbackStorage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

export function markFeedbackPromptHandled(storage: FeedbackStorage | null = browserStorage()) {
  if (!storage) return;
  try {
    storage.setItem(FEEDBACK_SEEN_KEY, "1");
  } catch {
    // Storage may be disabled.
  }
}

/** Open the dialog manually (e.g. from Settings › Updates). */
export function openFeedbackPrompt(manual = true) {
  feedbackPrompt.manual = manual;
  feedbackPrompt.open = true;
}

export function closeFeedbackPrompt() {
  if (!feedbackPrompt.manual) markFeedbackPromptHandled();
  feedbackPrompt.open = false;
  feedbackPrompt.manual = false;
}

/** How long the post-update notice stays; **Send feedback…** in Settings remains afterwards. */
const FEEDBACK_NOTICE_MS = 20_000;

/** Check once on startup and offer the form to an upgraded existing user, without covering the chat. */
export function maybeShowFeedbackPrompt(input: Omit<FeedbackEligibilityInput, "storage">): FeedbackPromptDecision {
  const decision = evaluateFeedbackPrompt({ ...input, storage: browserStorage() });
  if (decision === "show") {
    markFeedbackPromptHandled();
    showToast("How is Dial working for you?", {
      action: { label: "Give feedback", run: () => openFeedbackPrompt(false) },
      ms: FEEDBACK_NOTICE_MS,
    });
  }
  return decision;
}

export interface FeedbackDraft {
  sentiment: string;
  focusAreas: string[];
  improve: string;
  workingWell: string;
  contact: string;
  appVersion: string;
}

/** Plain-text fallback when the user copies their feedback to paste into Discord. */
export function formatFeedbackForClipboard(draft: FeedbackDraft): string {
  const lines: string[] = [`Dial Desktop feedback (${draft.appVersion || FEEDBACK_CAMPAIGN})`];
  const sentimentLabel = SENTIMENT_OPTIONS.find((s) => s.id === draft.sentiment)?.label;
  if (sentimentLabel) lines.push(`Overall: ${sentimentLabel}`);
  if (draft.focusAreas.length) {
    const labels = draft.focusAreas.map((id) => FOCUS_AREA_OPTIONS.find((a) => a.id === id)?.label ?? id);
    lines.push(`Improve most: ${labels.join(", ")}`);
  }
  if (draft.improve.trim()) lines.push(`What should improve:\n${draft.improve.trim()}`);
  if (draft.workingWell.trim()) lines.push(`Working well / use case:\n${draft.workingWell.trim()}`);
  if (draft.contact.trim()) lines.push(`Contact: ${draft.contact.trim()}`);
  return lines.join("\n\n");
}
