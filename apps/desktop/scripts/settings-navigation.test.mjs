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
  for (const [query, destination] of [['Model tuning', 'Image generation']]) {
    await search.fill(query);
    await settings.getByRole('button', { name: new RegExp(`^${query} `) }).press('Enter');
    await heading(destination).waitFor();
    assert.equal(await search.inputValue(), '');
    assert.equal(await settings.locator('button:focus[aria-current="page"]').count(), 1);
  }
  await settings.getByRole('button', { name: 'Appearance', exact: true }).press('Enter');
  await heading('Appearance').waitFor();
  assert.equal(await settings.getByRole('button', { name: 'Preferences group' }).count(), 1);
  assert.equal(await settings.getByRole('button', { name: 'Appearance', exact: true }).count(), 1);
  await settings.getByRole('navigation', { name: 'Settings pages' }).getByRole('button', { name: 'Notifications', exact: true }).press('Enter');
  await heading('Notifications').waitFor();
  await settings.getByRole('button', { name: 'Appearance', exact: true }).press('Enter');
  await heading('Appearance').waitFor();
  const overflow = await settings.locator('.body').evaluate(el => el.scrollWidth - el.clientWidth);
  assert.ok(overflow <= 1, `Appearance overflows by ${overflow}px`);
});

test(`${browserName}: narrow Settings shows whole navigation buttons after opening, scrolling and resizing`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 }, hasTouch: true });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'appearance';
    ui.settingsOpen = true;
  });
  const strip = page.locator('.settings .entries');
  const active = strip.locator('[aria-current="page"]');
  await active.waitFor();
  const whole = async () => {
    const clipped = await strip.evaluate(el => {
      const { left, right } = el.getBoundingClientRect();
      return [...el.querySelectorAll('button')].filter(button => {
        const box = button.getBoundingClientRect();
        return box.width && box.left < right - 1 && box.right > left + 1 &&
          (box.left < left - 1 || box.right > right + 1 || [...button.querySelectorAll('span')].some(s => s.scrollWidth > s.clientWidth + 1));
      }).map(button => button.innerText);
    });
    assert.deepEqual(clipped, []);
  };
  await whole();
  await strip.getByRole('button', { name: 'Advanced group' }).press('Enter');
  await strip.evaluate(el => { el.scrollLeft += 173; });
  await whole();
  await strip.getByRole('button', { name: 'Voice', exact: true }).tap();
  await expectCurrent('Voice');
  for (const width of [320, 540, 400]) {
    await page.setViewportSize({ width, height: 720 });
    await strip.getByRole('button', { name: 'Model tuning', exact: true }).press('Enter');
    await expectCurrent('Model tuning');
    const buttons = strip.locator('button:visible');
    await buttons.first().focus();
    const count = await buttons.count();
    for (let i = 1; i < count; i++) {
      await page.keyboard.press('Tab');
      assert.ok(await buttons.nth(i).evaluate(inView), `Tab ${i} at ${width}px`);
    }
  }
  function inView(el) {
    const box = el.getBoundingClientRect(), strip = el.parentElement.getBoundingClientRect();
    return el === document.activeElement && box.left >= strip.left - 1 && box.right <= strip.right + 1;
  }
  async function expectCurrent(name) {
    await active.and(strip.getByRole('button', { name, exact: true })).waitFor();
    await whole();
    assert.ok(await active.evaluate(inView));
  }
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
      const { PAGES, pageOfSetting } = await import('/src/settingsNav.ts');
      if (!project) window.__preview.patch({ workspace: null, sessionId: null, settingsPage: null });
      ui.settingsOpen = true;
      if (!project) return PAGES;
      while (!window.__preview.snap.settingsPage) await new Promise(resolve => setTimeout(resolve, 20));
      // Engine-only pages are listed when the preview's settings land on them.
      const { isCompactionSetting } = await import('/src/compactionSettings.ts');
      const filled = new Set(window.__preview.snap.settingsPage.settings.map(s => isCompactionSetting(s.key) ? 'compaction' : pageOfSetting(s)));
      return PAGES.filter(p => !p.engineOnly || filled.has(p.id));
    }, project);
    const settings = page.locator('section.settings');
    const menu = settings.getByRole('navigation', { name: 'Settings pages' });
    const body = settings.locator('.body');
    const button = (nav, name) => nav.getByRole('button', { name, exact: true });
    const failures = [];
    await menu.getByRole('button', { name: 'Advanced group' }).press('Enter');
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
      if (entry.hub) assert.ok([entry.label, entry.shortLabel].includes((await item.locator('span:visible').first().innerText()).trim()), entry.id);
      assert.equal(await item.getAttribute('aria-current'), 'page', entry.id);
      const tabs = body.getByRole('navigation', { name: `${entry.label} pages`, exact: true });
      assert.equal(await tabs.getByRole('button').count(), members.length > 1 ? members.length : 0, entry.id);
      for (const member of members) {
        if (members.length > 1) {
          const tab = button(tabs, member.label);
          if (member !== members[0]) await tab.press('Enter');
          assert.equal(await tab.getAttribute('aria-current'), 'page', member.id);
        }
        const title = member.label;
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
  await settings.getByRole('heading', { name: 'Home', level: 2 }).waitFor();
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

test(`${browserName}: settings radio groups use one Tab stop and wrap with arrow keys`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'appearance';
    ui.settingsOpen = true;
  });
  for (const name of ['Performance profile', 'Theme', 'Color theme', 'Background']) {
    const group = page.getByRole('radiogroup', { name, exact: true });
    const radios = group.getByRole('radio');
    const selected = group.getByRole('radio', { checked: true });
    await selected.waitFor();
    assert.equal(await radios.evaluateAll(items => items.filter(el => el.tabIndex === 0).length), 1, name);
    await selected.press('Home');
    await radios.first().press('ArrowLeft');
    assert.ok(await radios.last().evaluate(el => el === document.activeElement), name);
    // Navigating to the file chooser must not open it or replace the current artwork.
    assert.ok(await (name === 'Background' ? radios.first() : radios.last()).isChecked(), name);
    await page.keyboard.press('ArrowRight');
    assert.ok(await radios.first().evaluate(el => el === document.activeElement && el.getAttribute('aria-checked') === 'true'), name);
    await page.keyboard.press('Tab');
    assert.ok(await group.evaluate(el => !el.contains(document.activeElement)), name);
  }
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
