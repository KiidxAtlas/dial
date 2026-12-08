<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { conversationFindOpen } from "../commands";
import { entryKey, focusComposer, toggle, ui } from "../ui";
import { engine, showToast, workspaceChange } from "../bridge";
import { workspaceGitApi } from "../workspaceGitApi";
import { queuedRefresh } from "../queuedRefresh";
import type { GitStatusView } from "../workspaceGit";
import { engineCall } from "../engineTools";
import { canCompact, canRetry, canUndo, copyText, editFromHere, editLastPrompt, promptOccurrence, regenerateBlocker, regenerateLast, sentImagesFor } from '../sessionActions';
import { draftFor } from "../drafts";
import { isLongPrompt, withQuote } from "../quote";
import type { OpenSnapshot } from "../types";
import Markdown from "./Markdown.vue";
import ToolRun from "./ToolRun.vue";
import ReasoningDisclosure from './ReasoningDisclosure.vue';
import EmptyState from "./EmptyState.vue";
import Icon from "./Icon.vue";
import { pendingSave, saveMenu } from "../savedTypes";
import WorkingIndicator from "./WorkingIndicator.vue";
import { keepReviews, turnReviews, type Review } from "../turnReview";
import RecordedTurns from './RecordedTurns.vue';
import TurnSummary from "./TurnSummary.vue";
import { bookkeeping, keepRuns, keepSpoken, phaseOf, spokenLines, toolRuns, type ToolRun as Run } from "../toolFolds";
import { cacheHitState, formatLastInference, turnProgress } from "../turnProgress";
import { findOccurrences, transcriptCandidates } from '../chatFind';
import FindText from './FindText.vue';
import { viewAttachment } from '../imageViewer';
import { identityTurnsFor, openIdentityEditor, identities } from "../identities";
import { identityMarks, identityNames, type TurnSource } from "../identityTurns";
import { HISTORY_BATCH, readingOffsetChange, rememberScroll, savedAnchor, savedScroll, scrollKey, type ScrollAnchor } from "../chatScroll";
import { chatMoveProposal } from '../chatMoveProposal';
import { moveChatToProject } from '../sessionActions';
import WorkedFor from './WorkedFor.vue';
import PlanCard from './PlanCard.vue';
import { recordTurnDuration, turnDuration, workFolds as foldWork, workLabel, type WorkFold } from '../workFolds';
import TranscriptMedia from './TranscriptMedia.vue';
import { recordingPrompt } from '../recordingPrompt';

const props = defineProps<{ snap: OpenSnapshot }>();
const recordings = new WeakMap<Extract<OpenSnapshot['entries'][number], { kind: 'user' }>, ReturnType<typeof recordingPrompt>>();
function recordingFor(entry: Extract<OpenSnapshot['entries'][number], { kind: 'user' }>) {
  if (!recordings.has(entry)) recordings.set(entry, recordingPrompt(entry.text));
  return recordings.get(entry);
}
function captionFor(entry: Extract<OpenSnapshot['entries'][number], { kind: 'user' }>) {
  return recordingFor(entry)?.caption ?? entry.text;
}
const recorded = ref<InstanceType<typeof RecordedTurns> | null>(null);
// Folds/receipts depend on row kinds, tools, received messages, notices and the notes between
// calls, not on the contents of the answer that is streaming at the end. The bridge shares
// unchanged rows. Reuse the grouping input instead of rebuilding every run and handing every
// historical ToolRun new props while only the last answer grows.
const folds = (kind: string) => kind === 'tool' || kind === 'received' || kind === 'notice';
const grouping = computed<OpenSnapshot['entries']>((previous) => {
  const entries = props.snap.entries;
  return previous?.length === entries.length && entries.every((e, i) => e === previous[i] || (!folds(e.kind) && e.kind === previous[i].kind && (e.kind !== 'assistant' || i === entries.length - 1))) ? previous : entries;
});
// Runs and reviews that did not change keep their objects, so a new entry redraws only its own.
const reviews = computed<Map<number, Review[]>>((previous) => keepReviews(previous, turnReviews(grouping.value, props.snap.turnRunning, props.snap.turnFiles, props.snap.workspace.root)));
/** Git status for the project, so each turn card can say which of its files no longer differ, as
 *  the Changes panel does. Refreshed when a turn ends and when files change; null outside git. */
const gitView = ref<GitStatusView | null>(null);
let gitRequest = 0;
const queueGitView = queuedRefresh();
function loadGitView() {
  const root = props.snap.workspace.root, id = ++gitRequest;
  const current = () => id === gitRequest && root === props.snap.workspace.root;
  return queueGitView(async () => {
    if (!current() || props.snap.turnRunning) return;
    const view = root ? await workspaceGitApi.status(root).catch(() => null) : null;
    if (current()) gitView.value = view?.repo || view?.nestedRepos?.length ? view : null;
  });
}
watch([() => props.snap.workspace.root, () => props.snap.turnRunning, () => (props.snap.changes ?? []).map((c) => c.revision).join()], ([, running]) => {
  if (!running) void loadGitView();
}, { immediate: true });
watch(workspaceChange, ({ root }) => {
  if (!props.snap.turnRunning && root === props.snap.workspace.root) void loadGitView();
});
function forkAt(index: number, prompt: string) {
  const snap = props.snap;
  if (!snap.sessionId) return;
  const { occurrence, matches } = promptOccurrence(snap.entries, index);
  void engine.forkBefore(snap, prompt, occurrence, matches);
}
function evidence(index: number, key: string) {
  pinned.value = false;
  ui.expanded.add(key);
  const fold = foldOf.value.get(index);
  if (fold) ui.expanded.add(foldKey(fold));
  revealEntry(index);
}
function chooseCheckpoint(path: string) {
  recorded.value?.chooseCheckpoint(path);
}
const requestedStart = ref(Infinity);
/** Bring the destination into the rendered history before aligning it. */
let revealVersion = 0;
function revealEntry(index: number, kind: 'row' | 'occurrence' | 'prompt' = 'row') {
  const version = ++revealVersion;
  showFrom(index);
  const align = () => {
    if (version !== revealVersion) return;
    const row = scroller.value?.querySelector<HTMLElement>(`[data-entry="${index}"]`);
    const target = kind === 'occurrence' ? row?.querySelector('.find-current') ?? row : row;
    target?.scrollIntoView({ block: kind === 'prompt' ? 'start' : 'center', inline: 'nearest' });
  };
  void nextTick(() => { align(); requestAnimationFrame(() => requestAnimationFrame(align)); });
}

const scroller = ref<HTMLElement | null>(null);
/** Follow new output only while the reader is at the bottom. */
const pinned = ref(true);
const searchInput = ref<HTMLInputElement | null>(null);
const query = ref("");
/** What is searched for: `query` at once in a short conversation, and after a pause in typing in
 * a long one, where each new list of matches redraws many rows. */
const term = ref("");
const FIND_PAUSE_ENTRIES = 200;
let termTimer: ReturnType<typeof setTimeout> | undefined;
watch(query, (q) => {
  clearTimeout(termTimer);
  if (!q.trim() || props.snap.entries.length < FIND_PAUSE_ENTRIES) term.value = q;
  else termTimer = setTimeout(() => (term.value = q), 120);
}, { flush: 'sync' });
onBeforeUnmount(() => clearTimeout(termTimer));
const activeMatch = ref(-1);
const transcriptMatch = ref(-1);
const transcriptHit = computed(() => {
  const hit = ui.transcriptJump;
  return hit?.root === props.snap.workspace.root && hit.session_id === props.snap.sessionId ? hit : null;
});

const candidates = computed(() => transcriptHit.value && !props.snap.historyLoading ? transcriptCandidates(props.snap.entries, transcriptHit.value) : []);
function visitCandidate(index: number) {
  transcriptMatch.value = index;
  pinned.value = false;
  revealEntry(index);
}
watch([transcriptHit, candidates], ([hit, rows], old) => {
  if (hit === old?.[0] && rows.includes(transcriptMatch.value)) return;
  transcriptMatch.value = -1;
  if (rows.length === 1) visitCandidate(rows[0]);
}, { flush: 'post', immediate: true });
function nextCandidate() {
  const rows = candidates.value;
  if (rows.length) visitCandidate(rows[(rows.indexOf(transcriptMatch.value) + 1) % rows.length]);
}
const matches = computed(() => conversationFindOpen.value ? findOccurrences(props.snap.entries, term.value) : []);
const current = computed(() => matches.value[activeMatch.value]);
const matchNumber = computed(() => current.value ? activeMatch.value + 1 : 0);

function showMatch(index: number) {
  activeMatch.value = index;
  if (!current.value) return;
  pinned.value = false;
  revealEntry(current.value.entry, 'occurrence');
}

function stepMatch(step: number) {
  if (term.value !== query.value) {
    // Enter before the pause ended: search now; the first match shows as the list changes.
    clearTimeout(termTimer);
    term.value = query.value;
    return;
  }
  const list = matches.value;
  if (list.length) showMatch((activeMatch.value + step + list.length) % list.length);
}

