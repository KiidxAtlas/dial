import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName as name, preview } from './transcript-preview.mjs';

test(`${name}: long single-line prompts, secondary actions and failure evidence at narrow width`, async t => {
  const page = await preview(t, { viewport: { width: 720, height: 860 }, ready: 'textarea[data-prompt]' });
  await page.evaluate(() => {
    const p = window.__preview;
    const tool = { kind: 'tool', label: 'Run', activity: 'verify', check: true, changedPaths: [], images: [], facts: [] };
    p.patch({ turnRunning: false, turnFiles: {}, entries: [
      { kind: 'user', text: 'run checks '.repeat(100) },
      { ...tool, key: 'first', target: 'cargo check', state: 'succeeded' },
      { ...tool, key: 'second', target: 'cargo test', state: 'failed', output: { caption: 'result', text: 'warning: unused\ntest a ... FAILED\ntest b ... FAILED' } },
      { kind: 'assistant', text: 'Two failures.', reasoning: 'Investigate', streaming: false },
    ] });
  });
  const expand = page.getByRole('button', { name: 'Show full prompt' });
  const prompt = page.locator('.user-text');
  await expand.waitFor();
  const height = await prompt.evaluate(el => el.clientHeight);
  await expand.press('Enter');
  assert.ok(await prompt.evaluate(el => el.clientHeight) > height);
  await page.getByRole('button', { name: 'Show less' }).press('Enter');
  async function focusAction(button) {
    await button.focus();
    await page.waitForFunction(el => document.activeElement === el && getComputedStyle(el).opacity === '1', await button.elementHandle());
  }
  await focusAction(page.getByRole('button', { name: 'Browse chat paths' }));
  const summary = page.getByRole('region', { name: 'Turn summary' });
  await summary.getByRole('button', { name: /Check details: Tool results only/ }).press('Enter');
  assert.match(await summary.locator('.proof-strip button').first().innerText(), /cargo test/);
  assert.ok(await summary.evaluate(el => el.scrollWidth <= el.clientWidth));
  await summary.getByRole('button', { name: /Show output · cargo test/ }).press('Enter');
  const lens = page.getByRole('region', { name: 'Command highlights' });
  await focusAction(lens.getByRole('button', { name: /Ask about test b/ }));
  assert.ok(await lens.evaluate(el => el.scrollWidth <= el.clientWidth));
});

test(`${name}: prompt folding follows visible overflow without disturbing an unsent draft`, async t => {
  const page = await preview(t, { viewport: { width: 1024, height: 720 } });
  const draft = page.locator('textarea[data-prompt]');
  await draft.fill('Keep my draft');
  await page.evaluate(() => window.__preview.patch({ turnRunning: false, turnFiles: {}, entries: [
    { kind: 'user', text: 'Check this token: ' + 'i'.repeat(900) + ' END', images: 1 },
    { kind: 'assistant', text: 'Saved.', reasoning: '', streaming: false },
  ] }));
  const text = page.locator('.user-text');
  await text.waitFor();
  await page.evaluate(() => document.fonts.ready);
  const more = page.getByRole('button', { name: 'Show full prompt' });
  const fits = () => text.evaluate(el => el.scrollHeight <= el.clientHeight + 1);
  assert.ok(await fits());
  assert.equal(await more.isVisible(), false);
  assert.equal(await text.evaluate(el => getComputedStyle(el).maskImage), 'none');
  await page.setViewportSize({ width: 360, height: 720 });
  await more.waitFor();
  assert.ok(!await fits());
  await more.press('Enter');
  assert.ok(await fits());
  await page.getByRole('button', { name: 'Show less' }).press('Enter');
  await page.setViewportSize({ width: 1024, height: 720 });
  await more.waitFor({ state: 'hidden' });
  await page.getByRole('button', { name: 'Edit prompt', exact: true }).press('Enter');
  await page.getByText('Send or clear your current draft before editing the last prompt').waitFor();
  assert.equal(await draft.inputValue(), 'Keep my draft');
  assert.ok(!await page.evaluate(() => window.__preview.calls.includes('send_prompt')));
});

