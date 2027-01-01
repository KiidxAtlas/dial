// Gather everything Dial did between your message and its answer into one line of work.
import { bookkeeping, doneSummary, isCheck, runOutcomes, testsPassed, type ToolRun } from './toolFolds.ts';
import { relativeTo } from './paths.ts';
import type { Review } from './turnReview';
import type { Entry } from './types';

type AssistantEntry = Extract<Entry, { kind: 'assistant' }>;
type NoticeEntry = Extract<Entry, { kind: 'notice' }>;

export type WorkItem =
  | { kind: 'run'; index: number; run: ToolRun }
  | { kind: 'note'; index: number; entry: AssistantEntry }
  | { kind: 'notice'; index: number; entry: NoticeEntry };

export interface TurnWork {
  start: number;
  end: number;
  /** Key the open state is stored under in `ui.expanded`; kept while the work grows. */
  key: string;
  items: WorkItem[];
}

/** Longer or richer text is worth reading on its own, so it never folds away. */
const NOTE_LIMIT = 600;
const RICH = /```|~~~|!\[|^\s*\|.*\|\s*$|^#{1,6}\s/m;
export function isNote(entry: Entry): entry is AssistantEntry {
  return entry.kind === 'assistant' && !entry.streaming && !entry.voiceState
    && entry.text.length <= NOTE_LIMIT && !RICH.test(entry.text);
}

/** Alerts, your own mid-turn messages and spoken notices always stay in view. */
export function quiet(entry: Entry): entry is NoticeEntry {
  return entry.kind === 'notice' && entry.lane !== 'alert' && entry.noticeKind !== 'steer' && !entry.speechQueued;
}

/** Whether text still being written can show as the plan step's note. Every test here stays true once
 *  it is, so growing text leaves the step at most once. */
export function joinsStep(entry: Entry | undefined): boolean {
  return entry?.kind === 'assistant' && !entry.voiceState && !entry.abandoned && !!entry.text.trim()
    && entry.text.length <= NOTE_LIMIT && !/```|~~~|!\[|^\s*\||^#{1,6}\s/m.test(entry.text);
}

const hasBoard = (run: ToolRun) => run.tools.some(tool => !!tool.board);

/**
 * Work segments by their first entry. A message joins only when more work follows it, so the text
 * being written now, and the closing answer, are outside. `joining`: a plan step is under way, so once
 * work has begun the last message is that step's note from its first word instead of moving there later. Errors, alerts,
 * boards and your own messages end a segment, which keeps the transcript in the order it happened.
 */
export function turnWork(entries: readonly Entry[], runs: Map<number, ToolRun>, closing: ReadonlySet<number>, session: string | null = null, joining = false): Map<number, TurnWork> {
  const out = new Map<number, TurnWork>();
  let work: TurnWork | undefined;
  let held: WorkItem[] = [];
  const stop = () => { work = undefined; held = []; };
  const add = (item: WorkItem, end: number) => {
    if (!work) {
      const start = held[0]?.index ?? item.index;
      work = { start, end, key: `work:${session ?? 'new'}:${start}`, items: [] };
      out.set(start, work);
    }
    work.items.push(...held, item);
    work.end = end;
    held = [];
  };
  for (let index = 0; index < entries.length; index++) {
    const entry = entries[index], run = runs.get(index);
    if (run) {
      if (hasBoard(run)) stop();
      else add({ kind: 'run', index, run }, run.end);
      index = run.end;
    } else if (bookkeeping(entry)) continue;
    // Thinking between calls is part of the work, even while it is still arriving.
    else if (work && entry.kind === 'assistant' && ((joining && index === entries.length - 1)
      || (!entry.voiceState && !entry.text.trim()))) add({ kind: 'note', index, entry }, index);
    else if (!closing.has(index) && isNote(entry)) held.push({ kind: 'note', index, entry });
    // A status line before any work belongs to the conversation, not to the work.
    else if (quiet(entry) && (work || held.length)) held.push({ kind: 'notice', index, entry });
    else stop();
  }
  return out;
}

