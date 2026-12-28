// Where a board project stands, read from the chat itself so a reopened chat agrees with a live one.
import type { BoardWiring, Entry, ToolEntry } from './types.ts';

export type BoardEntry = ToolEntry & { board: NonNullable<ToolEntry['board']> };
export type Stage = 'wire' | 'upload' | 'run';
export type BoardProgress = {
  /** Index of the newest board card; earlier ones are history. */
  index: number;
  entry: BoardEntry;
  /** The user said the newest wiring is connected. */
  wired: boolean;
  stage: Stage;
};

/** What the wiring card's last button sends. Finding it in the chat is how a wiring counts as done. */
export const wiredMessage = (plan: Pick<BoardWiring, 'title'>) =>
  `“${plan.title}” is connected as shown and the board is plugged back in. Check the connection first if the parts allow it, then carry on.`;

export const isBoardEntry = (entry: Entry | undefined): entry is BoardEntry => entry?.kind === 'tool' && !!entry.board;

export function boardProgress(entries: readonly Entry[]): BoardProgress | null {
  let index = entries.length - 1;
  while (index >= 0 && !isBoardEntry(entries[index])) index--;
  if (index < 0) return null;
  const entry = entries[index] as BoardEntry, card = entry.board;
  if (card.kind === 'wiring') {
    const done = wiredMessage(card.plan);
    const wired = entries.slice(index + 1).some(e => e.kind === 'user' && e.text.trim() === done);
    return { index, entry, wired, stage: wired ? 'upload' : 'wire' };
  }
  return { index, entry, wired: true, stage: ['working', 'pending', 'failed'].includes(card.state) ? 'upload' : 'run' };
}
