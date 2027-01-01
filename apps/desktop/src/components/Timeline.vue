<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onBeforeUpdate, onMounted, ref, shallowRef, watch } from "vue";
import { useDocumentVisible } from "../documentVisible";
import { conversationFindOpen } from "../commands";
import { focusComposer, runItemKey, ui } from "../ui";
import { inspectActivity, projectPref, setProjectPref } from '../workspace';
import { engine, showToast, workspaceChange } from "../bridge";
import { workspaceGitApi } from "../workspaceGitApi";
import { queuedRefresh } from "../queuedRefresh";
import type { GitStatusView } from "../workspaceGit";
import { engineCall } from "../engineTools";
import { canRetry, canUndo } from '../sessionActions';
import { draftFor } from "../drafts";
import { withQuote } from "../quote";
import type { OpenSnapshot } from "../types";
import ToolRun from "./ToolRun.vue";
import EmptyState from "./EmptyState.vue";
import Icon from "./Icon.vue";
import LoadingRows from './LoadingRows.vue';
import { animateDetails } from '../disclosure';
import WorkingIndicator from "./WorkingIndicator.vue";
import WorkLine from './WorkLine.vue';
import LiveResearch from './LiveResearch.vue';
import Markdown from './Markdown.vue';
import ReasoningDisclosure from './ReasoningDisclosure.vue';
import { questionInline, questionKey } from '../questionPlace';
import { fileSteps, joinsStep, keepWork, quiet, rememberPlan, requestSteps, turnPlans, turnWork, type TurnWork } from '../turnWork';
import { keepReviews, reviewsByRun, turnReviews, type Review } from "../turnReview";
import RecordedTurns from './RecordedTurns.vue';
import TurnSummary from "./TurnSummary.vue";
import { bookkeeping, keepRuns, toolRuns, type ToolRun as Run } from "../toolFolds";
import { turnProgress } from "../turnProgress";
import { jobWaitStatus } from "../jobWait";
import { listJobs } from "../engineTools";
import { timelineFinder, transcriptRows } from '../chatFind';
import FindText from './FindText.vue';
import WorkNotice from './WorkNotice.vue';
import { identityTurnsFor, openIdentityEditor, identities } from "../identities";
import { identityMarks, identityNames } from "../identityTurns";
import { HISTORY_BATCH, readingOffsetChange, relatedRequests, requestOutline, scrollKey, type ScrollAnchor } from "../chatScroll";
import { chatMoveProposal } from '../chatMoveProposal';
import BoardCard from './board/BoardCard.vue';
import { boardProgress, isBoardEntry } from '../boardProgress';
import SelectionActions from './SelectionActions.vue';
import AssistantRow from './timeline/AssistantRow.vue';
import { earlierCopies, isAnswer, lastAnswerIndex, timelineEntries, type TimelineEntries } from '../timelineEntries';
import ErrorRow from './timeline/ErrorRow.vue';
import UserRow from './timeline/UserRow.vue';

const props = defineProps<{ snap: OpenSnapshot }>();
const emit = defineEmits<{ reading: [active: boolean] }>();
const recorded = ref<InstanceType<typeof RecordedTurns> | null>(null);
// Event handlers read the latest snapshot without invalidating every historical row.
const snapshot = () => props.snap;
const source = computed(() => props.snap.entries);
const session = computed(() => props.snap.sessionId);
const root = computed(() => props.snap.workspace.root);
const running = computed(() => props.snap.turnRunning);
const turnFiles = computed(() => props.snap.turnFiles);
const display = computed<TimelineEntries>(previous => timelineEntries(source.value, previous));
const conversation = computed(() => display.value.rows);
const copies = computed(() => earlierCopies(conversation.value));
const boards = computed(() => boardProgress(conversation.value));
// Runs and reviews that did not change keep their objects, so a new entry redraws only its own.
const reviews = computed<Map<number, Review[]>>((previous) => keepReviews(previous, turnReviews(conversation.value, running.value, turnFiles.value, root.value)));
const documentVisible = useDocumentVisible();
const needsGit = computed(() => documentVisible.value && !running.value &&
  Array.from(reviews.value.values()).some(group => group.some(review => review.files.length)));
/** Git status for the project, so each turn card can say which of its files no longer differ, as
 *  the Changes panel does. Refreshed when a turn ends and when files change; null outside git. */
const gitView = ref<GitStatusView | null>(null);
let gitRequest = 0;
const queueGitView = queuedRefresh();
function loadGitView() {
  const root = props.snap.workspace.root, id = ++gitRequest;
  const current = () => id === gitRequest && root === props.snap.workspace.root;
  return queueGitView(async () => {
    if (!current() || !needsGit.value) return;
    const view = root ? await workspaceGitApi.status(root).catch(() => null) : null;
    if (current()) gitView.value = view?.repo || view?.nestedRepos?.length ? view : null;
  });
}
watch([root, session, needsGit, () => (props.snap.changes ?? []).map((c) => c.revision).join()], ([, , needed], previous) => {
  if (previous[0] !== root.value || previous[1] !== session.value) gitView.value = null;
  if (needed) void loadGitView();
  else gitRequest++;
}, { immediate: true });
watch(workspaceChange, ({ root }) => {
  if (needsGit.value && root === props.snap.workspace.root) void loadGitView();
});
function evidence(index: number, key: string) {
  pinned.value = false;
  ui.expanded.add(key);
  revealEntry(index);
}
const requestedStart = ref<number | null>(null);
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
const selecting = ref(false);
// Hold only the reply, not the snapshot: tools, approvals and Stop must stay live.
type ReplyHold = { index: number; entry: Extract<OpenSnapshot['entries'][number], { kind: 'assistant' }> };
const heldReply = shallowRef<ReplyHold>();
const unread = ref(false);
watch(display, ({ tail, rows }, previous) => {
  if (pinned.value || unread.value || tail?.kind !== 'assistant' || !tail.text || tail.abandoned) return;
  const prior = previous.tail;
  if (rows.length > previous.rows.length || (rows.length === previous.rows.length && prior?.kind === 'assistant' && tail.text !== prior.text)) {
    unread.value = true;
  }
});
/** Keep the conversation from getting shorter during a selection. When a turn ends its progress row
 *  goes away, and the floating prompt box can lose rows; near the end the browser would then clamp
 *  the scroll position and move the selected text. */
function holdExtent(el: HTMLElement | null, hold: boolean) {
  const column = el?.querySelector<HTMLElement>(':scope > .column');
  if (!el || !column) return;
  column.style.minHeight = hold ? `${column.getBoundingClientRect().height}px` : '';
  // The room reserved for the prompt box may still grow with it (see `dock-float` in App.vue).
  const reserved = hold ? parseFloat(getComputedStyle(el).paddingBottom) : 0;
  el.style.paddingBottom = reserved > 0 ? `max(${reserved}px, var(--dock-h, 0px))` : '';
}
function selectionChanged() {
  const selection = window.getSelection();
  const el = scroller.value;
  if (!selection?.rangeCount || selection.isCollapsed || !el?.contains(selection.anchorNode)) {
    selecting.value = false;
    heldReply.value = undefined;
    holdExtent(el, false);
    return;
  }
  if (!selecting.value) holdExtent(el, true);
  selecting.value = true;
  pinned.value = false;
  stopFollowing();
  if (heldReply.value) return;
  const { tail, rows } = display.value;
  if (tail?.kind !== 'assistant' || !tail.streaming) return;
  const index = rows.length - 1;
  const row = el.querySelector(`[data-entry="${index}"]`);
  if (row && selection.getRangeAt(0).intersectsNode(row)) heldReply.value = { index, entry: tail };
}
// The chat can still grow after the selection starts, so keep its latest height before each change.
onBeforeUpdate(() => { if (selecting.value) holdExtent(scroller.value, true); });
watch(() => !pinned.value || selecting.value || conversationFindOpen.value, active => emit('reading', active));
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

const candidates = computed(() => transcriptHit.value && !props.snap.historyLoading ? transcriptRows(conversation.value, transcriptHit.value) : []);
function visitCandidate(index: number) {
  transcriptMatch.value = index;
  pinned.value = false;
  revealEntry(index);
}
function nextCandidate() {
  const rows = candidates.value;
  if (rows.length) visitCandidate(rows[(rows.indexOf(transcriptMatch.value) + 1) % rows.length]);
}
const find = timelineFinder();
const matches = computed(() => conversationFindOpen.value
  ? find(conversation.value, display.value.tail, term.value)
  : find([], undefined, ''));
const current = computed(() => matches.value.get(activeMatch.value));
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

/** Closes Find without moving what is being read. The bar sits above the scroller, and rows above
 *  the reading point can relayout a frame or two later (a run row regains its summary), so the
 *  current match (or the top row) is held at the same screen position while the column settles.
 *  The hold ends at the first scroll the reader makes, or when the view follows the end. */
