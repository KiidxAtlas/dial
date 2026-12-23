// From apps/desktop after preview:ui --fixtures:
//   node scripts/ui-audit-combos.mjs   (DIAL_UI_BROWSER=webkit for WebKit)
// Pairwise combinations of theme, zoom/width, motion, connection and input across core scenes.
// 200% zoom is emulated as the CSS viewport a 1280×800 window has at that zoom (640×400), the
// way browser and webview zoom reflow layout; it is not the native webview zoom setting.
// Captures go to .tmp/ui-audit/combos/<engine>/ for human review; they are not pixel baselines.
import assert from 'node:assert/strict';
import { mkdirSync } from 'node:fs';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const factors = {
  scene: ['idle', 'approvals', 'question', 'settings'],
  size: ['100%', '200%', 'narrow'],
  theme: ['light', 'dark'],
  motion: ['reduce', 'no-preference'],
  connection: ['live', 'offline'],
  input: ['pointer', 'keyboard'],
};
const viewports = { '100%': { width: 1280, height: 800 }, '200%': { width: 640, height: 400 }, narrow: { width: 360, height: 640 } };

/** A greedy all-pairs covering array: every value pair of every two factors appears in some row. */
export function pairwise(spec) {
  const names = Object.keys(spec);
  const uncovered = new Set();
  const key = (a, i, b, j) => `${a}=${i}|${b}=${j}`;
  names.forEach((a, x) => names.slice(x + 1).forEach(b => spec[a].forEach(i => spec[b].forEach(j => uncovered.add(key(a, i, b, j))))));
  const rows = [];
  const gain = row => {
    let n = 0;
    names.forEach((a, x) => names.slice(x + 1).forEach(b => { if (a in row && b in row && uncovered.has(key(a, row[a], b, row[b]))) n++; }));
    return n;
  };
  while (uncovered.size) {
    const [first] = uncovered;
    const [[a, i], [b, j]] = first.split('|').map(part => part.split('='));
    const row = { [a]: i, [b]: j };
    for (const name of names) {
      if (name in row) continue;
      let best = spec[name][0], score = -1;
      for (const value of spec[name]) {
        const s = gain({ ...row, [name]: value });
        if (s > score) { best = value; score = s; }
      }
      row[name] = best;
    }
    names.forEach((a, x) => names.slice(x + 1).forEach(b => uncovered.delete(key(a, row[a], b, row[b]))));
    rows.push(row);
  }
  return rows;
}

const rows = pairwise(factors);
// Every pair is covered (recomputed independently of the generator's bookkeeping).
for (const [x, a] of Object.keys(factors).entries()) for (const b of Object.keys(factors).slice(x + 1)) {
  for (const i of factors[a]) for (const j of factors[b]) assert.ok(rows.some(r => r[a] === i && r[b] === j), `uncovered ${a}=${i} ${b}=${j}`);
}
mkdirSync(`.tmp/ui-audit/combos/${browserName}`, { recursive: true });

