import assert from 'node:assert/strict';
import test from 'node:test';
import { plainLabel, plainSections, resultImages, testsPassed, toolRuns } from './toolFolds.ts';
import { fileSteps, joinsStep, keepWork, mergedRun, rememberPlan, requestSteps, turnPlans, turnWork, workResult, workStages } from './turnWork.ts';

const user = text => ({ kind: 'user', text, images: 0 });
const say = (text, more = {}) => ({ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false, ...more });
const tool = (key, activity = 'read', more = {}) => ({ kind: 'tool', key, label: activity, activity, target: `${key}.rs`, state: 'succeeded',
  outcome: null, changedPaths: [], images: [], facts: [], ...more });
const notice = (message, lane = null, noticeKind = null) => ({ kind: 'notice', lane, noticeKind, message });
const group = (entries, closing = []) => turnWork(entries, toolRuns(entries, 's'), new Set(closing), 's');
const shape = work => [...work.values()].map(w => w.items.map(item => `${item.kind}:${item.index}`));

test('notes between calls join the work; the answer stays outside', () => {
  const entries = [user('Fix it'), say('Looking first.'), tool('a'), say('Found it.'), tool('b', 'edit', { changedPaths: ['b.rs'] }), say('Fixed.')];
  const work = group(entries, [5]);
  assert.deepEqual(shape(work), [['note:1', 'run:2', 'note:3', 'run:4']]);
  assert.deepEqual([...work.keys()], [1]);
  assert.equal(work.get(1).end, 4);
  assert.deepEqual(workResult(mergedRun(work.get(1))), { text: 'Changed 1 file', failures: [] });
});

test('text with no work after it is never folded, even before the turn ends', () => {
  assert.deepEqual(shape(group([user('Hi'), say('Hello.')])), []);
  assert.deepEqual(shape(group([user('Go'), tool('a'), say('Checking the next part.')])), [['run:1']]);
});

test('anything that needs you, or that you wrote, keeps its place', () => {
  const between = middle => shape(group([user('Go'), tool('a'), middle, tool('b')]));
  const split = [['run:1'], ['run:3']];
  assert.deepEqual(between({ kind: 'error', message: 'No' }), split);
  assert.deepEqual(between(notice('Low disk', 'alert')), split);
  assert.deepEqual(between(notice('Use the other file', null, 'steer')), split);
  assert.deepEqual(between(say('x'.repeat(601))), split, 'a long reply');
  assert.deepEqual(between(say('```js\n1\n```')), split, 'a reply with code');
  assert.deepEqual(between(say('Spoken', { voiceState: 'spoken' })), split);
  assert.deepEqual(between(tool('q', 'other', { board: {} })), split, 'a board card');
  assert.deepEqual(shape(group([user('A'), tool('a'), user('B'), tool('b')])), split, 'separate turns');
});

test('a question pauses the work without splitting it, and keeps your answer', () => {
  const ask = tool('q', 'ask', { target: 'How long?', output: { caption: 'result', text: 'User answers:\n{"id":"a","selectedOptions":["A minute"],"customInput":"or two","timedOut":false}' } });
  assert.deepEqual(shape(group([user('Go'), tool('a'), ask, tool('b')])), [['run:1', 'run:2', 'run:3']]);
  assert.equal(plainLabel(ask), 'You answered “A minute, or two”');
  assert.equal(plainLabel({ ...ask, output: { caption: 'result', text: 'User skipped without answering. Continue.' } }), 'You skipped the question');
  assert.equal(plainLabel({ ...ask, output: { caption: 'result', text: 'User answers:\n{broken' } }), 'Asked you a question');
});

test('a note being written joins the plan step at once, until it outgrows a note', () => {
  const entries = text => [user('Go'), tool('a'), say(text, { streaming: true })];
  const work = (text, joining) => shape(turnWork(entries(text), toolRuns(entries(text), 's'), new Set(), 's', joining));
  assert.deepEqual(work('Checking', true), [['run:1', 'note:2']]);
  assert.deepEqual(work('Checking', false), [['run:1']]);
  const reply = [user('Go'), say('Just an answer', { streaming: true })];
  assert.deepEqual(shape(turnWork(reply, toolRuns(reply, 's'), new Set(), 's', true)), [], 'no work yet, so it is a reply');
  assert.equal(joinsStep(say('Checking', { streaming: true })), true);
  for (const text of ['', 'x'.repeat(601), '# Result', '| a | b |', '```js']) assert.equal(joinsStep(say(text, { streaming: true })), false, text.slice(0, 9));
  assert.equal(joinsStep(tool('a')), false);
});

