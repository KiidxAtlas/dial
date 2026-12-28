import { engineCall } from './engineTools';
import { sameSessionWorker, readyForFollowUp, restoreInput, draftReady } from './draftInput';
import { draftFor } from './drafts';
import { snapshot, sessionToolsApi, showToast } from './bridge';
import { focusComposer } from './ui';
import type { OpenSnapshot } from './types';

export interface BranchNode {
  id: string;
  parent: string | null;
  kind: 'user' | 'assistant' | 'summary' | 'other';
  depth: number;
  label: string | null;
  text: string;
  ts: string;
  on_active_branch: boolean;
  current: boolean;
  children: number;
}

export interface BranchTree {
  session_id: string;
  nodes: BranchNode[];
}

export interface BranchEvidence {
  answer: { entry_id: string; text: string; truncated: boolean } | null;
  turn: number | null;
  outcome: string | null;
  files: { path: string; workspace: 'matches' | 'differs' | 'unknown' }[] | null;
  /** `reused` is absent on engines that do not report it. */
  checks: { name: string; status: string; reused?: boolean }[] | null;
  checks_current: boolean | null;
  truncated: boolean;
}

export interface BranchComparison extends BranchEvidence {
  entry_id: string;
  common_ancestor_id: string | null;
  active: (BranchEvidence & { entry_id: string }) | null;
}

export type BranchOwner = Pick<OpenSnapshot, 'workspace' | 'sessionId' | 'engineId'>;
export interface BranchView {
  owner: BranchOwner;
  nodes: BranchNode[];
  start: number;
}

export const branchPageSize = 40;

// A transcript row doesn't carry a journal ID. A short caption may help locate a
// page, never authorize a move. Repeated or truncated matches fall back to current.
export function branchStart(nodes: BranchNode[], prompt?: string): number {
  if (prompt) {
    const text = prompt.trim().replace(/\s+/g, ' ');
    const matches = nodes.filter(n => n.on_active_branch && n.kind === 'user' && n.text === text);
    if (matches.length === 1) return nodes.indexOf(matches[0]);
  }
  return Math.max(0, nodes.findIndex(n => n.current));
}

export function filterBranches(nodes: BranchNode[], query: string) {
  const needle = query.trim().toLowerCase();
  return needle ? nodes.filter(n => `${n.label ?? ''}\n${n.text}`.toLowerCase().includes(needle)) : nodes;
}

function scope(owner: BranchOwner) {
  return { sessionId: owner.sessionId, engineId: owner.engineId };
}

export async function compareBranch(owner: BranchOwner, entryId: string) {
  if (!sameSessionWorker(snapshot.value, owner)) throw new Error('Reopen branches in the current chat.');
  const reply = await engineCall<{ session_id: string; comparison?: BranchComparison }>(
    'session_tree', { compare_entry_id: entryId }, owner.workspace.root, scope(owner));
  if (!sameSessionWorker(snapshot.value, owner) || reply.session_id !== owner.sessionId) throw new Error('The chat changed.');
  if (reply.comparison?.entry_id !== entryId) throw new Error('Branch comparison is unavailable for this entry or engine.');
  return reply.comparison;
}

export async function navigateBranch(owner: BranchOwner, entryId: string, edit: boolean) {
  const snap = snapshot.value;
  if (!readyForFollowUp(snap, owner)) throw new Error('Return to the original idle chat before switching paths.');
  const draft = draftFor(snap);
  if (!draftReady(draft)) throw new Error('Wait for the draft to finish loading.');
  const reply = await engineCall<{ session_id: string; moved: boolean; prefill?: string | null }>('tree_navigate',
    { entry_id: entryId }, owner.workspace.root, scope(owner));
  if (reply.session_id !== owner.sessionId || typeof reply.moved !== 'boolean') {
    throw new Error('Could not confirm the move. Reopen the original chat before trying again.');
  }
  // Hold the original draft across awaits. A tab switch or reload must never put
  // historical text into the currently visible (possibly unrelated) composer.
  if (edit && reply.prefill) restoreInput(draft, { text: reply.prefill, attachments: [] });
  if (reply.moved && sameSessionWorker(snapshot.value, owner)) {
    try {
      await sessionToolsApi.reload(owner.workspace.root, owner.sessionId);
    } catch {
      throw new Error('The chat moved, but the view did not refresh. Reopen this chat. Files are unchanged.');
    }
  }
  if (edit && reply.prefill && sameSessionWorker(snapshot.value, owner)) focusComposer();
  showToast(edit && reply.prefill ? 'Prompt restored to the original draft. Files unchanged.' :
    reply.moved ? 'Chat path changed. Files unchanged.' : 'Already on this path.');
}
