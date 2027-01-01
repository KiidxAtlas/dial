import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName as name, preview } from './transcript-preview.mjs';

async function conversation(t, width = 360) {
  const page = await preview(t, { viewport: { width, height: 600 }, ready: 'textarea[data-prompt]' });
  const prompt = page.locator('textarea[data-prompt]');
  const scope = await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.delivery = [];
    ipc.invoke = (cmd, args) => {
      if (!['send_prompt', 'steer', 'abort'].includes(cmd)) return invoke(cmd, args);
      const { workspaceRoot, expectSession, text } = args;
      window.delivery.push([cmd, text ?? null, { workspaceRoot, expectSession }]);
      if (cmd === 'send_prompt') return new Promise((resolve, reject) => {
        window.settle = ok => ok ? resolve(null) : reject('Refused send');
      });
      return Promise.resolve();
    };
    const { workspace, sessionId, engineId } = window.__preview.snap;
    return { workspaceRoot: workspace.root, expectSession: { sessionId, engineId } };
  });
  const calls = () => page.evaluate(() => window.delivery);
  return { page, prompt, scope, calls };
}

test(`${name}: IME confirmation never activates a command or sends a message`, async t => {
  const { page, prompt, calls } = await conversation(t, 320);
  await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
  await prompt.fill('/');
  const menu = page.locator('.composer .slash');
  await menu.waitFor();
  await prompt.press('ArrowDown');
  const active = await menu.locator('.active').innerText();
  for (const ime of [{ isComposing: true }, { keyCode: 229 }]) {
    await prompt.dispatchEvent('keydown', { key: 'Enter', ...ime });
    assert.equal(await prompt.inputValue(), '/');
    assert.equal(await menu.locator('.active').innerText(), active);
  }
  await prompt.press('Escape');
  await menu.waitFor({ state: 'hidden' });
  await prompt.fill('確認');
  await prompt.dispatchEvent('keydown', { key: 'Enter', keyCode: 229 });
  assert.equal(await prompt.inputValue(), '確認');
  assert.deepEqual(await calls(), []);
});

test(`${name}: a rejected send restores only its project draft, ahead of newer typing`, async t => {
  const { page, prompt, calls, scope } = await conversation(t, 1120);
  const text = 'First line\nAnother line';
  await prompt.fill(text);
  await prompt.press('Enter');
  await page.waitForFunction(() => window.settle);
  await prompt.fill('Later');
  await prompt.press('Enter');
  const workspace = await page.evaluate(() => window.__preview.snap.workspace);
  const switchProject = root => page.evaluate(workspace => {
    const p = window.__preview;
    p.snap = { ...p.snap, workspace };
  }, root);
  await switchProject({ root: '/other', display: '/other', name: 'other' });
  await page.waitForFunction(() => !document.querySelector('textarea[data-prompt]').value);
  await prompt.fill('Other project');
  await page.evaluate(() => window.settle(false));
  await page.getByText('Refused send', { exact: true }).waitFor();
  assert.equal(await prompt.inputValue(), 'Other project');
  await switchProject(workspace);
  await page.waitForFunction(text => document.querySelector('textarea[data-prompt]').value === text, `${text}\n\nLater`);
  assert.deepEqual(await calls(), [['send_prompt', text, scope]]);
});

test(`${name}: editing a queue and stopping a turn never dispatches without resume`, async t => {
  const { page, prompt, calls, scope } = await conversation(t);
  await page.evaluate(() => window.__preview.patch({ turnRunning: true, platform: 'linux' }));
  const stop = page.locator('.send-group .stop');
  await stop.waitFor();
  await prompt.fill('Steer');
  await prompt.press('Enter');
  await page.waitForFunction(() => window.delivery.length === 1);
  const queue = page.getByRole('region', { name: 'Follow-up queue' });
  for (const text of ['First', 'Second', 'Third']) {
    await prompt.fill(text);
    await prompt.press('Control+Enter');
    await queue.getByText(text, { exact: true }).waitFor();
  }
  await queue.getByRole('button', { name: 'Remove queued prompt' }).nth(1).click();
  await queue.getByText('Second').waitFor({ state: 'detached' });
  await queue.getByRole('button', { name: 'Edit queued prompt' }).last().click();
  await queue.getByText('Third').waitFor({ state: 'detached' });
  assert.equal(await prompt.inputValue(), 'Third');
  await stop.press('Enter');
  await page.evaluate(() => window.__preview.patch({ turnRunning: false, canSend: true }));
  await queue.getByText('Queue paused').waitFor();
  assert.deepEqual(await calls(), [['steer', 'Steer', scope], ['abort', null, scope]]);
  await queue.getByRole('button', { name: 'Send next' }).press('Enter');
  await page.waitForFunction(() => window.settle);
  await page.evaluate(() => window.settle(true));
  await queue.waitFor({ state: 'detached' });
  assert.deepEqual(await calls(), [['steer', 'Steer', scope], ['abort', null, scope], ['send_prompt', 'First', scope]]);
  assert.equal(await prompt.inputValue(), 'Third');
});

test(`${name}: research choices preserve the topic and stage steering for review`, async t => {
  const { page, prompt, calls, scope } = await conversation(t, 400);
  const globe = page.getByRole('button', { name: /^Research: / });
  const options = page.getByRole('group', { name: 'Research options' });
  const topic = 'HTTP versions\nWhich clients support them?';
  await prompt.fill(topic);
  await globe.press('Enter');
  assert.ok(await options.evaluate(el => el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= innerWidth));
  await options.getByLabel('Web searches').selectOption({ label: 'One quick call' });
  await options.getByLabel('Queries').selectOption({ label: 'Ask first' });
  await options.getByRole('button', { name: /^Deep Research/ }).press('Enter');
  assert.ok(await prompt.evaluate(el => el === document.activeElement));
  assert.ok((await prompt.inputValue()).startsWith('[Dial Research: Deep Research]'));
  await globe.press('Enter');
  assert.equal(await options.getByLabel('Queries').inputValue(), 'true');
  assert.equal(await options.getByLabel('Web searches').inputValue(), 'true');
  await options.getByRole('button', { name: /^Auto/ }).press('Enter');
  assert.equal(await prompt.inputValue(), topic);
  await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
  await globe.press('Enter');
  await options.getByRole('button', { name: 'Summarize now' }).press('Enter');
  const draft = await prompt.inputValue();
  assert.ok(draft.startsWith(topic + '\n\n'));
  assert.deepEqual(await calls(), []);
  await prompt.press('Enter');
  await page.waitForFunction(() => window.delivery.length);
  assert.deepEqual(await calls(), [['steer', draft, scope]]);
});

test(`${name}: Follow opens an editable routine for a public topic without sending`, async t => {
  const { page, prompt, calls } = await conversation(t, 1100);
  const globe = page.getByRole('button', { name: /^Research: / });
  const follow = page.getByRole('group', { name: 'Research options' }).getByRole('button', { name: /^Follow/ });
  await globe.press('Enter');
  assert.ok(await follow.isDisabled());
  const topic = 'HTTP compatibility';
  await prompt.fill(topic);
  await globe.press('Enter');
  await follow.press('Enter');
  const editor = page.getByRole('textbox', { name: 'What should Dial do?' });
  assert.ok((await editor.inputValue()).includes(topic));
  assert.deepEqual(await calls(), []);
});
