// Voice says what it is doing with the same words and colours in the island, the folded Companion
// and the main window.
import assert from 'node:assert/strict';
import { mkdirSync } from 'node:fs';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const out = '.tmp/voice-states';
mkdirSync(out, { recursive: true });
const token = (page, name) => page.evaluate(name => {
  const probe = document.body.appendChild(document.createElement('i'));
  probe.style.color = `var(${name})`;
  const color = getComputedStyle(probe).color;
  probe.remove();
  return color;
}, name);
const color = locator => locator.evaluate(el => getComputedStyle(el).color);

for (const scheme of ['dark', 'light']) {
  test(`${browserName}: the voice island follows the theme and colours each state (${scheme})`, async t => {
    const page = await preview(t, { viewport: { width: 300, height: 60 }, colorScheme: scheme });
    const origin = new URL(page.url()).origin;
    await page.evaluate(theme => localStorage.setItem('dial.appearance', JSON.stringify({ theme })), scheme);
    const seen = new Set();
    for (const stage of ['Listening', 'Thinking', 'Working', 'Speaking']) {
      await page.goto(`${origin}/island.html?stage=${stage}`);
      const label = page.getByText(stage, { exact: true });
      await label.waitFor();
      assert.equal(await page.locator('html').getAttribute('data-theme'), scheme);
      const shown = await color(label);
      assert.equal(shown, await token(page, `--voice-${stage.toLowerCase()}`));
      seen.add(shown);
      await page.screenshot({ path: `${out}/island-${scheme}-${stage.toLowerCase()}.png` });
    }
    assert.equal(seen.size, 4, 'each state has its own colour');
  });
}

test(`${browserName}: the main window names thinking and speaking as the island does`, async t => {
  const page = await preview(t);
  const panel = page.getByRole('region', { name: 'Voice mode' });
  for (const [phase, name] of [['thinking', 'Thinking'], ['speaking', 'Speaking']]) {
    await page.evaluate(phase => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase, listening: true } });
    }, phase);
    const word = panel.getByText(`· ${name}`);
    await word.waitFor();
    assert.equal(await color(word), await token(page, `--voice-${phase}`));
  }
});

test(`${browserName}: after speech ends the last message can be edited without cancelling or sending`, async t => {
  const page = await preview(t, { viewport: { width: 396, height: 700 } });
  const panel = page.getByRole('region', { name: 'Voice mode' });
  const draft = page.locator('textarea[data-prompt]');
  await draft.fill('Existing draft');
  const phase = phase => page.evaluate(phase => {
    const p = window.__preview;
    p.patch({ turnRunning: false, voice: { ...p.snap.voice, phase, listening: true, heard: 'Check releases' } });
  }, phase);
  await phase('speaking');
  const edit = panel.getByRole('button', { name: 'Edit in composer' });
  await panel.getByRole('button', { name: 'Stop reading aloud' }).waitFor();
  assert.equal(await edit.count(), 0);
  await panel.getByRole('button', { name: /Open voice settings/ }).press('Enter');
  const settings = page.getByRole('dialog', { name: 'Settings' });
  await settings.getByText('Speech program', { exact: true }).first().waitFor();
  await page.keyboard.press('Escape');
  await settings.waitFor({ state: 'hidden' });
  await phase('listening');
  await edit.press('Enter');
  assert.equal(await draft.inputValue(), 'Existing draft\nCheck releases');
  assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth));
  assert.deepEqual(await page.evaluate(() => window.__preview.calls.filter(cmd => ['voice_cancel', 'send_prompt'].includes(cmd))), []);
});

test(`${browserName}: wake capture follows the selected Companion, not the foreground title`, async t => {
  const page = await preview(t, { viewport: { width: 420, height: 700 } });
  const panel = page.getByRole('region', { name: 'Voice mode' });
  for (const selected of ['a', 'b']) {
    await page.evaluate(selected => {
      const p = window.__preview;
      p.patch({ title: 'Foreground', collabChats: { selected, chats: [{ id: 'a', title: 'Travel '.repeat(24) }, { id: 'b', title: 'Receipts' }] },
        voice: { ...p.snap.voice, phase: 'off', companionWake: 'standby' } });
    }, selected);
    await panel.getByText(selected === 'a' ? /Travel/ : /Receipts/).waitFor();
    assert.equal(await panel.getByText(/Foreground/).count(), 0);
    assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth));
    assert.ok(await panel.locator('.detail').evaluate(el => el.scrollWidth <= el.clientWidth), 'a long owner cannot hide the routing notice');
  }
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ voice: { ...p.snap.voice, companionWake: 'active', wakePreview: 'Find the train', heldToken: 'other' } });
  });
  await panel.getByText('Find the train').waitFor();
  assert.equal(await panel.getByRole('button', { name: 'Send Now' }).count(), 0, 'background capture is never controlled from this chat');
});

for (const scheme of ['dark', 'light']) {
  test(`${browserName}: the folded Companion names the voice state in its colour (${scheme})`, async t => {
    const page = await preview(t, { viewport: { width: 396, height: 448 }, colorScheme: scheme });
    const origin = new URL(page.url()).origin;
    await page.evaluate(theme => localStorage.setItem('dial.appearance', JSON.stringify({ theme })), scheme);
    await page.goto(`${origin}/companion.html`);
    await page.getByRole('button', { name: 'Microphone', exact: true }).click();
    await page.screenshot({ path: `${out}/companion-${scheme}.png` });
    await page.getByRole('button', { name: /^(Fold|Collapse|Minimi[sz]e)/ }).first().click();
    const state = page.locator('#pill-state');
    await state.getByText('Listening', { exact: true }).waitFor();
    assert.equal(await color(page.locator('.pill-open .signal')), await token(page, '--voice-listening'));
    assert.ok(await state.evaluate(el => el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight && el.clientHeight >= parseFloat(getComputedStyle(el).fontSize) * 1.3), 'the state is not cut off');
    await page.screenshot({ path: `${out}/pill-${scheme}.png`, clip: { x: 0, y: 0, width: 200, height: 60 } });
  });
}
