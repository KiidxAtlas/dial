/** The next text to show while a reply streams: `shown` advanced toward `target` by `elapsed` ms.
 *  The pace is at least `MIN_RATE` characters a second and rises with the backlog so that it
 *  clears in about `CATCH_UP` ms (faster once the reply has finished arriving). It stops at the end
 *  of a word, so words appear whole. */
const MIN_RATE = 0.09; // characters per ms
const CATCH_UP = 280;
const CATCH_UP_DONE = 140;

export function paceStep(shown: string, target: string, elapsed: number, streaming: boolean): string {
  if (!target.startsWith(shown)) return target;
  const behind = target.length - shown.length;
  if (behind <= 0) return target;
  const rate = Math.max(MIN_RATE, behind / (streaming ? CATCH_UP : CATCH_UP_DONE));
  let end = shown.length + Math.max(1, Math.round(rate * Math.min(Math.max(elapsed, 0), 64)));
  if (end >= target.length) return target;
  // Finish the word under the cut, and the spacing after it.
  while (end < target.length && !/\s/u.test(target[end])) end++;
  while (end < target.length && /\s/u.test(target[end])) end++;
  // Keep surrogate pairs together.
  if (end < target.length && /[\uDC00-\uDFFF]/.test(target[end])) end++;
  return target.slice(0, end);
}
