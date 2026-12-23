// From apps/desktop after preview:ui --fixtures: DIAL_UI_BROWSER=webkit node scripts/ui-audit-visual.mjs
// Viewport captures for human review, not pixel comparisons. Use the same isolated browser
// contexts, reduced motion and uncaught error checks as the transcript suite.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';
import { writeFile } from 'node:fs/promises';

const prompt = 'textarea[data-prompt]';
const approval = '.card.approval';
const scenarios = [
  { name: 'idle' },
  { name: 'long', width: 960, height: 660, ready: approval },
  { name: 'question', width: 360, height: 540, ready: '.card.question' },
  { name: 'approvals', width: 800, height: 600, ready: approval },
  { name: 'session-dark', state: 'session', theme: 'dark', ready: approval },
  { name: 'empty', ready: '.empty .hero h2' },
  { name: 'offline', ready: '.composer.offline' },
  { name: 'settings', state: 'idle' },
  { name: 'workspace', state: 'idle' },
];
// The same core scenes in the dark theme, for the per-criterion review in both themes.
for (const base of ['idle', 'question', 'approvals', 'empty', 'offline', 'settings', 'workspace']) {
  const light = scenarios.find(s => s.name === base);
  scenarios.push({ ...light, name: `${base}-dark`, base, state: light.state ?? base, theme: 'dark' });
}

