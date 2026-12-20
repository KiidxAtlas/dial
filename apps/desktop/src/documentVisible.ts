import { onScopeDispose, ref } from 'vue';

/** For presentation work only. A visible window still needs updates when unfocused. */
export function useDocumentVisible() {
  if (typeof document === 'undefined') return ref(false);
  const visible = ref(!document.hidden);
  const update = () => { visible.value = !document.hidden; };
  document.addEventListener('visibilitychange', update);
  onScopeDispose(() => document.removeEventListener('visibilitychange', update));
  return visible;
}
