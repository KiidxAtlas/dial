import { engine, showToast, snapshot } from './bridge';
import { draftReady, readyForFollowUp } from './draftInput';
import { draftFor } from './drafts';
import { addToPrompt } from './workspace';
import { typeIdFor, typeSessionOnScreen } from './savedTypes';
import { awaitingTurn } from './submissions';
import { ui } from './ui';

/** Stage a follow-up for review. During a turn the composer offers Send note or Queue. */
export function draftResearch(text: string): boolean {
  const snap = snapshot.value;
  if (!snap?.workspace || snap.historyLoading || (ui.typeOpen && !typeSessionOnScreen()) || !text.trim()) {
    showToast('Open the chat before drafting research.');
    return false;
  }
  const draft = draftFor({ workspace: snap.workspace, sessionId: snap.sessionId, startupDraftKey: snap.startupDraftKey });
  if (!draftReady(draft) || draft.text.trimStart().startsWith('/')) {
    showToast('Finish the current draft or command before adding research.');
    return false;
  }
  addToPrompt(text);
  return true;
}

/** Explicit research actions send just the request, never the composer's text or files. */
export function runResearch(text: string) {
  const snap = snapshot.value;
  if (!snap?.workspace || (ui.typeOpen && !typeSessionOnScreen()) ||
      !readyForFollowUp(snap, { workspace: snap.workspace, sessionId: snap.sessionId, engineId: snap.engineId }) || awaitingTurn(snap)) {
    showToast('Research not sent. Try again when the chat is ready.');
    return false;
  }
  void engine.send(text, [], {
    workspaceRoot: snap.workspace.root, sessionId: snap.sessionId, engineId: snap.engineId,
    typeId: typeIdFor(snap.sessionId),
  });
  return true;
}
