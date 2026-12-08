import type { Entry, ToolEntry, TurnFiles } from './types';

type Receipt = { index: number; tool: ToolEntry };
export interface Review { start: number; calls: Receipt[]; checks: Receipt[]; files: { path: string; calls: Receipt[] }[]; tracking?: TurnFiles }

/** The settled filesystem receipt owns the file list; tool receipts supply supporting detail. */
export function turnReviews(entries: Entry[], running: boolean, receipts: Record<number, TurnFiles> = {}, root = '') {
  const byEnd = new Map<number, Review[]>();
  const prefix = root ? `${root.replace(/\\/g, '/').replace(/\/$/, '')}/` : '';
  let start = -1, calls: Receipt[] = [], checks: Receipt[] = [], files = new Map<string, Receipt[]>();
  function finish(end: number) {
    const tracking = receipts[start];
    if (start >= 0 && end >= start && (tracking || checks.length || files.size)) {
      const paths = tracking ? [...new Set(tracking.paths)] : [...files.keys()];
      const recorded = paths.map(path => ({ path, calls: files.get(path) ?? [] }));
      byEnd.set(end, [{ start, calls, checks, files: recorded, tracking }]);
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
      for (const path of new Set(entry.changedPaths.map(path => {
        const normalized = path.replace(/\\/g, '/');
        return receipts[start] && prefix && normalized.startsWith(prefix) ? normalized.slice(prefix.length) : path;
      }))) {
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
  && Boolean(a.tracking) === Boolean(b.tracking) && a.tracking?.incomplete === b.tracking?.incomplete
  && a.tracking?.changeset === b.tracking?.changeset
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
export function turnFilesLabel(review: Review, settled = 0): string {
  const n = review.files.length;
  const tail = settled ? ` · ${settled === n ? (n === 1 ? 'no longer differs' : 'none still differ') : `${settled} no longer ${settled === 1 ? 'differs' : 'differ'}`}` : '';
  if (review.tracking && !review.tracking.incomplete) return n ? `${n} ${n === 1 ? 'file' : 'files'} changed${tail}` : 'No files changed';
  if (n) return `${n} ${n === 1 ? 'file change' : 'file changes'} recorded${tail} · ${review.tracking ? 'tracking incomplete' : 'tool receipts only'}`;
  return review.tracking ? 'File tracking incomplete' : 'File changes not recorded';
}
