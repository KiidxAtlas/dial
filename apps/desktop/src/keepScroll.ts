// Remembers how far a panel's list was scrolled, per project or chat.
import type { Directive } from 'vue';
import { projectPref, setProjectPref } from './workspace';

interface Kept { key: string; timer: number; stop: () => void; onScroll: () => void }
const kept = new WeakMap<HTMLElement, Kept>();

function flush(el: HTMLElement, state: Kept) {
  if (!state.timer) return;
  clearTimeout(state.timer);
  state.timer = 0;
  setProjectPref('scroll', state.key, Math.round(el.scrollTop));
}

/** Lists fill in after they mount, so keep aiming until the place exists or the person scrolls. */
function restore(el: HTMLElement, key: string): () => void {
  const target = projectPref<unknown>('scroll', key);
  el.scrollTop = 0;
  if (typeof target !== 'number' || !(target > 0)) return () => {};
  const aim = () => { el.scrollTop = target; if (Math.abs(el.scrollTop - target) <= 1) stop(); };
  const observer = new MutationObserver(aim);
  const timer = window.setTimeout(() => stop(), 5000);
  function stop() {
    observer.disconnect();
    clearTimeout(timer);
    el.removeEventListener('wheel', stop);
    el.removeEventListener('pointerdown', stop);
    el.removeEventListener('keydown', stop);
  }
  observer.observe(el, { childList: true, subtree: true });
  el.addEventListener('wheel', stop, { passive: true });
  el.addEventListener('pointerdown', stop, { passive: true });
  el.addEventListener('keydown', stop);
  aim();
  return stop;
}

function attach(el: HTMLElement, key: string | null) {
  if (!key) return;
  const state: Kept = { key, timer: 0, stop: () => {}, onScroll: () => {
    // A hidden panel reports zero; that is not where the person left it.
    if (!el.offsetHeight) return;
    clearTimeout(state.timer);
    state.timer = window.setTimeout(() => flush(el, state), 200);
  } };
  kept.set(el, state);
  state.stop = restore(el, key);
  el.addEventListener('scroll', state.onScroll, { passive: true });
}
function detach(el: HTMLElement) {
  const state = kept.get(el);
  if (!state) return;
  state.stop();
  flush(el, state);
  el.removeEventListener('scroll', state.onScroll);
  kept.delete(el);
}

/** `v-keep-scroll="key"`; a null key remembers nothing. */
export const vKeepScroll: Directive<HTMLElement, string | null> = {
  mounted: (el, { value }) => attach(el, value),
  updated: (el, { value, oldValue }) => { if (value !== oldValue) { detach(el); attach(el, value); } },
  beforeUnmount: detach,
};
