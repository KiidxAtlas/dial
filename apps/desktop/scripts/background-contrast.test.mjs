import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PALETTES } from '@kiidxatlas/dial-design-system';
import { browserName, preview } from './transcript-preview.mjs';

// Text over the user's own image must reach 4.5:1 against the pixels really painted behind it,
// for the images that are hardest to read on, with no dimming or blur.
const IMAGES = {
  white: '<rect width="80" height="80" fill="#fff"/>',
  black: '<rect width="80" height="80"/>',
  checks: '<rect width="80" height="80" fill="#fff"/><path d="M0 0h40v40H0zM40 40h40v40H40z"/>',
};

/** Visible text in the pane, with its colour and the boxes it is painted in. */
function textBoxes() {
  const canvas = Object.assign(document.createElement('canvas'), { width: 1, height: 1 }).getContext('2d', { willReadFrequently: true });
  const rgba = color => {
    canvas.clearRect(0, 0, 1, 1);
    canvas.fillStyle = color;
    canvas.fillRect(0, 0, 1, 1);
    return [...canvas.getImageData(0, 0, 1, 1).data];
  };
  const pane = document.querySelector('main.main').getBoundingClientRect();
  const boxes = [];
  const walk = document.createTreeWalker(document.querySelector('main.main'), NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) {
    const node = walk.currentNode, el = node.parentElement;
    if (!node.data.trim() || el.closest(':disabled, [aria-disabled="true"], pre, script, style, svg')) continue;
    let opacity = 1;
    for (let up = el; up; up = up.parentElement) opacity *= Number(getComputedStyle(up).opacity);
    if (opacity < 0.05 || getComputedStyle(el).visibility === 'hidden') continue;
    const range = document.createRange();
    range.selectNodeContents(node);
    const color = rgba(getComputedStyle(el).color);
    for (const r of range.getClientRects()) {
      const x = r.x + r.width / 2, y = r.y + r.height / 2;
      if (r.width < 4 || y < pane.top || y > pane.bottom || x < pane.left || x > pane.right) continue;
      // Skip text scrolled out of its box or covered by something else.
      const hit = document.elementFromPoint(x, y);
      if (!hit || !(hit === el || hit.contains(el) || el.contains(hit))) continue;
      boxes.push({ x: r.x, y: r.y, width: r.width, height: r.height, color, opacity, label: `${el.className || el.tagName} “${node.data.trim().slice(0, 24)}”` });
    }
  }
  return boxes;
}

/** The boxes whose text falls below 4.5:1 on any sampled pixel of the text-free `shot`. */
async function unreadable({ shot, boxes }) {
  const image = new Image();
  image.src = `data:image/png;base64,${shot}`;
  await image.decode();
  const canvas = Object.assign(document.createElement('canvas'), { width: image.width, height: image.height }).getContext('2d', { willReadFrequently: true });
  canvas.drawImage(image, 0, 0);
  const luminance = color => {
    const [r, g, b] = color.map(c => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const worst = {};
  for (const box of boxes) {
    const alpha = (box.color[3] / 255) * box.opacity;
    for (let i = 1; i < 12; i++) for (const row of [0.3, 0.7]) {
      const back = [...canvas.getImageData(Math.round(box.x + (box.width * i) / 12), Math.round(box.y + box.height * row), 1, 1).data].slice(0, 3);
      const front = back.map((c, k) => box.color[k] * alpha + c * (1 - alpha));
      const [hi, lo] = [luminance(front), luminance(back)].sort((a, b) => b - a);
      const ratio = (hi + 0.05) / (lo + 0.05);
      if (ratio < 4.5 && !(worst[box.label] < ratio)) worst[box.label] = ratio;
    }
  }
  return Object.entries(worst).map(([label, ratio]) => `${label} ${ratio.toFixed(2)}`);
}

for (const theme of ['light', 'dark']) for (const [state, ready] of [['empty', '.hero h2'], ['idle', '.k-assistant .prose']]) {
  test(`${browserName}: text over a custom image is readable (${state}, ${theme})`, async t => {
    const page = await preview(t, { state: `${state}&theme=${theme}`, ready, viewport: { width: 1200, height: 800 } });
    const failures = [];
    let checked = 0;
    for (const [name, body] of Object.entries(IMAGES)) {
      const url = `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 80 80" width="80" height="80">${body}</svg>`)}`;
      await page.evaluate(async url => {
        const { background, customUrl } = await import('/src/backgrounds.ts');
        customUrl.value = url;
        Object.assign(background, { id: 'custom', placement: 'always', dim: 0, blur: 0 });
      }, url);
      await page.locator('.backdrop img').waitFor({ state: 'attached' });
      for (const { id } of PALETTES) {
        await page.evaluate(async id => { (await import('/src/appearance.ts')).appearance.palette = id; }, id);
        await page.waitForTimeout(600);
        const boxes = await page.evaluate(textBoxes);
        assert.ok(boxes.length > 3, `${state} has no text to check`);
        checked += boxes.length;
        const hide = await page.addStyleTag({ content: 'main.main * { color: transparent !important; text-shadow: none !important; transition: none !important; }' });
        const shot = (await page.screenshot()).toString('base64');
        await hide.evaluate(el => el.remove());
        failures.push(...(await page.evaluate(unreadable, { shot, boxes })).map(f => `${name}/${id}: ${f}`));
        if (process.env.BACKGROUND_SHOTS && id === PALETTES[0].id) await page.screenshot({ path: `${process.env.BACKGROUND_SHOTS}/${state}-${theme}-${name}.png` });
      }
    }
    t.diagnostic(`${checked} text boxes checked`);
    assert.deepEqual(failures, []);
  });
}
