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
  await page.evaluate(states => window.__preview.patch({ turnRunning: true,
    plan: states.map((status, i) => ({ status, text: `Step ${i}` })) }), statuses);
  const plan = page.locator('.plan-card');
  await plan.locator('summary').press('Enter');
  const steps = plan.getByRole('listitem');
  await steps.first().waitFor();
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
