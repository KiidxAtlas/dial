export interface CheckpointTurn { turn: number | null; files: string[] }
export interface CheckpointDiff {
  path: string; turn: number; token: string; diff: string;
  truncated?: boolean; safe_restore?: boolean; conflict?: string;
}
export type ReviewedFile = Pick<CheckpointDiff, 'path' | 'turn' | 'token'>;

/** Preserve the journal's newest-first order. Receipts without a checkpoint aren't versions. */
export function checkpointsFor<T extends CheckpointTurn>(turns: T[], path: string, except?: number) {
  return turns.filter(t => t.turn && t.turn !== except && t.files.includes(path));
}

/** Keep only explicit selections and their original review tokens, never whole previews.
 * Revisiting a file with changed content requires selecting it again. */
export function reviewedSelection(selected: ReviewedFile[], preview: CheckpointDiff, include?: boolean) {
  const { path, turn, token } = preview;
  const sameTurn = selected.filter(file => file.turn === turn);
  const previous = sameTurn.find(file => file.path === path);
  const others = sameTurn.filter(file => file.path !== path);
  if (!preview.safe_restore || preview.truncated || !preview.diff || !token || include === false) return others;
  if (include) return [...others, { path, turn, token }];
  return previous?.token === token ? sameTurn : others;
}

export interface CheckpointComparison {
  leftTurn: number | null;
  rightTurn: number | null;
  shared: string[];
  onlyLeft: string[];
  onlyRight: string[];
}

/** Compare the modified file sets of two recorded checkpoints (e.g. parallel or sequential attempts). */
export function compareCheckpoints(left: CheckpointTurn, right: CheckpointTurn): CheckpointComparison {
  const leftSet = new Set(left.files);
  const rightSet = new Set(right.files);
  const shared = [...leftSet].filter(f => rightSet.has(f)).sort();
  const onlyLeft = [...leftSet].filter(f => !rightSet.has(f)).sort();
  const onlyRight = [...rightSet].filter(f => !leftSet.has(f)).sort();
  return { leftTurn: left.turn, rightTurn: right.turn, shared, onlyLeft, onlyRight };
}