function closeFind() {
  conversationFindOpen.value = false;
  if (searchInput.value?.parentElement?.contains(document.activeElement)) scroller.value?.focus({ preventScroll: true });
  onScroll();
}

function findKey(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || ui.settingsOpen || ui.menu || ui.paletteOpen || ui.shortcutsOpen || ui.modelPickerOpen) return;
  if (event.target instanceof Element && event.target.closest(".xterm")) return;
  const mod = props.snap.platform === 'macos' ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (mod && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "f" && !empty.value) {
    event.preventDefault();
    conversationFindOpen.value = true;
    nextTick(() => { searchInput.value?.focus(); searchInput.value?.select(); });
  } else if (mod && event.altKey && !event.shiftKey && (event.key === "ArrowUp" || event.key === "ArrowDown") && !empty.value) {
    event.preventDefault();
    stepPrompt(event.key === "ArrowUp" ? -1 : 1);
  }
}

/** Scroll to the previous or next prompt you sent, relative to the top of the view. */
function stepPrompt(step: 1 | -1) {
  const el = scroller.value;
  if (!el) return;
  const top = el.getBoundingClientRect().top + 8;
  const rows = [...el.querySelectorAll<HTMLElement>(".row.k-user")];
  const target = step < 0
    ? rows.filter((row) => row.getBoundingClientRect().top < top - 4).at(-1)
    : rows.find((row) => row.getBoundingClientRect().top > top + 4);
  if (!target) {
    if (step < 0) {
      for (let i = firstEntry.value - 1; i >= 0; i--) {
        if (props.snap.entries[i].kind !== 'user') continue;
        pinned.value = false;
        revealEntry(i, 'prompt');
        break;
      }
    }
    if (step > 0) jumpToEnd();
    return;
  }
  pinned.value = false;
  revealEntry(Number(target.dataset.entry), 'prompt');
  target.classList.remove("flash");
  void target.offsetWidth;
  target.classList.add("flash");
}

// ── Quoting into the prompt box, or saving the selection to a type ──
function quote(text: string) {
  const draft = draftFor(props.snap);
  draft.text = withQuote(draft.text, text);
  window.getSelection()?.removeAllRanges();
  selection.value = null;
  focusComposer();
}
/** Offer the selected text to a type, as the Save under an answer does for the whole answer. */
function saveSelection(event: MouseEvent, text: string) {
  // At the pointer: the selection's buttons go away once the menu is open.
  saveMenu(event, pendingSave(text, [], props.snap.workspace.root, props.snap.sessionId));
  window.getSelection()?.removeAllRanges();
  selection.value = null;
}
/** Selected conversation text, with where to show its Quote and Save buttons (window coordinates). */
const selection = ref<{ text: string; x: number; y: number } | null>(null);
function onSelect() {
  // After the click lands, so a click that clears the selection hides the button.
  setTimeout(() => {
    const sel = window.getSelection();
    const text = sel?.toString() ?? "";
    const node = sel?.anchorNode instanceof Element ? sel.anchorNode : sel?.anchorNode?.parentElement;
    if (!sel || sel.isCollapsed || !text.trim() || !node?.closest(".row.k-user, .row.k-assistant, .row .spoken, .received-detail") || !scroller.value?.contains(node)) {
      selection.value = null;
      return;
    }
    const rect = sel.getRangeAt(0).getBoundingClientRect();
    selection.value = { text, x: rect.left + rect.width / 2, y: rect.top };
  });
}

onMounted(() => {
  window.addEventListener("keydown", findKey);
  document.addEventListener("selectionchange", onSelectionChange);
  window.addEventListener('pagehide', saveReadingPosition);
});
function onSelectionChange() {
  if (selection.value && window.getSelection()?.isCollapsed) selection.value = null;
}
onBeforeUnmount(() => {
  window.removeEventListener("keydown", findKey);
  window.removeEventListener('pagehide', saveReadingPosition);
  saveReadingPosition();
  revealVersion++;
  document.removeEventListener("selectionchange", onSelectionChange);
  conversationFindOpen.value = false;
});
watch(searchInput, (el) => el?.focus());
watch([term, matches], ([q, list], [old]) => {
  if (q !== old || activeMatch.value < 0 || activeMatch.value >= list.length) showMatch(list.length ? 0 : -1);
}, { flush: 'post' });

const empty = computed(() => props.snap.entries.length === 0 && !props.snap.turnRunning);
const progressState = computed(() => turnProgress(props.snap));
const elapsedSecs = ref<number>();
watch([() => props.snap.turnRunning && !progressState.value?.waiting, () => props.snap.turnStartedAtMs], ([show, started], _, onCleanup) => {
  elapsedSecs.value = undefined;
  if (!show || started == null) return;
  const tick = () => { elapsedSecs.value = Math.max(0, (Date.now() - started) / 1000); };
  tick();
  const timer = setInterval(tick, 1000);
  onCleanup(() => clearInterval(timer));
}, { immediate: true });
const progress = computed(() => progressState.value?.showElapsed
  ? turnProgress(props.snap, elapsedSecs.value)
  : progressState.value);
/** The engine is gone: calls it was running will not finish, so they show as interrupted. */
const stalled = computed(() => props.snap.connection.state === "failed" || props.snap.connection.state === "ended");
/** The indicator names what the running call does ("Reading…", "Editing…") rather than "Running a tool…". */
const progressLabel = computed(() => {
  const p = progress.value;
  return p?.tool ? `${phaseOf(p.tool)}…` : p?.label ?? "";
});

/** Last seen scroll position, to tell scrolling up from scrolling down. */
let lastTop = 0;
function onScroll() {
  const el = scroller.value;
  // Preview and initial layout scroll events do not describe the reader's position in
  // the full conversation. In particular, a short preview can look pinned at its end.
  if (!el || props.snap.historyLoading || restoreTop !== null) return;
  const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
  // At the end: follow. Moving up: the reader is leaving, even within a few lines of the end
  // (otherwise the next streamed update snaps them straight back down). Moving down near the
  // end: follow again. Moving down further up (a smooth jump to the end) keeps the current state.
  if (distance <= 2) pinned.value = true;
  else if (el.scrollTop < lastTop - 1) pinned.value = false;
  else if (el.scrollTop > lastTop && distance < 48) pinned.value = true;
  lastTop = el.scrollTop;
  if (pinned.value) seen.value = props.snap.entries.length;
  if (selection.value) selection.value = null;
  if (!pinned.value || savedScroll(positionKey.value) !== null) {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(saveReadingPosition, 200);
  }
}
/** Scrolling up by wheel, trackpad or keys stops following at once, before the scroll lands, so a
 * streamed update arriving meanwhile does not pull the view back to the end. */
