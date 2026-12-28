import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const viewport = { width: 320, height: 540 };

test(`${browserName}: dense mixed-script prose and a long filename keep keyboard access at 320px`, async t => {
  const page = await preview(t, { viewport });
  const path = `reports/${'releasecandidate'.repeat(12)}overview.png`;
  const summary = 'Résumé — تم التحقق من النتائج · 更新内容を確認しました · 👩🏽‍💻';
  await page.evaluate(({ path, summary }) => {
    const backend = window.__dialDevInternals;
    const invoke = backend.invoke.bind(backend);
    backend.invoke = (command, args) => command === 'read_transcript_image'
      ? Promise.reject(new Error(`Not found: ${args.path}`)) : invoke(command, args);
    const text = `${Array(10).fill(summary).join(' ')}\n\n\`${path}\``;
    window.__preview.patch({ turnRunning: false, entries: [{ kind: 'assistant', text, reasoning: '', streaming: false }] });
  }, { path, summary });
  const answer = page.locator('.k-assistant .prose');
  const link = answer.getByRole('link', { name: path, exact: true });
  await link.waitFor();
  await page.evaluate(() => document.fonts.ready);
  assert.ok((await answer.innerText()).includes(summary));
  assert.ok(await answer.evaluate(el => el.scrollWidth <= el.clientWidth));
  await link.press('Enter');
  const dialog = page.getByRole('dialog', { name: path, exact: true });
  const status = dialog.getByRole('status');
  for (const name of ['Open', 'Show in folder', 'Copy path', 'Close']) {
    await dialog.getByRole('button', { name, exact: true }).click({ trial: true });
  }
  assert.ok((await status.innerText()).includes(path));
  assert.ok(await dialog.evaluate(el => [...el.querySelectorAll('button, [role=status]')].every(control => {
    const box = control.getBoundingClientRect();
    return box.width > 0 && box.height > 0 && box.left >= 0 && box.right <= innerWidth
      && box.top >= 0 && box.bottom <= innerHeight && control.scrollWidth <= control.clientWidth;
  })));
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'detached' });
  assert.ok(await link.evaluate(el => document.activeElement === el));
});

test(`${browserName}: rapid chat switches discard late image successes and failures for the same filename`, async t => {
  const page = await preview(t, { viewport });
  await page.evaluate(() => {
    const backend = window.__dialDevInternals;
    const invoke = backend.invoke.bind(backend);
    window.pendingImages = [];
    backend.invoke = (command, args) => command === 'read_transcript_image'
      ? new Promise((resolve, reject) => window.pendingImages.push({ resolve, reject })) : invoke(command, args);
  });
  const dialog = page.getByRole('dialog', { name: 'chart.png' });
  for (const [index, sessionId] of ['alpha', 'beta', 'alpha'].entries()) {
    await page.evaluate(sessionId => window.__preview.patch({ sessionId, turnRunning: false, entries: [
      { kind: 'assistant', text: `${sessionId}: \`chart.png\``, reasoning: '', streaming: false },
    ] }), sessionId);
    await dialog.waitFor({ state: 'detached' });
    await page.locator('.prose').filter({ hasText: sessionId }).getByRole('link', { name: 'chart.png' }).press('Enter');
    await dialog.waitFor();
    await page.waitForFunction(count => window.pendingImages.length === count, index + 1);
  }
  const expectedUrl = await page.evaluate(() => {
    const canvas = document.createElement('canvas');
    canvas.width = 120;
    canvas.getContext('2d').fillRect(0, 0, 120, 150);
    const url = canvas.toDataURL();
    window.pendingImages[2].resolve({ name: 'chart.png', url });
    return url;
  });
  const image = dialog.getByRole('img', { name: 'chart.png' });
  async function checkCurrent() {
    assert.equal(await dialog.getByRole('status').count(), 0);
    assert.deepEqual(await image.evaluate(async el => {
      await el.decode();
      return [el.currentSrc, el.naturalWidth, el.naturalHeight];
    }), [expectedUrl, 120, 150]);
  }
  await checkCurrent();
  await page.evaluate(async () => {
    window.pendingImages[1].reject(new Error('Stale read'));
    await new Promise(requestAnimationFrame);
  });
  await checkCurrent();
  await page.evaluate(async () => {
    window.pendingImages[0].resolve({ name: 'chart.png', url: document.createElement('canvas').toDataURL() });
    await new Promise(requestAnimationFrame);
  });
  await checkCurrent();
});

test(`${browserName}: a missing thumbnail does not disable a neighboring generated image`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 720 } });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'read_transcript_image' && args.path === 'missing.png') throw new Error('File removed');
      return invoke(cmd, args);
    };
    const tool = { kind: 'tool', label: 'Images', target: '', state: 'succeeded', activity: 'image', changedPaths: [] };
    window.__preview.patch({ entriesFrom: 0, entriesTail: [
      { kind: 'user', text: 'Compare two images', images: 0 },
      { ...tool, key: 'first', images: ['missing.png'] },
      { ...tool, key: 'second', images: ['present.png'] },
      { kind: 'assistant', reasoning: '', text: 'Review both images.', streaming: false },
    ] });
  });
  const thumbs = page.locator('.generated.compact');
  const missing = thumbs.getByRole('status');
  assert.equal(await missing.innerText(), 'No preview\nRetry');
  assert.ok(await missing.getByRole('button', { name: 'Retry preview of missing.png' }).isEnabled());
  assert.match(await missing.getAttribute('title'), /missing\.png: .*File removed/);
  await thumbs.getByRole('button', { name: 'present.png' }).press('Enter');
  const viewer = page.getByRole('dialog', { name: 'present.png' });
  await viewer.getByRole('img').evaluate(el => el.decode());
  await page.keyboard.press('Escape');
  await viewer.waitFor({ state: 'detached' });
  assert.ok(await missing.isVisible());
});
