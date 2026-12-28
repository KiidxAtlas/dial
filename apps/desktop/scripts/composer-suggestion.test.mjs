import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName as name, preview } from './transcript-preview.mjs';

const HINT = 'Message Dial…';

/** An idle chat whose engine answers `suggest_prompt` with `window.reply`; every send is recorded. */
async function idleChat(t, reply) {
  const page = await preview(t, { viewport: { width: 1120, height: 600 }, ready: 'textarea[data-prompt]' });
  await page.evaluate(reply => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    Object.assign(window, { asked: 0, sent: [], held: [], reply });
    ipc.invoke = (cmd, args) => {
      if (cmd === 'engine_call' && args.method === 'suggest_prompt') {
        window.asked += 1;
        const { prompt, session, hold, fail } = window.reply;
        if (fail) return Promise.reject('unknown method');
        const value = { session_id: session ?? window.__preview.snap.sessionId, prompt };
        return hold ? new Promise(resolve => window.held.push(() => resolve(value))) : Promise.resolve(value);
      }
      if (['send_prompt', 'steer'].includes(cmd)) window.sent.push(args.text);
      return invoke(cmd, args);
    };
  }, reply);
  const prompt = page.locator('textarea[data-prompt]');
  const shows = text => page.waitForFunction(
    text => document.querySelector('textarea[data-prompt]').placeholder === text, text);
  /** Ends a turn, which is when the composer asks for the next suggestion. */
  const finishTurn = async () => {
    const before = await page.evaluate(() => window.asked);
    await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
    await page.waitForFunction(hint => document.querySelector('textarea[data-prompt]').placeholder !== hint, HINT);
    await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
    await page.waitForFunction(before => window.asked > before, before);
  };
  const sent = () => page.evaluate(() => window.sent);
  return { page, prompt, shows, finishTurn, sent };
}

test(`${name}: → puts the suggested prompt in the box without sending it`, async t => {
  const { page, prompt, shows, finishTurn, sent } = await idleChat(t, { prompt: 'Run the tests' });
  await finishTurn();
  await shows('Run the tests');
  // The key hint shows only while the box has focus, and only where the bar has room for it.
  await prompt.focus();
  await page.getByText('use suggestion').waitFor();
  for (const key of ['Shift+ArrowRight', 'Enter']) {
    await prompt.press(key);
    assert.equal(await prompt.inputValue(), '', `${key} must not accept the suggestion`);
  }
  await prompt.press('ArrowRight');
  assert.equal(await prompt.inputValue(), 'Run the tests');
  await page.getByText('use suggestion').waitFor({ state: 'hidden' });
  assert.deepEqual(await sent(), []);
});

test(`${name}: typing hides the suggestion and keeps → for the caret`, async t => {
  const { page, prompt, shows, finishTurn } = await idleChat(t, { prompt: 'Run the tests' });
  await finishTurn();
  await shows('Run the tests');
  await prompt.focus();
  await page.getByText('use suggestion').waitFor();
  await prompt.fill('My own');
  await page.getByText('use suggestion').waitFor({ state: 'hidden' });
  await prompt.press('ArrowRight');
  assert.equal(await prompt.inputValue(), 'My own');
});

test(`${name}: a suggestion for another chat, an older engine or a late reply offers nothing`, async t => {
  const { page, prompt, shows, finishTurn } = await idleChat(t, { prompt: 'Other chat', session: 'someone-else' });
  await finishTurn();
  await shows(HINT);
  await page.evaluate(() => { window.reply = { fail: true }; });
  await finishTurn();
  await shows(HINT);
  // This reply arrives only after the user has started typing.
  await page.evaluate(() => { window.reply = { prompt: 'Too late', hold: true }; });
  await finishTurn();
  await prompt.fill('Typing');
  await page.evaluate(() => window.held.splice(0).forEach(release => release()));
  await prompt.press('ArrowRight');
  assert.equal(await prompt.inputValue(), 'Typing');
  assert.notEqual(await prompt.getAttribute('placeholder'), 'Too late');
});