function onWheel(event: WheelEvent) {
  if (!event.deltaY) return;
  revealVersion++; // A pending second centering pass must yield to the reader.
  const inner = event.target instanceof Element && event.target.closest<HTMLElement>('.code-viewport, .search-block pre');
  if (inner && inner.scrollTop > 0 && event.deltaY < 0) return;
  if (event.deltaY < 0 && (scroller.value?.scrollTop ?? 0) > 0) {
    pinned.value = false;
    stopFollowing();
  }
}
function onScrollKey(event: KeyboardEvent) {
  if (['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' '].includes(event.key)) revealVersion++;
  if (event.target instanceof HTMLElement && event.target.closest("input, textarea, [contenteditable]")) return;
  if (["ArrowUp", "PageUp", "Home"].includes(event.key) || (event.key === " " && event.shiftKey)) pinned.value = false;
}

// Opening a disclosure is reading, not incoming output. Keep its header under the pointer
// rather than letting the content resize pull the reader to the new bottom.
function onDisclosure(event: MouseEvent) {
  if (event.target instanceof Element && event.target.closest('[aria-expanded="false"], details:not([open]) > summary')) {
    revealVersion++;
    pinned.value = false;
  }
}

/** Entries the reader has had in view; answers that arrived after scrolling up count as new. */
const seen = ref(0);
const unseen = computed(() => {
  if (pinned.value) return 0;
  return props.snap.entries.slice(seen.value).filter((e) => e.kind === "assistant" && e.text.trim() && !e.streaming).length;
});
watch(pinned, (now) => {
  if (now) return;
  seen.value = Math.min(seen.value || props.snap.entries.length, props.snap.entries.length);
  if (props.snap.entries.length) showFrom(firstEntry.value);
});

/** Follow actual layout growth, not each token. Retarget the same glide when several lines,
 * images or cards arrive together, so streaming never queues up scroll animations. */
let followFrame = 0;
let followTarget = 0;
let followTime = 0;
const reducedMotion = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
function stopFollowing() {
  cancelAnimationFrame(followFrame);
  followFrame = 0;
}
function setScrollTop(el: HTMLElement, top: number) {
  el.scrollTop = top;
  lastTop = el.scrollTop;
}
function followEnd(el: HTMLElement, immediate = false) {
  followTarget = Math.max(0, el.scrollHeight - el.clientHeight);
  if (immediate || reducedMotion()) {
    stopFollowing();
    setScrollTop(el, followTarget);
    return;
  }
  if (followFrame || Math.abs(followTarget - el.scrollTop) <= 1) return;
  followTime = performance.now();
  function step(now: number) {
    followFrame = 0;
    if (scroller.value !== el || !pinned.value || matches.value.length) return;
    const from = el.scrollTop;
    const delta = followTarget - from;
    const elapsed = Math.max(1, now - followTime);
    followTime = now;
    if (Math.abs(delta) <= 1 || reducedMotion()) setScrollTop(el, followTarget);
    else {
      // Advance at least a pixel (some webviews round scrollTop writes to integers).
      setScrollTop(el, from + Math.sign(delta) * Math.max(1, Math.abs(delta) * -Math.expm1(-elapsed / 45)));
      followFrame = requestAnimationFrame(step);
    }
  }
  followFrame = requestAnimationFrame(step);
}
watch(scroller, (el, _, onCleanup) => {
  if (!el) return;
  if (pinned.value && !matches.value.length) followEnd(el, true);
  const observer = new ResizeObserver(() => {
    if (restoreTop !== null) return applyRestore();
    if (pinned.value && !matches.value.length) followEnd(el);
  });
  observer.observe(el);
  if (el.firstElementChild) observer.observe(el.firstElementChild);
  onCleanup(() => { observer.disconnect(); stopFollowing(); });
}, { flush: 'post' });

/** Keep the reader's place when already-rendered rows resize (e.g. an image loads)
 * on webviews without native scroll anchoring. */
const nativeAnchoring = typeof CSS !== "undefined" && CSS.supports("overflow-anchor", "auto");
const heights = new WeakMap<Element, number>();
let lazyObserver: ResizeObserver | null = null;
function keepPlace(changes: ResizeObserverEntry[]) {
  const el = scroller.value;
  if (!el) return;
  const shift = readingOffsetChange(el, changes, heights, pinned.value);
  if (shift) {
    el.scrollTop += shift;
    lastTop = el.scrollTop;
  }
}
// Observe rows for exactly their DOM lifetime. In particular, a removed row's final zero-size
// notification must not move the transcript, and appending a row need not rescan the column.
const vAnchorRow = {
  mounted(row: HTMLElement) {
    if (nativeAnchoring) return;
    lazyObserver ??= new ResizeObserver(keepPlace);
    lazyObserver.observe(row);
  },
  beforeUnmount(row: HTMLElement) {
    lazyObserver?.unobserve(row);
  },
};
onBeforeUnmount(() => {
  lazyObserver?.disconnect();
});

/** The first entry at least partly in view, and where its top sits relative to the view's top. */
function topAnchor(el: HTMLElement): ScrollAnchor | null {
  const top = el.getBoundingClientRect().top;
  // A fold's "Worked for" line has no entry of its own; anchor on the rows around it.
  const rows = el.querySelectorAll<HTMLElement>('.column > .row:is([data-entry], [data-run])');
  let lo = 0, hi = rows.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (rows[mid].getBoundingClientRect().bottom <= top) lo = mid + 1; else hi = mid;
  }
  const row = rows[lo];
  return row ? { entry: Number(row.dataset.entry ?? row.dataset.run), offset: row.getBoundingClientRect().top - top } : null;
}
/** Scroll so `anchor`'s entry sits where it was; false when that entry is not drawn. */
function placeAnchor(el: HTMLElement, anchor: ScrollAnchor): boolean {
  const row = el.querySelector(`.row[data-entry="${anchor.entry}"], .row[data-run="${anchor.entry}"]`);
  if (!row) return false;
  el.scrollTop += row.getBoundingClientRect().top - el.getBoundingClientRect().top - anchor.offset;
  lastTop = el.scrollTop;
  return true;
}

function jumpToEnd() {
  const el = scroller.value;
  if (!el) return;
  pinned.value = true;
  followEnd(el);
}

/** Index of the last entry that matches, or -1. */
function lastIndex(test: (entry: OpenSnapshot["entries"][number]) => boolean) {
  const entries = props.snap.entries;
  for (let i = entries.length - 1; i >= 0; i--) if (test(entries[i])) return i;
  return -1;
}
/** The last prompt can be undone (files included) once its turn has ended. */
const lastUser = computed(() => lastIndex((e) => e.kind === "user"));
/** Answers an Identity shaped: its name above the first, what it drew on under the last. */
const idMarks = computed(() => identityMarks(props.snap.entries, identityTurnsFor(props.snap.workspace.root, props.snap.sessionId), props.snap.turnRunning));
const answerNames = computed(() => identityNames(props.snap.entries));
const SOURCE_ICONS = { agents: "sparkle", file: "file", link: "globe", doc: "book" } as const satisfies Record<TurnSource["kind"], string>;
function sourceTitle(source: TurnSource): string {
  return source.inContext ? `${source.label}: in this answer's context` : `${source.label}: read during this answer`;
}
/** Edit the Identity named on an answer, if it still exists. */
function editMarked(id: string) {
  if (identities.list.some((item) => item.id === id)) void openIdentityEditor(id);
  else showToast("That Identity was deleted");
}
const liveTranscript = computed(() => !props.snap.historyLoading && props.snap.connection.state === 'live');
const undoable = computed(() => liveTranscript.value && canUndo(props.snap));
/** The last turn failed: its error row offers to send the prompt again. */
const lastError = computed(() => (liveTranscript.value && canRetry(props.snap) ? lastIndex((e) => e.kind === "error") : -1));
/** The latest finished answer keeps its actions in view; earlier ones show them on hover. */
const lastAnswer = computed(() =>
  props.snap.turnRunning ? -1 : lastIndex((e) => e.kind === "assistant" && !!e.text.trim()),
);
const proposedMove = computed(() => {
  const index = lastAnswer.value;
  const entry = props.snap.entries[index];
  if (!liveTranscript.value || index < lastUser.value || entry?.kind !== 'assistant' || entry.streaming || entry.abandoned) return null;
  const proposal = chatMoveProposal(entry.text);
  if (!proposal) return null;
  const sessions = props.snap.sessions;
  const matches = proposal.chat ? sessions.filter(s => s.id === proposal.chat || s.title === proposal.chat) : sessions.filter(s => s.selected);
  return { ...proposal, index, session: matches.length === 1 ? matches[0] : null };
});
/** The last answer with text in each finished turn. The notes Dial writes between tool calls are
    not answers: their actions wait for the pointer or the keyboard. A running turn has none yet. */
const closingAnswers = computed(() => {
  const closing = new Set<number>();
  const entries = props.snap.entries;
  let wanted = !props.snap.turnRunning;
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.kind === "user") wanted = true;
    else if (wanted && entry.kind === "assistant" && entry.text.trim()) {
      closing.add(i);
      wanted = false;
    }
  }
  return closing;
});

/** The reply "Read aloud" was pressed on, while it is being read. */
const readingEntry = ref(-1);
watch(() => props.snap.voice.reading, (reading, was) => { if (was && !reading) readingEntry.value = -1; });
function toggleReading(index: number, text: string) {
  const stop = readingEntry.value === index && props.snap.voice.reading;
  readingEntry.value = stop ? -1 : index;
  void engine.readAloud(stop ? null : text);
}

/** A remembered position to put the reader back at once the returned-to session's entries show. */
const positionKey = computed(() => scrollKey(props.snap.workspace.root, props.snap.sessionId));
let saveTimer: ReturnType<typeof setTimeout> | undefined;
let restoreTop = transcriptHit.value ? null : savedScroll(positionKey.value);
let restoreAnchor = restoreTop === null ? null : savedAnchor(positionKey.value);
if (restoreTop !== null) pinned.value = false;
function savePosition(key: string | null, loading = props.snap.historyLoading) {
  // Flushed on session change, trailing scroll, unmount and window close.
  clearTimeout(saveTimer);
  const el = scroller.value;
  // Preview indices start at zero, not at their positions in the full transcript.
  if (!key || !el?.clientHeight || restoreTop !== null || loading) return;
  rememberScroll(key, el.scrollTop, pinned.value, pinned.value ? null : topAnchor(el));
}
function saveReadingPosition() { savePosition(positionKey.value); }
function applyRestore() {
  const el = scroller.value;
  if (restoreTop === null || !el?.clientHeight || !props.snap.entries.length || props.snap.historyLoading) return;
  stopFollowing();
  pinned.value = false;
  el.scrollTop = restoreTop;
  lastTop = el.scrollTop;
  restoreTop = null;
  // The entry anchor survives changes to the rendered window and row heights.
  const anchor = restoreAnchor;
  restoreAnchor = null;
  if (anchor && placeAnchor(el, anchor)) {
    const key = positionKey.value, version = revealVersion;
    requestAnimationFrame(() => requestAnimationFrame(() => {
      // Only intervening navigation or user input cancels the correction.
      if (!pinned.value && key === positionKey.value && version === revealVersion && scroller.value === el) placeAnchor(el, anchor);
    }));
  }
}

// The ResizeObserver follows actual content growth (including image loads). Reading scrollHeight
// after each token flushes layout even when the current line hasn't changed height.
watch([() => props.snap.entries.length, scroller, () => props.snap.historyLoading], ([, el, loading], [, , wasLoading]) => {
  if (restoreTop !== null) applyRestore();
  else if (el && wasLoading && !loading && pinned.value && !matches.value.length) followEnd(el, true);
}, { flush: 'post' });

