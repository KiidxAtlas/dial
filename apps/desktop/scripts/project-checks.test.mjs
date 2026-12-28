import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: a project check can be suggested, added, edited and tested from one page`, async t => {
  const page = await preview(t, { viewport: { width: 760, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'checks';
    ui.settingsOpen = true;
  });
  const confirm = name => page.getByRole('button', { name, exact: true }).last().click();
  const calls = () => page.evaluate(() => window.__projectChecks.calls);

  await page.getByRole('button', { name: 'Add lint', exact: true }).click();
  await confirm('Add check');
  await page.getByRole('button', { name: 'Edit lint', exact: true }).waitFor();
  assert.equal(await page.getByRole('button', { name: 'Add lint', exact: true }).count(), 0);

  await page.getByRole('button', { name: 'Edit tests', exact: true }).press('Enter');
  const command = page.getByRole('textbox', { name: 'Check command' });
  await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Check command');
  assert.equal(await command.inputValue(), 'npm test');
  assert.ok(await page.getByRole('textbox', { name: 'Check name' }).isDisabled());
  await command.fill('npm test -- --bail');
  await page.screenshot({ path: `.tmp/ui-audit/${browserName}/project-checks.png`, animations: 'disabled' });
  await page.getByRole('button', { name: 'Save check', exact: true }).click();
  await confirm('Save');
  await page.getByText('npm test -- --bail', { exact: true }).first().waitFor();

  // Testing asks for approval in the composer, so Settings has to get out of the way.
  await page.getByRole('button', { name: 'Test tests', exact: true }).click();
  await page.getByText('All tests passed').waitFor();
  assert.equal(await page.evaluate(async () => (await import('/src/ui.ts')).ui.settingsOpen), false);
  assert.deepEqual((await calls()).map(({ method, params }) => [method, params.name ?? params.command]),
    [['add_check', 'lint'], ['edit_check', 'tests'], ['run_shell', 'npm test -- --bail']]);
  assert.equal((await calls())[2].params.include_in_context, false);
});
