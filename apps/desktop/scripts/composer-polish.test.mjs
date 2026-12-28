import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

/** Record the calls a decision makes, without letting the preview answer them. */
const record = page => page.evaluate(() => {
  const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
  window.calls = [];
  ipc.invoke = async (cmd, args) => {
    if (cmd === 'file_git_branches') return { current: 'release', local: ['release'], upstream: null, ahead: 0, behind: 0 };
    if (['approve', 'answer_question'].includes(cmd)) { window.calls.push([cmd, args.reply ?? args.decision]); return; }
    return invoke(cmd, args);
  };
});

test(`${browserName}: keyboard navigation between pasted text, prompt and sent mention`, async t => {
  const page = await preview(t, { viewport: { width: 1200, height: 800 } });
  const prompt = page.getByRole('textbox', { name: 'Prompt', exact: true });
  await prompt.fill('Check: ');
  await prompt.evaluate(el => {
    const clipboardData = new DataTransfer();
    clipboardData.setData('text/plain', 'one\ntwo');
    if (el.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData })))
      document.execCommand('insertText', false, 'one\ntwo');
  });
  const chip = page.getByRole('button', { name: /Pasted text · 2 lines/ });
  await chip.waitFor();
  await page.keyboard.press('Shift+Tab');
  assert.ok(await chip.evaluate(el => el.matches(':focus-visible')));
  await page.keyboard.press('Enter');
  assert.deepEqual(await prompt.evaluate(el => [el.value, el.selectionStart, el.selectionEnd]), ['Check: one\ntwo', 7, 14]);
  await page.keyboard.type('replacement');
  assert.equal(await prompt.inputValue(), 'Check: replacement');
  await chip.waitFor({ state: 'hidden' });
  await page.evaluate(() => window.__preview.patch({ entries: [{ kind: 'user', text: 'See `src/a.ts`' }] }));
  const conversation = page.getByRole('region', { name: 'Conversation', exact: true });
  await conversation.getByRole('button', { name: 'Open src/a.ts' }).press('Enter');
  await page.getByRole('complementary', { name: 'Workspace panels' }).getByText('src/a.ts', { exact: true }).first().waitFor();
  assert.equal(await prompt.inputValue(), 'Check: replacement');
});

test(`${browserName}: a push names its project and branch, and Allow all says what it covers`, async t => {
  const page = await preview(t, { viewport: { width: 1100, height: 800 } });
  await record(page);
  await page.evaluate(() => window.__preview.patch({ turnRunning: true, approvals: [
    { approvalId: 'a', tool: 'bash', summary: 'git push origin HEAD' },
    { approvalId: 'b', tool: 'write_file', summary: 'src/a.rs\n+ 4 lines' },
  ] }));
  const card = page.getByRole('region', { name: 'Permission request' });
  await card.locator('.place').getByText('release').waitFor();
  assert.match(await card.locator('.place').innerText(), /In\s+app\s+on branch\s+release/);
  assert.match(await card.locator('.waiting li').innerText(), /write a file\s+src\/a\.rs \(\+1 more line\)/i);
  const all = card.getByRole('button', { name: 'Allow all 2 once' });
  assert.match(await all.evaluate(el => document.getElementById(el.getAttribute('aria-describedby')).textContent), /covers the request above and this one/);
  await page.evaluate(() => window.__preview.patch({ approvals: [{ approvalId: 'c', tool: 'bash', summary: 'git status' }] }));
  await card.getByText('git status').waitFor();
  assert.equal(await card.locator('.place').count(), 0);
  assert.deepEqual(await page.evaluate(() => window.calls), []);
});

test(`${browserName}: the deny key skips a question, never a typed answer or a waiting request`, async t => {
  const page = await preview(t, { state: 'question', viewport: { width: 1100, height: 800 }, ready: '.card.question .option' });
  await record(page);
  await page.evaluate(() => window.__preview.patch({ platform: 'linux' }));
  const calls = () => page.evaluate(() => window.calls);
  const skip = page.locator('.card.question').getByRole('button', { name: /^Skip/ });
  await page.waitForFunction(() => [...document.querySelectorAll('.card.question button')].some(b => /^\s*Skip/.test(b.textContent) && !b.disabled));
  const custom = page.locator('.card.question input.custom');
  await custom.fill('typed words');
  await custom.press('Control+Backspace');
  assert.deepEqual(await calls(), [], 'editing the answer is not a decision');
  await page.locator('textarea[data-prompt]').fill('draft words');
  await page.keyboard.press('Control+Backspace');
  assert.deepEqual(await calls(), [], 'editing the prompt is not a decision');
  await page.evaluate(() => window.__preview.patch({ approvals: [{ approvalId: 'a', tool: 'bash', summary: 'ls' }] }));
  await page.getByRole('region', { name: 'Permission request' }).waitFor();
  await skip.focus();
  await page.keyboard.press('Control+Backspace');
  assert.deepEqual(await calls(), [], 'with a request also waiting, the key from the question decides neither');
  await page.evaluate(() => { window.calls = []; window.__preview.patch({ approvals: [] }); });
  await page.getByRole('region', { name: 'Permission request' }).waitFor({ state: 'detached' });
  await skip.focus();
  await page.keyboard.press('Control+Backspace');
  await page.waitForFunction(() => window.calls.length);
  assert.deepEqual(await calls(), [['answer_question', 'cancel']]);
});

test(`${browserName}: queued prompts can be reordered from the keyboard`, async t => {
  const page = await preview(t, { viewport: { width: 1100, height: 800 } });
  await page.evaluate(() => window.__preview.patch({ turnRunning: true, platform: 'linux' }));
  const prompt = page.locator('textarea[data-prompt]');
  const queue = page.getByRole('region', { name: 'Follow-up queue' });
  await page.locator('.send-group .stop').waitFor();
  for (const text of ['First', 'Second']) {
    await prompt.fill(text);
    await prompt.press('Control+Enter');
    await queue.getByText(text, { exact: true }).waitFor();
  }
  assert.ok(await queue.getByRole('button', { name: 'Move queued prompt earlier' }).first().isDisabled());
  await queue.getByRole('button', { name: 'Move queued prompt earlier' }).last().press('Enter');
  await page.waitForFunction(() => document.querySelector('.queue-row .truncate').textContent.trim() === 'Second');
  assert.deepEqual((await queue.locator('.queue-row .truncate').allTextContents()).map(s => s.trim()), ['Second', 'First']);
});

test(`${browserName}: the context meter explains itself on focus and voice controls are named`, async t => {
  const page = await preview(t, { viewport: { width: 1280, height: 800 } });
  const meter = page.getByRole('button', { name: /tokens in use/ });
  const hint = page.locator('.meter-hint');
  assert.ok(await hint.isHidden());
  await page.locator('textarea[data-prompt]').focus();
  await page.keyboard.press('Tab');
  await meter.focus();
  await hint.getByText(/Chat memory: \d+% full/).waitFor();
  assert.ok(await page.locator('.mic span').isVisible());
  assert.ok(await page.locator('.speech-toggle span').isVisible());
  await page.setViewportSize({ width: 420, height: 800 });
  await page.locator('.mic span').waitFor({ state: 'hidden' });
  await page.getByRole('button', { name: 'Voice mode', exact: true }).waitFor();
});
