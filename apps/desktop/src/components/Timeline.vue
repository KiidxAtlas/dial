<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { conversationFindOpen } from "../commands";
import { entryKey, focusComposer, toggle, ui } from "../ui";
import { engine, showToast, workspaceChange } from "../bridge";
import { workspaceGitApi } from "../workspaceGitApi";
import { queuedRefresh } from "../queuedRefresh";
import type { GitStatusView } from "../workspaceGit";
import { engineCall } from "../engineTools";
import { canRetry, canUndo, copyText } from '../sessionActions';
import { draftFor } from "../drafts";
import { withQuote } from "../quote";
import type { OpenSnapshot } from "../types";
import Markdown from "./Markdown.vue";
import ToolRun from "./ToolRun.vue";
import EmptyState from "./EmptyState.vue";
import Icon from "./Icon.vue";
import WorkingIndicator from "./WorkingIndicator.vue";
import { keepReviews, turnReviews, type Review } from "../turnReview";
import RecordedTurns from './RecordedTurns.vue';
import TurnSummary from "./TurnSummary.vue";
import { bookkeeping, keepRuns, keepSpoken, phaseOf, spokenLines, toolRuns, type ToolRun as Run } from "../toolFolds";
import { turnProgress } from "../turnProgress";
import { findOccurrences, transcriptCandidates } from '../chatFind';
import FindText from './FindText.vue';
import { identityTurnsFor, openIdentityEditor, identities } from "../identities";
import { identityMarks, identityNames } from "../identityTurns";
import { HISTORY_BATCH, readingOffsetChange, scrollKey, type ScrollAnchor } from "../chatScroll";
import { chatMoveProposal } from '../chatMoveProposal';
import WorkedFor from './WorkedFor.vue';
import PlanCard from './PlanCard.vue';
import { recordTurnDuration, turnDuration, workFolds as foldWork, workLabel, type WorkFold } from '../workFolds';
import SelectionActions from './SelectionActions.vue';
import AssistantRow from './timeline/AssistantRow.vue';
import ErrorRow from './timeline/ErrorRow.vue';
import UserRow from './timeline/UserRow.vue';

const props = defineProps<{ snap: OpenSnapshot }>();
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

/** The Quote and Save buttons over selected conversation text. */
const selectionActions = ref<InstanceType<typeof SelectionActions> | null>(null);
/** Quote a message, or the selection, into the prompt box. */
function quote(text: string) {
  const draft = draftFor(props.snap);
  draft.text = withQuote(draft.text, text);
  window.getSelection()?.removeAllRanges();
  selectionActions.value?.clear();
  focusComposer();
}

onMounted(() => {
  window.addEventListener("keydown", findKey);
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", findKey);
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
  // A preview's scroll events don't describe the reader's position in full history.
  if (!el || props.snap.historyLoading) return;
  const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
  // At the end: follow. Moving up: the reader is leaving, even within a few lines of the end
  // (otherwise the next streamed update snaps them straight back down). Moving down near the
  // end: follow again. Moving down further up (a smooth jump to the end) keeps the current state.
  if (distance <= 2) pinned.value = true;
  else if (el.scrollTop < lastTop - 1) pinned.value = false;
  else if (el.scrollTop > lastTop && distance < 48) pinned.value = true;
  lastTop = el.scrollTop;
  if (pinned.value) seen.value = props.snap.entries.length;
  selectionActions.value?.clear();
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
  stopFollowing();
  seen.value = Math.min(seen.value || props.snap.entries.length, props.snap.entries.length);
  if (props.snap.entries.length) showFrom(firstEntry.value);
});

/** Follow actual layout growth, not each token. Retarget the same glide when several lines,
 * images or cards arrive together, so streaming never queues up scroll animations. */
let followFrame = 0;
let followTarget = 0;
let followTime = 0;
const motionPreference = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');
const reducedMotion = () => motionPreference?.matches ?? true;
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
  // Skip the offscreen part of a long return rather than sweeping through pages of history.
  if (immediate || reducedMotion() || document.hidden) {
    stopFollowing();
    setScrollTop(el, followTarget);
    return;
  }
  if (followTarget - el.scrollTop > el.clientHeight) setScrollTop(el, followTarget - el.clientHeight);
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

const positionKey = computed(() => scrollKey(props.snap.workspace.root, props.snap.sessionId));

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

