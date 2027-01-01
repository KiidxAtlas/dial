// Height motion shared by everything that opens and closes in the transcript, so rows below glide
// both ways. Reveal.vue covers `v-if` content; this file covers native <details>, clamped text and
// groups of blocks that cannot share a wrapper.
import { nextTick } from 'vue';
import { motionReduced } from './autoplay';

// The same curves and times as --ease, --move and the --dur tokens in styles.css.
export const EASE = 'cubic-bezier(0.2, 0.8, 0.2, 1)';
export const FAST_MS = 100;
export const BASE_MS = 140;
export const SLOW_MS = 200;
/** For boxes changing size: starts gently, so rows below ease into the move. */
export const MOVE = 'cubic-bezier(0.45, 0.05, 0.15, 1)';
export const SHUT = { height: '0px', marginTop: '0px', marginBottom: '0px', paddingTop: '0px', paddingBottom: '0px', opacity: 0 };

/** Tall content takes longer, so rows below never race past. */
export const openMs = (height: number) => Math.round(Math.min(320, 220 + height * 0.25));
export const closeMs = (height: number) => Math.round(openMs(height) * 0.9);
export const still = (el: Element) => motionReduced.value || typeof el.animate !== 'function';

/** The box as it is now, including any height animation in progress. */
export function shape(el: HTMLElement) {
  const { marginTop, marginBottom, paddingTop, paddingBottom, opacity } = getComputedStyle(el);
  return { height: `${el.getBoundingClientRect().height}px`, marginTop, marginBottom, paddingTop, paddingBottom, opacity: Number(opacity) };
}
/** Clip vertically only: marks and focus rings may hang outside the inline edges. */
export function clip(el: HTMLElement, on: boolean) {
  el.style.overflowY = on ? 'clip' : '';
  el.style.boxSizing = on ? 'border-box' : '';
}

const gliding = new WeakMap<HTMLElement, Animation>();
function glide(el: HTMLElement, from: number, to: number, done?: () => void) {
  gliding.get(el)?.cancel();
  clip(el, true);
  const motion = el.animate(
    // A clamp's max-height would otherwise cut the animated height short.
    [{ height: `${from}px`, maxHeight: 'none' }, { height: `${to}px`, maxHeight: 'none' }],
    { duration: (to > from ? openMs : closeMs)(Math.abs(to - from)), easing: MOVE, fill: 'forwards' },
  );
  gliding.set(el, motion);
  motion.onfinish = () => {
    gliding.delete(el);
    done?.();
    clip(el, false);
    motion.cancel();
  };
}

/** Apply a state change that resizes `el`, and move between the two heights. */
export async function resize(el: HTMLElement | null | undefined, change: () => void) {
  if (!el || still(el)) return change();
  const from = el.getBoundingClientRect().height;
  change();
  await nextTick();
  if (!el.isConnected) return;
  gliding.get(el)?.cancel();
  const to = el.getBoundingClientRect().height;
  if (Math.abs(to - from) >= 1) glide(el, from, to);
  else clip(el, false);
}

/**
 * Click handler for a container: animates any native <details> toggled inside it. `open` has to stay
 * set until the content has gone, so `data-closing` marks the way down for chevrons.
 */
export async function animateDetails(event: MouseEvent) {
  if (event.defaultPrevented || !(event.target instanceof Element)) return;
  const summary = event.target.closest('summary');
  const details = summary?.parentElement;
  if (!(details instanceof HTMLDetailsElement) || still(details)) return;
  if (event.target.closest('a, button, input, select, textarea')) return;
  event.preventDefault();
  const from = details.getBoundingClientRect().height;
  gliding.get(details)?.cancel();
  gliding.delete(details);
  clip(details, false);
  if (details.open && !('closing' in details.dataset)) {
    details.open = false;
    const to = details.getBoundingClientRect().height;
    details.open = true;
    details.dataset.closing = '';
    glide(details, from, to, () => {
      details.open = false;
      delete details.dataset.closing;
    });
  } else {
    delete details.dataset.closing;
    details.open = true;
    // Content may be drawn only once the disclosure opens.
    await nextTick();
    if (details.isConnected) glide(details, from, details.getBoundingClientRect().height);
  }
}

/**
 * Open or close several sibling blocks as one. Only what fits on screen moves: a long section would
 * otherwise race past, or leave the content below it out of sight until the last moment.
 * Returns a function that stops where it is.
 */
export function moveBlocks(blocks: HTMLElement[], opening: boolean, done: () => void): () => void {
  const first = blocks[0]?.getBoundingClientRect().top ?? 0;
  let moved = 0;
  const plans = blocks.map(el => {
    const { top, height } = el.getBoundingClientRect();
    const seen = Math.max(0, Math.min(height, innerHeight - Math.max(top, first)));
    moved += seen;
    return { el, full: seen ? { ...shape(el), height: `${seen}px` } : SHUT };
  });
  const duration = (opening ? openMs : closeMs)(moved);
  const motions = plans.map(({ el, full }) => {
    clip(el, true);
    return el.animate(opening ? [SHUT, full] : [full, SHUT], { duration, easing: MOVE, fill: 'forwards' });
  });
  const stop = () => {
    motions.forEach(motion => motion.cancel());
    blocks.forEach(el => clip(el, false));
  };
  if (motions.length) motions[0].onfinish = () => { done(); void nextTick(stop); };
  else done();
  return stop;
}
