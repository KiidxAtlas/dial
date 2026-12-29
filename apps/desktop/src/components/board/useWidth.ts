import { ref } from 'vue';

/** The width an element has now, so a drawing keeps its text readable instead of scaling it.
 *  Bind `observe` as the element's template ref. */
export function useWidth(initial = 400) {
  const width = ref(initial);
  let observer: ResizeObserver | undefined, watched: unknown;
  function observe(el: unknown) {
    if (el === watched) return;
    observer?.disconnect();
    watched = el;
    if (!(el instanceof HTMLElement)) return;
    observer = new ResizeObserver(([entry]) => { if (entry.contentRect.width) width.value = Math.min(520, Math.max(260, Math.floor(entry.contentRect.width))); });
    observer.observe(el);
  }
  return { width, observe };
}
