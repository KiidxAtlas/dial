import assert from 'node:assert/strict';
import { mkdirSync } from 'node:fs';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const shots = process.env.DIAL_UI_SHOTS;
if (shots) mkdirSync(shots, { recursive: true });

test(`${browserName}: Anthropic billing is explicitly saved and scoped to the official provider`, async t => {
  const page = await preview(t, { viewport: { width: 380, height: 760 } });
  await page.evaluate(() => {
    const p = window.__preview;
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => cmd === 'engine_call' && args.method === 'auth_providers'
      ? { providers: [{ provider: 'anthropic', signed_in: window.signedIn }] } : invoke(cmd, args);
    window.signedIn = true;
    p.patch({ connection: { state: 'live' }, turnRunning: false,
      model: { ...p.snap.model, provider: 'anthropic', modelId: 'claude-test', label: 'Claude Test' } });
  });
  await page.locator('button.trigger').filter({ hasText: 'Claude Test' }).click();
  const picker = page.getByRole('dialog', { name: 'Choose a model' });
  await picker.getByText('Current: Claude Test · Anthropic').click();
  const select = picker.getByLabel('Anthropic billing');
  assert.equal(await select.inputValue(), 'auto');
  const saved = picker.locator('.billing .saved');
  await saved.filter({ hasText: 'Auto · Claude subscription (signed in)' }).waitFor();
  for (const [signedIn, label] of [[false, 'Anthropic API key required'], [null, 'Sign-in unknown'], [true, 'Claude subscription (signed in)']]) {
    await picker.press('Escape');
    await picker.waitFor({ state: 'hidden' });
    await page.evaluate(value => { window.signedIn = value; }, signedIn);
    await page.locator('button.trigger').filter({ hasText: 'Claude Test' }).click();
    await picker.getByText('Current: Claude Test · Anthropic').click();
    await saved.filter({ hasText: label }).waitFor();
  }
  for (const method of ['oauth', 'api-key']) {
    await select.selectOption(method);
    const chosen = await select.locator('option:checked').innerText();
    assert.ok(!(await saved.innerText()).includes(`Saved billing: ${chosen}`));
    const save = picker.getByRole('button', { name: 'Save', exact: true });
    await save.focus();
    if (shots) await page.screenshot({ path: `${shots}/billing-${method}.png` });
    await save.press('Enter');
    await picker.getByText('Saved.', { exact: true }).waitFor();
    assert.equal(await select.inputValue(), method);
    assert.equal(await saved.innerText(), `Saved billing: ${chosen}`);
    assert.equal(await page.evaluate(() => window.__preview.snap.settingsPage.settings.find(s => s.key === 'providers').value.anthropic.auth), method);
  }
  await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
  assert.ok(await select.isDisabled());
  await page.evaluate(() => window.__preview.patch({ model: { ...window.__preview.snap.model, provider: 'openrouter' } }));
  await select.waitFor({ state: 'detached' });
});
async function open(t, provider, viewport) {
  const page = await preview(t, { viewport });
  await page.evaluate(async provider => {
    // The page's own copy: a second Vue instance never runs this component's hooks.
    const vue = performance.getEntriesByType('resource').find(entry => new URL(entry.name).pathname.endsWith('/deps/vue.js'));
    const { createApp, h } = await import(vue.name);
    const { default: ModelSettings } = await import('/src/components/ModelSettings.vue');
    const host = document.body.appendChild(document.createElement('div'));
    const app = createApp({ render: () => h(ModelSettings, {
      snap: { ...window.__preview.snap, turnRunning: false }, provider, modelId: 'test-model', label: 'Test model',
    }) });
    // Keep useId() values apart from the page's own app, or the dialog is named by another element.
    app.config.idPrefix = 'model-settings-test';
    app.mount(host);
  }, provider);
  const dialog = page.getByRole('dialog', { name: 'Test model' });
  await dialog.getByRole('heading', { name: 'Length' }).waitFor();
  return { page, dialog };
}

