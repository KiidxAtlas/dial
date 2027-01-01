import { checksLabel, type FileChange, type ToolRun, type TurnSummary } from './toolFolds.ts';
import type { ChangesetFile, ChangesetSummary, Entry, ToolEntry, TurnFiles } from './types';
import { relativeTo } from './paths.ts';

type Receipt = { index: number; tool: ToolEntry };
export interface Review { start: number; root?: string; calls: Receipt[]; checks: Receipt[]; files: { path: string; calls: Receipt[] }[]; tracking?: TurnFiles }

export type ProofTone = 'failed' | 'partial' | 'passed' | 'plain';
export interface ProofPart { text: string; tone: ProofTone }

const NO_CHECKS = 'No checks recorded';

/** Each kind of result on its own, so a pass never takes a failure's colour. */
export function verificationParts(review: Review, attempts: TurnSummary): ProofPart[] {
  // Changed files with no check behind them are worth saying plainly.
  const none = review.files.length ? 'Not tested' : NO_CHECKS;
  const cs = review.tracking?.changeset;
  if (!cs) {
    const tone = attempts.failed ? 'failed' : attempts.unknown || review.tracking?.incomplete ? 'partial' : 'plain';
    return review.checks.length
      ? [{ text: 'Tool results only', tone: 'plain' }, { text: checksLabel(attempts), tone }]
      : [{ text: none, tone }];
  }
  const parts: ProofPart[] = [];
  if (cs.outcome === 'needs_input') parts.push({ text: 'Needs your answer', tone: 'partial' });
  else if (cs.outcome && !['completed', 'answered'].includes(cs.outcome)) parts.push({ text: `Turn ${cs.outcome.replaceAll('_', ' ')}`, tone: 'partial' });
  return parts.concat(checkParts(cs.summary, none));
}

/** Reused passes are included in checks_passed, not additional runs. */
export function checkParts(s: ChangesetSummary, none = NO_CHECKS): ProofPart[] {
  const parts: ProofPart[] = [];
  const add = (n: number, text: string, tone: ProofTone) => { if (n > 0) parts.push({ text: `${n} ${text}`, tone }); };
  add(s.regressions, `regression${s.regressions === 1 ? '' : 's'}`, 'failed');
  add(s.checks_failed - s.regressions - s.pre_existing_failures, 'failed', 'failed');
  add(s.pre_existing_failures, `pre-existing failure${s.pre_existing_failures === 1 ? '' : 's'}`, 'partial');
  add(s.checks_stale, 'stale', 'partial');
  add(s.checks_not_run, 'not run', 'partial');
  add(s.checks_unknown ?? 0, 'unknown', 'partial');
  const reused = s.checks_reused ?? 0;
  add(s.checks_passed - reused, 'passed', 'passed');
  add(reused, 'reused', 'plain');
  if (!parts.length) parts.push({ text: none, tone: 'plain' });
  return parts;
}

/** Turn-end proof supersedes individual attempts, including successful calls before later edits. */
export function verificationSummary(review: Review, attempts: TurnSummary) {
  const parts = verificationParts(review, attempts);
  const has = (tone: ProofTone) => parts.some(part => part.tone === tone);
  const tone: ProofTone = has('failed') ? 'failed' : has('partial') || review.tracking?.incomplete ? 'partial' : has('passed') ? 'passed' : 'plain';
  return { label: parts.map(part => part.text).join(' · '), tone };
}

/** The settled filesystem receipt owns the file list; tool receipts supply supporting detail. */
export function turnReviews(entries: Entry[], running: boolean, receipts: Record<number, TurnFiles> = {}, root = '') {
  const byEnd = new Map<number, Review[]>();
  let start = -1, calls: Receipt[] = [], checks: Receipt[] = [], files = new Map<string, Receipt[]>();
  function finish(end: number) {
    const tracking = receipts[start];
    if (start >= 0 && end >= start && (tracking || checks.length || files.size)) {
      const paths = tracking ? [...new Set(tracking.paths.map(path => relativeTo(root, path)))] : [...files.keys()];
      const recorded = paths.map(path => ({ path, calls: files.get(path) ?? [] }));
      byEnd.set(end, [{ start, root, calls, checks, files: recorded, tracking }]);
    }
  }
  entries.forEach((entry, index) => {
    if (entry.kind === 'user') {
      finish(index - 1);
      start = index; calls = []; checks = []; files = new Map();
    } else if (start >= 0 && entry.kind === 'tool') {
      const receipt = { index, tool: entry };
      calls.push(receipt);
      if (entry.check) checks.push(receipt);
      for (const path of new Set(entry.changedPaths.map(path => receipts[start] ? relativeTo(root, path) : path))) {
        if (!files.has(path)) files.set(path, []);
        files.get(path)!.push(receipt);
      }
    }
  });
  if (!running) finish(entries.length - 1);
  return byEnd;
}