watch(
  [positionKey, () => props.snap.historyLoading],
  ([key, loading], [previous, wasLoading]) => {
    if (key === previous) {
      // Never carry the preview's requested start (often zero) into full history.
      if (wasLoading && !loading) {
        requestedStart.value = restoreAnchor?.entry ?? Infinity;
        if (restoreTop === null) pinned.value = true;
        seen.value = props.snap.entries.length;
      }
      return;
    }
    // Before Vue patches the DOM, this still measures the previous session.
    savePosition(previous, wasLoading);
    revealVersion++;
    conversationFindOpen.value = false;
    query.value = "";
    activeMatch.value = -1;
    restoreTop = transcriptHit.value ? null : savedScroll(key);
    restoreAnchor = restoreTop === null ? null : savedAnchor(key);
    requestedStart.value = restoreAnchor?.entry ?? Infinity;
    pinned.value = restoreTop === null;
    seen.value = props.snap.entries.length;
    selection.value = null;
    void nextTick(() => {
      if (key !== positionKey.value) return;
      if (restoreTop !== null) applyRestore();
      else if (pinned.value && scroller.value) followEnd(scroller.value, true);
    });
  },
);

// A tool call ends a streaming row, not the reader's choice to see its reasoning.
const thoughtOverrides = ref(new Map<number, boolean>());
watch(positionKey, () => thoughtOverrides.value.clear());
function reasoningOpen(index: number) {
  if (current.value?.entry === index && current.value.field === 'reasoning') return true;
  return thoughtOverrides.value.get(index) ?? false;
}
function toggleThought(index: number) {
  thoughtOverrides.value.set(index, !reasoningOpen(index));
}

const lastInferenceLabel = computed(() =>
  !props.snap.turnRunning ? formatLastInference(props.snap.lastInference) : "",
);
const lastInferenceCacheState = computed(() =>
  !props.snap.turnRunning
    ? cacheHitState(props.snap.lastInference?.cachedTokens, props.snap.lastInference?.promptTokens)
    : undefined,
);
const wrappingUp = ref(false);
watch(() => [props.snap.turnRunning, props.snap.entries.length], () => {
  wrappingUp.value = false;
});
async function wrapUpThinking() {
  if (wrappingUp.value || !props.snap.turnRunning) return;
  wrappingUp.value = true;
  try {
    const res = await engineCall<{ accepted?: boolean }>("wrap_up_thinking", {}, props.snap.workspace.root);
    if (!res?.accepted) wrappingUp.value = false;
  } catch (error) {
    wrappingUp.value = false;
    showToast(String(error));
  }
}
/** Classify local-model error text so error cards offer concrete next steps. */
function localErrorKind(message: string): "context" | "server" | null {
  if (!props.snap.model?.local) return null;
  const lower = message.toLowerCase();
  if (/context|too large|token limit|n_ctx|exceed/.test(lower)) return "context";
  if (/out of memory|oom|exited|refused|could not start|not running|broken pipe|connection reset|model server/.test(lower)) return "server";
  return null;
}
const restartingModel = ref(false);
async function restartLocalModel() {
  if (restartingModel.value || props.snap.turnRunning) return;
  restartingModel.value = true;
  try {
    await engineCall("restart_model", {}, props.snap.workspace.root);
    showToast("Local model unloaded. It will reload cleanly on the next turn.");
  } catch (error) {
    showToast(String(error));
  } finally {
    restartingModel.value = false;
  }
}
function openLocalContextSettings() {
  ui.settingsTab = "";
  ui.settingsOpen = true;
}
// Spoken lines depend on the answer text that follows them (a repeated line folds away), so they
// read every entry; the set itself is kept while it is unchanged.
const spokenRows = computed<Set<number>>((previous) => keepSpoken(previous, spokenLines(props.snap.entries)));
const runs = computed<Map<number, Run>>((previous) => keepRuns(previous, toolRuns(grouping.value, props.snap.sessionId, spokenRows.value)));
/** Entries drawn by their run's line rather than as rows of their own. */
const inRun = computed(() => {
  const out = new Set<number>();
  for (const run of runs.value.values()) for (let i = run.start; i <= run.end; i++) out.add(i);
  return out;
});
/** Each turn's work, folded under one "Worked for 12s" line above its answer. */
const workFolds = computed(() => foldWork(props.snap.entries, closingAnswers.value, props.snap.turnRunning, runs.value.values()));
const foldOf = computed(() => {
  const out = new Map<number, WorkFold>();
  for (const fold of workFolds.value.values()) for (const i of fold.rows) out.set(i, fold);
  return out;
});
const foldKey = (fold: WorkFold) => entryKey(props.snap.sessionId, 'work', fold.user);
const durationKey = (user: number) => `${props.snap.workspace.root}\n${props.snap.sessionId}\n${user}`;
/** Open when opened, or when a search lands in it. */
function foldOpen(fold: WorkFold) {
  if (ui.expanded.has(foldKey(fold))) return true;
  const inside = (i: number) => fold.rows.includes(i);
  return inside(transcriptMatch.value) || inside(highlighted.value) || (!!current.value && inside(current.value.entry));
}
const hiddenWork = (index: number) => {
  const fold = foldOf.value.get(index);
  return !!fold && !foldOpen(fold);
};
function toggleWork(fold: WorkFold) {
  toggle(foldKey(fold));
}
function foldSeconds(fold: WorkFold) {
  return fold.running ? elapsedSecs.value : turnDuration(durationKey(fold.user));
}
// Measure how long each turn this view watches takes, for its "Worked for" line.
let turnStart: number | null = null;
watch(() => [props.snap.turnRunning, props.snap.turnStartedAtMs, positionKey.value] as const, ([running, started, key], old) => {
  if (running) {
    turnStart = started ?? (old?.[0] && old[2] === key ? turnStart : Date.now());
    return;
  }
  if (old?.[0] && old[2] === key && turnStart !== null && lastUser.value >= 0) {
    recordTurnDuration(durationKey(lastUser.value), (Date.now() - turnStart) / 1000);
  }
  turnStart = null;
}, { immediate: true });
/** Rows that arrive after the conversation is drawn ease in; the history already there does not. */
const animateFrom = ref(Infinity);
watch([positionKey, () => props.snap.historyLoading], ([, loading]) => {
  animateFrom.value = Infinity;
  if (!loading) void nextTick(() => { animateFrom.value = props.snap.entries.length; });
}, { immediate: true });
watch(() => props.snap.entries.length, (length) => { if (length < animateFrom.value) animateFrom.value = length; });
function rowMotion(index: number) {
  return foldOf.value.has(index) ? 'in-fold' : index >= animateFrom.value ? 'enter' : '';
}
/** An Identity's name for a run whose folded notes include the answer it would have marked. */
function runMark(run: Run) {
  for (const { index } of run.items) {
    const mark = idMarks.value.get(index);
    if (mark?.label) return mark;
  }
  return null;
}
/** Where a row of a run keeps its own open state; status lines and notes have none. */
function rowKey({ index, entry }: Run['items'][number]) {
  return entry.kind === 'tool' ? entry.key : entry.kind === 'received' ? entryKey(props.snap.sessionId, 'received', index) : '';
}
// Recompute disclosure state on run/search/expansion changes, not on each text delta.
const openRuns = computed(() => {
  const open = new Set<number>();
  for (const run of runs.value.values()) if (!folded(run)) open.add(run.start);
  return open;
});
/** A run opens when it was opened, one of its rows is expanded, or a search lands in it. */
function folded(run: Run) {
  if (ui.expanded.has(run.key) || run.items.some((item) => ui.expanded.has(rowKey(item)))) return false;
  const inside = (i: number) => i >= run.start && i <= run.end;
  return !inside(transcriptMatch.value) && !(current.value && inside(current.value.entry));
}
function setOpen(run: Run, open: boolean) {
  if (open) ui.expanded.add(run.key);
  else {
    ui.expanded.delete(run.key);
    for (const item of run.items) ui.expanded.delete(rowKey(item));
  }
}
/** ⌥-click opens or closes every run in the conversation, as in Finder's outline views. */
function toggleFold(run: Run, event: MouseEvent) {
  const open = folded(run);
  if (!event.altKey) return setOpen(run, open);
  for (const each of runs.value.values()) if (each.items.length > 1) setOpen(each, open);
}
/** The entry a search highlights, or -1. */
const highlighted = computed(() => current.value?.entry ?? transcriptMatch.value);
// Mount only the readable suffix; unrendered rows never contribute estimated scroll height.
// Keep transcript indices absolute for search, reviews, disclosures and saved positions.
if (restoreAnchor) showFrom(restoreAnchor.entry);
// Keep already drawn rows mounted as the conversation grows. Sliding the start forward on
// every append removes height above the viewport just as new height is added below it.
const historyWindow = computed<{ key: string | null; start: number; loading: boolean }>((previous) => {
  const key = positionKey.value;
  const loading = props.snap.historyLoading;
  let start = Math.min(loading ? Infinity : requestedStart.value, Math.max(0, props.snap.entries.length - HISTORY_BATCH));
  if (previous?.key === key && previous.loading === loading) start = Math.min(start, previous.start);
  while (inRun.value.has(start) && !runs.value.has(start)) start--;
  // Start at a fold's line, not among the rows it hides.
  const fold = foldOf.value.get(start);
  if (fold) start = Math.min(start, fold.start);
  return { key, start, loading };
});
const firstEntry = computed(() => historyWindow.value.start);
const renderedEntries = computed(() => props.snap.entries.slice(firstEntry.value)
  .map((entry, offset) => ({ entry, index: firstEntry.value + offset })));
