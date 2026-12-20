// Shared rules for motion that starts on its own in the transcript: only while the thing is on
// screen, and never when the system asks to reduce motion.
import { computed, onBeforeUnmount, ref, watch, type Ref } from "vue";
import { appearance } from './appearance';

const query = typeof matchMedia === "function" ? matchMedia("(prefers-reduced-motion: reduce)") : null;

const systemReduced = ref(!!query?.matches);
query?.addEventListener('change', () => { systemReduced.value = query.matches; });
export const motionReduced = computed(() => systemReduced.value || appearance.economy);
const foreground = ref(typeof document === 'undefined' || !document.hidden);
if (typeof document !== 'undefined') {
  document.addEventListener('visibilitychange', () => { foreground.value = !document.hidden; });
}

/**
 * Whether `target` is visible in the foreground window. By default discount the bottom fifth
 * for autoplay; use a zero margin for content the reader may explicitly start at the edge.
 */
export function useOnScreen(target: Ref<HTMLElement | null>, rootMargin = '0px 0px -20% 0px'): Ref<boolean> {
  const visible = ref(false);
  let observer: IntersectionObserver | null = null;
  watch(target, (el) => {
    observer?.disconnect();
    observer = null;
    visible.value = !!el && typeof IntersectionObserver !== 'function';
    if (!el || typeof IntersectionObserver !== 'function') return;
    observer = new IntersectionObserver((entries, source) => {
      if (source !== observer) return;
      visible.value = entries[entries.length - 1].isIntersecting;
    }, { rootMargin });
    observer.observe(el);
  }, { immediate: true, flush: "post" });
  onBeforeUnmount(() => observer?.disconnect());
  return computed(() => foreground.value && visible.value);
}

/** Preserve transcript scroll geometry when an offscreen GIF is removed to suspend playback. */
export function useAnimationPlaceholder() {
  const height = ref(0);
  function rememberSize(event: Event) {
    height.value = (event.target as HTMLImageElement).offsetHeight;
  }
  return { height, rememberSize };
}