function closeFind() {
  const el = scroller.value;
  const top = el && topAnchor(el);
  const row = el?.querySelector<HTMLElement>('.row.current-match')
    ?? (top ? el!.querySelector<HTMLElement>(`.row[data-entry="${top.entry}"], .row[data-run="${top.entry}"]`) : null);
  const screenTop = row?.getBoundingClientRect().top;
  conversationFindOpen.value = false;
  if (searchInput.value?.parentElement?.contains(document.activeElement)) el?.focus({ preventScroll: true });
  if (!el || !row || screenTop === undefined) return void nextTick(onScroll);
  let held = -1;
  const restore = () => {
    if (el !== scroller.value || !row.isConnected || pinned.value || (held >= 0 && el.scrollTop !== held)) return release();
    el.scrollTop += row.getBoundingClientRect().top - screenTop;
    held = lastTop = el.scrollTop;
  };
  const settle = new ResizeObserver(restore);
  const timer = setTimeout(() => release(), 300);
  function release() { settle.disconnect(); clearTimeout(timer); }
  nextTick(() => {
    restore();
    onScroll();
    if (el.firstElementChild) settle.observe(el.firstElementChild);
  });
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

// Compute on demand for Find or a settled reading position, not on every streaming delta.
const outline = computed(() => requestOutline(conversation.value));
const requestNumber = ref(0);
const selectedRequest = computed(() => outline.value[requestNumber.value]);
const requestSelect = ref<HTMLSelectElement | null>(null);
const related = computed(() => query.value.trim() ? [] : relatedRequests(outline.value, requestNumber.value));
// Native selects create every option eagerly. Keep endpoints and one page near the
// reader, with direct jumps to the next and previous pages.
const outlinePage = computed(() => {
  const start = Math.floor(requestNumber.value / HISTORY_BATCH) * HISTORY_BATCH;
  const end = Math.min(outline.value.length, start + HISTORY_BATCH);
  return { start, end, requests: outline.value.slice(start, end) };
});
function requestAt(entry: number) {
  const requests = outline.value;
  let lo = 0, hi = requests.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (requests[mid].index <= entry) lo = mid + 1; else hi = mid;
  }
  return lo - 1;
}
function cardScope(index: number, text: string) {
  if (!session.value || !/dial-app/i.test(text)) return;
  const request = outline.value[requestAt(index)];
  if (request) return JSON.stringify([session.value, request.id, index - request.index]);
}
const positionKey = computed(() => scrollKey(props.snap.workspace.root, props.snap.sessionId));
const bookmarks = ref(new Set<string>());
const bookmarkKey = computed(() => positionKey.value && `dial.requestBookmarks.${positionKey.value}`);
watch([conversationFindOpen, bookmarkKey], ([open]) => {
  if (!open) return;
  if (!transcriptHit.value) transcriptMatch.value = -1;
  const top = scroller.value && topAnchor(scroller.value);
  const entry = pinned.value ? lastUser.value : top?.entry ?? 0;
  requestNumber.value = Math.max(0, requestAt(entry));
  bookmarks.value = new Set();
  if (!bookmarkKey.value) return;
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(bookmarkKey.value) ?? '[]');
    if (Array.isArray(saved)) bookmarks.value = new Set(saved.filter(id => typeof id === 'string'));
  } catch { /* A corrupt or unavailable store should not prevent navigation. */ }
});
function toggleBookmark() {
  const key = bookmarkKey.value, request = selectedRequest.value;
  if (!key || !request) return;
  const next = new Set(bookmarks.value);
  if (!next.delete(request.id)) next.add(request.id);
  try {
    if (next.size) localStorage.setItem(key, JSON.stringify([...next]));
    else localStorage.removeItem(key);
    bookmarks.value = next;
  } catch { showToast('Could not save chat bookmarks'); }
}
function choosePrompt(number: number) {
  const request = outline.value[number];
  if (!request) return;
  query.value = '';
  requestNumber.value = number;
  pinned.value = false;
  revealEntry(request.index, 'prompt');
}

