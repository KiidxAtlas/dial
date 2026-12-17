// Scroll helpers shared by transcript rendering and history pagination.
import type { Entry } from './types';
import { recordingPrompt, attachmentChip } from './recordingPrompt.ts';

/** Use request order, not raw entry offsets (tool and progress rows can change on
 * reload). Fingerprint the request to reject an edited/replaced turn without storing text. */
export function requestOutline(entries: Entry[]) {
  const requests: { index: number; title: string; id: string }[] = [];
  entries.forEach((entry, index) => {
    if (entry.kind !== 'user') return;
    let hash = 2166136261;
    for (let i = 0; i < entry.text.length; i++) hash = Math.imul(hash ^ entry.text.charCodeAt(i), 16777619);
    const staged = entry.text.includes('.dial-attachments-') ? recordingPrompt(entry.text) : undefined;
    const title = (staged?.caption ?? entry.text).trim().slice(0, 96).replace(/\s+/g, ' ')
      || (staged?.otherFiles.length ? attachmentChip(staged.otherFiles[0]).label : staged?.videos[0]?.name)
      || (entry.images ? 'Image' : 'Request');
    requests.push({ index, title, id: `${requests.length}:${entry.images}:${hash >>> 0}` });
  });
  return requests;
}

/** A streaming tail isn't a read reply until it finishes. */
export function readBoundary(entries: Entry[]) {
  const tail = entries.at(-1);
  return entries.length - Number(tail?.kind === 'assistant' && tail.streaming === true);
}

/** The entry at the top of the view and its offset from the viewport's top (px). */
export interface ScrollAnchor {
  entry: number;
  offset: number;
}

/** Identifies a transcript across workspace and session switches. */
export function scrollKey(root: string | undefined, id: string | null | undefined): string | null {
  return root && id ? `${root}\n${id}` : null;
}

/** Number of transcript entries drawn initially and in each older batch. */
export const HISTORY_BATCH = 40;

/** Fallback for webviews without native scroll anchoring. Only live rows wholly above the
 * viewport contribute; detached elements also report a zero rect (including bottom = 0). */
export function readingOffsetChange(view: HTMLElement, changes: ResizeObserverEntry[], heights: WeakMap<Element, number>, pinned: boolean): number {
  const resized: { target: Element; delta: number }[] = [];
  for (const { target, borderBoxSize, contentRect } of changes) {
    if (!view.contains(target) || !view.clientHeight) { heights.delete(target); continue; }
    const height = borderBoxSize?.[0]?.blockSize ?? contentRect.height;
    const was = heights.get(target);
    heights.set(target, height);
    if (!pinned && was !== undefined && height !== was) resized.push({ target, delta: height - was });
  }
  if (!resized.length) return 0;
  const top = view.getBoundingClientRect().top;
  // Observer batches need not be in DOM order. Undo earlier height changes when comparing
  // each row's old bottom against the viewport; a row can grow past (or shrink under) it.
  resized.sort((a, b) => a.target.compareDocumentPosition(b.target) & 4 /* FOLLOWING */ ? -1 : 1);
  let shift = 0, preceding = 0;
  for (const { target, delta } of resized) {
    preceding += delta;
    if (target.getBoundingClientRect().bottom - preceding <= top) shift += delta;
  }
  return shift;
}