function showFrom(index: number) {
  requestedStart.value = Math.min(requestedStart.value, index);
}

const historyEdge = ref<HTMLElement | null>(null);
const drawingOlder = ref(false);
watch([scroller, historyEdge, firstEntry, () => props.snap.historyLoading], ([el, edge, first, loading], _, onCleanup) => {
  if (!el || !edge || first === 0 || loading) return;
  let frame = 0;
  let active = true;
  const observer = new IntersectionObserver(([entry]) => {
    if (!active || !entry?.isIntersecting || drawingOlder.value) return;
    // A coalesced scroll event can still leave us marked as following the end.
    if (el.scrollHeight - el.scrollTop - el.clientHeight > 2) pinned.value = false;
    drawingOlder.value = true;
    // Make the loading status paint before asking Vue to draw the next batch.
    frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(async () => {
        if (!active || scroller.value !== el || firstEntry.value !== first) return;
        // If the reader scrolled down during the wait, preserve where they are now.
        const anchor = pinned.value ? null : topAnchor(el);
        showFrom(Math.max(0, first - HISTORY_BATCH));
        await nextTick();
        if (anchor && scroller.value === el && !pinned.value) placeAnchor(el, anchor);
      });
    });
  }, { root: el });
  observer.observe(edge);
  onCleanup(() => {
    active = false;
    cancelAnimationFrame(frame);
    observer.disconnect();
    drawingOlder.value = false;
  });
}, { flush: 'post' });
/** "Regenerate" on the last answer: why not, or `""` when it can. */
const resultsSlot = computed(() => props.snap.connection.state === 'live' ? props.snap.sessionId : null);
const reserveResultsSlot = computed(() => resultsSlot.value || (props.snap.connection.state === 'starting' && props.snap.sessionId));
const regenerateNote = computed(() => regenerateBlocker(props.snap));
/** The engine keeps the last plan between turns. A plan already finished when this turn started
    belongs to an earlier turn, so it stays hidden until the agent sends a different one. */
const planKey = (plan: OpenSnapshot["plan"]) => JSON.stringify(plan.map((t) => [t.text, t.status]));
const planFinished = (plan: OpenSnapshot["plan"]) => plan.length > 0 && plan.every((t) => ["completed", "abandoned", "cancelled"].includes(t.status));
const earlierPlan = ref<string | null>(null);
watch([() => props.snap.turnRunning, () => props.snap.sessionId], ([running]) => {
  earlierPlan.value = running && planFinished(props.snap.plan) ? planKey(props.snap.plan) : null;
}, { immediate: true });
/** The plan, checked off under the live step while a turn runs. */
const planShown = computed(() => props.snap.turnRunning && props.snap.plan.length > 0 && planKey(props.snap.plan) !== earlierPlan.value);
/** The plan sits under the running turn's "Working for" line, or above the live line before there is one. */
const planInFold = computed(() => planShown.value && [...workFolds.value.values()].some((fold) => fold.running));
</script>

