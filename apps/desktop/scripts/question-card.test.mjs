import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const focused = locator => locator.evaluate(el => el === document.activeElement);

test(`${browserName}: skipping does not claim a draft was sent`, async t => {
  const page = await preview(t, { state: 'question', ready: '.card.question' });
  const card = page.locator('.card.question');
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = (cmd, args) => cmd !== 'answer_question' ? invoke(cmd, args) : new Promise(resolve => {
      window.finishSkip = () => { resolve(); return [args.reply, args.answers]; };
    });
  });
  await card.getByRole('textbox').fill('Private draft');
  await card.getByRole('button', { name: /^Skip/ }).click();
  await card.getByText('Skipping…').waitFor();
  assert.deepEqual(await page.evaluate(() => window.finishSkip()), ['cancel', []]);
  await card.getByText('Skipped · no answers sent').waitFor();
});

test(`${browserName}: questions preserve explicit picks, not implicit suggestions, with custom answers`, async t => {
  const page = await preview(t, { viewport: { width: 960, height: 760 }, ready: '.sidebar', reducedMotion: 'no-preference' });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = (cmd, args) => {
      if (cmd === 'answer_question') window.answers = args.answers;
      return invoke(cmd, args);
    };
    const options = [{ label: 'One' }, { label: 'Two' }, { label: 'Three' }];
    window.__preview.patch({ question: { id: 'draft', items: [
      { id: 'first', text: 'Pick a number', options, multi: false, recommended: 1 },
      { id: 'second', text: 'Pick extras', options, multi: true, recommended: 0 },
      { id: 'last', text: 'Explain', options: [], multi: false, recommended: null },
    ] } });
  });
  const card = page.locator('.card.question');
  const radios = card.getByRole('radiogroup', { name: 'Pick a number' }).getByRole('radio');
  const input = card.getByRole('textbox');
  await radios.nth(1).focus();
  assert.ok(await radios.nth(1).isChecked());
  assert.ok(!await card.getByText('Enter continues').isVisible());
  await page.keyboard.press('Tab');
  assert.ok(await focused(input));
  assert.ok(await card.getByText('Enter continues').isVisible());
  await input.fill('My own');
  assert.equal(await card.getByRole('radio', { checked: true }).count(), 0);
  await radios.first().press('ArrowUp');
  assert.ok(await focused(radios.last()));
  assert.ok(await radios.last().isChecked());
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Space');
  assert.ok(await radios.first().isChecked());
  await card.getByRole('button', { name: 'Clear choice' }).press('Enter');
  assert.ok(await focused(input));
  await radios.nth(1).press('Space');
  await input.fill('Extra context');
  await input.press('Enter');
  const checks = card.getByRole('group', { name: 'Pick extras' }).getByRole('checkbox');
  assert.ok(await focused(checks.first()));
  await page.keyboard.press('ArrowDown');
  assert.ok(await focused(checks.nth(1)));
  assert.ok(!await checks.nth(1).isChecked());
  await input.fill('Alternative');
  await card.getByRole('button', { name: 'Back' }).press('Enter');
  assert.ok(await focused(radios.nth(1)));
  await input.press('Enter');
  await page.setViewportSize({ width: 360, height: 540 });
  await page.waitForFunction(() => {
    const card = document.querySelector('.card.question');
    return card.scrollWidth <= card.clientWidth && card.getBoundingClientRect().top >= 0
      && card.getBoundingClientRect().right <= innerWidth && card.querySelector('.items').clientHeight > 80;
  });
  await card.getByRole('button', { name: 'Next' }).press('Enter');
  assert.ok(await focused(input));
  await input.fill('Done');
  await input.press('Enter');
  await card.waitFor({ state: 'hidden' });
  assert.deepEqual(await page.evaluate(() => window.answers.map(a => [a.selected, a.custom])), [
    [['Two'], 'Extra context'], [[], 'Alternative'], [[], 'Done'],
  ]);
});

