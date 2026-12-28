/** The signals Dial watches for in a chat, their nudge limits and the guidance a nudge sends. */
export const NUDGES = [
  { id: 'reasoning', label: 'Reasoning time', max: 120, step: 5, initial: 30, unit: 's', guidance: 'Consolidate what is known and take the next evidence-backed action or answer. Do not start the same deliberation again.' },
  { id: 'reads', label: 'Actions / reads', max: 10, step: 1, initial: 5, unit: ' stale reads', guidance: 'Record the settled findings, isolate the missing fact, and make one targeted call. If implementation was requested, act on settled findings; if research only, synthesize what is known.' },
  { id: 'repeats', label: 'Repeats', max: 9, step: 1, initial: 3, unit: ' repeats', guidance: 'Reuse existing results. State the current hypothesis and take a step that distinguishes it from the alternative. Rerun a check after relevant inputs change.' },
  { id: 'wandering', label: 'Wandering', max: 9, step: 1, initial: 0, unit: ' switches', guidance: 'Stop switching between lookups without new evidence. Name the missing fact and test one approach, or act on what is already known.' },
] as const;
export type Nudge = typeof NUDGES[number];