for (const provider of ['anthropic', 'openrouter', 'mlx']) {
  for (const width of [900, 380]) {
    test(`${browserName}: ${provider} settings are all real controls at ${width}px`, async t => {
      const { page, dialog } = await open(t, provider, { width, height: 760 });
      if (shots) await page.screenshot({ path: `${shots}/${provider}-${width}.png` });
      for (const fold of await dialog.locator('.fold').all()) await fold.click();
      assert.equal(await dialog.locator('textarea').count(), 0);
      const text = await dialog.innerText();
      assert.doesNotMatch(text, /TOML|JSON|[{}]/);
      const wide = await dialog.locator('.body').evaluate(el => el.scrollWidth - el.clientWidth);
      assert.ok(wide <= 0, `content overflows by ${wide}px`);
      if (shots) {
        await dialog.locator('.fold').last().scrollIntoViewIfNeeded();
        await page.screenshot({ path: `${shots}/${provider}-${width}-open.png` });
      }
    });
  }
}

test(`${browserName}: a number is checked, saved and reset in place`, async t => {
  const { dialog } = await open(t, 'anthropic', { width: 900, height: 760 });
  const size = dialog.getByRole('textbox', { name: 'Context size' });
  await size.fill('5');
  await size.press('Tab');
  assert.match(await dialog.getByRole('alert').innerText(), /^Enter 2,048 to/);
  await size.fill('65,536');
  await size.press('Tab');
  await dialog.getByText('Context size saved.').waitFor();
  assert.equal(await size.inputValue(), '65536');
  await dialog.getByRole('button', { name: 'Reset Context size' }).click();
  await dialog.getByRole('button', { name: 'Reset Context size' }).waitFor({ state: 'detached' });
  assert.equal(await size.inputValue(), '');
});

test(`${browserName}: a waiting setting leads to the one it needs, then unlocks`, async t => {
  const { page, dialog } = await open(t, 'mlx', { width: 900, height: 760 });
  await dialog.getByRole('searchbox', { name: 'Find a setting' }).fill('draft tokens');
  assert.equal(await dialog.getByRole('textbox', { name: 'Draft tokens' }).count(), 0);
  await dialog.getByRole('button', { name: 'Go to Draft model' }).click();
  const model = dialog.getByRole('textbox', { name: 'Draft model' });
  assert.equal(await model.evaluate(el => el === document.activeElement), true);
  await page.keyboard.type('org/draft');
  await page.keyboard.press('Tab');
  await dialog.getByRole('textbox', { name: 'Draft tokens' }).waitFor();
});

test(`${browserName}: tools are picked by name`, async t => {
  const { dialog } = await open(t, 'anthropic', { width: 900, height: 760 });
  await dialog.getByRole('button', { name: 'Agent behavior' }).click();
  await dialog.getByRole('button', { name: 'Add read to Tool allow-list' }).click();
  await dialog.getByRole('button', { name: 'Add grep to Tool allow-list' }).click();
  await dialog.getByRole('button', { name: 'Remove read' }).click();
  await dialog.getByText('Tool allow-list saved.').waitFor();
  assert.equal(await dialog.getByRole('button', { name: 'Remove grep' }).count(), 1);
});

test(`${browserName}: added instructions keep their lines and are never lost to Escape`, async t => {
  const { page, dialog } = await open(t, 'mlx', { width: 380, height: 760 });
  await dialog.getByRole('button', { name: 'Edit Added instructions' }).click();
  const box = dialog.getByRole('textbox', { name: 'Added instructions' });
  assert.equal(await box.evaluate(el => el === document.activeElement), true);
  await box.fill('First line\n  second line\n');
  await page.keyboard.press('Escape');
  await dialog.getByText('Save or cancel your changes to Added instructions first.').waitFor();
  assert.equal(await box.inputValue(), 'First line\n  second line\n');
  if (shots) await page.screenshot({ path: `${shots}/instructions-380.png` });
  await dialog.getByRole('button', { name: 'Save', exact: true }).click();
  await box.waitFor({ state: 'detached' });
  const edit = dialog.getByRole('button', { name: 'Edit Added instructions' });
  assert.equal(await edit.evaluate(el => el === document.activeElement), true);
  await edit.click();
  assert.equal(await box.inputValue(), 'First line\n  second line\n');
  await page.keyboard.press('Escape');
  await box.waitFor({ state: 'detached' });
  assert.equal(await dialog.isVisible(), true);
});