for (const { name: file, base = file, state = base, theme = 'light', width = 1280, height = 800, ready } of scenarios) {
  // `name` is the scene kind the checks below branch on; `file` names the capture.
  const name = base;
  test(`${browserName}: ${file} ${width}×${height}`, async t => {
    const page = await preview(t, { state: `${state}&theme=${theme}`, viewport: { width, height }, ready });
    const button = name => page.getByRole('button', { name, exact: true });
    const targets = [];
    if (name === 'settings') {
      await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).press('Enter');
      targets.push(page.getByRole('dialog', { name: 'Settings' }), button('Close settings'));
    } else {
      targets.push(page.locator(prompt));
      if (name === 'workspace') {
        const toggle = button('Plan and changes');
        if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.press('Enter');
        await button('Files').press('Enter');
        const panel = page.locator('aside.inspector');
        targets.push(panel, panel.getByRole('button', { name: 'README.md', exact: true }));
      }
      if (ready === approval || name === 'question') {
        targets.push(page.locator('.send-group').getByRole('button', { name: /Stop/ }));
        targets.push(name === 'question' ? page.locator('.card.question .btn-primary') : button('Allow once'));
      }
      if (name === 'approvals') targets.push(button('Allow all 3 once'));
      if (name === 'offline') targets.push(button('Reconnect'), button('Copy error'));
      // Shortened names keep their end in view, so projects sharing a long prefix stay distinct.
      if (name === 'long') targets.push(page.locator('.project-btn .middle-truncate .tail').filter({ hasText: /^-testing$/ }));
      if (name === 'empty') targets.push(page.locator(ready));
    }
    for (const target of targets) await target.waitFor();
    await page.evaluate(async () => {
      await document.fonts.ready;
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    await page.screenshot({ path: `.tmp/ui-audit/${browserName}/${file}.png`, animations: 'disabled', caret: 'hide' });
    assert.equal(await page.locator('html').getAttribute('data-theme'), theme);
    // `html` and `body` clip overflow, so measure the content boxes, not the document.
    assert.ok(await page.evaluate(() => Math.max(document.body.scrollWidth, document.getElementById('app')?.scrollWidth ?? 0) <= innerWidth), 'page overflows horizontally');
    if (name === 'question') {
      assert.ok(await page.locator('.topbar .session-name').evaluate(el => el.clientWidth >= 32), 'retain a readable title prefix');
      targets.push(page.getByText('Needs you', { exact: true }).filter({ visible: true }));
    }
    for (const target of targets) {
      const box = await target.boundingBox();
      assert.ok(box && box.x >= 0 && box.y >= 0 && box.x + box.width <= width && box.y + box.height <= height,
        `${target} outside viewport: ${JSON.stringify(box)}`);
      assert.ok(await target.evaluate(el => {
        const rect = el.getBoundingClientRect();
        return el.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
      }), `${target} obscured at center`);
    }
    if (name === 'workspace') {
      // A command whose own result was not recorded must not look like a pass.
      const run = page.locator('.tool').filter({ has: page.getByText('cargo test -p server limiter', { exact: true }) }).first();
      assert.equal(await run.locator('.status').getAttribute('aria-label'), 'Finished, result not recorded');
      assert.ok(await run.evaluate(el => !el.querySelector('.status svg') &&
        getComputedStyle(el).getPropertyValue('--tone').trim() !== getComputedStyle(document.documentElement).getPropertyValue('--success').trim()));
    }
  });
}

test(`${browserName}: a pending decision survives the sidebar docking boundary`, async t => {
  const page = await preview(t, { state: 'approvals', ready: approval, viewport: { width: 749, height: 600 } });
  const deny = page.getByRole('button', { name: 'Deny', exact: true });
  await deny.focus();
  for (const width of [749, 748, 747, 748, 749]) {
    await page.setViewportSize({ width, height: 600 });
    await page.waitForFunction(w => innerWidth === w && !!document.querySelector('.sidebar:not(.floating)') === (w >= 748), width);
    assert.equal(await page.locator('.sidebar.floating').count(), 0);
    assert.ok(await deny.evaluate(el => el === document.activeElement), `lost decision focus at ${width}`);
    await deny.click({ trial: true });
    await page.getByRole('button', { name: 'Allow all 3 once', exact: true }).click({ trial: true });
    await page.locator('.send-group').getByRole('button', { name: /Stop/ }).click({ trial: true });
  }
});

for (const reducedMotion of ['reduce', 'no-preference']) {
  test(`${browserName}: rapid shrink releases the dock immediately (${reducedMotion})`, async t => {
    const page = await preview(t, { state: 'approvals', ready: approval, reducedMotion, viewport: { width: 1024, height: 640 } });
    const deny = page.getByRole('button', { name: 'Deny', exact: true });
    await deny.focus();
    await page.evaluate(() => {
      window.dockFrames = [];
      const sample = () => {
        if (innerWidth === 360) window.dockFrames.push(document.querySelector('.sidebar')?.offsetWidth ?? 0);
        if (window.dockFrames.length < 18) requestAnimationFrame(sample);
      };
      sample();
    });
    await page.setViewportSize({ width: 360, height: 640 });
    await page.waitForFunction(() => window.dockFrames.length === 18);
    assert.deepEqual(await page.evaluate(() => window.dockFrames), Array(18).fill(0));
    assert.ok(await deny.evaluate(el => el === document.activeElement));
    await deny.click({ trial: true });
  });
}

// Test the shared focus token against a real surface, including alpha blending.
for (const theme of ['light', 'dark']) {
  test(`${browserName}: ${theme} keyboard focus remains distinct on a clipped table`, async t => {
    const page = await preview(t, { state: `idle&theme=${theme}`, viewport: { width: 360, height: 540 } });
    await page.evaluate(() => window.__preview.patch({ entries: [{ kind: 'assistant', streaming: false,
      reasoning: '', text: '| Region | Duration | Count |\n|---|---|---|\n| east | 3 min | 45 |' }] }));
    const table = page.locator('.prose table');
    await table.waitFor();
    await page.evaluate(() => document.fonts.ready);
    await table.press('ArrowRight');
    await page.locator('table.more-start:focus-visible').waitFor();
    await table.evaluate(el => Promise.all(el.getAnimations().map(animation => animation.finished)));
    assert.ok(await table.evaluate(el => el.matches(':focus-visible') && getComputedStyle(el).outlineStyle === 'solid'));
    // The overflow fade is a mask on the same element: it must not hide the ring or the edge cell.
    const mask = el => getComputedStyle(el).maskImage || getComputedStyle(el).webkitMaskImage || '';
    assert.equal(await table.evaluate(mask), 'none');
    const contrast = await table.evaluate(el => {
      const style = getComputedStyle(el);
      const ctx = document.createElement('canvas').getContext('2d');
      function luminance(color) {
        ctx.fillStyle = color;
        ctx.fillRect(0, 0, 1, 1);
        const [r, g, b] = Array.from(ctx.getImageData(0, 0, 1, 1).data, byte => {
          const x = byte / 255;
          return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
        });
        return 0.2126 * r + 0.7152 * g + 0.0722 * b;
      }
      const bg = luminance(style.backgroundColor);
      const ring = luminance(style.outlineColor);
      return (Math.max(bg, ring) + 0.05) / (Math.min(bg, ring) + 0.05);
    });
    const path = `.tmp/ui-audit/${browserName}/focus-${theme}`;
    await page.screenshot({ path: `${path}.png`, animations: 'disabled' });
    await writeFile(`${path}.txt`, await page.locator('body').ariaSnapshot());
    t.diagnostic(`${theme} focus outline contrast ${contrast.toFixed(2)}:1`);
    assert.ok(contrast >= 3, `${theme} focus outline contrast ${contrast.toFixed(2)}:1`);
    await table.evaluate(el => el.blur());
    const fade = await table.evaluate(mask);
    assert.ok(fade && fade !== 'none', `fade returns without focus (mask: ${JSON.stringify(fade)})`);
  });
}

// 1023px is the narrowest full-name width: with WebKit's scrollbar the nav's content box is 194px there.
for (const [width, short] of [[1280, false], [1023, false], [1022, true]]) {
  test(`${browserName}: Settings page names are ${short ? 'short' : 'full'} at ${width}px, whatever the scrollbar`, async t => {
    const page = await preview(t, { state: 'idle&theme=light', viewport: { width, height: 800 } });
    await page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.settingsOpen = true; });
    const nav = page.getByRole('navigation', { name: 'Settings pages' });
    await nav.waitFor();
    // The app's 10px classic scrollbar (styles.css) narrows the nav's content box, not the window;
    // a container query on the nav shortened names in a full-size window. WebKit draws that
    // scrollbar and reproduces it; headless Chromium hides scrollbars, so there it checks layout only.
    const gutter = await nav.evaluate(el => el.offsetWidth - el.clientWidth);
    t.diagnostic(`scrollbar gutter ${gutter}px`);
    const item = nav.getByRole('button', { name: 'Providers & accounts', exact: true });
    const shown = await item.evaluate(el => {
      const full = el.querySelector('.full-name'), brief = el.querySelector('.short-name');
      return { full: getComputedStyle(full).display !== 'none', short: getComputedStyle(brief).display !== 'none',
        fullClipped: full.scrollWidth > full.clientWidth };
    });
    assert.deepEqual(shown, short ? { full: false, short: true, fullClipped: false } : { full: true, short: false, fullClipped: false });
    // No visible page label is cut short, at any width.
    const cut = await nav.evaluate(el => [...el.querySelectorAll('.item *')]
      .filter(node => node.getClientRects().length && [...node.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())
        && node.scrollWidth > node.clientWidth + 0.5 && getComputedStyle(node).overflow !== 'visible')
      .map(node => node.textContent.trim()));
    assert.deepEqual(cut, []);
  });
}
