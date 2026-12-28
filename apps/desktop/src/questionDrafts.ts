import { reactive } from 'vue';
import type { Attachment, OpenSnapshot, Question } from './types';

interface PickDraft { selected: string[]; preselected: boolean; custom: string; attachments: Attachment[] }

/** A custom answer replaces an untouched suggestion, but can supplement an explicit choice. */
export function clearSuggestion(pick: PickDraft) {
  if (!pick.preselected) return;
  pick.selected = [];
  pick.preselected = false;
}
interface QuestionDraft {
  id: string;
  picks: Record<string, PickDraft>;
  step: number;
  reading: number;
  reply: 'sending' | 'skipping' | 'sent' | 'skipped' | null;
}

export function questionOwner(snap: OpenSnapshot) {
  return JSON.stringify([snap.workspace.root, snap.engineId, snap.sessionId]);
}

// Only one question can be open per worker. Keep recent forms in memory across chat
// switches, never on disk (answers can include private text and image data).
const drafts = new Map<string, QuestionDraft>();
export function questionDraft(owner: string, question: Question) {
  const previous = drafts.get(owner);
  drafts.delete(owner);
  let draft = previous;
  if (!draft || draft.id !== question.id) {
    const picks: Record<string, PickDraft> = Object.create(null);
    for (const item of question.items) {
      const suggested = item.recommended === null ? null : item.options[item.recommended]?.label;
      picks[item.id] = { selected: suggested ? [suggested] : [], preselected: !!suggested, custom: '', attachments: [] };
    }
    draft = reactive<QuestionDraft>({ id: question.id, picks, step: 0, reading: 0, reply: null });
  }
  drafts.set(owner, draft);
  if (drafts.size > 8) drafts.delete(drafts.keys().next().value!);
  return draft;
}

export function closeQuestionDraft(owner: string, expected?: QuestionDraft) {
  if (!expected || drafts.get(owner) === expected) drafts.delete(owner);
}
