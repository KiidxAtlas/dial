import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const viewport = { width: 550, height: 510 };

test(`${browserName}: a session prompt cycles enabled controls and cancels back to its row`, async t => {
  const page = await preview(t, { viewport });
  await page.getByRole('button', { name: 'Show sidebar' }).click();
  await page.evaluate(() => document.fonts.ready.then(() => true));
  const title = page.locator('.collab-session .chat-title');
  assert.ok(await title.evaluate(el => {
    const word = document.createRange();
    word.setStart(el.firstChild, 0);
    word.setEnd(el.firstChild, 'Companion'.length);
    return word.getClientRects().length === 1;
  }));
  const row = page.locator('.sidebar .session.selected').first();
  await row.click({ button: 'right' });
  await page.locator('.context-menu').getByText('Set a goal…', { exact: true }).click();
  const dialog = page.locator('.context-menu[role=dialog]');
  const input = dialog.locator('input');
  await input.waitFor();
  const focused = async selector => assert.equal(await dialog.locator(`${selector}:focus`).count(), 1, selector);
  await focused('input');
  await page.keyboard.press('Shift+Tab');
  await focused('button[type=button]');
  await page.keyboard.press('Tab');
  await focused('input');
  await input.fill('Draft only');
  await page.keyboard.press('Shift+Tab');
  await focused('button[type=submit]');
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'detached' });
  assert.ok(await row.evaluate(el => el === document.activeElement));
});

test(`${browserName}: repeated notices respect hover, focus and release`, async t => {
  const page = await preview(t, { viewport, reducedMotion: 'no-preference' });
  const notify = message => page.evaluate(async text => (await import('/src/bridge.ts')).showToast(text, { ms: 800 }), message);
  const id = await notify('Saved file');
  const row = page.locator('.toast').filter({ hasText: 'Saved file' });
  await row.hover();
  assert.equal(await notify('Saved file'), id);
  await page.waitForTimeout(1000);
  assert.equal(await row.count(), 1);
  await row.locator('.close').focus();
  await page.mouse.move(0, 0);
  await notify('Copied path');
  await page.waitForTimeout(1000);
  assert.equal(await row.locator('.close:focus').count(), 1);
  await page.locator('textarea[data-prompt]').focus();
  await row.waitFor({ state: 'detached' });
});

test(`${browserName}: stacked errors leave space and actions reachable`, async t => {
  const page = await preview(t, { viewport });
  await page.evaluate(async () => {
    const { showToast } = await import('/src/bridge.ts');
    for (let i = 0; i < 3; i++) showToast(`Failed to save ${i}: ` + 'error details '.repeat(50), {
      ms: 30000, action: { label: 'Try again', run: () => { window.retry = i; } },
    });
  });
  const stack = page.locator('.toasts');
  assert.ok(await stack.evaluate(el => el.clientHeight < innerHeight * .4));
  const messages = stack.locator('.message');
  assert.equal(await messages.count(), 3);
  assert.ok(await messages.first().evaluate(el => el.scrollHeight > el.clientHeight));
  await stack.getByText('Try again').nth(1).click();
  assert.equal(await page.evaluate(() => window.retry), 1);
  await messages.filter({ hasText: 'Failed to save 1' }).waitFor({ state: 'detached' });
  assert.equal(await messages.count(), 2);
});

const modifier = page => page.evaluate(() => navigator.platform.toLowerCase().includes('mac') ? 'Meta' : 'Control');

test(`${browserName}: narrow navigation keeps chat width, Escape priority and the saved layout`, async t => {
  const page = await preview(t, { state: 'question', viewport: { width: 620, height: 650 }, ready: '.card.question' });
  const show = page.getByRole('button', { name: 'Show sidebar' });
  const sidebar = page.locator('.sidebar');
  const width = async () => (await page.locator('.scroller').boundingBox()).width;
  // The question can mount before first paint. Compare the two painted layouts,
  // not an intermediate startup width against the settled drawer.
  await page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  const before = await width();
  assert.ok(before >= 540);
  await show.press('Enter');
  await sidebar.locator('.collapse:focus').waitFor();
  assert.equal(await width(), before);
  await page.keyboard.press('Escape');
  await sidebar.waitFor({ state: 'detached' });
  await page.locator('.show-sidebar:focus').waitFor();
  assert.ok(await page.locator('.card.question').isVisible());
  const resize = width => page.setViewportSize({ width, height: 650 });
  await resize(1000);
  await sidebar.locator('.collapse').click();
  await sidebar.waitFor({ state: 'detached' });
  await resize(620);
  await page.keyboard.press(`${await modifier(page)}+Shift+f`);
  await sidebar.locator('input:focus').waitFor();
  await resize(1000);
  await sidebar.waitFor({ state: 'detached' });
  assert.ok(await show.isVisible());
});

test(`${browserName}: shortcuts own focus and Escape during rapid reopen`, async t => {
  const page = await preview(t, { viewport, reducedMotion: 'no-preference' });
  const mod = await modifier(page);
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.focus();
  const filter = page.getByRole('searchbox', { name: 'Filter shortcuts' });
  for (let i = 0; i < 4; i++) {
    await page.keyboard.press(`${mod}+/`);
    await filter.waitFor();
    await page.keyboard.press('Shift+Tab');
    assert.ok(await page.locator('.overlay').getByRole('button', { name: 'Close', exact: true }).evaluate(el => el === document.activeElement));
    await page.keyboard.press('Tab');
    assert.ok(await filter.evaluate(el => el === document.activeElement));
    await page.keyboard.press(`${mod}+k`);
    assert.equal(await page.locator('.overlay:not([inert])').count(), 1);
    await filter.fill('files');
    await page.keyboard.press('Escape');
    assert.equal(await filter.inputValue(), '');
    await page.keyboard.press('Escape');
    assert.equal(await page.locator('.overlay:not([inert])').count(), 0);
  }
  await page.locator('.overlay').waitFor({ state: 'detached' });
  assert.ok(await prompt.evaluate(el => el === document.activeElement));
});