test('only images made for you count as results, not ones Dial looked at', () => {
  const shot = 'artifact://' + 'a'.repeat(64);
  assert.deepEqual(resultImages(tool('s', 'read', { images: [shot, '/p/seen.png'] })), []);
  assert.deepEqual(resultImages(tool('i', 'image', { images: [shot] })), [shot]);
  assert.deepEqual(resultImages(tool('w', 'write', { changedPaths: ['a.png'], images: ['/p/a.png', shot] })), ['/p/a.png']);
});

test('growing work keeps earlier turns and its own key', () => {
  const entries = [user('A'), tool('a'), say('Done.'), user('B'), tool('b')];
  const before = group(entries, [2]);
  const now = keepWork(before, group([...entries, say('Next.'), tool('c')], [2]));
  assert.notEqual(now.get(4), before.get(4));
  assert.equal(now.get(4).key, before.get(4).key);
  const runs = toolRuns(entries, 's');
  const first = turnWork(entries, runs, new Set([2]), 's');
  assert.equal(keepWork(first, turnWork(entries, runs, new Set([2]), 's')).get(1), first.get(1));
});

test('work sits under the step that was current, and unplaced work is kept', () => {
  const items = [2, 4, 6, 8].map(index => ({ kind: 'note', index, entry: say(String(index)) }));
  const plan = [{ text: 'Find', status: 'completed' }, { text: 'Fix', status: 'in_progress' }, { text: 'Test', status: 'pending' }];
  const { stages, before } = workStages(items, plan, new Map([['Find', 3], ['Fix', 7]]));
  assert.deepEqual(before.map(i => i.index), [2]);
  assert.deepEqual(stages.map(s => s.items.map(i => i.index)), [[4, 6], [8], []]);
  assert.equal(workStages(items, plan, new Map()).before.length, 4);
});

test('calls that run on into the next step are divided between the steps', () => {
  const entries = [user('Go'), tool('a'), tool('b'), tool('c')];
  const [work] = group(entries).values();
  assert.deepEqual(work.items.map(i => i.index), [1], 'one run to begin with');
  const plan = [{ text: 'Find', status: 'completed' }, { text: 'Fix', status: 'in_progress' }];
  const { stages, before } = workStages(work.items, plan, new Map([['Find', 1], ['Fix', 3]]));
  assert.deepEqual(before, []);
  assert.deepEqual(stages.map(s => s.items.map(i => i.run.tools.map(t => t.key))), [[['a', 'b']], [['c']]]);
  assert.equal(new Set(stages.flatMap(s => s.items.map(i => i.run.key))).size, 2);
});

test('a step begins at the plan call that moved to it, even when other work arrives with it', () => {
  const plan = now => ['Find', 'Fix', 'Test'].map((text, i) => ({ text, status: i < now ? 'completed' : i === now ? 'in_progress' : 'pending' }));
  const began = () => [...turnPlans.get('steps').began];
  const call = (key, state = 'succeeded') => tool(key, 'plan', { state });
  const entries = [user('Go'), say('Looking.'), call('p1'), tool('a')];
  rememberPlan('steps', plan(0), entries, 0);
  assert.deepEqual(began(), [['Find', 2]]);
  // The first update has landed; the second is still queued behind it.
  entries.push(call('p2'), tool('b', 'edit'), call('p3', 'running'), tool('c', 'run'));
  rememberPlan('steps', plan(1), entries, 0);
  assert.deepEqual(began(), [['Find', 2], ['Fix', 4]]);
  // The plan can change just before its own call reports back.
  rememberPlan('steps', plan(2), entries, 0);
  assert.deepEqual(began(), [['Find', 2], ['Fix', 4], ['Test', 6]]);
  const [work] = group(entries).values();
  const { stages } = workStages(work.items, plan(2), turnPlans.get('steps').began);
  assert.deepEqual(stages.map(s => s.items.flatMap(i => i.run.tools.map(t => t.key))), [['p1', 'a'], ['p2', 'b'], ['p3', 'c']]);
  // An earlier turn's plan call is not this turn's, and a failed one moved nothing.
  rememberPlan('next turn', plan(0), [...entries, user('Again'), call('p4', 'failed'), tool('d')], 8);
  assert.deepEqual([...turnPlans.get('next turn').began], [['Find', 11]]);
});

const runOf = (...tools) => toolRuns(tools, 's').values().next().value;
const check = (key, text, more = {}) => tool(key, 'verify', { check: true, outcome: 'checkPassed', output: { caption: 'result', text }, ...more });

