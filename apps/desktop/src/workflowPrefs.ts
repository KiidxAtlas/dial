// Evidence-backed, opt-in workflow preference suggestions (e.g. repeated project verification commands).
// Never auto-saves a default; every suggestion requires explicit user confirmation and can be dismissed.

export const MIN_REPEATED_USES = 3;

export interface CommandHistoryEntry {
  command: string;
  count: number;
  dismissed?: boolean;
}

export interface ProjectCommandPrefs {
  defaultCommand: string | null;
  counts: Record<string, CommandHistoryEntry>;
}

export function emptyProjectCommandPrefs(): ProjectCommandPrefs {
  return { defaultCommand: null, counts: {} };
}

/** Record an explicit command run for a project without changing the project default. */
export function recordCommandUse(prefs: ProjectCommandPrefs, rawCommand: string): ProjectCommandPrefs {
  const command = rawCommand.trim();
  if (!command) return prefs;
  const existing = prefs.counts[command];
  return {
    ...prefs,
    counts: {
      ...prefs.counts,
      [command]: {
        command,
        count: (existing?.count ?? 0) + 1,
        dismissed: existing?.dismissed ?? false,
      },
    },
  };
}

/** Return the most-repeated non-dismissed command once it reaches `threshold`, unless it is already the default. */
export function suggestedDefaultCommand(
  prefs: ProjectCommandPrefs,
  threshold = MIN_REPEATED_USES,
): CommandHistoryEntry | null {
  let best: CommandHistoryEntry | null = null;
  for (const entry of Object.values(prefs.counts)) {
    if (entry.dismissed || entry.command === prefs.defaultCommand || entry.count < threshold) continue;
    if (!best || entry.count > best.count) best = entry;
  }
  return best;
}

export function acceptSuggestedCommand(prefs: ProjectCommandPrefs, command: string): ProjectCommandPrefs {
  return { ...prefs, defaultCommand: command.trim() || null };
}

export function dismissSuggestedCommand(prefs: ProjectCommandPrefs, command: string): ProjectCommandPrefs {
  const key = command.trim();
  const existing = prefs.counts[key];
  if (!existing) return prefs;
  return {
    ...prefs,
    counts: { ...prefs.counts, [key]: { ...existing, dismissed: true } },
  };
}