test(`${browserName}: obstructed notices wait for palette and confirmation dismissal`, async t => {
  const page = await preview(t, { viewport });
  await page.keyboard.press(`${await modifier(page)}+k`);
  await page.getByRole('dialog', { name: 'Command palette' }).waitFor();
  await page.evaluate(async () => {
    const { showToast } = await import('/src/bridge.ts');
    showToast('Removed', { ms: 600, action: { label: 'Undo removal', run: () => { window.undone = true; } } });
  });
  const undo = page.getByText('Undo removal', { exact: true });
  assert.equal(await undo.isVisible(), false);
  await page.evaluate(async () => {
    const { ask } = await import('/src/confirmation.ts');
    window.answer = ask('Continue?', { title: 'Confirm' });
  });
  await page.locator('dialog[open]').waitFor();
  await page.waitForTimeout(800);
  await page.keyboard.press('Escape');
  assert.equal(await page.evaluate(() => window.answer), false);
  assert.equal(await undo.isVisible(), false);
  await page.keyboard.press('Escape');
  await undo.click();
  assert.equal(await page.evaluate(() => window.undone), true);
});

test(`${browserName}: a notice cannot intercept the title menu or expire behind it`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 510 } });
  await page.locator('.topbar .title').click();
  await page.getByRole('menu').waitFor();
  await page.evaluate(async () => (await import('/src/bridge.ts')).showToast('Saved file', { ms: 600 }));
  const toast = page.locator('.toast');
  assert.equal(await toast.isVisible(), false);
  await page.waitForTimeout(800);
  await page.keyboard.press('Escape');
  await toast.waitFor();
  await toast.waitFor({ state: 'detached' });
});

test(`${browserName}: first use keeps engine choices and project setup reachable`, async t => {
  const page = await preview(t, { state: 'empty', ready: 'textarea[data-prompt]', viewport: { width: 360, height: 510 } });
  const workspace = await page.evaluate(async () => {
    const { workspace } = window.__preview.snap;
    window.__preview.patch({ workspace: null });
    (await import('/src/updates.ts')).updates.engine = { state: 'missing', error: 'missing' };
    return { ...workspace, name: 'W'.repeat(60), display: '/dev/' + 'x'.repeat(120) };
  });
  const welcome = page.locator('.welcome');
  await welcome.waitFor();
  await welcome.evaluate(el => { el.scrollTop = el.scrollHeight; });
  const alternative = welcome.getByRole('button', { name: /Already installed/ });
  assert.ok(await alternative.evaluate(el => el.getBoundingClientRect().bottom <= innerHeight));
  await page.evaluate(workspace => window.__preview.patch({ workspace, historyLoading: true }), workspace);
  await welcome.waitFor({ state: 'detached' });
  assert.equal(await page.locator('.empty .hero').count(), 0);
  await page.evaluate(() => window.__preview.patch({ historyLoading: false, model: null, connection: { state: 'live' } }));
  const setup = page.getByRole('region', { name: 'Finish setup' });
  await setup.waitFor();
  assert.ok(await page.locator('.transcript').evaluate(el => el.scrollWidth <= el.clientWidth));
  await page.evaluate(async () => {
    (await import('/src/updates.ts')).updates.app = { version: '3.0.0', notes: '' };
  });
  await page.locator('.banner').waitFor();
  await page.setViewportSize({ width: 360, height: 390 });
  assert.ok(await page.locator('.send-group').evaluate(el => el.getBoundingClientRect().bottom <= innerHeight));
  await setup.getByRole('button', { name: 'Hide setup for this project' }).click();
  await setup.waitFor({ state: 'detached' });
  await page.evaluate(workspace => window.__preview.patch({ workspace: { ...workspace, root: '/other' } }), workspace);
  await setup.waitFor();
  await page.evaluate(workspace => window.__preview.patch({ workspace }), workspace);
  await setup.waitFor({ state: 'detached' });
});

test(`${browserName}: menu ignores queued scroll but retires on movement or chat change`, async t => {
  const page = await preview(t, { viewport: { width: 640, height: 540 } });
  await page.getByRole('button', { name: 'Show sidebar' }).click();
  const row = page.locator('.sidebar .session.selected').first();
  const menu = page.locator('.context-menu');
  const list = page.locator('.sidebar .list');
  await row.click({ button: 'right' });
  await list.dispatchEvent('scroll');
  await menu.waitFor();
  await list.evaluate(el => el.scrollTop = el.scrollTop ? 0 : el.scrollHeight);
  await menu.waitFor({ state: 'detached' });
  await row.click({ button: 'right' });
  await menu.getByText('Set a goal…').click();
  await menu.locator('input').fill('Old chat only');
  await page.evaluate(() => window.__preview.patch({ sessionId: 'other-chat' }));
  await menu.waitFor({ state: 'detached' });
  await page.keyboard.press(`${await modifier(page)}+p`);
  const search = page.getByRole('combobox', { name: 'Find a project file' });
  await search.fill('previous-project');
  await page.evaluate(() => window.__preview.patch({ workspace: { ...window.__preview.snap.workspace, root: '/other' } }));
  await search.waitFor({ state: 'detached' });
});
