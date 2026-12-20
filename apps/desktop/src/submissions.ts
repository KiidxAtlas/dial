// Prompts handed to the engine whose turn does not show as running yet. Stop pressed in that
// window must still reach them: before the engine has the prompt it is not sent at all; after,
// the Stop owner aborts as soon as the turn shows.
import { shallowReactive } from 'vue';
import type { OpenSnapshot } from './types';

type Target = Pick<OpenSnapshot, 'workspace' | 'sessionId' | 'engineId'>;

interface Submission {
  key: string;
  stopped: boolean;
  /** Resolves with whether the engine accepted the prompt, once `send` settles. */
  done: Promise<boolean>;
}

// Membership is reactive so the Stop control appears as soon as a prompt is sent.
const awaiting = shallowReactive(new Set<Submission>());

export function submissionKey(root: string, sessionId: string | null, engineId: OpenSnapshot['engineId']): string {
  return JSON.stringify([root, sessionId, engineId ?? null]);
}

function keyOf(target: Target): string {
  return submissionKey(target.workspace.root, target.sessionId, target.engineId);
}

export interface PendingSubmission {
  /** Stop was requested before the turn showed as running. */
  readonly stopped: boolean;
  /** Settle once; `accepted` says whether the engine took the prompt. */
  finish(accepted: boolean): void;
}

export function beginSubmission(key: string): PendingSubmission {
  let settle!: (accepted: boolean) => void;
  const submission: Submission = { key, stopped: false, done: new Promise(resolve => { settle = resolve; }) };
  awaiting.add(submission);
  return {
    get stopped() { return submission.stopped; },
    finish(accepted) {
      awaiting.delete(submission);
      settle(accepted);
    },
  };
}

/** A prompt for this session worker was sent and its turn is not shown as running yet. */
export function awaitingTurn(target: Target): boolean {
  const key = keyOf(target);
  for (const submission of awaiting) if (submission.key === key) return true;
  return false;
}

/** The worker shows a running turn: Stop now reaches the engine directly. */
export function turnShown(target: Target) {
  const key = keyOf(target);
  for (const submission of [...awaiting]) if (submission.key === key) awaiting.delete(submission);
}

/** Mark this worker's not-yet-running prompts stopped. Resolves once they all settle, with
 *  whether the engine accepted any of them; `undefined` when none is waiting. */
export function stopSubmissions(target: Target): Promise<boolean> | undefined {
  const key = keyOf(target);
  const matching = [...awaiting].filter(submission => submission.key === key);
  if (!matching.length) return undefined;
  for (const submission of matching) submission.stopped = true;
  return Promise.all(matching.map(submission => submission.done)).then(accepted => accepted.some(Boolean));
}