/** `next`, keeping each segment of `previous` that holds the same rows, so only live work redraws. */
export function keepWork(previous: Map<number, TurnWork> | undefined, next: Map<number, TurnWork>): Map<number, TurnWork> {
  if (!previous) return next;
  for (const [start, work] of next) {
    const old = previous.get(start);
    if (old && old.key === work.key && old.end === work.end && old.items.length === work.items.length
      && old.items.every((item, i) => {
        const now = work.items[i];
        return item.kind === now.kind && item.index === now.index
          && (item.kind === 'run' ? now.kind === 'run' && item.run === now.run : now.kind !== 'run' && item.entry === now.entry);
      })) next.set(start, old);
  }
  return next;
}

/** All of a segment's calls as one run, for its headline and its results. */
export function mergedRun(work: TurnWork): ToolRun {
  const runs = work.items.flatMap(item => item.kind === 'run' ? [item.run] : []);
  return {
    start: work.start, end: work.end, key: work.key,
    tools: runs.flatMap(run => run.tools), items: runs.flatMap(run => run.items),
    reruns: new Set(runs.flatMap(run => [...run.reruns])),
    recovered: new Set(runs.flatMap(run => [...run.recovered])),
  };
}

/**
 * What finished work came to: "Changed 2 files, 12 tests passed". `review` is the whole turn's
 * recorded result, when this work is all of it; its checks at turn end outrank single attempts.
 * `answered`: the turn went on to answer, so a command that failed on the way is not its result.
 */
export function workResult(run: ToolRun, root = '', review?: Review, answered = false): { text: string; failures: string[] } {
  const count = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;
  const files = review?.files.length ?? new Set(run.tools.flatMap(tool => tool.changedPaths.map(path => relativeTo(root, path)))).size;
  const checks = run.tools.filter(tool => isCheck(tool) && !run.recovered.has(tool.key));
  const passing = checks.filter(tool => tool.outcome === 'checkPassed' || tool.outcome === 'commandSucceeded');
  const recorded = review?.tracking?.changeset?.summary;
  const settled = recorded && (recorded.checks_passed || recorded.checks_failed || recorded.checks_stale || recorded.checks_not_run || recorded.checks_unknown);
  let passed = passing.length === checks.length ? passing.length : 0;
  let failures = runOutcomes(answered ? { ...run, tools: checks } : run).filter(outcome => outcome.tone === 'failed').map(outcome => outcome.label);
  if (settled) {
    const failed = recorded.checks_failed - recorded.pre_existing_failures;
    const open = recorded.checks_failed || recorded.checks_stale || recorded.checks_not_run || recorded.checks_unknown;
    passed = open ? 0 : recorded.checks_passed;
    if (answered) failures = failed > 0 ? [failed === 1 ? 'Check failed' : `${failed} checks failed`] : [];
  }
  const tests = passed === 1 && passing.length ? testsPassed(passing.at(-1)!) : null;
  const result = passed ? tests ? `${count(tests, 'test')} passed` : `${count(passed, 'check')} passed` : '';
  const parts = [files && `changed ${count(files, 'file')}`, result].filter(Boolean).join(', ');
  const text = parts || doneSummary(run.tools, 2) || 'Worked through it';
  return { text: text.charAt(0).toUpperCase() + text.slice(1), failures };
}

/** A step of the plan and the work done while it was the current one. */
export interface WorkStage { text: string; status: string; items: WorkItem[] }

/** Calls run on from one step into the next, so cut a run where a step began inside it. */
function splitRun(item: WorkItem, cuts: readonly number[]): WorkItem[] {
  if (item.kind !== 'run') return [item];
  const { run } = item;
  const step = (index: number) => cuts.filter(at => at <= index).length;
  const parts: ToolRun['items'][] = [];
  for (const row of run.items) {
    const part = parts.at(-1);
    if (part && step(part[0].index) === step(row.index)) part.push(row);
    else parts.push([row]);
  }
  if (parts.length < 2) return [item];
  return parts.map((rows, i) => {
    const start = i ? rows[0].index : item.index;
    return { kind: 'run', index: start, run: { ...run, start, end: i < parts.length - 1 ? rows.at(-1)!.index : run.end,
      key: i ? `${run.key}:${start}` : run.key, items: rows, tools: rows.flatMap(({ entry }) => entry.kind === 'tool' ? [entry] : []) } };
  });
}