/** Scroll to the previous or next prompt you sent, relative to the top of the view. */
function stepPrompt(step: 1 | -1) {
  if (conversationFindOpen.value && !props.snap.historyLoading) return choosePrompt(requestNumber.value + step);
  const el = scroller.value;
  if (!el) return;
  const top = el.getBoundingClientRect().top + 8;
  const rows = [...el.querySelectorAll<HTMLElement>(".row.k-user")];
  const target = step < 0
    ? rows.filter((row) => row.getBoundingClientRect().top < top - 4).at(-1)
    : rows.find((row) => row.getBoundingClientRect().top > top + 4);
  if (!target) {
    const rows = conversation.value;
    for (let i = step < 0 ? firstEntry.value - 1 : endEntry.value; i >= 0 && i < rows.length; i += step) {
      if (rows[i].kind !== 'user') continue;
      pinned.value = false;
      revealEntry(i, 'prompt');
      return;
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

/** Actions over selected conversation text. */
const selectionActions = ref<InstanceType<typeof SelectionActions> | null>(null);
/** Quote a message, or the selection, into the prompt box. */
function quote(text: string, question = '') {
  const draft = draftFor(props.snap);
  draft.text = withQuote(draft.text, text) + question;
  window.getSelection()?.removeAllRanges();
  selectionActions.value?.clear();
  focusComposer();
}

onMounted(() => {
  window.addEventListener("keydown", findKey);
  document.addEventListener('selectionchange', selectionChanged);
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", findKey);
  document.removeEventListener('selectionchange', selectionChanged);
  emit('reading', false);
  revealVersion++;
  conversationFindOpen.value = false;
});
watch(searchInput, (el) => el?.focus());
watch([term, matches], ([q, list], [old]) => {
  if (q !== old || activeMatch.value < 0 || activeMatch.value >= list.length) showMatch(list.length ? 0 : -1);
}, { flush: 'post' });

const empty = computed(() => props.snap.entries.length === 0 && !props.snap.turnRunning);
const progressState = computed(() => turnProgress(props.snap));
const elapsedSecs = ref<number>();
watch([() => documentVisible.value && props.snap.turnRunning && !progressState.value?.waiting, () => props.snap.turnStartedAtMs], ([show, started], _, onCleanup) => {
  elapsedSecs.value = undefined;
  if (!show || started == null) return;
  const tick = () => { elapsedSecs.value = Math.max(0, (Date.now() - started) / 1000); };
  tick();
  const timer = setInterval(tick, 1000);
  onCleanup(() => clearInterval(timer));
}, { immediate: true });
/** What the jobs a paused turn waits for are doing. Asked for only while it is on screen. */
const jobStatus = ref('');
watch(() => documentVisible.value && props.snap.turnRunning && props.snap.waitingForBackground && props.snap.waitingJobs?.length
  ? JSON.stringify([props.snap.workspace.root, props.snap.sessionId, props.snap.engineId, props.snap.waitingJobs]) : '', (key, _, onCleanup) => {
  jobStatus.value = '';
  if (!key) return;
  const { workspace: { root }, sessionId, engineId, waitingJobs = [] } = props.snap;
  let stopped = false, timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => { stopped = true; clearTimeout(timer); });
  const refresh = async () => {
    try {
      const { jobs } = await listJobs(root, { sessionId, engineId }, { persistent: false });
      if (stopped) return;
      jobStatus.value = jobWaitStatus(jobs, waitingJobs);
      timer = setTimeout(refresh, 2000);
    } catch { if (!stopped) jobStatus.value = ''; /* The plain waiting line still holds. */ }
  };
  void refresh();
}, { immediate: true });
const progress = computed(() => progressState.value?.showElapsed
  ? turnProgress(props.snap, elapsedSecs.value, jobStatus.value)
  : progressState.value);
/** The engine is gone: calls it was running will not finish, so they show as interrupted. */
const stalled = computed(() => props.snap.connection.state === "failed" || props.snap.connection.state === "ended");

/** Last seen scroll position, to tell scrolling up from scrolling down. */
let lastTop = 0;
let lastExtent = 0;
let firstLayout = false;
function onScroll() {
  const el = scroller.value;
  // A preview's scroll events don't describe the reader's position in full history.
  if (!el || props.snap.historyLoading) return;
  const extent = el.scrollHeight - el.clientHeight;
  const distance = extent - el.scrollTop;
  // During hydration the browser can clamp the old bottom, then grow the column
  // before delivering scroll. Don't mistake that small correction for a reader
  // scrolling up. Wheel and key input already unpin before the event lands.
  // WebKit may also deliver a font clamp before the first resize observation,
  // even when the final extent is unchanged.
  const reflow = pinned.value && (firstLayout || extent !== lastExtent) && lastTop - el.scrollTop < 48;
  // At the end: follow. Moving up: the reader is leaving, even within a few lines of the end
  // (otherwise the next streamed update snaps them straight back down). Moving down near the
  // end: follow again. Moving down further up (a smooth jump to the end) keeps the current state.
  if (selecting.value || hasNewer.value) pinned.value = false;
  // Holding a control in place also scrolls; that is not the reader returning to the end.
  else if (holdFrame) { /* keep the current state */ }
  else if (distance <= 2) pinned.value = true;
  else if (el.scrollTop < lastTop - 1 && !reflow) pinned.value = false;
  else if (el.scrollTop > lastTop && distance < 48) pinned.value = true;
  lastTop = el.scrollTop;
  lastExtent = extent;
  selectionActions.value?.clear();
  scheduleReadingPosition();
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
  // A control in the transcript, such as a question's choices, used the key.
  if (event.defaultPrevented) return;
  if (['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' '].includes(event.key)) revealVersion++;
  if (event.target instanceof HTMLElement && event.target.closest("input, textarea, [contenteditable]")) return;
  if (["ArrowUp", "PageUp", "Home"].includes(event.key) || (event.key === " " && event.shiftKey)) {
    pinned.value = false;
    stopFollowing();
  }
}

// Opening a disclosure is reading, not incoming output. Keep its header under the pointer
// rather than letting the content resize pull the reader to the new bottom.
function onDisclosure(event: MouseEvent) {
  const trigger = event.target instanceof Element && event.target.closest<HTMLElement>(
    ':is(.row, .turn-summary, .transcript-footer) :is([aria-expanded], summary)');
  const opening = event.target instanceof Element && event.target.closest('.row [aria-expanded="false"], .row details:not([open]) > summary, .turn-summary [aria-expanded="false"], .transcript-footer details:not([open]) > summary');
  if (opening) {
    revealVersion++;
    pinned.value = false;
    stopFollowing();
  }
  if (trigger && !pinned.value) holdInPlace(trigger, !!opening);
}
/** Longer than any disclosure takes to open or close (see disclosure.ts). */
const HOLD_MS = 400;
/** How much of what a control opened has to clear the prompt box. */
const PEEK = 160;
let holdFrame = 0;
/** Keep a clicked control where it is while content above or below it changes height. One that opens
 * at the foot of the view rises with its content instead of opening it behind the prompt box. */
function holdInPlace(trigger: HTMLElement, opening: boolean) {
  const el = scroller.value;
  if (!el) return;
  releaseHold();
  const version = revealVersion;
  let place = trigger.getBoundingClientRect().top;
  const opened = opening && (trigger.closest('details') ?? trigger.closest('.answer-end') ?? trigger.closest('.row, .turn-summary, .transcript-footer'));
  const until = performance.now() + HOLD_MS;
  // The browser's own anchoring would answer the same height change a second time.
  el.style.overflowAnchor = 'none';
  function step(now: number) {
    holdFrame = 0;
    // Any scroll, key or press since the click means the reader has moved on.
    if (scroller.value !== el || revealVersion !== version || pinned.value || !trigger.isConnected) return releaseHold();
    const { top, bottom } = trigger.getBoundingClientRect();
    if (opened) {
      const shown = Math.min(opened.getBoundingClientRect().bottom - top, bottom - top + PEEK);
      const floor = el!.getBoundingClientRect().bottom - (parseFloat(getComputedStyle(el!).scrollPaddingBottom) || 0);
      place = Math.min(place, floor - shown);
    }
    const shift = top - place;
    if (Math.abs(shift) >= 0.5) setScrollTop(el!, el!.scrollTop + shift);
    if (now < until) holdFrame = requestAnimationFrame(step);
    else releaseHold();
  }
  holdFrame = requestAnimationFrame(step);
}
function releaseHold() {
  cancelAnimationFrame(holdFrame);
  holdFrame = 0;
  if (scroller.value) scroller.value.style.overflowAnchor = '';
}
onBeforeUnmount(releaseHold);

watch(pinned, (now) => {
  if (now) {
    requestedStart.value = null;
    unread.value = false;
    return;
  }
  stopFollowing();
  requestedStart.value ??= windowStart.value;
});

/** Follow actual layout growth, not each token. Retarget the same glide when several lines,
 * images or cards arrive together, so streaming never queues up scroll animations. */
let followFrame = 0;
let followTarget = 0;
let followTime = 0;
let followPos = 0;
let followSpeed = 0;
const motionPreference = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');
const reducedMotion = () => motionPreference?.matches ?? true;
function stopFollowing() {
  cancelAnimationFrame(followFrame);
  followFrame = 0;
}
function setScrollTop(el: HTMLElement, top: number) {
  el.scrollTop = top;
  lastTop = el.scrollTop;
  lastExtent = el.scrollHeight - el.clientHeight;
}
function lastRow(el: HTMLElement) {
  const rows = el.querySelectorAll<HTMLElement>('.row');
  return rows[rows.length - 1];
}
function followEnd(el: HTMLElement, immediate = false) {
  followTarget = Math.max(0, el.scrollHeight - el.clientHeight);
  // Skip the offscreen part of a long return rather than sweeping through pages of history.
  if (immediate || reducedMotion() || document.hidden) {
    stopFollowing();
    setScrollTop(el, followTarget);
    return;
  }
  const distance = followTarget - el.scrollTop;
  if (distance > el.clientHeight) setScrollTop(el, followTarget - el.clientHeight);
  if (Math.abs(distance) <= 1) {
    stopFollowing();
    if (distance) setScrollTop(el, followTarget);
    return;
  }
  if (followFrame) return;
  followTime = performance.now();
  followPos = el.scrollTop;
  followSpeed = 0;
  let row = lastRow(el), rowTop = row?.offsetTop ?? 0;
  // A critically damped spring: new lines retarget it without losing its speed, so growth that
  // arrives in bursts still reads as one movement.
  function step(now: number) {
    followFrame = 0;
    if (scroller.value !== el || !pinned.value || matches.value.length) return;
    if (reducedMotion()) return setScrollTop(el, followTarget);
    const dt = Math.min(.04, Math.max(.001, (now - followTime) / 1000));
    followTime = now;
    // Work folding above the answer would add its speed to the scroll's. Absorb it, so the answer
    // moves only as fast as the spring. If the browser already moved the page, continue from there.
    const newest = lastRow(el), newestTop = newest?.offsetTop ?? 0;
    if (Math.abs(el.scrollTop - followPos) > 1.5) followPos = el.scrollTop;
    else if (newest && newest === row) followPos += newestTop - rowTop;
    row = newest;
    rowTop = newestTop;
    followTarget = Math.max(0, el.scrollHeight - el.clientHeight);
    const time = .2, k = 2 / time, x = k * dt;
    const decay = 1 / (1 + x + .48 * x * x + .235 * x * x * x);
    const reach = Math.max(1600, Math.abs(followPos - followTarget) * 2.5) * time;
    const gap = Math.max(-reach, Math.min(reach, followPos - followTarget));
    const push = (followSpeed + k * gap) * dt;
    followSpeed = (followSpeed - k * push) * decay;
    followPos += (gap + push) * decay - gap;
    if (Math.abs(followTarget - followPos) < .5 && Math.abs(followSpeed) < 6) return setScrollTop(el, followTarget);
    setScrollTop(el, followPos);
    followFrame = requestAnimationFrame(step);
  }
  followFrame = requestAnimationFrame(step);
}
watch(scroller, (el, _, onCleanup) => {
  if (!el) return;
  firstLayout = true;
  if (pinned.value && !matches.value.length) followEnd(el, true);
  const observer = new ResizeObserver(() => {
    firstLayout = false;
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
  if (shift && !holdFrame) {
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
  revealVersion++;
  if (selecting.value) window.getSelection()?.removeAllRanges();
  if (!transcriptHit.value) transcriptMatch.value = -1;
  pinned.value = true;
  if (hasNewer.value) {
    requestedStart.value = null;
    void nextTick(() => { if (scroller.value === el && pinned.value) followEnd(el, true); });
  } else followEnd(el);
}

/** Index of the last entry that matches, or -1. */
function lastIndex(test: (entry: OpenSnapshot["entries"][number]) => boolean) {
  const entries = conversation.value;
  for (let i = entries.length - 1; i >= 0; i--) if (test(entries[i])) return i;
  return -1;
}
/** The last prompt can be undone (files included) once its turn has ended. */
const lastUser = computed(() => lastIndex((e) => e.kind === "user"));
/** The conversation with the notes inside work left silent, so names mark what is still in view. */
const spoken = computed(() => conversation.value.map((entry, i) => entry.kind === 'assistant' && inWork.value.has(i) ? { ...entry, text: '' } : entry));
/** Answers an Identity shaped: its name above the first, what it drew on under the last. */
const idMarks = computed(() => identityMarks(spoken.value, identityTurnsFor(root.value, session.value), running.value));
const answerNames = computed(() => identityNames(spoken.value));
/** Edit the Identity named on an answer, if it still exists. */
function editMarked(id: string) {
  if (identities.list.some((item) => item.id === id)) void openIdentityEditor(id);
  else showToast("That Identity was deleted");
}
const liveTranscript = computed(() => !props.snap.historyLoading && props.snap.connection.state === 'live');
const undoable = computed(() => liveTranscript.value && canUndo(props.snap));
/** The last turn failed: its error row offers to send the prompt again. */
const lastError = computed(() => (liveTranscript.value && canRetry(props.snap) ? lastIndex((e) => e.kind === "error") : -1));
/** The latest finished answer owns regeneration and the last inference details. */
const lastAnswer = computed(() => lastAnswerIndex({ entries: conversation.value, turnRunning: running.value }));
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
  const entries = conversation.value;
  let wanted = !running.value;
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.kind === "user") wanted = true;
    else if (entry.kind === 'error' || (entry.kind === 'assistant' && (entry.streaming || entry.abandoned))) wanted = false;
    else if (wanted && isAnswer(entry)) {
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


const endRequest = computed(() => {
  const request = ui.transcriptEndRequest;
  return request?.root === props.snap.workspace.root && request.id === props.snap.sessionId ? request : null;
});

// Land at the end before painting an explicit reopen, a saved preview, or the live transcript
// that replaces it. Once open, layout growth follows only while the reader stays at the end.
watch([() => props.snap.entries.length, scroller, () => props.snap.historyLoading, endRequest],
  ([, el, loading, request], [, , wasLoading, previousRequest]) => {
    const reopened = request && request !== previousRequest;
    if (el && (reopened || loading || wasLoading) && pinned.value && !matches.value.length) followEnd(el, true);
  }, { flush: 'post' });

// Finished wiring folds from a tall card to one line. The browser clamps the scroll position as the
// column shrinks, which must not read as the reader scrolling away from the end.
watch([() => boards.value?.entry.key, () => boards.value?.wired], () => {
  const el = scroller.value;
  if (el && pinned.value && !matches.value.length) followEnd(el, true);
}, { flush: 'post' });

watch(
  [positionKey, () => props.snap.historyLoading, endRequest],
  ([key, loading, request], [previous, wasLoading, previousRequest]) => {
    const switched = key !== previous;
    const loadingChanged = wasLoading !== loading;
    const reopened = request && request !== previousRequest;
    // Never carry the previous chat's or preview's requested start into full history.
    if (switched || loadingChanged || reopened) {
      requestedStart.value = null;
      heldReply.value = undefined;
        unread.value = false;
      selecting.value = false;
      pinned.value = true;
    }
    if (!switched && !reopened) return;
    revealVersion++;
    conversationFindOpen.value = false;
    query.value = "";
    activeMatch.value = -1;
    transcriptMatch.value = -1;
    selectionActions.value?.clear();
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
const runs = computed<Map<number, Run>>((previous) => keepRuns(previous, toolRuns(conversation.value, session.value, turnFiles.value, root.value)));
const runReviews = computed(() => reviewsByRun(runs.value, reviews.value));
/** Entries drawn by their run's line rather than as rows of their own. */
const inRun = computed(() => {
  const out = new Map<number, Run>();
  for (const run of runs.value.values()) for (const item of run.items) out.set(item.index, run);
  return out;
});
// When a new call absorbs an open thought, keep it visible. Later deltas must
// not reopen a run the reader has since closed.
watch(inRun, (next, previous) => {
  for (const [index, open] of thoughtOverrides.value) {
    const run = next.get(index);
    if (open && run && !previous.has(index)) setOpen(run, true);
  }
});
/** This request's steps, checked off in its work while the turn runs. */
const planSteps = ref<OpenSnapshot["plan"]>([]);
/** While a step is under way, what Dial is writing is that step's note until it outgrows one. */
const joining = computed(() => running.value && !stalled.value && planSteps.value.some(step => step.status === 'in_progress') && joinsStep(display.value.tail));
const works = computed<Map<number, TurnWork>>(previous => keepWork(previous, turnWork(conversation.value, runs.value, closingAnswers.value, session.value, joining.value)));
/** Entries drawn inside a work line, by the segment that holds them. */
const inWork = computed(() => {
  const out = new Map<number, TurnWork>();
  for (const work of works.value.values()) for (const item of work.items) {
    if (item.kind === 'run') for (const { index } of item.run.items) out.set(index, work);
    out.set(item.index, work);
  }
  return out;
});
/** The segment new work goes to: the turn's last one, while nothing but Dial's own words follows it. */
const liveWork = computed(() => {
  if (!running.value) return;
  const work = [...works.value.values()].at(-1);
  if (!work || work.start < lastUser.value) return;
  return conversation.value.slice(work.end + 1).every(entry => entry.kind === 'assistant' || bookkeeping(entry) || quiet(entry)) ? work : undefined;
});
/** Before the first call there is no segment yet, but the same line already says what is happening. */
const noWork: TurnWork = { start: -1, end: -1, key: '', items: [] };
const footWork = computed(() => running.value && !stalled.value && !liveWork.value
  && ((progress.value && !progress.value.tool && !progress.value.waiting) || planShown.value));
/** The first of the segments after the same prompt owns its plan's key. */
const planKeyAt = (prompt: number) => `${positionKey.value}:${prompt}`;
const promptOf = (work: TurnWork) => {
  for (let i = work.start; i >= 0; i--) if (conversation.value[i]?.kind === 'user') return i;
  return -1;
};
/** A question shows where the work paused for it. A reader who is further up gets it above the message
 *  box instead; so does a window too short for both. Settled when the question arrives. */
const questionHere = ref<string | null>(null);
watch([() => questionKey(props.snap), () => props.snap.historyLoading], ([key, loading]) => {
  questionHere.value = key && !loading && pinned.value && !matches.value.length ? key : null;
}, { immediate: true });
const shownQuestion = computed(() => questionInline.value && !props.snap.historyLoading ? questionHere.value : null);
const lastWorks = computed(() => {
  const last = new Map<number, number>();
  for (const work of works.value.values()) last.set(promptOf(work), work.start);
  return new Set(last.values());
});
/** Segments whose turn went on to answer or to more work, and the recorded result of a turn that has just one. */
const answeredWorks = computed(() => {
  const prompts = new Set([...closingAnswers.value].map(index => {
    while (index >= 0 && conversation.value[index]?.kind !== 'user') index--;
    return index;
  }));
  // Work that more work followed did not end there either.
  return new Set([...works.value.values()].filter(work => prompts.has(promptOf(work)) || !lastWorks.value.has(work.start)).map(work => work.start));
});
const worksByPrompt = computed(() => {
  const all = new Map<number, TurnWork[]>();
  for (const work of works.value.values()) all.set(promptOf(work), [...all.get(promptOf(work)) ?? [], work]);
  return all;
});
const workReviews = computed(() => {
  const out = new Map<number, Review>();
  for (const group of reviews.value.values()) for (const review of group) {
    const own = worksByPrompt.value.get(review.start);
    if (own?.length === 1) out.set(own[0].start, review);
  }
  return out;
});
function stepsOf(review: Review) {
  void planVersion.value;
  return fileSteps(worksByPrompt.value.get(review.start) ?? [], turnPlans.get(planKeyAt(review.start)), root.value);
}
const planVersion = ref(0);
function planOf(work: TurnWork) {
  void planVersion.value;
  return turnPlans.get(planKeyAt(work.items.length ? promptOf(work) : lastUser.value));
}
const openWorks = computed(() => new Set([...works.value.values()].filter(work =>
  ui.expanded.has(work.key) || work.items.some(item => item.kind === 'run' ? !folded(item.run)
    : item.index === highlighted.value || item.index === current.value?.entry)).map(work => work.start)));
function setWorkOpen(work: TurnWork, open: boolean) {
  if (open) return void ui.expanded.add(work.key);
  ui.expanded.delete(work.key);
  for (const item of work.items) if (item.kind === 'run') setOpen(item.run, false);
}
/** ⌥-click opens or closes the work of every turn, as in Finder's outline views. */
function toggleWork(work: TurnWork, event: MouseEvent) {
  const open = !openWorks.value.has(work.start);
  for (const each of event.altKey ? works.value.values() : [work]) setWorkOpen(each, open);
}
/** The streaming tail can be newer than the structural rows. */
const noteAt = (index: number, entry: Extract<OpenSnapshot['entries'][number], { kind: 'assistant' }>) => {
  const { rows, tail } = display.value;
  return index === rows.length - 1 && tail?.kind === 'assistant' ? tail : entry;
};
const firstRun = (work: TurnWork) => work.items.find(item => item.kind === 'run')?.index ?? work.start;
/** A turn that ends in an answer shows its results inside that answer's footer. */
const answered = (index: number) => conversation.value[index]?.kind === 'assistant' && !inWork.value.has(index) && reviews.value.has(index);
/** The review controls only this turn's activity, never its messages. */
function showSummaryWork(user: number, open: boolean) {
  const next = conversation.value.findIndex((entry, i) => i > user && entry.kind === 'user');
  for (const work of works.value.values()) {
    if (work.start > user && (next < 0 || work.start < next)) setWorkOpen(work, open);
  }
}
/** Rows that arrive after the conversation is drawn ease in; the history already there does not. */
const animateFrom = ref(Infinity);
watch([positionKey, () => props.snap.historyLoading], ([, loading]) => {
  animateFrom.value = Infinity;
  if (!loading) void nextTick(() => { animateFrom.value = props.snap.entries.length; });
}, { immediate: true });
watch(() => props.snap.entries.length, (length, before) => {
  if (length < animateFrom.value) animateFrom.value = length;
  // Undo can reuse these indices for a different reply.
  if (length < before) {
    for (const index of thoughtOverrides.value.keys()) if (index >= length) thoughtOverrides.value.delete(index);
  }
});
const rowKey = (item: Run['items'][number]) => runItemKey(props.snap.sessionId, item);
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
  if (open) ui.expanded.add(run.items.length === 1 ? rowKey(run.items[0]) : run.key);
  else {
    ui.expanded.delete(run.key);
    for (const item of run.items) ui.expanded.delete(rowKey(item));
  }
}
/** ⌥-click opens or closes every run in the conversation, as in Finder's outline views. */
function toggleFold(run: Run, event: MouseEvent) {
  const open = folded(run);
  if (!event.altKey) return setOpen(run, open);
  for (const each of runs.value.values()) setOpen(each, open);
}
/** The entry a search highlights, or -1. */
const highlighted = computed(() => current.value?.entry ?? transcriptMatch.value);
// Page by visible rows, not raw RPC entries: a folded run is one row and a turn's
// summary stays with its last row even if the last source entry was bookkeeping.
const rowIndices = computed(() => {
  const rows: number[] = [];
  conversation.value.forEach((entry, i) => {
    if (works.value.has(i) || reviews.value.has(i) || (!inWork.value.has(i) && (runs.value.has(i) || (!inRun.value.has(i) && !bookkeeping(entry))))) rows.push(i);
  });
  return rows;
});
const capacity = HISTORY_BATCH * 2;
// Leave one batch of headroom for new output. Evict only once that fills, so the
// scrolling animation can follow ordinary appends without removing height above it.
const page = computed<{ key: string | null; loading: boolean; start: number }>(previous => {
  const key = positionKey.value, loading = props.snap.historyLoading;
  const count = rowIndices.value.length;
  const latest = Math.max(0, count - HISTORY_BATCH);
  const fits = previous?.key === key && previous.loading === loading && count <= previous.start + capacity;
  const start = Math.min(latest, requestedStart.value ?? (fits ? previous.start : latest));
  return { key, loading, start };
});
const windowStart = computed(() => page.value.start);
const firstEntry = computed(() => rowIndices.value[windowStart.value] ?? 0);
const endEntry = computed(() => rowIndices.value[windowStart.value + capacity] ?? conversation.value.length);
const hasNewer = computed(() => endEntry.value < conversation.value.length);
const showReadingControls = computed(() => !matches.value.length && !pinned.value);
const renderedEntries = computed(() => {
  const { rows, tail } = display.value;
  const hold = heldReply.value;
  return rowIndices.value.slice(windowStart.value, windowStart.value + capacity)
    .map(index => {
      const entry = index === rows.length - 1 ? tail! : rows[index];
      return hold?.index === index && entry.kind === 'assistant' ? hold : { entry, index };
    });
});
function showFrom(index: number) {
  if (index >= firstEntry.value && index < endEntry.value) return;
  const rows = rowIndices.value;
  let lo = 0, hi = rows.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (rows[mid] <= index) lo = mid + 1; else hi = mid;
  }
  requestedStart.value = Math.max(0, lo - 1 - HISTORY_BATCH);
}

// Opening a chat returns to the place it was left at, unless it was left at the end. Tie the row
// to its request fingerprint, not just a potentially reused index.
type ReadingPosition = ScrollAnchor & { request: string; kind: string };
const readingPref = 'reading.v1';
let readingTimer: number | undefined;
let savedReading = false;
function rememberReading() {
  clearTimeout(readingTimer);
  const key = positionKey.value, el = scroller.value;
  if (!key || !el?.clientHeight || props.snap.historyLoading || matches.value.length || transcriptHit.value) return;
  if (pinned.value) {
    if (savedReading) setProjectPref(readingPref, key, null);
    savedReading = false;
    return;
  }
  const anchor = topAnchor(el);
  if (!anchor) return;
  const request = outline.value[requestAt(anchor.entry)];
  const entry = conversation.value[anchor.entry];
  if (!request || !entry) return;
  setProjectPref(readingPref, key, { ...anchor, entry: anchor.entry - request.index, request: request.id, kind: entry.kind });
  savedReading = true;
}
function scheduleReadingPosition() {
  clearTimeout(readingTimer);
  if (savedReading || !pinned.value) readingTimer = window.setTimeout(rememberReading, 250);
}
onMounted(() => window.addEventListener('pagehide', rememberReading));
// Leaving soon after a scroll must not lose the place. Synchronous, so it is saved while this chat
// is still the one drawn, never under the chat being opened.
watch(() => ui.opening, opening => { if (opening) rememberReading(); }, { flush: 'sync' });
onBeforeUnmount(() => {
  window.removeEventListener('pagehide', rememberReading);
  clearTimeout(readingTimer);
});
watch([positionKey, () => props.snap.historyLoading, () => !!conversation.value.length], ([key, loading, populated], [oldKey, wasLoading, wasPopulated]) => {
  if (key !== oldKey) {
    clearTimeout(readingTimer);
    savedReading = false;
  }
  if (!key || loading || !populated || (key === oldKey && !wasLoading && wasPopulated)) return;
  const resume = !endRequest.value && !transcriptHit.value;
  const saved = projectPref<ReadingPosition>(readingPref, key);
  if (!saved) return;
  if (!resume || !Number.isSafeInteger(saved.entry) || saved.entry < 0 || !Number.isFinite(saved.offset)) {
    setProjectPref(readingPref, key, null);
    return;
  }
  const requests = outline.value;
  const index = requests.findIndex(row => row.id === saved.request);
  if (index < 0) return;
  const entry = requests[index].index + saved.entry;
  if (entry >= (requests[index + 1]?.index ?? conversation.value.length) || conversation.value[entry]?.kind !== saved.kind) return;
  savedReading = true;
  pinned.value = false;
  showFrom(entry);
  void nextTick(() => {
    const el = scroller.value;
    if (!el || key !== positionKey.value || pinned.value || transcriptHit.value) return;
    const anchor = { entry, offset: saved.offset };
    if (!placeAnchor(el, anchor)) return jumpToEnd();
    // WebKit can lay out the first rows with fallback fonts. Re-anchor once after
    // painting, but never override a reader who has already moved on.
    const top = el.scrollTop, version = revealVersion;
    requestAnimationFrame(() => void document.fonts.ready.then(() => {
      if (scroller.value === el && version === revealVersion && !pinned.value && el.scrollTop === top) placeAnchor(el, anchor);
    }));
  });
}, { immediate: true });
// Sliding the window can remove more height than it adds, so a resize alone cannot
// signal that we must follow. Never carry a page lock back into live output.
watch(windowStart, () => {
  if (scroller.value && pinned.value && !matches.value.length) followEnd(scroller.value, true);
}, { flush: 'post' });

watch([transcriptHit, candidates], ([hit, rows], old) => {
  // Consume an exact jump once. Keep the local highlight until navigation, but
  // release the search and never rescan it as more rows arrive.
  if (!hit && old?.[1]?.length === 1) return;
  if (hit === old?.[0] && rows.includes(transcriptMatch.value)) return;
  transcriptMatch.value = -1;
  if (hit && conversationFindOpen.value) closeFind();
  if (rows.length === 1) {
    visitCandidate(rows[0]);
    ui.transcriptJump = null;
    scheduleReadingPosition();
  }
}, { flush: 'post', immediate: true });

const historyEdge = ref<HTMLElement | null>(null);
const newerEdge = ref<HTMLElement | null>(null);
const drawingOlder = ref(false);
watch([scroller, historyEdge, newerEdge, windowStart, () => props.snap.historyLoading, selecting], ([el, older, newer, start, loading, selected], _, onCleanup) => {
  if (!el || (!older && !newer) || loading || selected) return;
  let frame = 0;
  let active = true;
  const observer = new IntersectionObserver(changes => {
    const edge = changes.find(change => change.isIntersecting)?.target;
    if (!active || !edge || frame) return;
    const previous = edge === older;
    if (newer || el.scrollHeight - el.scrollTop - el.clientHeight > 2) pinned.value = false;
    drawingOlder.value = previous;
    // Let the older-history status paint. Measure the reader's actual position after the wait.
    frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(async () => {
        frame = 0;
        drawingOlder.value = false;
        if (!active || scroller.value !== el || windowStart.value !== start) return;
        const rect = edge.getBoundingClientRect(), view = el.getBoundingClientRect();
        if (rect.bottom < view.top || rect.top > view.bottom) return;
        const anchor = pinned.value ? null : topAnchor(el);
        requestedStart.value = Math.max(0, start + (previous ? -HISTORY_BATCH : HISTORY_BATCH));
        await nextTick();
        if (!anchor || scroller.value !== el || pinned.value || !placeAnchor(el, anchor)) return;
        // Newly mounted rows can finish layout after nextTick, even on WebKit
        // with native anchoring. Correct once before paint unless the reader moved.
        const top = el.scrollTop;
        const settled = new ResizeObserver(() => {
          settled.disconnect();
          if (scroller.value === el && !pinned.value && el.scrollTop === top) placeAnchor(el, anchor);
        });
        settled.observe(el);
      });
    });
  }, { root: el });
  if (older) observer.observe(older);
  if (newer) observer.observe(newer);
  onCleanup(() => {
    active = false;
    cancelAnimationFrame(frame);
    observer.disconnect();
    drawingOlder.value = false;
  });
}, { flush: 'post' });
function chooseCheckpoint(path: string, turn?: number | null) {
  // RecordedTurns focuses the panel after nextTick. Make its footer visible first.
  revealVersion++;
  pinned.value = false;
  if (hasNewer.value) requestedStart.value = Math.max(0, rowIndices.value.length - HISTORY_BATCH);
  recorded.value?.chooseCheckpoint(path, turn);
}
const resultsSlot = computed(() => props.snap.connection.state === 'live' ? props.snap.sessionId : null);
const reserveResultsSlot = computed(() => resultsSlot.value || (props.snap.connection.state === 'starting' && props.snap.sessionId));
const planShown = computed(() => props.snap.turnRunning && planSteps.value.length > 0);
watch([() => props.snap.turnRunning, () => props.snap.plan, () => planKeyAt(lastUser.value)], ([running, plan, key]) => {
  const known = turnPlans.get(key);
  if (!running && !known) return void (planSteps.value = []);
  const steps = requestSteps(key, plan, conversation.value, lastUser.value);
  planSteps.value = steps;
  // The last step is often ticked in the same update that ends the turn.
  const ending = !!known && steps.length === known.tasks.length && steps.every((task, i) => task.text === known.tasks[i].text);
  if (!steps.length || (!running && !ending)) return;
  rememberPlan(key, steps, conversation.value, lastUser.value);
  planVersion.value++;
}, { immediate: true });
</script>

<template>
  <LoadingRows v-if="empty && snap.historyLoading" class="history-loading" label="Loading chat" />
  <EmptyState v-else-if="empty" :snap="snap" />
  <div v-if="conversationFindOpen && !empty" class="find-bar" @keydown.esc.stop.prevent="closeFind">
    <Icon name="search" :size="15" />
    <input
      ref="searchInput" v-model="query" placeholder="Find in chat" aria-label="Find in chat"
      @keydown.enter.prevent="stepMatch($event.shiftKey ? -1 : 1)"
    />
    <span class="match-count" role="status">{{ term.trim() ? (matches.length ? `${matchNumber} of ${matches.length}` : 'No matches') : '' }}</span>
    <button aria-label="Previous occurrence" title="Previous occurrence" :disabled="!matches.length" @click="stepMatch(-1)"><Icon name="arrowUp" :size="14" /></button>
    <button aria-label="Next occurrence" title="Next occurrence" :disabled="!matches.length" @click="stepMatch(1)"><Icon name="arrowDown" :size="14" /></button>
    <button aria-label="Close chat search" title="Close chat search" @click="closeFind"><Icon name="cross" :size="14" /></button>
    <nav v-if="!snap.historyLoading && outline.length" class="outline" aria-label="Chat outline">
      <button aria-label="Show selected request" title="Show selected request" :disabled="!selectedRequest" @click="choosePrompt(requestNumber)"><Icon name="list" :size="15" /></button>
      <button aria-label="Previous request" title="Previous request" :disabled="!requestNumber" @click="stepPrompt(-1)"><Icon name="arrowUp" :size="14" /></button>
      <button aria-label="Next request" title="Next request" :disabled="requestNumber >= outline.length - 1" @click="stepPrompt(1)"><Icon name="arrowDown" :size="14" /></button>
      <select ref="requestSelect" aria-label="Jump to a request" :title="selectedRequest?.title" :value="requestNumber" @change="choosePrompt(Number(($event.target as HTMLSelectElement).value))">
        <option v-if="outlinePage.start" value="0">First request</option>
        <option v-if="outlinePage.start > 1" :value="outlinePage.start - 1">Earlier requests…</option>
        <option v-for="(request, n) in outlinePage.requests" :key="request.id" :value="outlinePage.start + n">{{ bookmarks.has(request.id) ? '★ ' : '' }}{{ outlinePage.start + n + 1 }}. {{ request.title }}</option>
        <option v-if="outlinePage.end < outline.length - 1" :value="outlinePage.end">Later requests…</option>
        <option v-if="outlinePage.end < outline.length" :value="outline.length - 1">Last request ({{ outline.length }})</option>
      </select>
      <button v-if="bookmarkKey && selectedRequest" aria-label="Bookmark selected request" :title="bookmarks.has(selectedRequest.id) ? 'Remove bookmark' : 'Bookmark selected request'" :aria-pressed="bookmarks.has(selectedRequest.id)" @click="toggleBookmark"><Icon name="bookmark" :size="15" /></button>
    </nav>
    <nav v-if="!snap.historyLoading && related.length" class="related" aria-label="Related requests">
      <span>Related</span>
      <button v-for="request in related" :key="request.id" :title="request.title" @click="requestSelect?.focus(); choosePrompt(request.number)">
        <span class="ordinal">{{ request.number + 1 }}</span>
        <span class="truncate">{{ request.title }}</span>
      </button>
    </nav>
  </div>
  <div v-if="transcriptHit && !conversationFindOpen && (transcriptMatch < 0 || candidates.length > 1)" class="search-preview" role="status">
    <Icon name="search" :size="14" />
    <span class="truncate"><strong>{{ candidates.length > 1 ? `${candidates.length} identical messages` : 'Saved search result' }}</strong> · {{ transcriptHit.snippet }}</span>
    <button v-if="candidates.length > 1" class="btn btn-secondary" @click="nextCandidate">{{ transcriptMatch < 0 ? 'Show first' : `Next (${candidates.indexOf(transcriptMatch) + 1}/${candidates.length})` }}</button>
    <button class="btn btn-secondary" @click="ui.transcriptJump = null">Dismiss</button>
  </div>
  <div v-if="!empty" :key="positionKey ?? undefined" ref="scroller" class="scroller" role="region" aria-label="Conversation"
    :class="{ following: pinned, 'voice-conversation': snap.voice.phase !== 'off' }" tabindex="-1" @scroll.passive="onScroll" @wheel.passive="onWheel" @keydown="onScrollKey" @pointerdown.capture="revealVersion++" @click.capture="onDisclosure" @click="animateDetails" @mouseup="selectionActions?.check()" @keyup.shift="selectionActions?.check()">
    <div class="column">
      <div v-if="windowStart > 0 && !snap.historyLoading" ref="historyEdge" class="older-history"
        :role="drawingOlder ? 'status' : undefined">
        <span v-if="drawingOlder">Loading older messages…</span>
      </div>
      <template v-for="{ entry, index } in renderedEntries" :key="entry.kind === 'tool' ? entry.key : index">
        <div v-if="works.get(index)" v-anchor-row class="row k-work" :class="{ enter: index >= animateFrom }" :data-run="index">
          <button v-if="works.get(index)!.items.some(item => item.kind === 'run')" class="inspect" title="Open in Activity" aria-label="Open in Activity" @click="inspectActivity(firstRun(works.get(index)!))"><Icon name="arrowUp" :size="14" /></button>
          <WorkLine :work="works.get(index)!" :root="root" :open="openWorks.has(index)" :live="works.get(index) === liveWork && !stalled" :stalled="stalled" :progress="progress" :question="works.get(index) === liveWork ? shownQuestion : null" :plan="planOf(works.get(index)!)?.tasks" :began="planOf(works.get(index)!)?.began" :whole="lastWorks.has(index)" :answered="answeredWorks.has(index)" :review="workReviews.get(index)" @toggle="toggleWork(works.get(index)!, $event)">
            <template #progress><WorkingIndicator v-if="progress && !progress.tool" inline :label="progress.label" :detail="progress.detail" :meta="progress.meta" :elapsed="progress.showElapsed ? undefined : elapsedSecs" :fraction="progress.fraction" :can-wrap-up="progress.thinking && snap.connection.state === 'live'" :wrapping-up="wrappingUp" :cache-state="progress.cacheState" @wrap-up="wrapUpThinking" /></template>
            <template #item="{ item, mode }">
              <div v-if="item.kind === 'run'" class="k-run" :data-run="item.index">
                <ToolRun :mode="mode" :planned="!!planOf(works.get(index)!)" :answered="answeredWorks.has(index)" :review="runReviews.get(item.index)" :run="item.run" :root="root" open :session="snap.sessionId" :match="highlighted" :occurrence="current" :stalled="stalled" :preview-reasoning="snap.showThinking !== false" :reasoning-open="reasoningOpen" @toggle="toggleFold" @toggle-thought="toggleThought" />
              </div>
              <div v-else-if="item.kind === 'note'" class="work-note" :class="{ live: mode === 'live', abandoned: item.entry.abandoned, 'current-match': item.index === highlighted }" :data-entry="item.index">
                <ReasoningDisclosure v-if="noteAt(item.index, item.entry).reasoning" :text="noteAt(item.index, item.entry).reasoning" :open="reasoningOpen(item.index)" :active="noteAt(item.index, item.entry).streaming" :preview="snap.showThinking !== false" :match="current?.entry === item.index && current.field === 'reasoning' ? current : undefined" @toggle="toggleThought(item.index)" />
                <span v-if="item.entry.abandoned" class="discarded">Discarded attempt</span>
                <div v-if="current?.entry === item.index && current.field === 'text'" class="search-source"><FindText :text="item.entry.text" :match="current" /></div>
                <Markdown v-else-if="noteAt(item.index, item.entry).text.trim()" nested :text="noteAt(item.index, item.entry).text" :streaming="noteAt(item.index, item.entry).streaming" :workspace-root="root" />
              </div>
              <WorkNotice v-else-if="mode === 'flat'" class="work-status" :data-entry="item.index" :message="item.entry.message" :kind="item.entry.noticeKind" :match="current?.entry === item.index ? current : undefined" />
            </template>
          </WorkLine>
          <LiveResearch v-if="works.get(index) === liveWork && !stalled" :key="lastUser" :entries="conversation" :start="lastUser" />
        </div>
        <div v-else-if="runs.get(index) && !inWork.has(index)" v-anchor-row class="row k-run" :class="{ enter: index >= animateFrom }" :data-run="index">
          <button class="inspect" title="Open in Activity" aria-label="Open in Activity" @click="inspectActivity(index)"><Icon name="arrowUp" :size="14" /></button>
          <BoardCard v-if="isBoardEntry(entry) && highlighted !== index" :entry="entry" :current="index === boards?.index" :wired="index !== boards?.index || boards.wired" :running="snap.turnRunning" />
          <ToolRun v-else :review="runReviews.get(index)" :run="runs.get(index)!" :root="root" :open="openRuns.has(index)" :session="snap.sessionId" :match="highlighted" :occurrence="current" :stalled="stalled" :preview-reasoning="snap.showThinking !== false" :reasoning-open="reasoningOpen" @toggle="toggleFold" @toggle-thought="toggleThought" />
        </div>
        <div v-else-if="!inRun.has(index) && !inWork.has(index) && !bookkeeping(entry)" v-anchor-row class="row" :class="[`k-${entry.kind}`, { closing: closingAnswers.has(index), 'current-match': index === highlighted, enter: index >= animateFrom }]" :data-entry="index">
          <UserRow v-if="entry.kind === 'user'" :snapshot="snapshot" :session="snap.sessionId" :root="snap.workspace.root" :running="snap.turnRunning" :entry="entry" :index="index" :match="current?.entry === index ? current : undefined" :highlighted="highlighted === index" :last="index === lastUser" :undoable="undoable" :live="liveTranscript" @quote="quote" />

          <AssistantRow
            v-else-if="entry.kind === 'assistant'"
            :index="index"
            :snapshot="snapshot"
            :root="snap.workspace.root"
            :card-scope="cardScope(index, entry.text)"
            :preview="snap.showThinking !== false"
            :inference="index === lastAnswer ? snap.lastInference : undefined"
            :output-tokens="index === lastAnswer ? snap.turnOutputTokens : undefined"
            :entry="entry"
            :earlier-copy="copies.has(index) && highlighted !== index"
            :match="current?.entry === index ? current : undefined"
            :mark="idMarks.get(index)"
            :name="answerNames.get(index)"
            :closing="closingAnswers.has(index)"
            :last="index === lastAnswer"
            :reasoning-open="reasoningOpen(index)"
            :move="proposedMove?.index === index ? proposedMove : null"
            :can-regenerate="index === lastAnswer && index > lastUser && undoable"
            :live="liveTranscript"
            :reading="readingEntry === index && snap.voice.reading"
            @quote="quote"
            @read="toggleReading(index, entry.text)"
            @toggle-thought="toggleThought(index)"
            @edit-identity="editMarked"
          >
            <template v-if="answered(index)" #results>
              <TurnSummary
                v-for="review in entry.kind === 'assistant' ? reviews.get(index) : []"
                :key="review.start"
                :class="{ 'summary-enter': index >= animateFrom }"
                :review="review"
                :root="snap.workspace.root"
                :git="gitView"
                :checkpoints="!!recorded && !snap.turnRunning" :results="!!recorded" :steps="stepsOf(review)"
                @evidence="evidence"
                @checkpoint="chooseCheckpoint($event, review.tracking?.changeset?.checkpoint_turn)"
                @undo="recorded?.restoreTurn($event)"
                @work="showSummaryWork(review.start, $event)"
              />
            </template>
          </AssistantRow>

          <div v-else-if="entry.kind === 'notice' && entry.noticeKind === 'steer'" class="user" aria-label="Your mid-turn note">
            <div class="bubble user-text"><FindText v-if="current?.entry === index" :text="entry.message" :match="current" /><template v-else>{{ entry.message }}</template></div>
          </div>
          <div v-else-if="entry.kind === 'notice' && entry.lane === 'alert'" class="alert">
            <FindText v-if="current?.entry === index" :text="entry.message" :match="current" /><template v-else>{{ entry.message }}</template>
          </div>
          <WorkNotice v-else-if="entry.kind === 'notice'" class="divider" :message="entry.message" :kind="entry.noticeKind" :match="current?.entry === index ? current : undefined" />

          <ErrorRow v-else-if="entry.kind === 'error'" :snapshot="snapshot" :entry="entry" :match="current?.entry === index ? current : undefined" :last="index === lastError" />
        </div>
        <TurnSummary
          v-for="review in answered(index) ? [] : reviews.get(index)"
          :key="review.start"
          :class="{ 'summary-enter': index >= animateFrom }"
          :review="review"
          :root="snap.workspace.root"
          :git="gitView"
          :checkpoints="!!recorded && !snap.turnRunning" :results="!!recorded" :steps="stepsOf(review)"
          @evidence="evidence"
          @checkpoint="chooseCheckpoint($event, review.tracking?.changeset?.checkpoint_turn)"
          @undo="recorded?.restoreTurn($event)"
          @work="showSummaryWork(review.start, $event)"
        />
      </template>

      <div v-if="hasNewer" ref="newerEdge" class="newer-history" aria-hidden="true" />
      <!-- Reserve one footer slot through session hydration and the working/results handoff. -->
      <div v-show="!hasNewer" v-if="reserveResultsSlot || footWork" class="transcript-footer">
        <RecordedTurns ref="recorded" v-if="resultsSlot && !snap.historyLoading" :key="JSON.stringify([snap.workspace.root, snap.sessionId, snap.engineId])" :root="snap.workspace.root" :session="resultsSlot" :engine-id="snap.engineId" :running="snap.turnRunning" />
        <!-- The same line the work moves into once the first call arrives. -->
        <WorkLine v-if="footWork" :work="noWork" :root="root" :open="false" live :stalled="false" :progress="progress" :question="shownQuestion" :plan="planShown ? planSteps : null" :whole="true">
          <template #progress><WorkingIndicator v-if="progress && !progress.tool" :key="positionKey ?? undefined" inline :label="progress.label" :detail="progress.detail" :meta="progress.meta" :elapsed="progress.showElapsed ? undefined : elapsedSecs" :fraction="progress.fraction" :can-wrap-up="progress.thinking && snap.connection.state === 'live'" :wrapping-up="wrappingUp" :cache-state="progress.cacheState" @wrap-up="wrapUpThinking" /></template>
        </WorkLine>
      </div>
    </div>
    <Transition name="pill"><div v-if="showReadingControls" class="jump">
      <button :class="{ unread: unread || shownQuestion }" title="Jump to the latest message"
        aria-label="Jump to the latest message" :aria-description="unread ? 'New text below' : undefined" @click="jumpToEnd">
        {{ shownQuestion ? 'Question' : unread ? 'New text' : 'Latest' }}
        <Icon name="arrowDown" :size="14" />
      </button>
    </div></Transition>
  </div>
  <SelectionActions ref="selectionActions" :snap="snap" :within="scroller" @quote="quote" />
</template>

<style scoped src="./timeline/rowParts.css"></style>
<style scoped>
.history-loading { margin: auto; }
.search-preview {
  display: flex;
  align-items: center;
  gap: var(--space-sm);
  margin: 0 0 var(--space-lg);
  padding: var(--space-xs-sm) var(--space-xs-sm) var(--space-xs-sm) var(--space-md);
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
  flex-wrap: wrap;
  margin: 0 var(--space-xl);
  padding: var(--space-xs) var(--space-sm);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-md);
  background: var(--glass);
  color: var(--text-muted);
}
.outline { order: 1; flex: 1 0 100%; display: flex; align-items: center; gap: 4px; min-width: 0; border-top: 1px solid var(--border); padding-top: 4px; }
.outline select { flex: 1; min-width: 0; font-size: var(--text-sm); text-overflow: ellipsis; }
.outline button[aria-pressed=true] { background: var(--hover); color: var(--accent); }
.outline button[aria-pressed=true] :deep(svg) { fill: currentColor; }
.find-bar input {
  flex: 1;
  min-width: 0;
  height: 30px;
  color: var(--text);
  background: transparent;
  border: 0;
  font: inherit;
}
.match-count { font-size: var(--text-xs); white-space: nowrap; }
.find-bar button { display: grid; place-items: center; width: 28px; height: 28px; border-radius: var(--radius-sm); }
.find-bar button:hover:not(:disabled) { background: var(--hover); }
.find-bar button:disabled { opacity: var(--disabled); }
.related {
  order: 2; display: flex; flex: 1 0 100%; min-width: 0; align-items: center;
  gap: var(--space-xs); font-size: var(--text-xs); padding-inline: var(--space-xs);
}
.related button {
  display: flex; gap: var(--space-xs); width: auto; min-width: 0; padding-inline: var(--space-sm);
  color: var(--text); background: color-mix(in srgb, var(--accent) 6%, transparent);
  border-radius: var(--radius-md); font: inherit;
}
.related .ordinal { color: var(--accent); font-variant-numeric: tabular-nums; font-weight: 600; }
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
  scroll-padding-block: 12px;
  transition-property: none;
  -webkit-mask-image: linear-gradient(to bottom, transparent 0, #000 24px, #000 calc(100% - 16px), transparent 100%);
  mask-image: linear-gradient(to bottom, transparent 0, #000 24px, #000 calc(100% - 16px), transparent 100%);
}
.has-backdrop .scroller {
  -webkit-mask-image: none;
  mask-image: none;
}
.scroller.following { overflow-anchor: none; }
/* Focused only from code (closing find), to keep arrow-key scrolling; no ring needed. */
.scroller:focus { outline: none; }
/* Soft top/bottom fades are handled by mask-image on .scroller so they work over any surface. */
.column {
  position: relative;
  max-width: var(--content);
  margin: 0 auto;
  padding: var(--space-xl) var(--space-xl) var(--space-lg);
}
.row {
  margin-top: var(--space-md);
}
/* Leave the same inset that the previous/next prompt shortcuts measure. */
.row.k-user { scroll-margin-top: 8px; }
.newer-history { height: 28px; overflow-anchor: none; }
.older-history {
  min-height: 28px;
  display: grid;
  place-items: center;
  color: var(--text-muted);
  font-size: var(--text-sm);
  overflow-anchor: none;
}
.transcript-footer { display: flow-root; min-height: 44px; padding-top: 4px; }
/* A very short window needs that space for the answer itself. */
@media (max-height: 480px) { .transcript-footer { min-height: 0; } }
.row:first-child {
  margin-top: 0;
}
.row.k-run { position: relative; margin-top: var(--space-sm); padding-right: 30px; }
.row.k-run + .row:not(.k-user, .closing) { margin-top: var(--space-sm-md); }
.row.k-run + .row.closing { margin-top: var(--space-lg-xl); }
.row.k-user + .row.k-run { margin-top: var(--space-md); }
.row.k-run:first-child { margin-top: 0; }
.row.k-work { position: relative; margin-top: var(--space-lg); padding-right: 30px; }
.row.k-work:first-child { margin-top: 0; }
.row.k-work + .row.k-assistant { margin-top: var(--space-lg-xl); }
.work-note { margin: 2px 0 var(--space-xs-sm); font-size: var(--text-md); color: var(--text-muted); }
.work-note :deep(.prose) { --reading-size: var(--text-md); font-size: var(--text-md); line-height: 1.6; color: inherit; }
.work-note :deep(.prose > * > :first-child) { margin-top: 0; }
.work-note :deep(.prose > :last-child > :last-child) { margin-bottom: 0; }
.work-note.live { color: var(--text); }
.work-note.live :deep(.prose) { --reading-size: 15.5px; font-size: var(--reading-size); }
.work-note.abandoned { opacity: .6; }
.discarded { font-size: var(--text-sm); color: var(--text-faint); }
.work-note.current-match { outline: 1px solid var(--accent); outline-offset: 5px; border-radius: var(--radius-sm); }
.work-status { padding-block: 2px; font-size: var(--text-sm); color: var(--text-muted); }
.row.k-notice:has(.divider), .row.k-notice:has(.divider) + .k-run { margin-top: var(--space-xs); }
.inspect {
  position: absolute; top: 0; right: 0; width: 26px; height: 26px;
  display: grid; place-items: center; border-radius: var(--radius-sm); color: var(--text-muted);
}
.inspect :deep(svg) { transform: rotate(45deg); }
.inspect:hover, .inspect:focus-visible { color: var(--text); background: var(--hover); }
@media (hover: hover) {
  :is(.k-run, .k-work):not(:hover):not(:focus-within) .inspect { opacity: 0; }
}
.has-backdrop.photo .scroller {
  background: linear-gradient(90deg, transparent, color-mix(in srgb, var(--bg) 24%, transparent) 20% 80%, transparent);
}
.row.k-user {
  display: flex;
  justify-content: flex-end;
  margin-top: 44px;
}
.row.k-user:first-child { margin-top: 0; }
.row.k-user + .row.k-user, .row.k-assistant + .row.k-assistant { margin-top: var(--space-sm); }
.row.k-user + .row.k-assistant { margin-top: var(--space-xl); }
.row.k-assistant:not(.closing) + .row.closing { margin-top: var(--space-lg); }
/* Set on the text itself: on the scroller, every element in the chat would restyle as a side panel
   moves. `:where` lets a work note keep its own size. */
:where(.voice-conversation, .reading-focus .scroller) :deep(:is(.prose, .bubble, .user-text)) { --reading-size: calc(var(--transcript-size, 16px) + 2px); }
.row.k-assistant:has(.voice-state.active) {
  border-inline-start: 2px solid var(--accent);
  padding-inline-start: var(--space-md);
}
@media (max-width: 600px) {
  .column { padding-inline: var(--space-md); }
}
.k-notice > .user { margin-inline-start: auto; }
/* A row whose actions wait out of sight keeps their room; the next row closes up to it, so
   nothing moves when they appear. */
.row:has(.message-footer > .actions.mid) + .row:not(.k-user) {
  margin-top: 0;
}
.jump {
  position: absolute;
  inset: auto 0 8px;
  display: flex;
  gap: var(--space-sm);
  justify-content: center;
  pointer-events: none;
}
.jump button {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  padding: 6px 14px;
  border-radius: 99px;
  background: var(--raised);
  color: var(--text-strong);
  font-size: var(--text-base);
  box-shadow: 0 4px 18px rgb(0 0 0 / 18%), inset 0 0 0 1px var(--border-strong);
  pointer-events: auto;
  transition: background var(--dur-fast) var(--ease);
}
.jump button.unread::before { content: ""; width: 7px; height: 7px; border-radius: 50%; background: var(--accent); }
.jump button:hover { background: color-mix(in srgb, var(--raised) 88%, var(--text)); }
.pill-enter-active, .pill-leave-active { transition: opacity var(--dur-base) var(--ease), transform var(--dur-base) var(--ease); }
.pill-enter-from, .pill-leave-to { opacity: 0; transform: translateY(6px); }
.alert, .divider { overflow-wrap: anywhere; }
.alert {
  padding: var(--space-xs-sm) var(--space-sm-md);
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--warning) 6%, transparent);
  color: var(--warning);
  font-size: var(--text-sm);
  user-select: text;
  -webkit-user-select: text;
}
/* Engine notices sit on the same rail as tool calls; neighbours join into one quiet thread. */
.divider {
  font-size: var(--text-sm);
  color: var(--text-muted);
  padding-block: 2px;
}
.row.k-notice:has(.divider) + .row.k-notice:has(.divider) { position: relative; margin-top: 0; }
.row.k-notice:has(.divider) + .row.k-notice:has(.divider)::before {
  content: "";
  position: absolute;
  inset-inline-start: 7px;
  top: calc(-1lh / 2 + 9px);
  height: calc(1lh - 14px);
  width: 1px;
  background: var(--border-strong);
}
/* A compaction is a real boundary: what came before is now a summary. */
.divider.is-compaction { align-items: center; color: var(--text-faint); font-size: var(--text-xs); padding-block: var(--space-sm); }
.divider.is-compaction::after { content: ""; flex: 1; height: 1px; background: var(--border-strong); }
@media (prefers-reduced-motion: no-preference) {
  .row.enter { animation: row-enter var(--dur-base) var(--ease); }
  .summary-enter { animation: receipt-enter var(--dur-base) var(--ease); }
  @keyframes row-enter { from { opacity: .55; transform: translateY(4px); } }
  @keyframes receipt-enter { from { opacity: 0; } }
}
</style>
