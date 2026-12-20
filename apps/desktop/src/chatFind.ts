import type { Entry, TranscriptHit } from './types';
import { bookkeeping, conversationEntries } from './toolFolds.ts';

type Field = 'text' | 'reasoning' | 'label' | 'target' | 'input' | 'output' | 'message' | 'sender';
export interface TextMatch { entry: number; field: Field; start: number; end: number }

/** Search fields independently: a match must exist in one piece of text the reader can reveal. */
function fields(entry: Entry): [Field, string][] {
  switch (entry.kind) {
    case 'tool': return [['label', entry.label], ['target', entry.target], ['input', entry.input?.text ?? ''], ['output', entry.output?.text ?? '']];
    case 'received': return [['sender', entry.sender], ['text', entry.text]];
    case 'notice': case 'error': return [['message', entry.message]];
    case 'assistant': return [['reasoning', entry.reasoning], ['text', entry.text]];
    default: return [['text', entry.text]];
  }
}

function scan(row: Entry, entry: number, pattern: RegExp, hits: TextMatch[]) {
  if (bookkeeping(row)) return;
  for (const [field, text] of fields(row)) {
    for (const m of text.matchAll(pattern)) hits.push({ entry, field, start: m.index!, end: m.index! + m[0].length });
  }
}

function literal(term: string) {
  // Match against the original UTF-16 string. Lowercasing the haystack can shift later offsets.
  return new RegExp(term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu');
}

export function findOccurrences(entries: Entry[], query: string): TextMatch[] {
  const term = query.trim();
  if (!term) return [];
  const pattern = literal(term);
  const hits: TextMatch[] = [];
  conversationEntries(entries).forEach((row, entry) => scan(row, entry, pattern, hits));
  return hits;
}

/** Search already merged display rows. Keep hits for unchanged rows, including their object
 * identity. A growing reply must not rescan or copy even a very large list of earlier hits. */
export function timelineFinder() {
  let previous: Entry[] = [], term = '';
  let pattern: RegExp;
  let prefix: TextMatch[] = [];
  return (rows: Entry[], tail: Entry | undefined, query: string) => {
    const next = query.trim();
    if (next !== term || previous !== rows) {
      let start = 0;
      if (term === next && next) {
        const limit = Math.min(previous.length, rows.length) - 1;
        while (start < limit && previous[start] === rows[start]) start++;
      }
      term = next;
      previous = rows;
      pattern = literal(term);
      prefix = start ? prefix.filter(hit => hit.entry < start) : [];
      if (term) for (let i = start; i < rows.length - 1; i++) scan(rows[i], i, pattern, prefix);
    }
    const last: TextMatch[] = [];
    if (term && tail) scan(tail, rows.length - 1, pattern, last);
    const first = prefix;
    return { length: first.length + last.length, get: (i: number) => first[i] ?? last[i - first.length] };
  };
}

/** Saved search results have storage entry IDs; dial-client's displayed messages do not. Never
 * treat an opaque ID (or the rank of a search result) as a displayed row index. */
export function transcriptCandidates(entries: Entry[], hit: Pick<TranscriptHit, 'role' | 'preview'>): number[] {
  return transcriptRows(conversationEntries(entries), hit);
}

/** Timeline already has a stable, voice-merged view. A partial reply isn't a saved message. */
export function transcriptRows(rows: Entry[], hit: Pick<TranscriptHit, 'role' | 'preview'>): number[] {
  const needle = hit.preview?.trim();
  if (!needle) return [];
  return rows.flatMap((row, i) => {
    if (row.kind === 'assistant' && row.streaming) return [];
    if (row.kind === 'received' && row.source === 'journal') return hit.role === 'user' && row.text.trim() === needle ? [i] : [];
    return (row.kind === 'user' || row.kind === 'assistant') && row.kind === hit.role && row.text.trim() === needle ? [i] : [];
  });
}
