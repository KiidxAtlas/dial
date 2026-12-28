import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PALETTES } from '@kiidxatlas/dial-design-system';
import { browserName, preview } from './transcript-preview.mjs';

// Text on every selected, pressed or current control must reach 4.5:1 against what is really
// painted behind it, in each colour theme, light and dark.
const SELECTED = '.selected, .active, .on, .current, [aria-selected="true"], [aria-pressed="true"], [aria-checked="true"], [aria-current]:not([aria-current="false"])';

function measure(selector) {
  const canvas = Object.assign(document.createElement('canvas'), { width: 1, height: 1 }).getContext('2d', { willReadFrequently: true });
  const rgba = color => {
    canvas.clearRect(0, 0, 1, 1);
    canvas.fillStyle = color;
    canvas.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = canvas.getImageData(0, 0, 1, 1).data;
    return [r, g, b, a / 255];
  };
  const over = (top, under) => top.slice(0, 3).map((c, i) => c * top[3] + under[i] * (1 - top[3]));
  const luminance = color => {
    const [r, g, b] = color.map(c => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const found = [];
  let checked = 0;
  for (const el of document.querySelectorAll(selector)) {
    for (const node of [el, ...el.querySelectorAll('*')]) {
      const text = [...node.childNodes].filter(n => n.nodeType === 3).map(n => n.textContent.trim()).join('');
      if (!text || !node.getClientRects().length || node.closest(':disabled, [aria-disabled="true"], .markdown, pre')) continue;
      const style = getComputedStyle(node);
      if (style.visibility === 'hidden') continue;
      const layers = [];
      let opacity = 1, image = false;
      for (let up = node; up; up = up.parentElement) {
        const s = getComputedStyle(up);
        opacity *= Number(s.opacity);
        if (s.backgroundImage !== 'none') image = true;
        layers.push(rgba(s.backgroundColor));
        if (layers.at(-1)[3] === 1) break;
      }
      if (image || opacity < 0.05) continue;
      const back = layers.reverse().reduce((under, layer) => over(layer, under), [255, 255, 255]);
      const ink = rgba(style.color);
      const front = over([...ink.slice(0, 3), ink[3] * opacity], back);
      const [hi, lo] = [luminance(front), luminance(back)].sort((a, b) => b - a);
      const ratio = (hi + 0.05) / (lo + 0.05);
      checked++;
      if (ratio < 4.5) found.push(`${el.className || el.tagName} > ${node.className || node.tagName} “${text.slice(0, 24)}” ${ratio.toFixed(2)}`);
    }
  }
  return { checked, found: [...new Set(found)] };
}

test(`${browserName}: the contrast check catches a faint selected label`, async t => {
  const page = await preview(t, { state: 'idle&theme=light' });
  await page.evaluate(() => document.body.insertAdjacentHTML('beforeend', '<p class="on" style="color:#aaa;background:#fff">Faint</p>'));
  const { found } = await page.evaluate(measure, SELECTED);
  assert.ok(found.some(f => f.includes('Faint')), 'known failure was missed');
});

for (const theme of ['light', 'dark']) {
  test(`${browserName}: selected states are readable in every ${theme} colour theme`, async t => {
    const page = await preview(t, { state: `session&theme=${theme}`, ready: '.sidebar', viewport: { width: 1440, height: 900 } });
    const failures = [];
    let checked = 0;
    const views = {
      chat: () => page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.settingsOpen = false; ui.inspectorOpen = true; ui.inspectorTab = 'changes'; }),
      settings: () => page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.settingsTab = 'appearance'; ui.settingsOpen = true; }),
      voice: () => page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.settingsTab = 'voice'; ui.settingsOpen = true; }),
      usage: () => page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.settingsTab = 'usage'; ui.settingsOpen = true; }),
    };
    for (const [view, open] of Object.entries(views)) {
      await open();
      await page.waitForTimeout(200);
      if (view === 'usage') await page.getByRole('radiogroup', { name: 'Usage range' }).waitFor();
      for (const { id } of PALETTES) {
        await page.evaluate(async id => { (await import('/src/appearance.ts')).appearance.palette = id; }, id);
        await page.waitForTimeout(250);
        const selector = view === 'usage' ? '[aria-label="Usage range"] [aria-checked="true"]' : SELECTED;
        const result = await page.evaluate(measure, selector);
        assert.ok(result.checked, `${view} has no selected text to check`);
        checked += result.checked;
        failures.push(...result.found.map(f => `${id}/${view}: ${f}`));
      }
    }
    t.diagnostic(`${checked} selected labels checked across ${PALETTES.length} colour themes`);
    assert.deepEqual(failures, []);
  });
}

for (const reducedMotion of ['reduce', 'no-preference']) {
  test(`${browserName}: text takes a new theme's colour at once (motion: ${reducedMotion})`, async t => {
    const page = await preview(t, { state: 'question&theme=light', reducedMotion, ready: '.question .option' });
    await page.waitForTimeout(500);
    const [first, settled] = await page.evaluate(async () => {
      const { appearance } = await import('/src/appearance.ts');
      const colors = () => ['.question .ask p', '.question .option', '.k-user'].map(s => getComputedStyle(document.querySelector(s)).color);
      appearance.theme = 'dark';
      await new Promise(requestAnimationFrame);
      const first = colors();
      await new Promise(resolve => setTimeout(resolve, 500));
      return [first, colors()];
    });
    assert.deepEqual(first, settled);
    assert.ok(settled.every(color => color !== 'rgb(22, 22, 22)'), 'the theme did not change');
  });
}