for (const row of rows) {
  const values = Object.keys(factors).map(name => row[name]);
  const label = values.join(' · ');
  test(`${browserName}: ${label}`, async t => {
    const { scene, size, theme, motion, connection, input } = row;
    const viewport = viewports[size];
    const state = scene === 'settings' ? 'idle' : scene;
    const page = await preview(t, { state: `${state}&theme=${theme}`, viewport, reducedMotion: motion, ready: 'textarea[data-prompt]' });
    if (connection === 'offline') {
      await page.evaluate(() => window.__preview.patch({ turnRunning: false, connection: { state: 'failed', problem: 'other', error: 'dial rpc exited with status 1' } }));
    }
    const button = name => page.getByRole('button', { name, exact: true });
    const targets = [];
    if (scene === 'settings') {
      await page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.settingsTab = 'appearance'; ui.settingsOpen = true; });
      targets.push(page.getByRole('dialog', { name: 'Settings' }).getByRole('button', { name: 'Close settings' }));
    } else {
      targets.push(page.locator('textarea[data-prompt]'));
      if (connection === 'offline') targets.push(page.locator('.disconnect').getByRole('button', { name: 'Reconnect' }));
      if (scene === 'approvals') targets.push(button('Allow all 3 once'));
      if (scene === 'question') targets.push(page.locator('.card.question .btn-primary'));
    }
    if (input === 'keyboard') await page.keyboard.press('Tab');
    for (const target of targets) await target.waitFor();
    assert.equal(await page.locator('html').getAttribute('data-theme'), theme);
    // Known-answer checks for this script: DIAL_AUDIT_INJECT=focus removes every focus ring and
    // =overflow adds a too-wide element; each must fail the matching assertion below.
    if (process.env.DIAL_AUDIT_INJECT === 'focus') await page.addStyleTag({ content: '*, *::before, *::after { outline: none !important; box-shadow: none !important; }' });
    if (process.env.DIAL_AUDIT_INJECT === 'overflow') await page.evaluate(() => document.body.append(Object.assign(document.createElement('div'), { style: 'width: 3000px; height: 1px' })));
    // `html` and `body` clip overflow, so the document's own scrollWidth never grows; measure the
    // content boxes instead.
    const overflow = await page.evaluate(() => Math.max(document.body.scrollWidth, document.getElementById('app')?.scrollWidth ?? 0) - innerWidth);
    assert.ok(overflow <= 1, `page content overflows horizontally by ${overflow}px`);
    for (const target of targets) {
      // Reachable: once scrolled to (as a reader or Tab would), the control is inside the
      // viewport and is what a pointer at its centre hits.
      await target.scrollIntoViewIfNeeded();
      const box = await target.boundingBox();
      assert.ok(box && box.x >= -1 && box.y >= -1 && box.x + box.width <= viewport.width + 1 && box.y + Math.min(box.height, 24) <= viewport.height + 1,
        `${target} outside the viewport: ${JSON.stringify(box)}`);
      assert.ok(await target.evaluate(el => {
        const rect = el.getBoundingClientRect();
        const y = Math.min(rect.y + rect.height / 2, rect.y + 12);
        return el.contains(document.elementFromPoint(rect.x + rect.width / 2, y));
      }), `${target} obscured`);
      if (input === 'keyboard') {
        // A focus style must appear on focus: compare the outline and shadow of the control and the
        // wrappers that may draw its ring (`:focus-within`) unfocused and focused, so a permanent
        // decorative shadow cannot pass for a focus indicator. Contrast is ui-audit-visual's check.
        const rings = () => target.evaluate(async el => {
          // Read settled styles: a transition reports its interpolated value until it ends.
          await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
          await Promise.all(document.getAnimations().filter(a => a instanceof CSSTransition).map(a => a.finished.catch(() => {})));
          return [el, el.parentElement, el.parentElement?.parentElement, el.closest('.composer, .input-wrap, .field')]
            .map(n => { if (!n) return ''; const s = getComputedStyle(n); return `${s.outlineStyle} ${s.outlineWidth} ${s.outlineColor}|${s.boxShadow}`; });
        });
        await target.evaluate(el => { el.blur(); document.activeElement?.blur?.(); });
        const unfocused = await rings();
        await target.focus();
        assert.notDeepEqual(await rings(), unfocused, `${target} shows no focus indicator`);
      }
    }
    if (motion === 'reduce') {
      // Under reduced motion nothing may loop indefinitely except progress spinners (`spin`).
      const looping = await page.evaluate(() => document.getAnimations()
        .filter(a => a.playState === 'running' && a.effect?.getTiming().iterations === Infinity)
        .map(a => a.animationName ?? a.constructor.name).filter(name => name !== 'spin'));
      assert.deepEqual(looping, [], 'indefinite animation under reduced motion');
    }
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await page.screenshot({ path: `.tmp/ui-audit/combos/${browserName}/${values.join('-')}.png`, animations: 'disabled', caret: 'hide' });
  });
}
