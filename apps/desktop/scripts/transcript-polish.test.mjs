import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const call = (key, extra = {}) => ({ kind: 'tool', key, label: 'Run', activity: 'verify', target: key, state: 'succeeded', check: true,
  outcome: 'checkPassed', progress: null, input: null, output: null, images: [], facts: [], changedPaths: [], ...extra });
const user = text => ({ kind: 'user', text, images: 0 });
const answer = text => ({ kind: 'assistant', text, reasoning: '', streaming: false });
const show = (page, entries, extra = {}) => page.evaluate(([entries, extra]) =>
  window.__preview.patch({ turnRunning: false, entriesFrom: 0, entriesTail: entries, turnFiles: {}, ...extra }), [entries, extra]);

test(`${browserName}: an open thought stays visible when a tool absorbs it, until the reader closes the run`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 720 } });
  const request = user('Update notes');
  const thought = { ...answer(''), reasoning: 'Check the details.' };
  const edit = call('edit', { label: 'Edit', activity: 'edit', check: false, outcome: null, changedPaths: ['notes.txt'] });
  await show(page, [request, { ...thought, streaming: true }], { turnRunning: true });
  await page.locator('.thinking').filter({ hasText: 'Thinking…' }).press('Enter');
  await show(page, [request, thought, edit], { turnRunning: true });
  const run = page.locator('.k-work .work');
  await run.getByRole('button', { name: /Reasoning/, expanded: true }).waitFor();
  assert.equal(await run.locator('.thought').innerText(), thought.reasoning);
  await run.locator('.work-line').press('Enter');
  await show(page, [request, thought, edit, answer('Updated.')], { turnFiles: { 0: { paths: ['notes.txt'], incomplete: null } } });
  await page.locator('.turn-summary').getByText('Not tested', { exact: true }).waitFor();
  assert.equal(await run.locator('.work-line').getAttribute('aria-expanded'), 'false');
  await run.locator('.work-line').press('Enter');
  assert.equal(await run.locator('.thought').innerText(), thought.reasoning);
  await show(page, [request]);
  await show(page, [request, { ...answer('Replaced.'), reasoning: 'Another attempt.' }]);
  assert.equal(await page.locator('.thinking').getAttribute('aria-expanded'), 'false');
});

test(`${browserName}: a turn with only checks reads as one plain result`, async t => {
  const page = await preview(t, { viewport: { width: 900, height: 740 } });
  await show(page, [user('Check'), call('unit'), answer('Done.')]);
  const summary = page.locator('.turn-summary');
  await summary.getByText('1 check passed', { exact: true }).waitFor();
  assert.doesNotMatch(await summary.innerText(), /Receipts|File changes/);
  await summary.getByRole('button', { name: /Check details/ }).press('Enter');
  await summary.getByRole('button', { name: /Show output/ }).waitFor();
});

test(`${browserName}: a recovered failure says so, an unresolved one stays an error`, async t => {
  const page = await preview(t, { viewport: { width: 900, height: 740 } });
  const failed = (key, retryKey) => call(key, { retryKey, state: 'failed', outcome: 'checkFailed' });
  await show(page, [user('Fix'), failed('first', 'unit'), failed('lint', 'lint'), call('again', { retryKey: 'unit' }), answer('Done.')]);
  await page.locator('.k-work .work-line').press('Enter');
  assert.equal(await page.locator('[data-tool="first"] .badge').innerText(), 'Check failed · Recovered');
  assert.equal(await page.locator('[data-tool="first"] .badge.failed').count(), 0);
  assert.equal(await page.locator('[data-tool="lint"] .badge.failed').innerText(), 'Check failed');
});

test(`${browserName}: named arguments come before the raw JSON, which stays available`, async t => {
  const page = await preview(t, { viewport: { width: 900, height: 740 } });
  const input = { caption: 'arguments', text: JSON.stringify({ max_results: 5, recursive: true, query: 'limiter', nested: { a: 1 } }) };
  await show(page, [user('Look'), call('look', { activity: 'search', check: false, outcome: null, input, output: { caption: 'result', text: 'ok' } }), answer('Done.')]);
  const row = page.locator('[data-tool="look"]');
  await page.locator('.k-work .work-line').press('Enter');
  await row.locator('.head').press('Enter');
  assert.deepEqual(await row.locator('.arguments dt').allTextContents(), ['max results', 'recursive', 'query']);
  assert.deepEqual(await row.locator('.arguments dd').allTextContents(), ['5', 'yes', 'limiter']);
  const raw = row.locator('.arguments summary');
  assert.equal(await raw.innerText(), 'Raw arguments · 1 more');
  await raw.press('Enter');
  await row.getByText('"nested"').waitFor();
});