test(`${browserName}: short questions show both alternatives above the edge fade without moving the actions`, async t => {
  const page = await preview(t, { state: 'question', viewport: { width: 360, height: 540 }, ready: '.question .option' });
  const card = page.locator('.card.question');
  await page.evaluate(() => document.fonts.ready);
  const choices = card.getByRole('radio');
  const alternative = choices.getByText('upstream');
  await alternative.waitFor();
  const clearOfEdges = locator => locator.evaluate(el => {
    const box = el.closest('.items');
    const fade = parseFloat(getComputedStyle(box).getPropertyValue('--fade'));
    const rect = el.getBoundingClientRect(), bounds = box.getBoundingClientRect();
    // Scrollers round scrollTop to whole pixels; element bounds are fractional.
    return rect.top >= bounds.top + (box.classList.contains('more-top') ? fade : -1)
      && rect.bottom <= bounds.bottom - (box.classList.contains('more-bottom') ? fade : -1);
  });
  assert.ok(await clearOfEdges(choices.nth(1)), 'second choice must be fully readable before scrolling');
  assert.ok(await clearOfEdges(card.getByRole('textbox')));
  await page.setViewportSize({ width: 360, height: 500 });
  await card.locator('.items.more-bottom').waitFor();
  assert.ok(await clearOfEdges(choices.nth(1)));
  const next = card.getByRole('button', { name: 'Next' });
  const before = await next.boundingBox();
  await choices.first().press('ArrowDown');
  assert.ok(await choices.nth(1).isChecked());
  await page.keyboard.press('Tab');
  const input = card.getByRole('textbox');
  assert.ok(await focused(input));
  await card.locator('.items.more-top').waitFor();
  assert.ok(await clearOfEdges(input));
  assert.deepEqual(await next.boundingBox(), before);
  await page.locator('.send-group').getByRole('button', { name: /Stop/ }).click({ trial: true });
});

test(`${browserName}: every plan step exposes its status without relying on the mark`, async t => {
  const page = await preview(t, { viewport: { width: 960, height: 760 }, ready: '.sidebar', reducedMotion: 'no-preference' });
  const statuses = ['completed', 'in_progress', 'blocked', 'pending', 'cancelled'];
  const show = states => page.evaluate(states => window.__preview.patch({ turnRunning: true,
    plan: states.map((status, i) => ({ status, text: `Step ${i}` })) }), states);
  const plan = page.getByRole('list', { name: 'Plan' });
  const steps = plan.getByRole('listitem');
  // Steps finished before this request are left out, so this one has to finish during it.
  await show(statuses.map(() => 'pending'));
  await steps.nth(statuses.length - 1).waitFor();
  await show(statuses);
  await steps.first().filter({ hasText: 'completed' }).waitFor();
  for (const [index, status] of statuses.entries()) {
    assert.match(await steps.nth(index).ariaSnapshot(), new RegExp(`${status.replace('_', ' ')}: Step ${index}`));
  }
});

test(`${browserName}: held Enter cannot answer the next question`, async t => {
  const page = await preview(t);
  await page.evaluate(() => {
    const options = [{ label: 'One' }, { label: 'Two' }];
    window.__preview.patch({ question: { id: 'repeat', items: [
      { id: 'first', text: 'Explain', options: [], multi: false, recommended: null },
      { id: 'second', text: 'Pick extras', options, multi: true, recommended: null },
    ] } });
  });
  const card = page.locator('.card.question');
  await card.getByRole('textbox').fill('Details');
  await page.keyboard.down('Enter');
  const choice = card.getByRole('checkbox').first();
  await choice.waitFor();
  assert.ok(await focused(choice));
  await page.keyboard.down('Enter');
  await page.keyboard.up('Enter');
  assert.ok(!await choice.isChecked());
  await page.keyboard.press('Enter');
  assert.ok(await choice.isChecked());
});

/** A plan under way, with one finished call. */
const planned = page => page.evaluate(async () => {
  const p = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
  window.answers = [];
  ipc.invoke = (cmd, args) => { if (cmd === 'answer_question') window.answers.push(args.answers); return invoke(cmd, args); };
  window.call = (key, activity, target, more = {}) => ({ kind: 'tool', key, label: activity, activity, target, tone: null, check: false,
    state: 'succeeded', outcome: null, progress: null, input: null, output: null, changedPaths: [], images: [], facts: [], ...more });
  p.patch({ plan: [], question: null, approvals: [], turnRunning: true, entries: [{ kind: 'user', text: 'Fix the retries', images: 0 }] });
  await new Promise(done => setTimeout(done, 100));
  p.patch({ plan: [{ text: 'Spread them out', status: 'in_progress' }, { text: 'Test it', status: 'pending' }] });
  p.patch({ entries: [...p.snap.entries, { kind: 'assistant', text: 'Each client waits a different time.', reasoning: '', streaming: false },
    window.call('failed', 'run', 'curl localhost', { state: 'failed', outcome: 'commandFailed' })] });
});
const ask = page => page.evaluate(() => {
  const p = window.__preview;
  p.patch({ entries: [...p.snap.entries, window.call('ask', 'ask', 'How long?', { state: 'running' })],
    question: { id: 'inline', items: [{ id: 'a', header: 'Retry', text: 'How long?', options: [{ label: 'A minute' }, { label: 'Forever' }], multi: false, recommended: null }] } });
});