const sameReceipts = (a: Receipt[], b: Receipt[]) => a.length === b.length && a.every((r, i) => r.index === b[i].index && r.tool === b[i].tool);
const sameReview = (a: Review, b: Review) =>
  a.start === b.start && sameReceipts(a.calls, b.calls) && a.files.length === b.files.length
  && a.root === b.root
  && Boolean(a.tracking) === Boolean(b.tracking) && a.tracking?.incomplete === b.tracking?.incomplete
  && a.tracking?.changeset === b.tracking?.changeset
  && a.tracking?.lineCounts === b.tracking?.lineCounts
  && a.files.every((file, i) => file.path === b.files[i].path && sameReceipts(file.calls, b.files[i].calls));

/** `next`, keeping each turn's reviews from `previous` while they hold the same receipts, so a
 *  new entry does not redraw the summary card of every earlier turn. */
export function keepReviews(previous: Map<number, Review[]> | undefined, next: Map<number, Review[]>): Map<number, Review[]> {
  if (!previous) return next;
  for (const [end, reviews] of next) {
    const old = previous.get(end);
    if (old && old.length === reviews.length && old.every((review, i) => sameReview(review, reviews[i]))) next.set(end, old);
  }
  return next;
}

/** The turn's file count; `settled` of those files git no longer reports as differing from the
 *  last commit (reverted or committed since), as the Changes panel marks them "no changes". */
export function turnFilesLabel(review: Review, settled = 0, format: 'full' | 'compact' = 'full'): string {
  const n = review.files.length;
  const tail = settled ? ` · ${settled === n ? (n === 1 ? 'no longer differs' : 'none still differ') : `${settled} no longer ${settled === 1 ? 'differs' : 'differ'}`}` : '';
  if (review.tracking && !review.tracking.incomplete) return n ? `${n} ${n === 1 ? 'file' : 'files'} changed${tail}` : 'No files changed';
  if (format === 'compact') {
    if (!n) return review.tracking ? 'Tracking incomplete' : 'File changes not recorded';
    return `${n} ${n === 1 ? 'file' : 'files'} · ${review.tracking ? 'tracking incomplete' : 'tool results only'}${tail}`;
  }
  if (n) return `${n} ${n === 1 ? 'file change' : 'file changes'} recorded${tail} · ${review.tracking ? 'tracking incomplete' : 'tool results only'}`;
  return review.tracking ? 'File tracking incomplete' : 'File changes not recorded';
}

/** Associate grouped calls with the exact review used by their turn card, even
 * when the run starts at a reasoning row or the same path appears in other turns. */
export function reviewsByRun(runs: Map<number, ToolRun>, reviews: Map<number, Review[]>) {
  const byCall = new Map<number, Review>();
  for (const group of reviews.values()) for (const review of group) {
    for (const call of review.calls) byCall.set(call.index, review);
  }
  const result = new Map<number, Review>();
  for (const run of runs.values()) {
    const call = run.items.find(item => item.entry.kind === 'tool');
    const review = call && byCall.get(call.index);
    if (review) result.set(run.start, review);
  }
  return result;
}

// Grouped changes carry contract metadata, but may not cover every recorded path.
export function reviewGroups(review: Review, recorded: FileChange[]) {
  const relative = (path: string) => relativeTo(review.root ?? '', path);
  const remaining = new Map(recorded.map(file => [relative(file.path), file]));
  const result: { label: string; files: (FileChange & ChangesetFile)[] }[] = [];
  const seen = new Set<string>();
  for (const group of review.tracking?.changeset?.groups ?? []) {
    const files: (FileChange & ChangesetFile)[] = [];
    for (const file of group.files) {
      const key = relative(file.path);
      if (seen.has(key)) continue;
      seen.add(key);
      const receipt = remaining.get(key);
      remaining.delete(key);
      files.push({ ...file, ...(receipt ?? { added: null, removed: null }) });
    }
    if (files.length) result.push({ label: group.label, files });
  }
  if (remaining.size) result.push({ label: result.length ? 'Other files' : 'Files', files: [...remaining.values()] });
  return result;
}
