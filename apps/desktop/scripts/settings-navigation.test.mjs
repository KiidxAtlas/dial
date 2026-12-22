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
  for (const [query, destination] of [['Features', 'Companion'], ['Model settings', 'Image generation']]) {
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