<template>
  <p v-if="empty && snap.historyLoading" class="history-loading" role="status">Loading conversation…</p>
  <EmptyState v-else-if="empty" :snap="snap" />
  <div v-if="conversationFindOpen && !empty" class="find-bar" @keydown.esc.stop.prevent="closeFind">
    <Icon name="search" :size="15" />
    <input
      ref="searchInput" v-model="query" placeholder="Find in conversation" aria-label="Find in conversation"
      @keydown.enter.prevent="stepMatch($event.shiftKey ? -1 : 1)"
    />
    <span class="match-count" role="status">{{ term.trim() ? (matches.length ? `${matchNumber} of ${matches.length}` : 'No matches') : '' }}</span>
    <button aria-label="Previous occurrence" title="Previous occurrence" :disabled="!matches.length" @click="stepMatch(-1)"><Icon name="arrowUp" :size="14" /></button>
    <button aria-label="Next occurrence" title="Next occurrence" :disabled="!matches.length" @click="stepMatch(1)"><Icon name="arrowDown" :size="14" /></button>
    <button aria-label="Close conversation search" title="Close conversation search" @click="closeFind"><Icon name="cross" :size="14" /></button>
  </div>
  <div v-if="transcriptHit && !conversationFindOpen && (transcriptMatch < 0 || candidates.length > 1)" class="search-preview" role="status">
    <Icon name="search" :size="14" />
    <span class="truncate"><strong>{{ candidates.length > 1 ? `${candidates.length} identical messages` : 'Saved search result' }}</strong> · {{ transcriptHit.snippet }}</span>
    <button v-if="candidates.length > 1" class="btn btn-secondary" @click="nextCandidate">{{ transcriptMatch < 0 ? 'Show first' : `Next (${candidates.indexOf(transcriptMatch) + 1}/${candidates.length})` }}</button>
    <button class="btn btn-secondary" @click="ui.transcriptJump = null">Dismiss</button>
  </div>
  <div v-if="!empty" :key="positionKey ?? undefined" ref="scroller" class="scroller" :class="{ following: pinned }" tabindex="-1" @scroll.passive="onScroll" @wheel.passive="onWheel" @keydown="onScrollKey" @pointerdown.capture="revealVersion++" @click.capture="onDisclosure" @mouseup="onSelect" @keyup.shift="onSelect">
    <div class="column">
      <div v-if="firstEntry > 0 && !snap.historyLoading" ref="historyEdge" class="older-history"
        :role="drawingOlder ? 'status' : undefined">
        <span v-if="drawingOlder">Loading older messages…</span>
      </div>
      <template v-for="{ entry, index } in renderedEntries" :key="entry.kind === 'tool' ? entry.key : index">
        <div v-if="workFolds.get(index)" class="row k-work" :class="{ enter: index >= animateFrom }">
          <WorkedFor :label="workLabel(workFolds.get(index)!, foldSeconds(workFolds.get(index)!))" :open="foldOpen(workFolds.get(index)!)" :running="workFolds.get(index)!.running" @toggle="toggleWork(workFolds.get(index)!)" />
          <PlanCard v-if="planInFold && workFolds.get(index)!.running" :plan="snap.plan" />
        </div>
        <div v-if="runs.get(index) && !hiddenWork(index)" v-anchor-row class="row k-run" :class="rowMotion(index)" :data-run="index">
          <button
            v-if="runMark(runs.get(index)!)"
            class="id-mark"
            :style="{ '--id-accent': runMark(runs.get(index)!)!.turn.accent || 'var(--accent)' }"
            :title="`Answered as ${runMark(runs.get(index)!)!.turn.name}. Edit this Identity`"
            @click="editMarked(runMark(runs.get(index)!)!.turn.id)"
          ><span class="glyph">{{ runMark(runs.get(index)!)!.turn.icon || "✦" }}</span>{{ runMark(runs.get(index)!)!.turn.name }}</button>
          <ToolRun :run="runs.get(index)!" :open="openRuns.has(index)" :session="snap.sessionId" :match="highlighted" :occurrence="current" :stalled="stalled" :preview-reasoning="snap.showThinking !== false" :reasoning-open="reasoningOpen" @toggle="toggleFold" @toggle-thought="toggleThought" />
        </div>
        <div v-else-if="!inRun.has(index) && !bookkeeping(entry) && !hiddenWork(index)" v-anchor-row class="row" :class="[`k-${entry.kind}`, { 'current-match': index === highlighted }, rowMotion(index)]" :data-entry="index">
          <div v-if="entry.kind === 'user'" class="user">
            <div class="speaker">You</div>
            <div class="bubble">
              <div v-if="captionFor(entry)" class="user-text" :class="{ clamped: highlighted !== index && isLongPrompt(captionFor(entry)) && !ui.expanded.has(entryKey(snap.sessionId, 'prompt', index)) }"><FindText v-if="current?.entry === index && current.end <= captionFor(entry).length" :text="captionFor(entry)" :match="current" /><template v-else>{{ captionFor(entry) }}</template></div>
              <button v-if="highlighted !== index && isLongPrompt(captionFor(entry))" class="more" :aria-expanded="ui.expanded.has(entryKey(snap.sessionId, 'prompt', index))" @click="toggle(entryKey(snap.sessionId, 'prompt', index))">
                {{ ui.expanded.has(entryKey(snap.sessionId, 'prompt', index)) ? "Show less" : `Show all ${captionFor(entry).split("\n").length} lines` }}
              </button>
              <template v-if="recordingFor(entry)">
                <div v-for="clip in recordingFor(entry)!.videos" :key="clip.path" class="sent-video">
                  <TranscriptMedia kind="video" :path="clip.path" :label="clip.name" :workspace-root="snap.workspace.root" />
                  <details class="video-input">
                    <summary>Prepared model input: {{ clip.input }}</summary>
                    <p v-for="(note, n) in clip.notes" :key="n">{{ note }}</p>
                    <p>This describes attachment preparation, not a provider receipt. To inspect a specific moment, ask Dial to read a range of the original recording. This uses local FFmpeg tools and requires approval.</p>
                    <button type="button" class="btn btn-secondary" @click="copyText(`read ${clip.path}:9s-12s@4fps`, 'Video inspection example copied')">Copy inspection example</button>
                  </details>
                </div>
                <details v-if="recordingFor(entry)!.otherFiles.length" class="video-input">
                  <summary>Other attached files</summary>
                  <div v-for="file in recordingFor(entry)!.otherFiles" :key="file.path"><code>{{ file.path }}</code><p v-for="(note, n) in file.notes" :key="n">{{ note }}</p></div>
                </details>
                <details v-if="current?.entry === index && current.end > captionFor(entry).length" open class="video-input">
                  <summary>Attachment search match</summary>
                  <p>…<mark class="find-current">{{ entry.text.slice(current.start, current.end) }}</mark>…</p>
                </details>
              </template>
              <div v-if="entry.images" class="images">
                <template v-if="!recordingFor(entry)"><Icon name="image" :size="13" />
                {{ entry.images === 1 ? "1 image" : `${entry.images} images` }}</template>
                <button v-for="(image, n) in sentImagesFor(entry)" :key="n" class="sent-image" :aria-label="`Enlarge ${image.name}`" :title="`Enlarge ${image.name}`" @click="viewAttachment(image)"><img :src="image.url" :alt="image.name" loading="lazy" /></button>
              </div>
            </div>
            <div class="actions" :class="{ shown: index === lastUser && !snap.turnRunning }">
              <button v-if="captionFor(entry)" class="act" title="Copy" aria-label="Copy prompt" @click="copyText(captionFor(entry))">
                <Icon name="copy" :size="14" />
              </button>
              <button v-if="snap.sessionId && !snap.turnRunning && liveTranscript" class="act" title="Fork conversation before this prompt (files unchanged)" aria-label="Fork conversation before this prompt" @click="forkAt(index, entry.text)"><Icon name="duplicate" :size="14" /></button>
              <template v-if="index === lastUser && undoable">
                <button class="act" title="Edit: undo this turn and put the prompt back in the box" aria-label="Edit prompt" @click="editLastPrompt(snap)">
                  <Icon name="pencil" :size="14" />
                </button>
                <button class="act" title="Undo this turn: restore its files and remove it" aria-label="Undo this turn" @click="engine.undoTurn(snap)">
                  <Icon name="undo" :size="14" />
                </button>
              </template>
              <button
                v-else-if="snap.sessionId && !snap.turnRunning && liveTranscript"
                class="act"
                title="Edit from here: copy the conversation before this prompt and put the prompt in the box (files unchanged)"
                aria-label="Edit from here in a copy"
                @click="editFromHere(snap, index)"
              >
                <Icon name="pencil" :size="14" />
              </button>
            </div>
          </div>

          <template v-else-if="entry.kind === 'assistant'">
            <button
              v-if="idMarks.get(index)?.label"
              class="id-mark"
              :style="{ '--id-accent': idMarks.get(index)!.turn.accent || 'var(--accent)' }"
              :title="`Answered as ${idMarks.get(index)!.turn.name}. Edit this Identity`"
              @click="editMarked(idMarks.get(index)!.turn.id)"
            ><span class="glyph">{{ idMarks.get(index)!.turn.icon || "✦" }}</span>{{ idMarks.get(index)!.turn.name }}</button>
            <div v-else-if="closingAnswers.has(index) && !entry.abandoned" class="speaker answer-mark"><span aria-hidden="true" />{{ answerNames.get(index) ?? 'Dial' }}</div>
            <ReasoningDisclosure v-if="entry.reasoning" :text="entry.reasoning" :open="reasoningOpen(index)"
              :active="entry.streaming && !entry.text" :preview="snap.showThinking !== false"
              :match="current?.entry === index && current.field === 'reasoning' ? current : undefined" @toggle="toggleThought(index)" />
            <div v-if="entry.abandoned" class="aside">Discarded attempt</div>
            <div :class="{ spoken: entry.speechQueued && entry.text.trim() }">
              <span v-if="entry.speechQueued && entry.text.trim()" class="spoken-mark" role="img" aria-label="Queued for speech" title="Queued for speech"><Icon name="volume" :size="13" /></span>
              <div v-if="current?.entry === index && current.field === 'text'" class="search-source"><small>Markdown source · Find match</small><FindText :text="entry.text" :match="current" /></div>
              <Markdown v-show="current?.entry !== index || current.field !== 'text'" :class="{ abandoned: entry.abandoned, 'stream-reveal': entry.streaming }" :text="proposedMove?.index === index ? proposedMove.before : entry.text" :streaming="entry.streaming" :workspace-root="snap.workspace.root" />
            </div>
            <div v-if="proposedMove?.index === index" class="chat-move-proposal">
              <p>Proposed move: <strong>{{ proposedMove.session?.title ?? proposedMove.chat ?? 'Current chat' }}</strong> → <span class="mono">{{ proposedMove.path }}</span></p>
              <button v-if="proposedMove.session" class="btn btn-secondary" @click="moveChatToProject(snap.workspace.root, proposedMove.session, proposedMove.path)">Review move…</button>
              <p v-else>No unique chat matches. Use the chat’s sidebar menu or ask Dial again with the exact chat ID.</p>
            </div>
            <div
              v-if="idMarks.get(index)?.drewOn"
              class="drew-on"
              :style="{ '--id-accent': idMarks.get(index)!.turn.accent || 'var(--accent)' }"
              :aria-label="`${idMarks.get(index)!.turn.name} drew on`"
            >
              <span class="drew-label">Drew on</span>
              <span v-for="(source, n) in idMarks.get(index)!.drewOn" :key="`${source.kind}:${source.label}`" class="drew-chip" :class="{ read: !source.inContext }" :title="sourceTitle(source)" :style="{ animationDelay: `${n * 70}ms` }">
                <Icon :name="SOURCE_ICONS[source.kind]" :size="11" />{{ source.label }}
              </span>
            </div>
            <div
              v-if="!entry.streaming && entry.text.trim()"
              class="actions"
              :class="{ shown: index === lastAnswer, mid: !closingAnswers.has(index) }"
            >
              <button
                class="act save"
                title="Save to a type…"
                @click="saveMenu($event, pendingSave(entry.text, [], snap.workspace.root, snap.sessionId), $event.currentTarget as HTMLElement)"
              >
                <Icon name="bookmark" :size="14" /> Save
              </button>
              <button class="act" title="Quote in your reply" aria-label="Quote in your reply" @click="quote(entry.text)">
                <Icon name="quote" :size="14" />
              </button>
              <button class="act" title="Copy answer as Markdown" aria-label="Copy answer as Markdown" @click="copyText(entry.text)">
                <Icon name="copy" :size="14" />
              </button>
              <button
                v-if="index === lastAnswer && index > lastUser && undoable"
                class="act"
                :class="{ off: !!regenerateNote }"
                :title="regenerateNote || 'Regenerate: undo this turn (files included) and send the same prompt again'"
                aria-label="Regenerate answer"
                :aria-disabled="!!regenerateNote"
                @click="regenerateLast(snap)"
              >
                <Icon name="refresh" :size="14" />
              </button>
              <button
                v-if="liveTranscript"
                class="act"
                :title="readingEntry === index && snap.voice.reading ? 'Stop reading' : 'Read aloud'"
                :aria-label="readingEntry === index && snap.voice.reading ? 'Stop reading' : 'Read aloud'"
                @click="toggleReading(index, entry.text)"
              >
                <Icon :name="readingEntry === index && snap.voice.reading ? 'volumeOff' : 'volume'" :size="14" />
              </button>
              <span
                v-if="index === lastAnswer && lastInferenceLabel"
                class="inference-stat"
                :class="lastInferenceCacheState ? `cache-${lastInferenceCacheState}` : undefined"
                :title="lastInferenceCacheState === 'low' ? 'Low KV cache hit — prompt prefix was rebuilt on this turn' : 'Last turn speed and prompt cache reuse'"
              >{{ lastInferenceLabel }}</span>
            </div>
          </template>

          <div v-else-if="entry.kind === 'tool' && entry.spoken" class="spoken">
            <span class="spoken-mark" role="img" aria-label="Spoken" title="Spoken aloud"><Icon name="volume" :size="13" /></span>
            <div class="spoken-text">
              <div v-if="current?.entry === index && current.field === 'text'" class="search-source"><small>Spoken · Find match</small><FindText :text="entry.spoken" :match="current" /></div>
              <Markdown v-else :text="entry.spoken" :streaming="false" :workspace-root="snap.workspace.root" />
            </div>
            <div class="actions mid">
              <button class="act" title="Quote in your reply" aria-label="Quote in your reply" @click="quote(entry.spoken)">
                <Icon name="quote" :size="14" />
              </button>
              <button class="act" title="Copy spoken text" aria-label="Copy spoken text" @click="copyText(entry.spoken)">
                <Icon name="copy" :size="14" />
              </button>
            </div>
          </div>

          <div v-else-if="entry.kind === 'notice' && entry.noticeKind === 'steer'" class="user" aria-label="Your mid-turn note">
            <div class="bubble user-text"><FindText v-if="current?.entry === index" :text="entry.message" :match="current" /><template v-else>{{ entry.message }}</template></div>
          </div>
          <div v-else-if="entry.kind === 'notice' && entry.speechQueued" class="spoken">
            <span class="spoken-mark" role="img" aria-label="Queued for speech" title="Queued for speech"><Icon name="volume" :size="13" /></span>
            <div class="spoken-text"><FindText v-if="current?.entry === index" :text="entry.message" :match="current" /><template v-else>{{ entry.message }}</template></div>
          </div>
          <div v-else-if="entry.kind === 'notice' && entry.lane === 'alert'" class="alert">
            <FindText v-if="current?.entry === index" :text="entry.message" :match="current" /><template v-else>{{ entry.message }}</template>
          </div>
          <div v-else-if="entry.kind === 'notice'" class="divider">
            <FindText v-if="current?.entry === index" :text="entry.message" :match="current" /><span v-else>{{ entry.message }}</span>
          </div>

          <div v-else-if="entry.kind === 'error'" class="error">
            <div class="error-body">
              <span><strong>Error:</strong> <FindText v-if="current?.entry === index" :text="entry.message" :match="current" /><template v-else>{{ entry.message }}</template></span>
              <div v-if="index === lastError && localErrorKind(entry.message)" class="error-actions">
                <button v-if="localErrorKind(entry.message) === 'context' && canCompact(snap)" class="btn btn-secondary" @click="engine.compact(snap)">Compact</button>
                <button v-if="localErrorKind(entry.message) === 'context'" class="btn btn-secondary" @click="openLocalContextSettings">Context settings</button>
                <button v-if="localErrorKind(entry.message) === 'server' && snap.model?.managedLocal" class="btn btn-secondary" :disabled="restartingModel || snap.turnRunning" @click="restartLocalModel">{{ restartingModel ? 'Unloading…' : 'Unload / restart model' }}</button>
                <button class="btn btn-secondary" @click="ui.modelPickerOpen = true">Switch model</button>
              </div>
            </div>
            <button class="act copy-error" title="Copy error" aria-label="Copy error" @click="copyText(entry.message, 'Error copied')">
              <Icon name="copy" :size="14" />
            </button>
            <button v-if="index === lastError" class="btn btn-secondary retry" @click="engine.retryTurn(snap)">
              <Icon name="refresh" :size="13" /> Retry
            </button>
          </div>
        </div>
        <TurnSummary
          v-for="review in reviews.get(index)"
          :key="review.start"
          :class="{ 'summary-enter': index >= animateFrom }"
          :review="review"
          :root="snap.workspace.root"
          :git="gitView"
          :undoable="review.start === lastUser && undoable"
          :checkpoints="!!recorded && !snap.turnRunning"
          @evidence="evidence"
          @checkpoint="chooseCheckpoint"
          @undo="engine.undoTurn(snap)"
        />
      </template>

      <!-- Reserve one footer slot through session hydration and the working/results handoff. -->
      <div v-if="reserveResultsSlot || (progress && !progress.waiting && !stalled) || planShown" class="transcript-footer">
        <RecordedTurns ref="recorded" v-if="resultsSlot && !snap.historyLoading" :key="JSON.stringify([snap.workspace.root, snap.sessionId, snap.engineId])" :root="snap.workspace.root" :session="resultsSlot" :engine-id="snap.engineId" :running="snap.turnRunning" />
        <PlanCard v-if="planShown && !planInFold" :plan="snap.plan" />
        <!-- While Dial waits on you, the request card under the conversation says so. -->
        <WorkingIndicator v-if="progress && !progress.waiting && !stalled" :key="positionKey ?? undefined" :label="progressLabel" :detail="progress.detail" :meta="progress.meta" :elapsed="progress.showElapsed ? undefined : elapsedSecs" :fraction="progress.fraction" :waiting="progress.waiting" :can-wrap-up="progress.thinking && snap.connection.state === 'live'" :wrapping-up="wrappingUp" :cache-state="progress.cacheState" @wrap-up="wrapUpThinking" />
      </div>
    </div>
    <div v-if="!pinned && !matches.length" class="jump">
      <button :class="{ wide: unseen }" :title="unseen ? 'Jump to the new replies' : 'Jump to the latest message'" aria-label="Jump to the latest message" @click="jumpToEnd">
        <Icon name="arrowDown" :size="16" />
        <span v-if="unseen">{{ unseen === 1 ? "1 new reply" : `${unseen} new replies` }}</span>
      </button>
    </div>
  </div>
  <Teleport to="body">
    <div
      v-if="selection"
      class="quote-pop"
      :style="{ left: `${selection.x}px`, top: `${selection.y}px` }"
      @mousedown.prevent
    >
      <button title="Quote the selection in your reply" @click="quote(selection.text)">
        <Icon name="quote" :size="13" /> Quote
      </button>
      <button title="Save the selection to a type…" @click="saveSelection($event, selection.text)">
        <Icon name="bookmark" :size="13" /> Save to type
      </button>
    </div>
  </Teleport>
