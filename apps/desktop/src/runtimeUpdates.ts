// Pure logic for Settings › Updates › Runtime updates. The engine owns checks, reviews and receipts
// (crates/dial-tools/src/setup/deps/updates.rs); this shapes what the page shows and
// drives one scope's check, review and confirm against an injected `runtime_update` call.

export type RuntimeStatus = 'Available' | 'Current' | 'Manual' | 'Failed';
export type RuntimeRow = { id: string; status: RuntimeStatus; detail: string };
/** The workspace and session a check or review ran under; its results belong only to that scope. */
export type RuntimeScope = { root: string; sessionId: string | null };

export function scopeKey(scope: RuntimeScope | null): string {
  return scope ? `${scope.root}\u0000${scope.sessionId ?? ''}` : '';
}

/** A reviewed update. `receipt` binds the confirm to this review; the engine rejects it if the plan changed.
 *  Without one the plan is reviewed again when confirmed and installed only if it still reads the same. */
export type RuntimePlan = { id: string; detail: string; receipt: string | null };
type Review = { detail: string; receipt: string | null };

export interface RuntimeBatch {
  /** Confirmed plans not yet attempted, including any whose dispatch was refused. */
  remaining: RuntimePlan[];
  completed: string[];
  /** A fresh plan that was not covered by the previous confirmation. Never retains a receipt. */
  approval: RuntimePlan[];
  failures: string[];
  /** The engine generation that was active at confirmation. */
  engine: number;
}

/** What the page holds for one scope. It lives outside the component (see runtimeUpdateStore.ts), so it
 *  survives a Settings tab change, and every result is written to the scope that asked for it. */
export interface RuntimeState {
  rows: RuntimeRow[] | null;
  checking: boolean;
  /** The id under review, including revalidation before a batch install. */
  reviewing: string;
  /** The id being installed. */
  updating: string;
  /** Correlates snapshot events with this apply, including across retries and tab changes. */
  progressId: number | null;
  /** Reviewed plans waiting for the user's confirmation. Cleared by a scope change or an engine restart. */
  pending: RuntimePlan[] | null;
  /** A confirmed Update all, retained when its originating scope becomes unavailable. */
  batch: RuntimeBatch | null;
  /** Runtimes updated since this scope's engine started; they load on its next start. */
  updated: string[];
  error: string;
  notice: string;
  /** Counts the engine stops seen; a result from before one is no reason to restart again. */
  engine: number;
  /** Counts loss of scope or readiness, including a departure that ends before an RPC answers. */
  visit: number;
}

let nextProgressId = Date.now();

export function newRuntimeState(): RuntimeState {
  return { rows: null, checking: false, reviewing: '', updating: '', progressId: null, pending: null, batch: null, updated: [], error: '', notice: '', engine: 0, visit: 0 };
}

/** How one scope reaches its engine. */
export interface RuntimeHost {
  /** `runtime_update` for this scope; dispatch is scoped but the reply stays with its caller. */
  call<T>(params: Record<string, unknown>): Promise<T>;
  /** This scope is shown and connected; a chat turn need not be idle. */
  checkReady(): boolean;
  /** This scope is shown, connected and idle. */
  ready(): boolean;
  /** This scope is still the one shown. */
  shown(): boolean;
  explain(error: unknown): string;
}

export const runtimeBusy = (s: RuntimeState) => s.checking || !!s.reviewing || !!s.updating;

/** The reviewed plan as the page shows it: the engine's text without its terminal-only confirm line. */
export function planText(detail: string): string {
  return detail.split('\n').filter(line => !/^Only if approved: \/setup update \S+ yes$/.test(line.trim())).join('\n').trimEnd();
}

/** A finished update's detail in the form check rows use (the engine prefixes it with the id). */
export function appliedDetail(id: string, detail: string): string {
  return detail.startsWith(`${id}: `) ? detail.slice(id.length + 2) : detail;
}

function errorCode(error: unknown): string | undefined {
  return error && typeof error === 'object' && 'code' in error && typeof error.code === 'string' ? error.code : undefined;
}

function reviewConflict(error: unknown): boolean {
  const code = errorCode(error);
  if (code !== undefined && code !== 'failed') return code === 'conflict';
  // Older engines reported review refusals as generic failures. Match their original messages only.
  const message = error instanceof Error ? error.message : typeof error === 'object' && error && 'message' in error ? String(error.message) : String(error);
  return /^(?:failed:\s*)?(?:installation or (?:the )?available update changed\b|review \/setup update \S+ first\b|update review expired\b)/i.test(message);
}

