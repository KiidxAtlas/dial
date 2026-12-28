// Scroll helpers shared by transcript rendering and history pagination.
import type { Entry } from './types';
import { recordingPrompt, attachmentChip } from './recordingPrompt.ts';

/** Prefer the request's heading or opening sentence to pasted context and code. */
function topicTitle(text: string) {
  const opening = text.trimStart().slice(0, 160).split(/\r?\n\s*\r?\n/, 1)[0];
  const heading = /^#{1,6}[ \t]+(.+)/.exec(opening);
  const title = (heading?.[1] ?? opening).replace(/\s+/g, ' ').trim();
  if (title.length <= 96) return title;
  const excerpt = Array.from(title).slice(0, 96).join('');
  const sentence = /^.{16,}?[.!?](?=\s)/u.exec(excerpt);
  return sentence?.[0] ?? `${excerpt.replace(/\s+\S*$/, '')}…`;
}

/** Use request order, not raw entry offsets (tool and progress rows can change on
 * reload). Fingerprint the request to reject an edited/replaced turn without storing text. */
export function requestOutline(entries: Entry[]) {
  const requests: { index: number; title: string; id: string }[] = [];
  entries.forEach((entry, index) => {
    if (entry.kind !== 'user') return;
    let hash = 2166136261;
    for (let i = 0; i < entry.text.length; i++) hash = Math.imul(hash ^ entry.text.charCodeAt(i), 16777619);
    const staged = entry.text.includes('.dial-attachments-') ? recordingPrompt(entry.text) : undefined;
    const title = topicTitle(staged?.caption ?? entry.text)
      || (staged?.otherFiles.length ? attachmentChip(staged.otherFiles[0]).label : staged?.videos[0]?.name)
      || (entry.images ? 'Image' : 'Request');
    requests.push({ index, title, id: `${requests.length}:${entry.images}:${hash >>> 0}` });
  });
  return requests;
}

const generic = new Set('about again also check could from have help image into just make more need please question request should some than that them then there these they this want what when where which with would your'.split(' '));

/** Suggest only shared title words, not nearby turns or hidden attachment content. */
export function relatedRequests(requests: ReturnType<typeof requestOutline>, selected: number) {
  if (!requests[selected] || requests.length < 2) return [];
  const words = (title: string) => new Set(title.toLowerCase().match(/[\p{L}\p{N}_]+/gu));
  const topics = [...words(requests[selected].title)].filter(word =>
    word.length >= 4 && /\p{L}/u.test(word) && !generic.has(word));
  if (!topics.length) return [];

  const matches = topics.map(() => [] as number[]);
  requests.forEach(({ title }, number) => {
    if (number === selected) return;
    const terms = words(title);
    topics.forEach((word, i) => { if (terms.has(word)) matches[i].push(number); });
  });
  // Downweight repeated vocabulary; boilerplate that occurs almost everywhere is not a topic.
  const scores = new Map<number, number>();
  for (const group of matches) {
    if (group.length > Math.max(1, requests.length / 2)) continue;
    for (const n of group) scores.set(n, (scores.get(n) ?? 0) + 1 / group.length);
  }
  return [...scores.keys()].sort((a, b) => scores.get(b)! - scores.get(a)! || Math.abs(a - selected) - Math.abs(b - selected))
    .slice(0, 3).map(number => ({ number, ...requests[number] }));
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