</template>

<style scoped>
.search-source { white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; }
.search-source small { display: block; color: var(--text-muted); }
.images { flex-wrap: wrap; }
.sent-image img { display: block; max-width: 90px; max-height: 66px; border-radius: var(--radius-sm); object-fit: contain; }
.history-loading {
  margin: auto;
  color: var(--text-muted);
  font-size: var(--text-base);
}
.search-preview {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 16px;
  padding: 6px 6px 6px 12px;
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--accent) 10%, transparent);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 30%, transparent);
  color: var(--text-muted);
  font-size: var(--text-sm);
}
.search-preview span { flex: 1; }
.search-preview strong { color: var(--text); font-weight: 600; }
.find-bar {
  flex: none;
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  margin: 0 var(--space-xl);
  padding: 4px 8px;
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-md);
  background: var(--glass);
  color: var(--text-muted);
}
.find-bar input {
  flex: 1;
  min-width: 0;
  height: 30px;
  color: var(--text);
  background: transparent;
  border: 0;
  font: inherit;
}
.match-count { font-size: 12px; white-space: nowrap; }
.find-bar button { display: grid; place-items: center; width: 28px; height: 28px; border-radius: var(--radius-sm); }
.find-bar button:hover:not(:disabled) { background: var(--hover); }
.find-bar button:disabled { opacity: 0.4; }
.row.current-match {
  outline: 1px solid var(--accent);
  outline-offset: 5px;
  border-radius: var(--radius-sm);
}
.scroller {
  flex: 1;
  overflow-y: auto;
  overscroll-behavior-y: none;
  scrollbar-gutter: stable both-edges;
}
.scroller.following { overflow-anchor: none; }
/* Focused only from code (closing find), to keep arrow-key scrolling; no ring needed. */
.scroller:focus { outline: none; }
/* Text scrolling under the title bar fades out instead of being cut mid-line. At the very top
   the fade lies over the column's own padding, so nothing changes there. Not over artwork,
   where there is no flat colour to fade to. */
.scroller::before {
  content: "";
  position: sticky;
  top: 0;
  z-index: 1;
  display: block;
  height: var(--space-lg);
  margin-bottom: calc(-1 * var(--space-lg));
  background: linear-gradient(var(--bg), transparent);
  pointer-events: none;
}
.has-backdrop .scroller::before { display: none; }
.column {
  position: relative;
  max-width: var(--content);
  margin: 0 auto;
  padding: var(--space-lg) var(--space-xl) var(--space-xxl);
}
.row {
  margin-top: 18px;
}
/* Leave the same inset that the previous/next prompt shortcuts measure. */
.row.k-user { scroll-margin-top: 8px; }
.older-history {
  min-height: 28px;
  display: grid;
  place-items: center;
  color: var(--text-muted);
  font-size: var(--text-sm);
  overflow-anchor: none;
}
.transcript-footer { display: flow-root; min-height: 56px; }
.row:first-child {
  margin-top: 0;
}
/* The work of a turn (calls and the notes between them) is one quiet line between the prompt
   and the answer. */
