/** Pace the visual emphasis, never the text itself. Keep short updates word-sized,
 * then group a burst into phrases and bound both the span count and the stagger. */
export function revealGroups(before: string, text: string, now: number, lastStart = now) {
  if (text.length - before.length > 2000 || !text.startsWith(before)) return [];
  const words = [...text.slice(before.length).matchAll(/\S+/gu)];
  const size = words.length <= 3 ? 1 : Math.max(3, Math.ceil(words.length / 12));
  // A second frame can arrive during the previous stagger. Keep the visible
  // reading order, compressing the next phrase instead of building a queue.
  const start = Math.max(now, Math.min(lastStart, now + 80));
  const step = Math.min(18, (now + 80 - start) / Math.max(1, Math.ceil(words.length / size) - 1));
  const groups = [];
  for (let i = 0; i < words.length; i += size) {
    const last = words[Math.min(i + size, words.length) - 1];
    groups.push({
      from: before.length + words[i].index!,
      to: before.length + last.index! + last[0].length,
      started: start + groups.length * step,
    });
  }
  return groups;
}
