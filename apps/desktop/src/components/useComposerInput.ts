import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, watch, type Ref } from "vue";
import type { OpenSnapshot } from "../types";
import type { Draft } from "../draftInput";
import { workspaceFiles, showToast } from "../bridge";
import { engineCall } from "../engineTools";
import { otherChatPrompts, promptHistory } from "../sessionActions";
import { typeIdFor } from "../savedTypes";
import { mention } from "../workspace";
import { sanitizeEditable } from "../macKeys";
import { ui } from "../ui";
import { BASE_MS, EASE } from "../disclosure";
import { connectorBlock, connectorPrompt, mentionable, reviewConnectors, type ConnectorRow } from "../connectors";

export function useComposerInput(
  props: { snap: OpenSnapshot },
  draft: Ref<Draft>,
  input: Ref<HTMLTextAreaElement | null>,
  surface: Ref<HTMLElement | null>,
) {
  function focus() {
    nextTick(() => input.value?.focus());
  }

  // Native field sizing follows wraps (including pane resizes) without a synchronous
  // layout on every keystroke. Older webviews still need a measured height.
  if (!globalThis.CSS?.supports?.('field-sizing', 'content')) {
    function resize() {
      const el = input.value;
      if (!el) return;
      el.style.height = 'auto';
      el.style.height = `${el.scrollHeight}px`; // The CSS max-height caps this even as the window resizes.
    }
    watch(() => draft.value.text, resize, { flush: 'post' });
    let observer: ResizeObserver | undefined;
    onMounted(() => {
      resize();
      if (!input.value || typeof ResizeObserver === 'undefined') return;
      let width: number | undefined;
      observer = new ResizeObserver(([entry]) => {
        if (!entry || entry.contentRect.width === width) return;
        width = entry.contentRect.width;
        resize();
      });
      observer.observe(input.value);
    });
    onUnmounted(() => observer?.disconnect());
  }

  // Ease only the painted edge. Animating layout would resize the transcript on
  // every frame; scaling the editor itself would also move the caret and Stop.
  let surfaceObserver: ResizeObserver | undefined;
  onMounted(() => {
    const el = surface.value;
    if (!el || typeof ResizeObserver === 'undefined' || !el.animate) return;
    const motion = globalThis.matchMedia?.('(prefers-reduced-motion: no-preference)');
    let previous: DOMRectReadOnly | undefined;
    surfaceObserver = new ResizeObserver(([entry]) => {
      if (!entry) return;
      const before = previous;
      previous = entry.contentRect;
      const { width, height } = previous;
      if (!motion?.matches || !before || before.width !== width || !height || before.height === height) return;
      // Bound travel to the prompt's padding, even for a multi-page paste.
      const offset = Math.max(-10, Math.min(10, before.height - height));
      el.animate([{ transform: `scaleY(${1 + offset / height})` }, { transform: 'none' }], {
        duration: BASE_MS, easing: EASE,
      });
    });
    surfaceObserver.observe(el);
  });
  onUnmounted(() => surfaceObserver?.disconnect());

  const selected = ref(0);
  const caret = ref(-1);
  const paths = ref<string[]>([]);
  const searching = ref(false);
  const connectors = ref<string[]>([]);
  const matches = computed(() => {
    const query = token.value?.toLowerCase() ?? "";
    return [
      ...paths.value.map(name => ({ name, connector: false })),
      ...connectors.value.filter(id => id.toLowerCase().includes(query)).slice(0, 5).map(name => ({ name, connector: true })),
    ];
  });
  const mentionOpen = computed(() => searching.value || !!matches.value.length);
  function trackCaret() {
    const el = input.value;
    if (el && sanitizeEditable(el)) draft.value.text = el.value;
    caret.value = el && el.selectionStart === el.selectionEnd ? el.selectionStart : -1;
  }
  const token = computed(() => {
    const text = draft.value.text;
    if (caret.value < 0 || (text[caret.value] && !/\s/.test(text[caret.value]))) return null;
    return /(?:^|\s)@([^\s@`]*)$/.exec(text.slice(0, caret.value))?.[1] ?? null;
  });
  // Fetch once per mention, independently of file search. Append results so a late
  // reply cannot change the keyboard selection of a file.
  watch([() => token.value !== null, draft, () => props.snap.workspace.root, () => props.snap.sessionId,
    () => props.snap.engineId, () => props.snap.connection.state, () => ui.settingsOpen],
    ([active, , root, sessionId, engineId, state, settings], _, cleanup) => {
      connectors.value = [];
      if (!active || settings || state !== "live") return;
      let current = true;
      cleanup(() => { current = false; });
      const scope = { sessionId, engineId };
      void engineCall<{ mcp?: ConnectorRow[] }>("list_extensions", {}, root, scope).then(async result => {
        if (!current) return;
        const rows = (result.mcp ?? []).filter(mentionable);
        const review = rows.some(row => row.deny_selector) ? await reviewConnectors(root, scope) : null;
        if (current) connectors.value = rows.filter(row => !connectorBlock(row, review)).map(row => row.id);
      }).catch(() => { /* File mentions still work when extensions are unavailable. */ });
    });
  // Batch the text and caret changes from a single keystroke. While refining a
  // query keep the old menu in place, but never let it complete the new token.
  watch([token, draft, () => props.snap.workspace.root], ([query, target, root], [, oldTarget, oldRoot], cleanup) => {
    if (query === null || target !== oldTarget || root !== oldRoot) paths.value = [];
    selected.value = 0;
    searching.value = query !== null;
    if (query === null) return;
    let current = true;
    const timer = setTimeout(async () => {
      try {
        const found = await workspaceFiles.search(query, 8);
        if (current) paths.value = found;
      } catch (e) {
        if (current) {
          paths.value = [];
          showToast(`File search failed: ${e}`);
        }
      } finally {
        if (current) searching.value = false;
      }
    }, 150);
    cleanup(() => { current = false; clearTimeout(timer); });
  });
  function pickMention(index: number) {
    const match = matches.value[index];
    if (searching.value || token.value === null || !match) return;
    const start = caret.value - token.value.length - 1;
    const insert = match.connector ? connectorPrompt(match.name, start > 0) : mention(match.name) + " ";
    draft.value.text = draft.value.text.slice(0, start) + insert + draft.value.text.slice(caret.value);
    caret.value = -1;
    nextTick(() => { input.value?.focus(); input.value?.setSelectionRange(start + insert.length, start + insert.length); });
  }

  /** Position in the earlier prompts (0 = newest) while ↑/↓ browses them, else -1. */
  const historyAt = ref(-1);
  /** A new chat has no prompts of its own, so ↑ recalls the project's other chats, read on first use. */
  const borrowed = shallowRef<{ key: string; prompts: string[] | null } | null>(null);
  const borrowKey = computed(() => {
    const { snap } = props;
    const own = snap.historyLoading || promptHistory(snap).length > 0;
    if (own || typeIdFor(snap.sessionId) || (snap.sessionId && snap.sessionId === snap.collabSessionId)) return null;
    return JSON.stringify([snap.workspace.root, snap.sessionId, snap.engineId]);
  });
  const history = computed(() => {
    if (!borrowKey.value) return promptHistory(props.snap);
    return borrowed.value?.key === borrowKey.value ? borrowed.value.prompts ?? [] : [];
  });
  /** Read the other chats' prompts once per new chat, then show the newest if the box is still empty. */
  async function borrowPrompts(key: string) {
    const target = draft.value;
    const request = { key, prompts: null };
    borrowed.value = request;
    const prompts = await otherChatPrompts(props.snap);
    if (borrowed.value !== request) return;
    // Nothing to recall yet: a later ↑ may ask again.
    borrowed.value = prompts.length ? { key, prompts } : null;
    if (borrowKey.value === key && draft.value === target && !target.text && !target.attachments.length && historyAt.value < 0) showRecalled(0);
  }
  /** Browsing starts from an empty box and continues while the recalled text is untouched. */
  function browsable() {
    const text = draft.value.text;
    return historyAt.value < 0 ? !text : text === history.value[historyAt.value];
  }
  function recall(step: 1 | -1, event: KeyboardEvent) {
    const key = borrowKey.value;
    if (step > 0 && key && borrowed.value?.key !== key) return void borrowPrompts(key);
    const next = historyAt.value + step;
    if (next < -1 || next >= history.value.length || (step < 0 && historyAt.value < 0)) return;
    event.preventDefault();
    showRecalled(next);
  }
  function showRecalled(at: number) {
    if (at >= history.value.length) return;
    historyAt.value = at;
    const text = at < 0 ? "" : history.value[at];
    draft.value.text = text;
    nextTick(() => input.value?.setSelectionRange(text.length, text.length));
  }
  watch(() => draft.value.text, (text) => {
    if (historyAt.value >= 0 && text !== history.value[historyAt.value]) historyAt.value = -1;
  });
  watch(draft, () => (historyAt.value = -1));

  return { focus, trackCaret, selected, caret, matches, searching, mentionOpen, pickMention, browsable, recall };
}
