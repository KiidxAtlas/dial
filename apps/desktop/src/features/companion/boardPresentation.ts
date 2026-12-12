import type { CollabDelegation, CollabDelegationLiveness } from '../../types';

export function needsYou(item: CollabDelegation) {
  return item.state === 'needs_approval' || item.state === 'needs_answer';
}

export function inProgress(item: CollabDelegation) {
  return item.state === 'running' || item.state === 'queued' || item.state === 'stopping';
}

export function finished(state: string) {
  return ['done', 'failed', 'cancelled'].includes(state);
}

export const stateLabel: Record<string, string> = {
  queued: 'Queued', running: 'Running', needs_approval: 'Needs approval',
  needs_answer: 'Needs answer', done: 'Done', failed: 'Failed', idle: 'Stalled',
  stopping: 'Stopping', cancelled: 'Cancelled', unknown: 'Unknown',
};

/** The colour family of a state chip; the label always carries the meaning as text too. */
export function stateTone(state: string): 'attention' | 'active' | 'success' | 'danger' | 'neutral' {
  if (state === 'needs_approval' || state === 'needs_answer') return 'attention';
  if (state === 'running' || state === 'stopping') return 'active';
  if (state === 'done') return 'success';
  if (state === 'failed') return 'danger';
  return 'neutral';
}

const format = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
/** The full date and time, for tooltips and `<time datetime>` companions. */
export function boardTime(seconds?: number | null) {
  return seconds == null ? '—' : format.format(seconds * 1000);
}

export function isoTime(seconds?: number | null) {
  return seconds == null ? undefined : new Date(seconds * 1000).toISOString();
}

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto', style: 'short' });
const day = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' });
/** A short relative label ("5 min. ago", "yesterday"); older than a week shows the date. */
export function shortTime(seconds?: number | null, now = Date.now() / 1000) {
  if (seconds == null) return '';
  const elapsed = Math.max(0, now - seconds);
  if (elapsed < 60) return 'just now';
  if (elapsed < 3600) return relative.format(-Math.floor(elapsed / 60), 'minute');
  if (elapsed < 86_400) return relative.format(-Math.floor(elapsed / 3600), 'hour');
  if (elapsed < 7 * 86_400) return relative.format(-Math.floor(elapsed / 86_400), 'day');
  return day.format(seconds * 1000);
}

/** The job's measured liveness as one line; a missing fact reads "unknown", never a guess. */
export function livenessText(liveness: CollabDelegationLiveness, now = Date.now() / 1000) {
  const age = liveness.lastActivityAt == null ? 'unknown' : `${ageText(Math.max(0, Math.floor(now - liveness.lastActivityAt)))} ago`;
  const step = liveness.step?.trim() || 'unknown';
  const lines = liveness.journalLines ?? 'unknown';
  return `Last activity ${age} · Step: ${step} · Journal: ${lines} lines`;
}

function ageText(seconds: number) {
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
  return `${Math.floor(seconds / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`;
}
