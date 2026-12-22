import type { ObjectDirective } from 'vue';
import { revealGroups } from './streamPace';
import { motionReduced } from './autoplay';

const duration = 180;
const maxFragment = 12_000;
type Reveal = { from: number; to: number; started: number };
type Fragment = { html: string; streaming?: boolean };
const fragments = new WeakMap<HTMLElement, { text: string; reveals: Reveal[] }>();

function reveal(el: HTMLElement, { value, oldValue }: { value: Fragment; oldValue?: Fragment | null }) {
  const previous = fragments.get(el);
  if (!value.streaming || value.html.length > maxFragment || motionReduced.value || el.querySelector('pre, table')) {
    fragments.delete(el);
    // Keep the reader's selection intact when the live edge moves to a new block.
    if (previous && value.html === oldValue?.html) {
      const selected = el.ownerDocument.getSelection()?.containsNode(el, true);
      for (const span of el.querySelectorAll('.stream-reveal')) {
        if (selected) {
          span.removeAttribute('class');
          span.removeAttribute('style');
        } else span.replaceWith(...span.childNodes);
      }
    }
    return;
  }
  if (previous && value.html === oldValue?.html) return;

  // Vue replaces the changed fragment's HTML. Track visible offsets, not source offsets:
  // Markdown delimiters, HTML entities and the renderer's trailing newline aren't new text.
  const text = (el.textContent ?? '').trimEnd();
  const before = previous?.text ?? '';
  const appended = text.startsWith(before);
  const now = performance.now();
  const reveals = appended ? (previous?.reveals ?? []).filter(chunk => now - chunk.started < duration) : [];
  // An existing block may become the tail again after a rewrite. Establish its
  // baseline without replaying the text that was already on screen.
  if (previous || !oldValue) reveals.push(...revealGroups(before, text, now, reveals.at(-1)?.started));
  fragments.set(el, { text, reveals });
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
