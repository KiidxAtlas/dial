// Shared rules for motion that starts on its own in the transcript: only while the thing is on
// screen, and never when the system asks to reduce motion.
import { onBeforeUnmount, ref, watch, type Ref } from "vue";

const query = typeof matchMedia === "function" ? matchMedia("(prefers-reduced-motion: reduce)") : null;

/** The system's "reduce motion" setting, kept current. */
export const motionReduced = ref(!!query?.matches);
query?.addEventListener("change", (event) => { motionReduced.value = event.matches; });

/**
 * Whether `target` is on screen: at least partly inside the viewport, above its bottom fifth, so
 * something just peeking in at the bottom edge does not count yet. Follows the element while the
 * calling component is mounted.
 */
export function useOnScreen(target: Ref<HTMLElement | null>): Ref<boolean> {
  const visible = ref(false);
  let observer: IntersectionObserver | null = null;
  watch(target, (el) => {
    observer?.disconnect();
    observer = null;
    visible.value = false;
    if (!el || typeof IntersectionObserver !== "function") return;
    observer = new IntersectionObserver((entries) => {
      visible.value = entries[entries.length - 1].isIntersecting;
    }, { rootMargin: "0px 0px -20% 0px" });
    observer.observe(el);
  }, { immediate: true, flush: "post" });
  onBeforeUnmount(() => observer?.disconnect());
  return visible;
}
