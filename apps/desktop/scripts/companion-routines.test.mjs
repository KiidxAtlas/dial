import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: folded Companion protects an unsent widget draft before switching chats`, async t => {
  const main = await preview(t, { state: 'companion', ready: 'textarea[data-prompt]' });
  const prompt = main.locator('textarea[data-prompt]');
  await prompt.fill('Separate main draft');
  const popup = main.waitForEvent('popup');
  await main.evaluate(() => { window.open('/companion.html?preview'); });
  const widget = await popup;
  widget.setDefaultTimeout(5000);
  await widget.setViewportSize({ width: 396, height: 340 });
  const draft = widget.getByRole('textbox', { name: 'Message Companion' });
  await draft.fill('Keep this draft');
  const button = name => widget.getByRole('button', { name, exact: true });
  await button('Collapse').click();
  await widget.getByText('Draft', { exact: true }).waitFor();
  await button('Expand').press('Enter');
  const open = button('Open Companion chat in Dial');
  await button('Collapse').press('Shift+Tab');
  assert.ok(await open.evaluate(el => el === document.activeElement));
  const hint = widget.locator('.open-chat span');
  await hint.waitFor();
  await open.press('Escape');
  await hint.waitFor({ state: 'hidden' });
  await open.press('Enter');
  await widget.getByRole('status').filter({ hasText: /Companion chat in Dial/ }).waitFor();
  assert.equal(await draft.inputValue(), 'Keep this draft');
  assert.equal(await prompt.inputValue(), 'Separate main draft');
  await button('New Companion chat').press('Enter');
  const discard = widget.getByRole('dialog', { name: 'Discard widget draft?' });
  await discard.getByRole('button', { name: 'Cancel' }).press('Enter');
  assert.equal(await draft.inputValue(), 'Keep this draft');
  await button('New Companion chat').press('Enter');
  await discard.getByRole('button', { name: 'Discard' }).click();
  await button('Switch Companion chats: Companion chat 2').waitFor();
  assert.equal(await draft.inputValue(), '');
  assert.equal(await prompt.inputValue(), 'Separate main draft');
});

test(`${browserName}: changing projects cancels routine deletion and a failed load is not an empty project`, async t => {
  const page = await preview(t, { state: 'session', ready: '.sidebar .routines-row' });
  await page.locator('.sidebar .routines-row').click();
  const dialog = page.getByRole('dialog', { name: 'Routines', exact: true });
  await dialog.getByRole('button', { name: /^Remove Read my email/ }).click();
  const removal = page.getByRole('dialog', { name: 'Remove routine' });
  await removal.waitFor();
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals;
    const invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (command, args) => {
      if (command === 'engine_call' && args.method === 'list_schedules') throw new Error('Schedule lookup failed');
      return invoke(command, args);
    };
    const { snap, patch } = window.__preview;
    patch({ workspace: { ...snap.workspace, root: '/other-project' } });
  });
  await dialog.getByText(/Schedule lookup failed/).waitFor();
  assert.equal(await removal.isVisible(), false);
  assert.equal(await dialog.getByText(/No routines yet|Routines are on|Routines are off/).count(), 0);
});

test(`${browserName}: an unavailable scheduler probe does not offer to start a second scheduler`, async t => {
  const page = await preview(t, { state: 'session', ready: '.sidebar .routines-row' });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals;
    const invoke = ipc.invoke.bind(ipc);
    let retry = false;
    ipc.invoke = async (command, args) => {
      if (command === 'scheduler_status') return { phase: 'stopped' };
      if (command === 'engine_call' && args.method === 'schedule_status') {
        if (retry) return { running: true };
        retry = true;
        throw new Error('No lease information');
      }
      return invoke(command, args);
    };
  });
  await page.locator('.sidebar .routines-row').press('Enter');
  const dialog = page.getByRole('dialog', { name: 'Routines', exact: true });
  const toggle = dialog.getByRole('switch', { name: 'Run routines' });
  const retry = dialog.getByRole('button', { name: 'Retry' });
  await retry.waitFor();
  assert.equal(await toggle.count(), 0);
  await dialog.getByRole('button', { name: /^Remove Read my email/ }).waitFor();
  await retry.press('Enter');
  await toggle.waitFor();
  assert.ok(await toggle.isChecked());
  assert.ok(await toggle.isDisabled());
});

test(`${browserName}: parking the sidebar preserves a routine draft and invalid time blocks saving`, async t => {
  const page = await preview(t, { state: 'session', ready: '.sidebar .routines-row' });
  await page.locator('.sidebar .routines-row').press('Enter');
  const dialog = page.getByRole('dialog', { name: 'Routines', exact: true });
  await dialog.getByRole('button', { name: 'New routine' }).press('Enter');
  const prompt = dialog.getByRole('textbox', { name: 'What should Dial do?' });
  await prompt.fill('Keep this unsaved routine');
  await page.setViewportSize({ width: 600, height: 575 });
  await page.locator('.sidebar').waitFor({ state: 'detached' });
  assert.equal(await prompt.inputValue(), 'Keep this unsaved routine');
  const time = dialog.locator('input[type=time]');
  const save = dialog.getByRole('button', { name: 'Save routine' });
  await time.fill('');
  await dialog.getByText('Enter a time.').waitFor();
  assert.ok(await save.isDisabled());
  await time.fill('08:30');
  assert.ok(await save.isEnabled());
});