export function runtimeMessage(error: unknown, readable = String(error instanceof Error ? error.message : error)): string {
  return reviewConflict(error) ? 'This update review is no longer valid. Review the update again, then confirm.' : readable;
}

function scopeChanged(error: unknown): boolean {
  return errorCode(error) === 'scope_changed';
}

function setRow(s: RuntimeState, id: string, next: Partial<RuntimeRow>) {
  s.rows = s.rows?.map(r => r.id === id ? { ...r, ...next } : r) ?? null;
}

/** The scope's engine stopped or restarted: its receipts are gone and it loads updated runtimes on start. */
export function engineStopped(s: RuntimeState) {
  s.engine += 1;
  s.progressId = null;
  s.pending = null; s.updated = [];
}

export async function checkRuntimes(s: RuntimeState, host: RuntimeHost) {
  if (runtimeBusy(s)) return;
  await refreshRows(s, host);
}

async function refreshRows(s: RuntimeState, host: RuntimeHost) {
  if (!host.checkReady() || s.checking) return;
  s.checking = true; s.error = '';
  const engine = s.engine;
  try {
    const { rows } = await host.call<{ rows: RuntimeRow[] }>({ action: 'check' });
    if (s.engine === engine) s.rows = rows;
  } catch (e) {
    if (s.engine === engine && !scopeChanged(e)) {
      s.rows = null; // A failed check cannot certify the previous results as current.
      s.error = host.explain(e);
    }
  } finally {
    s.checking = false;
  }
}

/** Check again after a review or confirm without losing what that step reported. */
async function recheck(s: RuntimeState, host: RuntimeHost, failures: string[]) {
  s.reviewing = ''; s.updating = '';
  await refreshRows(s, host);
  if (failures.length) s.error = [...failures, s.error].filter(Boolean).join('\n');
}

/** Review each runtime and collect the plans. Nothing is installed here; the plans wait for confirmRuntimes(). */
export async function reviewRuntimes(s: RuntimeState, host: RuntimeHost, ids: string[]) {
  if (!host.ready() || runtimeBusy(s) || s.batch || !ids.length) return;
  s.error = ''; s.notice = ''; s.pending = null;
  const { engine, visit } = s;
  const current = () => s.engine === engine && s.visit === visit && host.ready();
  const plans: RuntimePlan[] = [], failures: string[] = [];
  let refresh = false;
  try {
    for (const id of ids) {
      if (!current()) return;
      s.reviewing = id;
      try {
        const { detail, receipt } = await host.call<Review>({ action: 'review', id });
        if (!current()) return;
        // No receipt: nothing to apply (already current, or needs a manual step). Check decides the row's status.
        if (receipt) plans.push({ id, detail, receipt });
        else refresh = true;
      } catch (e) {
        if (!current() || scopeChanged(e)) return;
        const message = host.explain(e);
        setRow(s, id, { status: 'Failed', detail: message });
        failures.push(`${id}: ${message}`);
      }
    }
    s.error = failures.join('\n');
    if (refresh) await recheck(s, host, failures);
    if (plans.length && current()) s.pending = plans;
  } finally {
    s.reviewing = '';
  }
}

/** Confirm the exact plans currently shown; a paused batch has its own explicit Resume action. */
export async function confirmRuntimes(s: RuntimeState, host: RuntimeHost) {
  const batch = s.batch;
  const plans = batch ? (batch.remaining.length ? null : batch.approval) : s.pending;
  if (!plans?.length || runtimeBusy(s)) return;
  if (!host.ready()) { s.notice = 'Wait for the engine to be idle, then confirm the update.'; return; }
  s.pending = null;
  if (batch) {
    batch.remaining = batch.approval;
    batch.approval = [];
    batch.engine = s.engine;
  } else if (plans.length > 1) {
    s.batch = { remaining: plans.map(p => ({ ...p, receipt: null })), completed: [], approval: [], failures: [], engine: s.engine };
  }
  await runApproved(s, host, s.batch?.remaining ?? [...plans], plans[0].receipt);
}

export async function resumeRuntimes(s: RuntimeState, host: RuntimeHost) {
  if (!s.batch?.remaining.length || runtimeBusy(s) || !host.ready()) return;
  await runApproved(s, host, s.batch.remaining, null);
}

