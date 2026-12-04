import type { ObjectDirective } from 'vue';

/** How long one word takes to fade in, and the delay between the words of one update. */
const duration = 340;
const stagger = 18;
/** Longest spread of a single update, so a burst never lags far behind the text. */
const maxSpread = 160;
const maxFragment = 12_000;
const maxDelta = 2_000;
type Reveal = { from: number; to: number; started: number };
type Fragment = { html: string; streaming?: boolean };
const fragments = new WeakMap<HTMLElement, { text: string; reveals: Reveal[] }>();

function reveal(el: HTMLElement, { value, oldValue }: { value: Fragment; oldValue?: Fragment | null }) {
  if (!value.streaming || value.html.length > maxFragment || window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
    fragments.delete(el);
    // A reply can settle into the same HTML it streamed as; drop the reveal spans it still holds.
    if (el.querySelector('.stream-reveal')) el.innerHTML = value.html;
    return;
  }
  if (value.html === oldValue?.html || el.querySelector('pre, table')) return;

  // Vue replaces the changed fragment's HTML. Track visible offsets, not source offsets:
  // Markdown delimiters, HTML entities and the renderer's trailing newline aren't new text.
  const previous = fragments.get(el);
  const text = (el.textContent ?? '').trimEnd();
  const before = previous?.text ?? '';
  const appended = text.startsWith(before);
  const now = performance.now();
  const reveals = appended ? (previous?.reveals ?? []).filter(chunk => now - chunk.started < duration) : [];
  fragments.set(el, { text, reveals });
  if (appended && text.length - before.length <= maxDelta) {
    // Each word of the new text fades in a little after the one before it.
    const added = text.slice(before.length);
    const words = [...added.matchAll(/\S+/gu)];
    const gap = words.length > 1 ? Math.min(stagger, maxSpread / (words.length - 1)) : 0;
    words.forEach((word, n) => {
      const from = before.length + word.index!;
      reveals.push({ from, to: from + word[0].length, started: now + n * gap });
    });
  }
  if (!reveals.length) return;

  const doc = el.ownerDocument;
  const walker = doc.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  let offset = 0;
  for (let node = walker.nextNode() as Text | null; node;) {
    const next = walker.nextNode() as Text | null;
    const end = offset + node.length;
    let at = 0;
    let fragment: DocumentFragment | undefined;
    for (const chunk of reveals) {
      if (chunk.to <= offset || chunk.from >= end) continue;
      const from = Math.max(0, chunk.from - offset);
      const to = Math.min(node.length, chunk.to - offset);
      fragment ??= doc.createDocumentFragment();
      if (at < from) fragment.append(node.data.slice(at, from));
      const span = doc.createElement('span');
      span.className = 'stream-reveal';
      span.style.setProperty('--stream-duration', `${duration}ms`);
      // Rebuilt spans continue at their original age instead of blinking with each update.
      span.style.animationDelay = `${chunk.started - now}ms`;
      span.textContent = node.data.slice(from, to);
      fragment.append(span);
      at = to;
    }
    if (fragment) {
      if (at < node.length) fragment.append(node.data.slice(at));
      node.replaceWith(fragment);
    }
    offset = end;
    node = next;
  }
}

export const vStreamReveal: ObjectDirective<HTMLElement, Fragment> = { mounted: reveal, updated: reveal };