test('finished work says what came of it, not how many calls it took', () => {
  const edit = tool('a', 'edit', { changedPaths: ['/p/a.rs'] });
  const failed = tool('x', 'run', { state: 'failed', outcome: 'commandFailed' });
  const result = (tools, ...rest) => workResult(runOf(...tools), '/p', ...rest);
  assert.equal(result([edit, tool('s', 'search'), check('t', 'test result: ok. 12 passed; 0 failed')]).text, 'Changed 1 file, 12 tests passed');
  assert.equal(result([check('t', 'ok'), check('u', 'ok')]).text, '2 checks passed');
  assert.equal(result([tool('r'), tool('s', 'search'), tool('w', 'webSearch')]).text, 'Searched the web, read 1 file');
  // A command that failed on the way is not the result of a turn that answered; a failed check is.
  assert.deepEqual(result([edit, failed]).failures, ['Command failed']);
  assert.deepEqual(result([edit, failed], undefined, true).failures, []);
  const broken = check('t', '', { state: 'failed', outcome: 'checkFailed' });
  assert.deepEqual(result([edit, broken, check('u', '3 passed')], undefined, true), { text: 'Changed 1 file', failures: ['Check failed'] });
});

test('checks recorded at turn end outrank single attempts', () => {
  const summary = more => ({ files: [{ path: 'a.rs', calls: [] }, { path: 'b.rs', calls: [] }], checks: [], calls: [], start: 0,
    tracking: { changeset: { summary: { checks_passed: 0, checks_failed: 0, pre_existing_failures: 0, checks_stale: 0, checks_not_run: 0, ...more } } } });
  const run = runOf(check('t', '9 passed'));
  assert.equal(workResult(run, '', summary({ checks_passed: 1 }), true).text, 'Changed 2 files, 9 tests passed');
  assert.equal(workResult(run, '', summary({ checks_stale: 1 }), true).text, 'Changed 2 files', 'a stale pass is not claimed');
  assert.deepEqual(workResult(run, '', summary({ checks_passed: 1, checks_failed: 1 }), true), { text: 'Changed 2 files', failures: ['Check failed'] });
  assert.deepEqual(workResult(run, '', summary({ checks_failed: 1, pre_existing_failures: 1 }), true).failures, []);
});

test('a test count comes only from complete passing output', () => {
  const count = (text, more) => testsPassed(check('t', text, more));
  assert.equal(count('test result: ok. 3 passed; 0 failed\ntest result: ok. 4 passed; 0 failed'), 7);
  assert.equal(count('ℹ pass 31\nℹ fail 0'), 31);
  assert.equal(count('===== 5 passed in 0.2s ====='), 5);
  assert.equal(count('I saw 5 passed earlier'), null);
  assert.equal(count('4 passed\n1 failed'), null);
  assert.equal(count('ℹ pass 3\nℹ fail 2'), null);
  assert.equal(count('3 passed\n[... 900 bytes omitted from the middle ...]'), null);
  assert.equal(count('3 passed', { outcome: null }), null);
  assert.equal(plainLabel(check('unit', '3 passed')), '3 tests passed');
});

test('opened work leads with results and keeps every call reachable', () => {
  const failed = tool('x', 'run', { state: 'failed', outcome: 'commandFailed' });
  const run = runOf(tool('r'), failed, tool('s', 'search'), check('t', 'ok'));
  const keys = answered => plainSections(run, answered).map(({ label, items }) => [label, items.map(i => i.entry.key)]);
  assert.deepEqual(keys(true), [[undefined, ['t']], ['Read 1 file, searched the code, ran 1 command · 1 did not work', ['r', 'x', 's']]]);
  assert.deepEqual(keys(false), [[undefined, ['x', 't']], ['Read 1 file, searched the code', ['r', 's']]]);
});

test('the plan shows only steps of this request', () => {
  const step = (text, status) => ({ text, status });
  const old = [step('Old', 'completed'), step('Retry', 'completed')], entries = [user('Go')];
  const texts = tasks => requestSteps('mine', tasks, entries, 0).map(task => task.text);
  assert.deepEqual(texts(old), []);
  assert.deepEqual(texts([...old, step('New', 'in_progress')]), ['New']);
  assert.deepEqual(texts([old[0], step('Retry', 'in_progress'), step('New', 'completed')]), ['Retry', 'New']);
  assert.deepEqual(texts([...old, step('New', 'completed')]), ['Retry', 'New'], 'a step taken up again stays');
  // First seen after planning: which finished steps are its own is unknown, so none are hidden.
  assert.equal(requestSteps('late', old, [user('Go'), tool('p', 'plan')], 0).length, 2);
});

test('a file is explained by the step that changed it, unless one step explains them all', () => {
  const edit = key => tool(key, 'edit', { changedPaths: [`/p/${key}`] });
  const works = [...group([user('Go'), edit('a'), edit('b')]).values()];
  const plan = began => ({ tasks: [{ text: 'One', status: 'completed' }, { text: 'Two', status: 'completed' }], began: new Map(began) });
  assert.deepEqual([...fileSteps(works, plan([['One', 1], ['Two', 2]]), '/p')], [['a', 'One'], ['b', 'Two']]);
  assert.equal(fileSteps(works, plan([['One', 1]]), '/p').size, 0);
  assert.equal(fileSteps(works, undefined).size, 0);
});