/** An uninterrupted run can use the first receipt directly. Later installs can affect what the
 *  other plans depend on (including on older engines); after an install or a pause, review just
 *  before dispatch and compare exactly what the user saw. A different engine also needs fresh consent. */
async function runApproved(s: RuntimeState, host: RuntimeHost, queue: RuntimePlan[], firstReceipt: string | null) {
  const batch = s.batch;
  const failures = batch?.failures ?? [];
  const { engine, visit } = s;
  const current = () => s.engine === engine && s.visit === visit && host.ready();
  s.error = ''; s.notice = '';
  let refresh = false;
  try {
    while (queue.length) {
      if (!current()) break;
      const plan = queue[0];
      s.updating = '';
      s.reviewing = '';
      let sentApply = false;
      try {
        let receipt = firstReceipt;
        firstReceipt = null;
        if (!receipt) {
          s.reviewing = plan.id;
          const fresh = await host.call<Review>({ action: 'review', id: plan.id });
          if (!current()) break;
          if (!fresh.receipt) {
            refresh = true;
            queue.shift();
            continue;
          }
          if ((batch && batch.engine !== engine) || planText(fresh.detail) !== planText(plan.detail)) {
            const updated = { id: plan.id, detail: fresh.detail, receipt: null };
            if (batch) batch.approval.push(updated);
            else s.pending = [updated];
            queue.shift();
            continue;
          }
          receipt = fresh.receipt;
        }
        s.reviewing = '';
        s.updating = plan.id;
        sentApply = true;
        s.progressId = ++nextProgressId;
        const result = await host.call<{ detail: string }>({ action: 'apply', id: plan.id, receipt, progress_id: s.progressId });
        setRow(s, plan.id, { status: 'Current', detail: appliedDetail(plan.id, result.detail) });
        batch?.completed.push(plan.id);
        if (s.engine === engine && !s.updated.includes(plan.id)) s.updated.push(plan.id);
      } catch (e) {
        if (scopeChanged(e) || (batch && errorCode(e) === 'busy')) {
          s.notice = scopeChanged(e)
            ? (batch ? 'Paused before the next update was sent.' : 'Stopped before the update was sent. Review it again in this session.')
            : 'The engine is busy. Resume when it is idle.';
          break;
        }
        // A read-only review interrupted by a disconnect can safely be retried. An apply with
        // an uncertain outcome cannot: only the explicit pre-dispatch refusals above are retryable.
        if (!sentApply && !current()) break;
        const message = host.explain(e);
        if (!reviewConflict(e)) setRow(s, plan.id, { status: 'Failed', detail: message });
        failures.push(`${plan.id}: ${message}`);
      }
      queue.shift();
    }
    s.error = failures.join('\n');
    if (refresh && current()) await recheck(s, host, failures);
    if (batch && !batch.remaining.length) {
      if (batch.approval.length) s.notice = 'The remaining plans changed or the engine restarted. Review the plans below, then confirm again.';
      else s.batch = null;
    }
  } finally {
    s.updating = '';
    s.progressId = null;
    s.reviewing = '';
  }
}

export function cancelRuntimeUpdate(s: RuntimeState) {
  if (runtimeBusy(s)) return;
  s.pending = null;
  s.batch = null;
  s.notice = '';
}

export function statusLabel(status: RuntimeStatus): string {
  return status === 'Available' ? 'Update available' : status === 'Current' ? 'Up to date' : status === 'Manual' ? 'Manual update needed' : 'Failed';
}

export function statusTone(status: RuntimeStatus): 'warn' | 'ok' | 'bad' | undefined {
  return status === 'Available' ? 'warn' : status === 'Current' ? 'ok' : status === 'Failed' ? 'bad' : undefined;
}

/** One line for the whole list. "Up to date" is only claimed when every row is Current. */
export function runtimeSummary(rows: RuntimeRow[]): string {
  if (!rows.length) return 'No updatable runtimes are installed.';
  const count = (status: RuntimeStatus) => rows.filter(row => row.status === status).length;
  const available = count('Available'), manual = count('Manual'), failed = count('Failed');
  const parts: string[] = [];
  if (available) parts.push(`${available} ${available === 1 ? 'update' : 'updates'} available.`);
  if (manual) parts.push(`${manual} ${manual === 1 ? 'runtime needs' : 'runtimes need'} a manual update.`);
  if (failed) parts.push(`${failed} ${failed === 1 ? 'runtime' : 'runtimes'} failed.`);
  return parts.join(' ') || 'All runtimes are up to date.';
}