test(`${browserName}: a table has the code block's header and copies as cells`, async t => {
  const page = await preview(t, { viewport: { width: 900, height: 740 } });
  await page.evaluate(() => Object.defineProperty(navigator, 'clipboard', { value: { writeText: async text => { window.copied = text; } } }));
  await show(page, [user('Compare'), answer('| Name | Size |\n|---|---|\n| a **b** | 2 |\n\n```js\nlet x = 1;\n```')]);
  const copies = page.locator('.prose .code-head [data-copy]');
  await copies.nth(1).waitFor();
  assert.equal(await copies.count(), 2);
  await copies.first().press('Enter');
  await page.waitForFunction(() => window.copied);
  assert.equal(await page.evaluate(() => window.copied), 'Name\tSize\na b\t2');
  await copies.nth(1).press('Enter');
  await page.waitForFunction(() => window.copied.includes('let x = 1;'));
});

test(`${browserName}: a long step shows its time and keeps its row height when it ends`, async t => {
  const page = await preview(t, { viewport: { width: 900, height: 740 } });
  await page.clock.install();
  const step = call('build', { activity: 'run', check: false, state: 'running', outcome: null });
  await show(page, [user('Build'), step], { turnRunning: true });
  const line = page.locator('.k-work .work-line');
  await line.waitFor();
  const time = page.locator('.k-work .live-progress .step-time');
  assert.equal(await time.count(), 0);
  const before = (await line.boundingBox()).height;
  await page.clock.runFor(12_000);
  assert.match(await time.innerText(), /^1[12]s$/);
  assert.equal((await line.boundingBox()).height, before);
  await show(page, [user('Build'), { ...step, state: 'succeeded', outcome: 'commandSucceeded' }], { turnRunning: true });
  await time.waitFor({ state: 'detached' });
  assert.equal((await line.boundingBox()).height, before);
});

test(`${browserName}: moving artwork keeps moving while the reader types and scrolls`, async t => {
  const page = await preview(t, { viewport: { width: 900, height: 740 }, reducedMotion: 'no-preference' });
  await show(page, [user('Hi'), answer('Hello.')]);
  await page.evaluate(async () => {
    const { background, PRESETS } = await import('/src/backgrounds.ts');
    Object.assign(background, { id: PRESETS.find(p => p.moving && !p.reactive).id, placement: 'always', motion: true });
  });
  const canvas = page.locator('main .backdrop canvas');
  await canvas.waitFor({ state: 'attached' });
  const frame = () => canvas.evaluate(el => el.toDataURL());
  const moves = async from => page.waitForFunction(old => document.querySelector('main .backdrop canvas').toDataURL() !== old, from, { timeout: 8000 });
  await moves(await frame());
  await page.locator('textarea[data-prompt]').focus();
  for (const act of [() => page.keyboard.press('a'), () => page.mouse.wheel(0, 40)]) {
    await act();
    await page.waitForTimeout(150);
    const before = await frame();
    await page.waitForTimeout(400);
    assert.ok(await frame() !== before, 'the picture keeps moving');
  }
  // No dark column or bottom shade behind the conversation.
  assert.equal(await page.locator('main .backdrop .page').evaluate(el => getComputedStyle(el).opacity), '0');
  assert.ok(await page.locator('main .backdrop .floor').isHidden());
});

test(`${browserName}: quoting a prompt by keyboard appends to the unsent draft`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 720 } });
  await show(page, [user('Look here'), answer('Done.')]);
  const prompt = page.getByRole('textbox', { name: 'Prompt' });
  await prompt.fill('My draft');
  await page.getByRole('button', { name: 'Copy prompt' }).focus();
  await page.keyboard.press('Tab');
  assert.ok(await page.getByRole('button', { name: 'Quote prompt' }).evaluate(el => el === document.activeElement));
  await page.keyboard.press('Enter');
  assert.equal(await prompt.inputValue(), 'My draft\n\n> Look here\n\n');
});

test(`${browserName}: a media-only choice survives reload alongside draft text and attachments`, async t => {
  const page = await preview(t);
  await page.waitForFunction(async () => !(await import('/src/drafts.ts')).draftFor(window.__preview.snap).loading);
  await page.evaluate(async () => {
    const { draftFor } = await import('/src/drafts.ts');
    const { readLocal, DRAFT_ATTACHMENTS } = await import('/src/localPrompts.ts');
    const snap = window.__preview.snap;
    const draft = draftFor(snap);
    const key = JSON.stringify([snap.workspace.root, snap.sessionId]);
    draft.text = 'Review';
    draft.attachments = [{ key: 'clip', name: 'clip.mp4', path: '/clip.mp4', data: null, url: null }];
    await new Promise(requestAnimationFrame);
    if (!(await readLocal(DRAFT_ATTACHMENTS, key))) throw new Error('Initial draft not saved');
    draft.attachments = draft.attachments.map(file => ({ ...file, skipMedia: true }));
    await new Promise(requestAnimationFrame);
    await readLocal(DRAFT_ATTACHMENTS, key);
  });
  await page.reload();
  await page.locator('.k-assistant .prose').first().waitFor();
  await page.waitForFunction(() => document.querySelector('.composer textarea')?.value === 'Review');
  assert.equal(await page.evaluate(async () => {
    const { draftFor } = await import('/src/drafts.ts');
    return draftFor(window.__preview.snap).attachments[0]?.skipMedia;
  }), true);
});
