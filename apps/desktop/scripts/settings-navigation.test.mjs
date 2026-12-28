import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: Settings hubs open an available child from welcome, including keyboard search`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    window.__preview.patch({ workspace: null, sessionId: null, settingsPage: null });
    ui.settingsTab = 'model-settings';
    ui.settingsOpen = true;
  });
  const settings = page.locator('section.settings');
  const heading = name => settings.getByRole('heading', { name, exact: true });
  await heading('Image generation').waitFor();
  await settings.getByText('Open a project to change these settings.', { exact: true }).waitFor();
  const search = settings.getByRole('textbox', { name: 'Search settings' });
  for (const [query, destination] of [['Model settings', 'Image generation']]) {
    await search.fill(query);
    await settings.getByRole('button', { name: new RegExp(`^${query} `) }).press('Enter');
    await heading(destination).waitFor();
    assert.equal(await search.inputValue(), '');
    assert.equal(await settings.locator('button:focus[aria-current="page"]').count(), 1);
  }
  await settings.getByRole('button', { name: 'Appearance', exact: true }).press('Enter');
  await heading('Appearance').waitFor();
  const overflow = await settings.locator('.body').evaluate(el => el.scrollWidth - el.clientWidth);
  assert.ok(overflow <= 1, `Appearance overflows by ${overflow}px`);
});

test(`${browserName}: wide usage tables scroll without moving Settings`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'usage';
    ui.settingsOpen = true;
  });
  const tools = page.getByRole('region', { name: 'Tool usage' });
  await tools.waitFor();
  assert.equal(await tools.getAttribute('tabindex'), '0');
  await tools.press('ArrowRight');
  await page.waitForFunction(() => document.querySelector('[aria-label="Tool usage"]').scrollLeft > 0);
  assert.ok(await page.locator('.settings .body').evaluate(el => el.scrollWidth <= el.clientWidth + 1));
});

for (const width of [400, 1280]) for (const project of [true, false]) {
  test(`${browserName}: every Settings destination from ${project ? 'a project' : 'welcome'} fits ${width}px`, async t => {
    const page = await preview(t, { viewport: { width, height: 720 } });
    const pages = await page.evaluate(async project => {
      const { ui } = await import('/src/ui.ts');
      const { PAGES } = await import('/src/settingsNav.ts');
      if (!project) window.__preview.patch({ workspace: null, sessionId: null, settingsPage: null });
      ui.settingsOpen = true;
      return PAGES;
    }, project);
    if (project) await page.waitForFunction(() => window.__preview.snap.settingsPage !== null);
    const settings = page.locator('section.settings');
    const menu = settings.getByRole('navigation', { name: 'Settings pages' });
    const body = settings.locator('.body');
    const button = (nav, name) => nav.getByRole('button', { name, exact: true });
    const failures = [];
    // Drive the real buttons rather than setting ui.settingsTab. Hubs open their first
    // visible child; on welcome even the Tools parent has only its non-engine children.
    for (const entry of pages.filter(p => !p.parent)) {
      const members = pages.filter(p => (p.id === entry.id || p.parent === entry.id)
        && !p.hub && (project || !p.engineOnly));
      const item = button(menu, entry.label);
      if (!members.length) {
        assert.equal(await item.count(), 0, entry.id);
        continue;
      }
      await item.press('Enter');
      if (entry.hub) assert.ok((await item.innerText()).includes(entry.label), entry.id);
      assert.equal(await item.getAttribute('aria-current'), 'page', entry.id);
      const tabs = body.getByRole('navigation', { name: `${entry.label} pages`, exact: true });
      assert.equal(await tabs.getByRole('button').count(), members.length > 1 ? members.length : 0, entry.id);
      for (const member of members) {
        if (members.length > 1) {
          const tab = button(tabs, member.label);
          if (member !== members[0]) await tab.press('Enter');
          assert.equal(await tab.getAttribute('aria-current'), 'page', member.id);
        }
        const title = member.id === 'library' ? 'Model library'
          : member.id === 'training' && project ? 'LoRA / DoRA training' : member.label;
        const heading = body.getByRole('heading', { name: title, level: 2, exact: true });
        await heading.waitFor();
        const unavailable = body.getByText('Open a project to change these settings.', { exact: true });
        assert.equal(await unavailable.isVisible(), !project && !member.noProject, member.id);
        const overflow = await body.evaluate(el => el.scrollWidth - el.clientWidth);
        if (overflow > 1) failures.push(`${member.id}: ${overflow}px overflow`);
      }
    }
    assert.deepEqual(failures, []);
  });
}

test(`${browserName}: search opens the exact row, and rows say their default and where they save`, async t => {
  const page = await preview(t, { viewport: { width: 1200, height: 600 } });
  await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsOpen = true; });
  await page.waitForFunction(() => window.__preview.snap.settingsPage !== null);
  const settings = page.locator('section.settings');
  const search = settings.getByRole('textbox', { name: 'Search settings' });
  const located = settings.locator('.s-row.located');
  const heading = name => settings.getByRole('heading', { name, level: 2, exact: true });

  // An engine row: its result opens the page with the row in view, marked and focused.
  await search.fill('replay microphone');
  await settings.getByRole('button', { name: 'Show Replay microphone in Privacy' }).press('Enter');
  await heading('Privacy').waitFor();
  await located.getByText('Replay microphone', { exact: true }).waitFor();
  assert.ok(await located.evaluate(el => el.contains(document.activeElement)));
  assert.equal(await search.inputValue(), '');
  await located.waitFor({ state: 'detached' });

  // One of the app's own rows, further down a longer page.
  await search.fill('baud');
  await settings.getByRole('button', { name: /^Baud rate/ }).click();
  await heading('Boards & VMs').waitFor();
  const box = await located.boundingBox();
  assert.ok(box && box.y >= 0 && box.y + box.height <= 600, 'the row is on screen');
  await settings.locator('.s-title').getByText('This computer', { exact: true }).waitFor();

  // Every listed app row really exists under the label search looks for.
  const rows = await page.evaluate(async () => (await import('/src/settingsNav.ts')).APP_ROWS);
  for (const row of rows) {
    await page.evaluate(async id => { (await import('/src/ui.ts')).ui.settingsTab = id; }, row.page);
    await settings.locator('.s-label > span:first-child').filter({ hasText: row.label }).first().waitFor({ timeout: 4000 })
      .catch(() => assert.fail(`${row.page} has no row “${row.label}”`));
  }
});

test(`${browserName}: a changed switch names its default in words, and the changed filter says what it does`, async t => {
  const page = await preview(t, { viewport: { width: 1200, height: 800 } });
  await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsOpen = true; });
  await page.waitForFunction(() => window.__preview.snap.settingsPage !== null);
  const settings = page.locator('section.settings');
  const show = settings.getByRole('button', { name: /^Show \d+ changed$/ });
  await show.click();
  await settings.getByRole('heading', { name: 'Changed settings' }).waitFor();
  assert.doesNotMatch(await settings.locator('.body').innerText(), /Default: (true|false|auto)\b/);
  await settings.getByRole('button', { name: 'Show all pages' }).click();
  await settings.getByRole('heading', { name: 'Overview', level: 2 }).waitFor();
});

test(`${browserName}: a project trigger can be inspected and reset without editing its linked values separately`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'compaction';
    ui.settingsOpen = true;
  });
  const settings = page.locator('section.settings');
  await settings.getByRole('radiogroup', { name: 'Save changes for' }).getByRole('radio', { name: 'This project' }).click();
  await settings.getByRole('radio', { name: 'Percentage' }).click();
  await settings.getByRole('textbox', { name: 'Compaction trigger (%)' }).fill('75');
  await settings.getByRole('button', { name: 'Apply trigger' }).click();
  await settings.getByText('Saved trigger values and resets').press('Enter');
  const row = settings.locator('[data-setting="compaction.threshold_percent"]');
  await row.getByText('This project', { exact: true }).waitFor();
  await row.getByText('Default: Auto', { exact: true }).waitFor();
  assert.equal(await row.locator('input').count(), 0);
  await row.getByRole('button', { name: "Reset this project's value" }).press('Enter');
  await settings.getByText(/^Saved trigger: Auto/).waitFor();
  await row.getByText('This project', { exact: true }).waitFor({ state: 'detached' });
});

test(`${browserName}: device resets preserve sibling choices and stay separate from project settings`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'appearance';
    ui.settingsOpen = true;
  });
  const settings = page.locator('section.settings');
  await settings.locator('.s-title').getByText('This computer', { exact: true }).waitFor();
  const cards = settings.getByRole('switch', { name: 'Interactive cards' });
  const row = settings.locator('.s-row').filter({ hasText: 'Interactive cards' });
  await cards.press('Space');
  await row.getByText('Default: On').waitFor();
  const profiles = settings.getByRole('radiogroup', { name: 'Performance profile' });
  await profiles.getByRole('radio', { name: 'Economy' }).press('Enter');
  const profile = settings.locator('.s-row').filter({ hasText: 'Performance profile' });
  await profile.getByText('Default: Balanced').waitFor();
  await profile.getByRole('button', { name: 'Reset to the default' }).press('Enter');
  await profiles.getByRole('radio', { name: 'Balanced', checked: true }).waitFor();
  assert.equal(await cards.getAttribute('aria-checked'), 'false');
  await row.getByRole('button', { name: 'Reset to the default' }).press('Enter');
  assert.equal(await cards.getAttribute('aria-checked'), 'true');
  assert.equal(await row.getByRole('button').count(), 0);
  assert.ok(await settings.locator('.body').evaluate(el => el.scrollWidth <= el.clientWidth + 1));
});

test(`${browserName}: search identifies opt-in experiments even when enabled`, async t => {
  const page = await preview(t);
  await page.evaluate(async () => { (await import('/src/ui.ts')).ui.settingsOpen = true; });
  await page.waitForFunction(() => window.__preview.snap.settingsPage !== null);
  const settings = page.locator('section.settings');
  await settings.getByRole('textbox', { name: 'Search settings' }).fill('background workers');
  const row = settings.locator('[data-setting="experimental.workers"]');
  await row.getByRole('switch', { checked: true }).waitFor();
  await row.getByText('Experimental · Opt-in').waitFor();
});

test(`${browserName}: resetting a chat threshold restores its own default, not the engine page scope`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'model';
    ui.settingsOpen = true;
  });
  const row = page.locator('.settings .s-row').filter({ hasText: 'Repeats' });
  const slider = row.getByRole('slider', { name: 'Repeats nudge threshold' });
  await slider.press('Home');
  await row.getByText('Default: 3 repeats').waitFor();
  assert.equal(await slider.getAttribute('aria-valuetext'), 'Off');
  await row.getByRole('button', { name: 'Reset to the default' }).press('Enter');
  await page.waitForFunction(() => window.__preview.snap.sessionReview?.thresholds?.repeats === 3);
  assert.equal(await slider.inputValue(), '3');
});