test(`${browserName}: a question sits in its plan step, one click answers it and the work stays whole`, async t => {
  const page = await preview(t, { viewport: { width: 1100, height: 760 } });
  await planned(page);
  await ask(page);
  const card = page.locator('.step .card.question');
  await card.waitFor();
  assert.equal(await page.locator('.card.question').count(), 1);
  assert.equal(await page.getByText('Asking you').count(), 0);
  assert.equal(await page.getByText('Command failed').count(), 0);
  // Typed text is kept: choosing then waits for Answer.
  await card.getByRole('textbox').fill('Or two');
  assert.ok(await card.getByRole('button', { name: /^Answer/ }).isVisible());
  await card.getByRole('textbox').fill('');
  await card.getByRole('radio', { name: 'Forever' }).click();
  await page.waitForFunction(() => window.answers.length);
  assert.deepEqual(await page.evaluate(() => window.answers.map(sent => sent[0].selected)), [['Forever']]);
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ question: null, entries: [...p.snap.entries.map(entry => entry.key === 'ask' ? { ...entry, state: 'succeeded',
      output: { caption: 'result', text: 'User answers:\n{"id":"a","selectedOptions":["Forever"],"timedOut":false}' } } : entry), window.call('next', 'read', 'src/a.ts')] });
  });
  await card.waitFor({ state: 'detached' });
  assert.equal(await page.locator('.k-work').count(), 1);
});

test(`${browserName}: a question stays above the message box in a short window`, async t => {
  const page = await preview(t, { viewport: { width: 1100, height: 520 } });
  await planned(page);
  await ask(page);
  await page.locator('.column > .card.question').waitFor();
  assert.equal(await page.locator('.step .card.question').count(), 0);
});

test(`${browserName}: the plan holds still while calls start and finish`, async t => {
  const page = await preview(t, { viewport: { width: 1100, height: 620 }, reducedMotion: 'no-preference' });
  await planned(page);
  await page.waitForTimeout(900);
  const turns = await page.evaluate(async () => {
    const p = window.__preview, heights = [], wait = ms => new Promise(done => setTimeout(done, ms));
    let on = true;
    const sample = () => { heights.push(document.querySelector('.k-work .work').getBoundingClientRect().height); if (on) requestAnimationFrame(sample); };
    sample();
    for (let i = 0; i < 4; i++) {
      p.patch({ entries: [...p.snap.entries, window.call(`b${i}`, 'run', 'npm run build', { state: 'running', progress: 'compiling 12 of 40' })] });
      await wait(300);
      p.patch({ entries: p.snap.entries.map(entry => entry.key === `b${i}` ? { ...entry, state: 'succeeded', progress: null } : entry) });
      await wait(300);
    }
    on = false;
    let turns = 0, direction = 0;
    heights.forEach((height, i) => {
      const step = i ? height - heights[i - 1] : 0;
      if (Math.abs(step) <= .4) return;
      if (direction && Math.sign(step) !== direction) turns++;
      direction = Math.sign(step);
    });
    return turns;
  });
  assert.equal(turns, 0);
});

test(`${browserName}: the plan's status line stays put through pauses between calls`, async t => {
  const page = await preview(t, { viewport: { width: 1100, height: 760 }, reducedMotion: 'no-preference' });
  await planned(page);
  await page.waitForTimeout(900);
  const turns = await page.evaluate(async () => {
    const p = window.__preview, offsets = [], wait = ms => new Promise(done => setTimeout(done, ms));
    let on = true;
    const sample = () => {
      const work = document.querySelector('.k-work .work');
      offsets.push(work.querySelector('.act-line').getBoundingClientRect().top - work.querySelector('.goal').getBoundingClientRect().top);
      if (on) requestAnimationFrame(sample);
    };
    sample();
    // Pauses longer than the wait before a held height would ease shut.
    for (let i = 0; i < 2; i++) {
      p.patch({ entries: [...p.snap.entries, window.call(`gap${i}`, 'run', 'npm run build', { state: 'running', progress: 'compiling 12 of 40' })] });
      await wait(400);
      p.patch({ entries: p.snap.entries.map(entry => entry.key === `gap${i}` ? { ...entry, state: 'succeeded', progress: null } : entry) });
      await wait(2600);
    }
    on = false;
    return offsets.filter((y, i) => i && y < offsets[i - 1] - .4).length;
  });
  assert.equal(turns, 0);
});

test(`${browserName}: starting a note during a turn keeps the message box height`, async t => {
  const page = await preview(t, { viewport: { width: 1200, height: 800 } });
  await planned(page);
  const box = page.locator('textarea[data-prompt]');
  const height = () => page.locator('.dock').evaluate(el => el.offsetHeight);
  for (const width of [1200, 1000, 960, 920, 840, 720, 640]) {
    await page.setViewportSize({ width, height: 800 });
    await box.fill('');
    await page.waitForTimeout(250);
    const empty = await height();
    await box.fill('fix it');
    await page.getByRole('button', { name: 'Send note', exact: true }).waitFor();
    await page.waitForTimeout(250);
    assert.equal(await height(), empty, `at ${width}px`);
  }
});