.row.k-run {
  margin-top: 14px;
}
.row.k-run + .row:not(.k-run):not(.k-user) { margin-top: 12px; }
.row.k-run:first-child {
  margin-top: 0;
}
.row.k-user {
  display: flex;
  justify-content: flex-end;
  margin-top: 32px;
}
.row.k-user:first-child {
  margin-top: 0;
}
.user {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  max-width: min(88%, 62ch);
}
.k-notice > .user { margin-inline-start: auto; }
.bubble {
  max-width: 100%;
  padding: 10px 16px;
  border-radius: var(--radius-md);
  background: var(--user-bubble);
  font-size: 15px;
  user-select: text;
  -webkit-user-select: text;
  cursor: text;
}
.speaker {
  display: flex;
  align-items: center;
  gap: 7px;
  margin-bottom: 5px;
  color: var(--text-muted);
  font: 700 var(--text-xs) / 1.3 var(--font-label);
  letter-spacing: .08em;
  text-transform: uppercase;
}
.user > .speaker { padding-inline-end: 4px; }
.answer-mark > span { width: 10px; height: 10px; border: 2px solid var(--accent); border-radius: 50%; }
/* Old actions surface on hover or keyboard focus; keep the latest and touch controls visible. */
.actions {
  display: flex;
  gap: 2px;
  margin-top: 4px;
  opacity: 0;
  transition: opacity 120ms var(--ease);
}
/* A note between tool calls keeps its actions out of sight until it is pointed at or tabbed
   into; a turn's answer shows where they are. The row keeps their room (the next row closes
   up to it), so nothing moves when they appear. */
.actions.mid {
  margin-top: 0;
  opacity: 0;
}
.row:has(> .actions.mid) + .row {
  margin-top: 2px;
}
@media (hover: none) {
  .actions, .actions.mid { opacity: .75; }
}
.row:hover .actions,
.row:focus-within .actions,
.actions:focus-within,
.actions.shown {
  opacity: 1;
}
.k-assistant .actions {
  margin-left: -6px;
}
/* Words Dial spoke aloud read as its prose, marked by a quiet speaker in the margin. */
.spoken {
  display: grid;
  grid-template-columns: 18px minmax(0, 1fr);
  column-gap: 8px;
  user-select: text;
  -webkit-user-select: text;
}
.spoken-mark {
  display: grid;
  place-items: center;
  height: 1.6em;
  color: var(--text-faint);
  user-select: none;
  -webkit-user-select: none;
}
.spoken > .actions { grid-column: 2; margin-left: -6px; }
.act {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border-radius: var(--radius-sm);
  color: var(--text-faint);
  transition:
    background 120ms var(--ease),
    color 120ms var(--ease);
}
.act.save {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  width: auto;
  padding: 0 8px;
  font-size: var(--text-sm);
}
.act:hover {
  background: var(--hover);
  color: var(--text);
}
.act.off {
  opacity: 0.45;
}
.error .copy-error {
  flex: none;
  width: 26px;
  height: 26px;
  color: inherit;
  opacity: 0.7;
  user-select: none;
  -webkit-user-select: none;
}
.error .copy-error:hover {
  opacity: 1;
}
/* The round button stands in the empty margin beside the column when the window has one, and
   otherwise at the column's right edge, low in the gap above the composer, so it covers the
   ends of at most a line or two instead of the middle of what's being read. Percentages here
   are of the scroller's width. The "new replies" pill stays centred: it's a notice worth seeing. */
.jump {
  position: sticky;
  bottom: 8px;
  display: flex;
  justify-content: flex-end;
  height: 0;
  padding-right: max(var(--space-xl), calc((100% - var(--content)) / 2 - 20px));
  overflow: visible;
  pointer-events: none;
}
.jump:has(.wide) {
  justify-content: center;
  padding-right: 0;
}
.jump button {
  display: grid;
  place-items: center;
  width: 32px;
  height: 32px;
  margin-top: -40px;
  border-radius: 50%;
  background: var(--raised);
  color: var(--text);
  box-shadow: var(--shadow-pop), inset 0 0 0 1px var(--border);
  pointer-events: auto;
  animation: rise 160ms var(--ease) both;
  transition: transform 120ms var(--ease), background 120ms var(--ease);
}
.jump button.wide {
  display: inline-flex;
  gap: 6px;
  width: auto;
  padding: 0 14px 0 10px;
  border-radius: 999px;
  font-size: var(--text-sm);
}
.quote-pop {
  position: fixed;
  z-index: 60;
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  translate: -50% calc(-100% - 8px);
  border-radius: 999px;
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  animation: rise 120ms var(--ease) both;
}
.quote-pop button {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 10px;
  border-radius: 999px;
  color: var(--text);
  font-size: var(--text-sm);
}
.quote-pop button:hover { background: var(--hover); }
.user-text.clamped {
  max-height: calc(1.5em * 10);
  overflow: hidden;
  -webkit-mask-image: linear-gradient(to bottom, #000 70%, transparent);
  mask-image: linear-gradient(to bottom, #000 70%, transparent);
}
.more {
  margin-top: 4px;
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.more:hover { color: var(--text); text-decoration: underline; }
.row.k-user.flash .bubble { animation: flash 900ms var(--ease); }
@keyframes flash {
  0%, 40% { box-shadow: inset 0 0 0 1px var(--accent), 0 0 0 4px color-mix(in srgb, var(--accent) 20%, transparent); }
  100% { box-shadow: inset 0 0 0 1px var(--border); }
}
.jump button:hover {
  background: color-mix(in srgb, var(--raised) 88%, var(--text));
  transform: translateY(-1px);
}
.user-text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font-size: 14.5px;
}
.images {
  display: flex;
  align-items: center;
  gap: 5px;
  margin-top: 4px;
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.aside {
  margin-bottom: 4px;
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.inference-stat {
  margin-left: auto;
  font-size: var(--text-xs);
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
}
.inference-stat.cache-low {
  color: var(--warning);
}
.abandoned {
  color: var(--text-faint);
}
.alert {
  padding: 8px 12px;
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--warning) 8%, transparent);
  color: var(--warning);
  font-size: var(--text-ui);
  user-select: text;
  -webkit-user-select: text;
}
/* Engine notices ("Context compacted · 42k tokens freed"): a quiet centred note, not a rule
 * across the conversation. */
.divider {
  display: flex;
  justify-content: center;
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.divider > span {
  padding: 1px 8px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--hover) 60%, transparent);
}
.error {
  display: flex;
  align-items: flex-start;
  gap: 12px;
  padding: 8px 12px;
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--danger) 9%, transparent);
  color: var(--danger);
  font-size: var(--text-ui);
  white-space: pre-wrap;
  user-select: text;
  -webkit-user-select: text;
}
.error-body {
  flex: 1;
  min-width: 0;
  display: grid;
  gap: 8px;
}
.error-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.error span {
  min-width: 0;
  overflow-wrap: anywhere;
  padding-top: 2px;
}
.error .retry {
  flex: none;
  gap: 6px;
  user-select: none;
  -webkit-user-select: none;
}
/* An Identity's answer: its name above, the resources it drew on below. */
.id-mark {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  margin-bottom: 6px;
  font-family: var(--font-label);
  font-size: 11.5px;
  font-weight: 700;
  letter-spacing: 0.08em;
  text-transform: uppercase;
  color: var(--text-muted);
}
.id-mark:hover { color: var(--text); }
.id-mark .glyph { font-size: 13px; color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade)); letter-spacing: 0; }
.drew-on {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin-top: 10px;
  font-family: var(--font-label);
  font-size: 11.5px;
}
.drew-label { color: var(--text-faint); }
.drew-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 220px;
  padding: 3px 8px;
  border-radius: 2px;
  color: var(--text);
  background: var(--surface);
  box-shadow: inset 0 0 0 var(--edge) var(--ink);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  animation: rise 300ms var(--ease) both;
}
.drew-chip svg { flex: none; color: var(--text-muted); }
.drew-chip.read { box-shadow: inset 0 0 0 var(--edge) var(--id-accent), 3px 3px 0 color-mix(in srgb, var(--id-accent) 45%, transparent); }
@media (prefers-reduced-motion: no-preference) {
  .row:not(.lazy):last-of-type { animation: transcript-arrive 180ms var(--ease); }
  @keyframes transcript-arrive { from { opacity: .6; transform: translateY(3px); } }
  /* New rows rise out of a soft blur; a fold's rows unfold one after another. */
  .row.enter { animation: row-enter 420ms cubic-bezier(.2, .7, .2, 1) both; }
  .summary-enter { animation: row-enter 480ms cubic-bezier(.2, .7, .2, 1) 120ms both; }
  .row.in-fold { animation: fold-in 260ms var(--ease) both; }
  @keyframes row-enter { from { opacity: 0; transform: translateY(8px); filter: blur(3px); } }
  @keyframes fold-in { from { opacity: 0; transform: translateY(-4px); } }
  /* The answer being written fades in at its leading edge. */
  .stream-reveal {
    -webkit-mask-image: linear-gradient(to bottom, #000 calc(100% - 1.4em), rgb(0 0 0 / .25));
    mask-image: linear-gradient(to bottom, #000 calc(100% - 1.4em), rgb(0 0 0 / .25));
  }
}
.row.k-work { margin-top: 12px; }
.row.k-work + .row.in-fold { margin-top: 6px; }
.row.in-fold { padding-left: 12px; border-left: 1px solid var(--border); margin-top: 8px; }
@media (prefers-reduced-motion: reduce) {
  .drew-chip { animation: none; }
  .actions { transition: none; }
}
.chat-move-proposal { margin: 8px 0; padding: 10px 12px; border: 1px solid var(--border); border-radius: var(--radius-md); overflow-wrap: anywhere; }
.chat-move-proposal p { margin: 0 0 6px; }
</style>