/**
 * Put work under the plan step that was current when it happened. `began` holds the first entry
 * seen under each step, by its text; work from before any step was seen comes back as `before`.
 */
export function workStages(items: readonly WorkItem[], plan: readonly { text: string; status: string }[], began: ReadonlyMap<string, number>) {
  const stages: WorkStage[] = plan.map(({ text, status }) => ({ text, status, items: [] }));
  const starts = stages.filter(stage => began.has(stage.text))
    .map(stage => ({ stage, at: began.get(stage.text)! })).sort((a, b) => a.at - b.at);
  const before: WorkItem[] = [];
  for (const item of items.flatMap(item => splitRun(item, starts.map(({ at }) => at)))) {
    const owner = starts.filter(({ at }) => at <= item.index).at(-1);
    (owner?.stage.items ?? before).push(item);
  }
  return { stages, before };
}

/** The step each file was changed under, as a short reason for the change. A step that covers every
 *  one of several files tells them apart no better than nothing, so it is left out. */
export function fileSteps(works: readonly TurnWork[], plan: TurnPlan | undefined, root = ''): Map<string, string> {
  const steps = new Map<string, string>();
  if (!plan) return steps;
  for (const work of works) for (const stage of workStages(work.items, plan.tasks, plan.began).stages) {
    for (const item of stage.items) if (item.kind === 'run') for (const tool of item.run.tools) {
      for (const path of tool.changedPaths) steps.set(relativeTo(root, path), stage.text);
    }
  }
  return steps.size > 1 && new Set(steps.values()).size === 1 ? new Map() : steps;
}

const FINISHED = ['completed', 'abandoned', 'cancelled', 'skipped'];
export const stepFinished = (task: { status: string }) => FINISHED.includes(task.status);

/** The plan a turn followed and when each step began. Only seen live: the engine keeps one current
 *  plan, so a chat reopened later lists its work without steps. */
export interface TurnPlan { tasks: { text: string; status: string }[]; began: Map<string, number> }
export const turnPlans = new Map<string, TurnPlan>();
/** The steps already finished when each turn began. */
const finishedBefore = new Map<string, Set<string>>();
/**
 * This request's steps. The engine keeps finished steps from earlier requests in the plan, so those
 * are left out unless the turn takes one up again. When a turn is first seen after it has already
 * planned, which steps are its own is unknown and all of them stay.
 */
export function requestSteps<T extends TurnPlan['tasks'][number]>(key: string, tasks: readonly T[], entries: readonly Entry[], prompt: number): T[] {
  let earlier = finishedBefore.get(key);
  if (!earlier) {
    const planned = entries.slice(prompt + 1).some(entry => entry.kind === 'tool' && entry.activity === 'plan' && entry.state !== 'running');
    earlier = new Set(planned ? [] : tasks.filter(stepFinished).map(task => task.text));
    if (finishedBefore.size >= 200) finishedBefore.delete(finishedBefore.keys().next().value!);
    finishedBefore.set(key, earlier);
  }
  for (const task of tasks) if (!stepFinished(task)) earlier.delete(task.text);
  return tasks.filter(task => !earlier.has(task.text));
}
/** Where a newly current step began: the plan call that moved to it. Other calls sent alongside may
 *  already be listed, and later plan calls may still be queued. Without a call, it begins at the end. */
function stepStart(entries: readonly Entry[], after: number) {
  let queued: number | undefined;
  for (let index = entries.length - 1; index > after; index--) {
    const entry = entries[index];
    if (entry.kind !== 'tool' || entry.activity !== 'plan') continue;
    if (entry.state === 'succeeded') return index;
    if (entry.state === 'running') queued = index;
  }
  return queued ?? entries.length;
}
export function rememberPlan(key: string, tasks: TurnPlan['tasks'], entries: readonly Entry[], prompt: number) {
  let plan = turnPlans.get(key);
  if (!plan) {
    if (turnPlans.size >= 200) turnPlans.delete(turnPlans.keys().next().value!);
    turnPlans.set(key, plan = { tasks, began: new Map() });
  }
  plan.tasks = tasks;
  const at = stepStart(entries, Math.max(prompt, ...plan.began.values()));
  for (const { text, status } of tasks) if (status === 'in_progress' && !plan.began.has(text)) plan.began.set(text, at);
}