watch(
  [positionKey, () => props.snap.historyLoading, endRequest],
  ([key, loading, request], [previous, wasLoading, previousRequest]) => {
    const switched = key !== previous;
    const loaded = wasLoading && !loading;
    const reopened = request && request !== previousRequest;
    // Never carry the previous chat's or preview's requested start into full history.
    if (switched || loaded) requestedStart.value = Infinity;
    if (switched || loaded || reopened) {
      pinned.value = true;
      seen.value = props.snap.entries.length;
    }
    if (!switched && !reopened) return;
    revealVersion++;
    conversationFindOpen.value = false;
    query.value = "";
    activeMatch.value = -1;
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
/** A turn summary opens the same work timeline as its "Worked for" line, then shows it. */
function showSummaryWork(user: number, open: boolean) {
  const fold = [...workFolds.value.values()].find(f => f.user === user && !f.running);
  if (!fold) return;
  // Open the calls too, so the summary shows each call joined to its request, not "Used N tools".
  const foldRuns = [...runs.value.values()].filter(run => fold.rows.includes(run.start));
  for (const run of foldRuns) setOpen(run, open);
  if (!open) return void ui.expanded.delete(foldKey(fold));
  ui.expanded.add(foldKey(fold));
  pinned.value = false;
  showFrom(fold.start);
  void nextTick(() => scroller.value?.querySelector(`[data-work="${fold.start}"]`)?.scrollIntoView({ block: 'start' }));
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
  return { 'in-fold': foldOf.value.has(index), enter: index >= animateFrom.value };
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
// Keep transcript indices absolute for search, reviews and disclosures.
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
const resultsSlot = computed(() => props.snap.connection.state === 'live' ? props.snap.sessionId : null);
const reserveResultsSlot = computed(() => resultsSlot.value || (props.snap.connection.state === 'starting' && props.snap.sessionId));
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
  <div v-if="!empty" :key="positionKey ?? undefined" ref="scroller" class="scroller" :class="{ following: pinned }" tabindex="-1" @scroll.passive="onScroll" @wheel.passive="onWheel" @keydown="onScrollKey" @pointerdown.capture="revealVersion++" @click.capture="onDisclosure" @mouseup="selectionActions?.check()" @keyup.shift="selectionActions?.check()">
    <div class="column">
      <div v-if="firstEntry > 0 && !snap.historyLoading" ref="historyEdge" class="older-history"
        :role="drawingOlder ? 'status' : undefined">
        <span v-if="drawingOlder">Loading older messages…</span>
      </div>
      <template v-for="{ entry, index } in renderedEntries" :key="entry.kind === 'tool' ? entry.key : index">
        <div v-if="workFolds.get(index)" class="row k-work" :class="{ enter: index >= animateFrom }" :data-work="index">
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
          <UserRow v-if="entry.kind === 'user'" :snap="snap" :entry="entry" :index="index" :match="current?.entry === index ? current : undefined" :highlighted="highlighted === index" :last="index === lastUser" :undoable="undoable" :live="liveTranscript" />

          <AssistantRow
            v-else-if="entry.kind === 'assistant'"
            :snap="snap"
            :entry="entry"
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
          />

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

          <ErrorRow v-else-if="entry.kind === 'error'" :snap="snap" :entry="entry" :match="current?.entry === index ? current : undefined" :last="index === lastError" />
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
          @work="showSummaryWork(review.start, $event)"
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
      <button :class="{ wide: unseen || snap.turnRunning }" :title="unseen ? 'Jump to the new replies' : 'Jump to the latest message'" :aria-label="snap.turnRunning ? 'Return to live' : 'Jump to the latest message'" @click="jumpToEnd">
        <Icon name="arrowDown" :size="16" />
        <span v-if="unseen">{{ unseen === 1 ? "1 new reply" : `${unseen} new replies` }}</span>
        <span v-else-if="snap.turnRunning">Return to live</span>
      </button>
    </div>
  </div>
  <SelectionActions ref="selectionActions" :snap="snap" :within="scroller" @quote="quote" />
</template>

<style scoped src="./timeline/rowParts.css"></style>
<style scoped>
.history-loading {
  margin: auto;
  color: var(--text-muted);
  font-size: var(--text-base);
}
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
  margin: 0 var(--space-xl);
  padding: var(--space-xs) var(--space-sm);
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
  margin-top: var(--space-md-lg);
}
.row.k-run + .row:not(.k-run):not(.k-user) { margin-top: var(--space-md); }
.row.k-run:first-child {
  margin-top: 0;
}
.row.k-user {
  display: flex;
  justify-content: flex-end;
  margin-top: var(--space-xxl);
}
.row.k-user:first-child {
  margin-top: 0;
}
.k-notice > .user { margin-inline-start: auto; }
/* A row whose actions wait out of sight keeps their room; the next row closes up to it, so
   nothing moves when they appear. */
.row:has(> .actions.mid) + .row {
  margin-top: var(--space-xxs);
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
  animation: rise var(--dur-base) var(--ease) both;
  transition: transform var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease);
}
.jump button.wide {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  width: auto;
  padding: 0 var(--space-md-lg) 0 var(--space-sm-md);
  border-radius: 999px;
  font-size: var(--text-sm);
}
.jump button:hover {
  background: color-mix(in srgb, var(--raised) 88%, var(--text));
  transform: translateY(-1px);
}
.alert {
  padding: var(--space-sm) var(--space-md);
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
@media (prefers-reduced-motion: no-preference) {
  .row.enter, .summary-enter { animation: row-enter var(--dur-slow) var(--ease); }
  .row.in-fold.enter { animation: fold-in var(--dur-base) var(--ease); }
  @keyframes row-enter { from { opacity: .45; transform: translateY(4px); } }
  @keyframes fold-in { from { opacity: 0; transform: translateY(-4px); } }
}
.row.k-work { margin-top: var(--space-md); }
.row.k-work + .row.in-fold { margin-top: var(--space-xs-sm); }
.row.in-fold { padding-left: var(--space-md); border-left: 1px solid var(--border); margin-top: var(--space-sm); }
</style>
