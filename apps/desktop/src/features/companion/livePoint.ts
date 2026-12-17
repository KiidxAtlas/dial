// A streaming hint needs a complete first line. Do not interpret examples later
// in the answer, or a partial token at the end of a network chunk.
const leading = /^\[\[live-point:(1000|[0-9]{1,3}),(1000|[0-9]{1,3})\]\]\r?\n/;
export function draftPoint(partial: string) {
  return leading.exec(partial)?.[0] ?? '';
}

// A display hint only. Inspect just the longest marker and its surrounding line breaks.
function trailingPoint(reply: string) {
  const tail = reply.slice(-('[[point:1000,1000]]'.length + 3));
  return /(?:^|\n)\[\[point:(1000|[0-9]{1,3}),(1000|[0-9]{1,3})\]\](?:\r?\n)?$/.exec(tail);
}

export function parseLivePoint(reply: string): { x: number; y: number } | null {
  const match = trailingPoint(reply) ?? leading.exec(reply);
  if (!match) return null;
  return { x: Number(match[1]), y: Number(match[2]) };
}

/** Preserve the raw reply for Live. Older sessions use a trailing marker. */
export function withoutLivePoint(reply: string): string {
  const text = reply.replace(leading, '');
  return trailingPoint(text) ? text.slice(0, text.lastIndexOf('[[point:')).trimEnd() : text;
}