test(`${name}: an interrupted reading does not imply a discarded answer`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 660 } });
  const update = voiceState => page.evaluate(voiceState => window.__preview.patch({ turnRunning: false, entries: [
    { kind: 'user', text: 'Did it save?', images: 0 },
    { kind: 'assistant', text: 'Saved.', reasoning: 'Checked the file', streaming: false, voiceState },
  ] }), voiceState);
  await update('speaking');
  await page.getByRole('button', { name: /Reasoning/ }).press('Enter');
  await page.getByRole('img', { name: 'Speaking' }).waitFor();
  await update('interrupted');
  assert.equal(await page.locator('.voice-state').innerText(), 'Speech interrupted');
  assert.equal(await page.locator('.voice-marker').getAttribute('aria-label'), 'Speech interrupted');
  assert.ok(await page.locator('.thought').isVisible());
  assert.equal(await page.getByText('Discarded attempt').count(), 0);
  await page.getByRole('button', { name: 'Read aloud' }).click({ trial: true });
});

test(`${name}: editing a historical image prompt cannot undo a replacement turn`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 740 } });
  const update = text => page.evaluate(text => window.__preview.patch({ turnRunning: false, entries: [
    { kind: 'user', text, images: 1, voice: true },
    { kind: 'assistant', text: 'Saved.', reasoning: '', streaming: false },
  ] }), text);
  await update('Check the recording');
  const edit = page.getByRole('button', { name: 'Edit prompt', exact: true });
  await edit.press('Enter');
  const confirm = page.getByRole('button', { name: 'Edit text only' });
  await confirm.waitFor();
  await page.keyboard.press('Escape');
  await confirm.waitFor({ state: 'hidden' });
  await edit.press('Enter');
  await confirm.waitFor();
  await update('Different turn');
  await confirm.press('Enter');
  await page.getByText('The turn changed. Nothing was undone.').waitFor();
  assert.equal(await page.locator('.user-text').innerText(), 'Different turn');
  assert.equal(await page.locator('textarea[data-prompt]').inputValue(), '');
  assert.deepEqual(await page.evaluate(() => window.__preview.calls.filter(c => ['undo_turn', 'send_prompt'].includes(c))), []);
});

test(`${name}: late syntax colors preserve selected code while other blocks finish`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 740 } });
  const code = 'let total = item.price * quantity';
  await page.evaluate(code => {
    const observer = new MutationObserver(() => {
      const block = document.querySelector('.prose pre.plain code');
      if (block?.textContent !== code) return;
      observer.disconnect();
      getSelection().selectAllChildren(block);
    });
    observer.observe(document.body, { childList: true, subtree: true });
    window.__preview.patch({ turnRunning: false, entries: [
      { kind: 'user', text: 'Explain the calculation', images: 0 },
      { kind: 'assistant', reasoning: '', streaming: false,
        text: ['## Calculation', '> **Total** = price × quantity', '```swift\n' + code + '\n```', '```swift\nprint(total)\n```'].join('\n\n') },
    ] });
  }, code);
  const blocks = page.locator('.prose pre');
  await blocks.nth(1).locator('.line').waitFor();
  assert.equal(await page.evaluate(() => getSelection().toString()), code);
  await page.evaluate(() => getSelection().removeAllRanges());
  await blocks.first().locator('.line').waitFor();
});

test(`${name}: selected text near the end stays put when the turn finishes`, async t => {
  const page = await preview(t, { viewport: { width: 720, height: 500 } });
  const update = running => page.evaluate(running => window.__preview.patch({ turnRunning: running, entries: [
    { kind: 'user', text: 'Explain it\n'.repeat(12), images: 0 },
    { kind: 'assistant', text: Array.from({ length: 20 }, (_, i) => `Paragraph ${i}.`).join('\n\n'), reasoning: '', streaming: running },
  ] }), running);
  await update(true);
  const last = page.locator('.k-assistant .prose p', { hasText: 'Paragraph 19.' });
  await last.waitFor();
  const scroller = page.locator('.scroller');
  await scroller.evaluate(el => { el.scrollTop = el.scrollHeight; });
  const settle = () => page.evaluate(() => new Promise(done => setTimeout(done, 300)));
  await settle();
  await last.evaluate(el => getSelection().selectAllChildren(el));
  await settle();
  const top = () => last.evaluate(el => el.getBoundingClientRect().top);
  const before = await top();
  await update(false);
  await settle();
  assert.equal(await page.evaluate(() => getSelection().toString().trim()), 'Paragraph 19.');
  const moved = Math.abs(await top() - before);
  assert.ok(moved <= 1, `selected text moved ${moved}px`);
  await page.evaluate(() => getSelection().removeAllRanges());
  await page.waitForFunction(() => !document.querySelector('.scroller > .column').style.minHeight);
});
