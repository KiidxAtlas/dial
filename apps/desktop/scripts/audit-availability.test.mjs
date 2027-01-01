import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: review an available runtime update and cancel without applying it`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.fill('Review my project');
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    const backend = window.__dialDevInternals, invoke = backend.invoke.bind(backend);
    window.runtimeActions = [];
    backend.invoke = async (command, args) => {
      if (command === 'engine_call' && args.method === 'runtime_update') window.runtimeActions.push(args.params.action);
      return invoke(command, args);
    };
    ui.settingsTab = 'updates';
    ui.settingsOpen = true;
  });
  const settings = page.getByRole('dialog', { name: 'Settings' });
  const button = name => settings.getByRole('button', { name, exact: true });
  await settings.getByText('1.0 → 1.1 (Homebrew)', { exact: true }).waitFor();
  await button('Update').press('Enter');
  const plan = settings.locator('.ru-plan');
  assert.match(await plan.innerText(), /Destination: \/opt\/homebrew\/bin\/llama-server/);
  assert.match(await plan.innerText(), /"upgrade", "llama.cpp"/);
  await button('Confirm and update').waitFor();
  await button('Cancel').click();
  await plan.waitFor({ state: 'detached' });
  await button('Close settings').press('Enter');
  await settings.waitFor({ state: 'hidden' });
  assert.deepEqual(await page.evaluate(() => window.runtimeActions), ['check', 'review']);
  assert.equal(await prompt.inputValue(), 'Review my project');
});

test(`${browserName}: first conversation in a project with no history supports a follow-up`, async t => {
  const page = await preview(t, { state: 'empty', ready: '.empty .hero h2' });
  await page.evaluate(() => window.__preview.patch({ sessions: [] }));
  await page.getByText('Your chats appear here.', { exact: true }).waitFor();
  const prompt = page.locator('textarea[data-prompt]');
  const messages = ['What is a token bucket?', 'What limits the burst?'];
  for (const [i, text] of messages.entries()) {
    await prompt.fill(text);
    await prompt.press('Enter');
    await page.locator('.k-user .user-text').filter({ hasText: text }).waitFor();
    const reply = ['A bucket stores tokens that refill over time.', 'The bucket capacity caps the initial burst.'][i];
    await page.evaluate(text => {
      const p = window.__preview;
      p.patch({ turnRunning: false, entriesFrom: p.snap.entries.length, entriesTail: [{ kind: 'assistant', text, streaming: false, reasoning: '' }] });
    }, reply);
    await page.locator('.k-assistant .prose').filter({ hasText: reply }).waitFor();
  }
  assert.deepEqual(await page.locator('.k-user .user-text').allTextContents(), messages);
  assert.equal(await page.evaluate(() => window.__preview.calls.filter(cmd => cmd === 'send_prompt').length), 2);
});

test(`${browserName}: offline provider leaves the engine connected and retry explicit`, async t => {
  const page = await preview(t, { state: 'empty', ready: '.empty .hero h2' });
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.fill('Explain this file');
  await prompt.press('Enter');
  await page.locator('.send-group .stop').waitFor();
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ turnRunning: false, entriesFrom: p.snap.entries.length, entriesTail: [
      { kind: 'assistant', reasoning: '', text: 'Partial answer', streaming: false, abandoned: true },
      { kind: 'error', message: 'Provider offline: connection refused' },
    ] });
  });
  const chat = page.locator('.scroller');
  await chat.getByText('Provider offline: connection refused').waitFor();
  await chat.getByText('Discarded attempt').waitFor();
  assert.equal(await page.getByRole('button', { name: 'Reconnect', exact: true }).count(), 0);
  const attempts = () => page.evaluate(() => window.__preview.calls.filter(cmd => ['send_prompt', 'retry_turn'].includes(cmd)));
  assert.deepEqual(await attempts(), ['send_prompt']);
  await chat.getByRole('button', { name: 'Try again', exact: true }).press('Enter');
  await page.locator('.send-group .stop').waitFor();
  assert.deepEqual(await attempts(), ['send_prompt', 'retry_turn']);
  assert.equal(await page.evaluate(() => window.__preview.snap.connection.state), 'live');
});

test(`${browserName}: a failed Companion launch preserves the ordinary chat and can be retried`, async t => {
  const page = await preview(t);
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.fill('Ordinary chat draft');
  const session = await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.launches = 0;
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'collab_open_chat' && ++window.launches === 1) throw new Error('Companion unavailable');
      return invoke(cmd, args);
    };
    return window.__preview.snap.sessionId;
  });
  const open = page.locator('.sidebar .collab-session');
  await open.press('Enter');
  await page.getByText('Companion unavailable', { exact: false }).first().waitFor();
  assert.equal(await page.evaluate(() => window.__preview.snap.sessionId), session);
  assert.equal(await prompt.inputValue(), 'Ordinary chat draft');
  await open.press('Enter');
  await page.locator('.sidebar .collab-session[aria-current=true]').waitFor();
  assert.notEqual(await page.evaluate(() => window.__preview.snap.sessionId), session);
  assert.equal(await page.evaluate(() => window.launches), 2);
  assert.equal(await prompt.inputValue(), '');
});

test(`${browserName}: local model loading announces the pending model without losing the draft on fallback`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  const prompt = page.locator('textarea[data-prompt]');
  const label = page.locator('.composer button.trigger [aria-live=polite]');
  const original = await label.innerText();
  await prompt.fill('Keep this question');
  await page.evaluate(() => window.__preview.patch({ loadingLocalModel: 'demo/gguf' }));
  await label.filter({ hasText: 'Loading demo/gguf…' }).waitFor();
  assert.equal(await page.locator('.composer button.trigger .level').count(), 0);
  await page.evaluate(() => window.__preview.patch({ loadingLocalModel: null }));
  await label.filter({ hasText: original }).waitFor();
  assert.equal(await label.innerText(), original);
  assert.equal(await prompt.inputValue(), 'Keep this question');
  assert.equal(await page.evaluate(() => window.__preview.calls.includes('send_prompt')), false);
});
