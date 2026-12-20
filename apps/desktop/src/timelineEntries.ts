import { sharesPrefix } from './entryPages.ts';
import { conversationEntries } from './toolFolds.ts';
import { withoutLivePoint } from './features/companion/livePoint.ts';
import type { Entry, OpenSnapshot } from './types';

export function isAnswer(entry: Entry) {
  return entry.kind === 'assistant' && !entry.streaming && !entry.abandoned && !!entry.text.trim();
}

/** Never transfer the latest turn's stats or undo action to a previous answer or a work note. */
export function lastAnswerIndex({ entries, turnRunning }: Pick<OpenSnapshot, 'entries' | 'turnRunning'>) {
  if (turnRunning) return -1;
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.kind === 'user' || entry.kind === 'error') break;
    if (isAnswer(entry)) return i;
    if (entry.kind === 'assistant' && (entry.abandoned || entry.streaming)) break;
  }
  return -1;
}

function display(entry: Entry): Entry {
  if (entry.kind !== 'assistant') return entry;
  const text = withoutLivePoint(entry.text);
  return text === entry.text ? entry : { ...entry, text };
}

/** rejected_report wraps the unaccepted candidate in a separate status paragraph. */
export function reportedAnswer(text: string) {
  if (!/^(Incomplete|Blocked): /.test(text)) return null;
  const split = text.indexOf('\n\n');
  if (split < 0 || !text.slice(split + 2).trim()) return null;
  return { warning: text.slice(0, split), body: text.slice(split + 2) };
}

/** Preserve source rows, indices, actions and search. Only fold a finished copy of the
 * same answer, never narration across a new request, a tool action or a voice event. */
export function earlierCopies(rows: Entry[]) {
  const copies = new Set<number>();
  let previous = -1;
  rows.forEach((entry, i) => {
    if (entry.kind === 'tool' && entry.check) return;
    if (entry.kind === 'notice' && entry.noticeKind !== 'steer' && !entry.speechQueued) return;
    if (entry.kind !== 'assistant' || entry.voiceState || !isAnswer(entry)) {
      previous = -1;
      return;
    }
    const prior = rows[previous];
    if (prior?.kind === 'assistant') {
      const candidate = prior.text.trim();
      if (candidate === entry.text.trim() || candidate === reportedAnswer(entry.text)?.body.trim()) copies.add(previous);
    }
    previous = i;
  });
  return copies;
}

export interface TimelineEntries {
  source: Entry[];
  /** Structural view for runs, reviews and identities. Only the final streaming text may be stale. */
  rows: Entry[];
  tail: Entry | undefined;
}

/** A streaming reply never participates in voice merging. Keep the merged history intact until
 * another row changes, the answer first becomes visible, or playback can merge on completion. */
export function timelineEntries(source: Entry[], previous?: TimelineEntries): TimelineEntries {
  const last = source.at(-1), prior = previous?.tail;
  if (previous && last?.kind === 'assistant' && last.streaming && prior?.kind === 'assistant' && prior.streaming &&
      previous.source.length === source.length && sharesPrefix(previous.source, source, source.length - 1)) {
    const tail = display(conversationEntries([last])[0]);
    if (tail.kind === 'assistant' && !!prior.text.trim() === !!tail.text.trim() && prior.abandoned === tail.abandoned) {
      return { source, rows: previous.rows, tail };
    }
  }
  const rows = conversationEntries(source);
  rows.forEach((entry, i) => { rows[i] = display(entry); });
  return { source, rows, tail: rows.at(-1) };
}
