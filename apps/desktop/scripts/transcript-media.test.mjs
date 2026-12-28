import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

test(`${browserName}: linked media keeps separate controls, honors motion preferences and pauses during Find`, async t => {
  const page = await preview(t);
  const gif = await readFile(new URL('./fixtures/transcript.gif', import.meta.url), 'base64');
  const video = await readFile(new URL('./fixtures/transcript.mp4', import.meta.url), 'base64');
  const platform = await page.evaluate(({ gif, video }) => {
    const backend = window.__dialDevInternals;
    const invoke = backend.invoke.bind(backend);
    window.videoActions = [];
    backend.invoke = (command, args) => {
      if (command === 'read_transcript_video') {
        if (!window.retriedVideo) {
          window.retriedVideo = true;
          return Promise.reject('Not available');
        }
        return Promise.resolve(`data:video/mp4;base64,${video}`);
      }
      if (['open_transcript_video', 'save_transcript_video'].includes(command)) {
        window.videoActions.push([command, args.workspaceRoot, args.path]);
        return Promise.resolve(false);
      }
      return invoke(command, args);
    };
    const text = `[![Inline animation](data:image/gif;base64,${gif}) ![Searchable clip](clip.mp4)](guide.md)`;
    window.__preview.patch({ entriesFrom: 0, entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false }] });
    return window.__preview.snap.platform;
  }, { gif, video });
  const answer = page.locator('.k-assistant .prose');
  const link = answer.getByRole('link', { name: 'Inline animation Searchable clip' });
  await link.waitFor();
  assert.equal(await link.getAttribute('href'), 'guide.md');
  assert.equal(await link.locator('button').count(), 0);
  assert.equal(await answer.locator('img').count(), 0);
  await answer.getByRole('button', { name: 'Play animation' }).press('Enter');
  const image = answer.getByRole('img', { name: 'Inline animation' });
  await image.evaluate(el => el.decode());
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await answer.getByRole('button', { name: 'Load video' }).click();
  await answer.getByRole('status').filter({ hasText: 'Video unavailable' }).waitFor();
  assert.equal(await answer.getByRole('button', { name: 'Open video' }).count(), 0);
  await answer.getByRole('button', { name: 'Retry video' }).press('Enter');
  const player = answer.locator('video');
  await answer.getByRole('button', { name: 'Open video' }).press('Enter');
  await answer.getByRole('button', { name: 'Save video…' }).click();
  const root = await page.evaluate(() => window.__preview.snap.workspace.root);
  assert.deepEqual(await page.evaluate(() => window.videoActions), [
    ['open_transcript_video', root, 'clip.mp4'], ['save_transcript_video', root, 'clip.mp4'],
  ]);
  await player.evaluate(el => { el.loop = true; return el.play(); });
  await page.keyboard.press(platform === 'macos' ? 'Meta+f' : 'Control+f');
  await page.getByRole('textbox', { name: 'Find in chat' }).fill('Searchable clip');
  await player.waitFor({ state: 'hidden' });
  await page.waitForFunction(() => document.querySelector('video[aria-label="Searchable clip"]')?.paused);
  await answer.locator('img[alt="Inline animation"]').waitFor({ state: 'detached' });
  await page.getByRole('button', { name: 'Close chat search' }).click();
  await player.waitFor();
  assert.ok(await player.evaluate(el => el.paused));
  await image.evaluate(el => el.decode());
  await answer.getByRole('button', { name: 'Stop animation' }).click();
  assert.equal(await image.count(), 0);
  await answer.getByRole('button', { name: 'Play animation' }).press('Enter');
  await image.evaluate(el => el.decode());
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await image.waitFor({ state: 'detached' });
  const previous = await player.elementHandle();
  await player.evaluate(el => el.play());
  await page.evaluate(() => window.__preview.patch({ sessionId: 'another-chat' }));
  await answer.getByRole('button', { name: 'Load video' }).waitFor();
  assert.equal(await answer.getByRole('button', { name: 'Open video' }).count(), 0);
  assert.ok(await previous.evaluate(el => !el.isConnected && el.paused));
});

test(`${browserName}: generated images report empty and undecodable replies`, async t => {
  const page = await preview(t);
  await page.evaluate(() => {
    const backend = window.__dialDevInternals;
    const invoke = backend.invoke.bind(backend);
    backend.invoke = (command, args) => command === 'read_transcript_image'
      ? Promise.resolve({ name: args.path, url: args.path === 'empty.png' ? '' : 'data:image/png;base64,YQ==' })
      : invoke(command, args);
    window.__preview.patch({ entriesFrom: 0, entriesTail: [{ kind: 'tool', key: 'images', label: 'Images', target: '',
      state: 'succeeded', activity: 'image', changedPaths: [], images: ['empty.png', 'broken.png'] }] });
  });
  const status = page.locator('.generated').getByRole('status');
  await status.nth(1).waitFor();
  assert.match(await status.first().innerText(), /empty\.png/);
  assert.match(await status.last().innerText(), /broken\.png/);
  await repairImages(page);
  for (const name of ['empty.png', 'broken.png']) {
    await page.getByRole('button', { name: `Retry preview of ${name}` }).press('Enter');
    await page.locator('.generated').getByRole('img', { name }).evaluate(img => img.decode());
  }
  assert.equal(await status.count(), 0);
});

function repairImages(page) {
  return page.evaluate(() => {
    const backend = window.__dialDevInternals;
    const invoke = backend.invoke.bind(backend);
    backend.invoke = (command, args) => command === 'read_transcript_image'
      ? Promise.resolve({ name: args.path, url: document.createElement('canvas').toDataURL() })
      : invoke(command, args);
  });
}

async function imagePreview(t) {
  const page = await preview(t, { viewport: { width: 320, height: 540 } });
  await page.evaluate(() => {
    const backend = window.__dialDevInternals;
    const invoke = backend.invoke.bind(backend);
    window.openedImages = [];
    backend.invoke = (command, args) => {
      if (command === 'open_transcript_image') {
        window.openedImages.push(args.path);
        return Promise.resolve();
      }
      if (command !== 'read_transcript_image') return invoke(command, args);
      const canvas = document.createElement('canvas');
      const tall = args.path === 'tall.png';
      canvas.width = tall ? 300 : 1600;
      canvas.height = tall ? 1600 : 300;
      const ctx = canvas.getContext('2d');
      ctx.fillStyle = '#387878';
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      const url = args.path === 'broken.png' ? 'data:image/png;base64,YQ==' : canvas.toDataURL();
      return Promise.resolve({ name: args.path, url });
    };
    window.__preview.patch({ turnRunning: false, entries: [{ kind: 'assistant', reasoning: '', streaming: false,
      text: '`images/migration-overview.png` · `tall.png` · `broken.png`' }] });
  });
  return page;
}

test(`${browserName}: narrow viewer keeps tall and wide images and file controls in bounds`, async t => {
  const page = await imagePreview(t);
  for (const name of ['images/migration-overview.png', 'tall.png']) {
    const link = page.getByRole('link', { name });
    await link.press('Enter');
    const dialog = page.getByRole('dialog', { name });
    await dialog.locator('img').evaluate(img => img.decode());
    assert.ok(await dialog.evaluate(el => [...el.querySelectorAll('button,img')].every(item => {
      const r = item.getBoundingClientRect();
      const panel = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.left >= Math.max(0, panel.left) && r.right <= Math.min(innerWidth, panel.right)
        && r.top >= Math.max(0, panel.top) && r.bottom <= Math.min(innerHeight, panel.bottom);
    })), name);
    await dialog.getByRole('button', { name: 'Actual size' }).press('Enter');
    assert.ok(await dialog.locator('img').evaluate(img => img.width === img.naturalWidth && img.height === img.naturalHeight));
    await dialog.getByRole('button', { name: 'Fit image' }).press('Enter');
    assert.ok(await dialog.locator('img').evaluate(img => img.width < img.naturalWidth));
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    assert.ok(await link.evaluate(el => el === document.activeElement));
  }
});

test(`${browserName}: Enter on Close never opens an image externally and decode failure clears on reopen`, async t => {
  const page = await imagePreview(t);
  const dialog = page.getByRole('dialog');
  await page.getByRole('link', { name: 'broken.png' }).press('Enter');
  await dialog.getByRole('button', { name: 'Close' }).press('Enter');
  assert.deepEqual(await page.evaluate(() => window.openedImages), []);
  await dialog.waitFor({ state: 'detached' });
  await page.getByRole('link', { name: 'broken.png' }).press('Enter');
  await dialog.getByRole('status').filter({ hasText: 'Preview unavailable' }).waitFor();
  assert.equal(await dialog.getByRole('button', { name: /Actual size|Save image/ }).count(), 0);
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'detached' });
  await page.getByRole('link', { name: 'tall.png' }).press('Enter');
  await dialog.locator('img').evaluate(img => img.decode());
  assert.equal(await dialog.getByRole('status').count(), 0);
  await dialog.getByRole('button', { name: 'Open', exact: true }).press('Enter');
  assert.deepEqual(await page.evaluate(() => window.openedImages), ['tall.png']);
});

test(`${browserName}: switching chats retires the previous image viewer`, async t => {
  const page = await imagePreview(t);
  await page.getByRole('link', { name: 'tall.png' }).press('Enter');
  const dialog = page.getByRole('dialog');
  await dialog.locator('img').evaluate(img => img.decode());
  await page.evaluate(() => window.__preview.patch({ sessionId: 'different-chat', entries: [
    { kind: 'user', text: 'New conversation', images: 0 },
  ] }));
  await page.getByText('New conversation', { exact: true }).first().waitFor();
  await dialog.waitFor({ state: 'detached' });
  assert.deepEqual(await page.evaluate(() => window.openedImages), []);
});

test(`${browserName}: unreadable linked images keep a descriptive fallback`, async t => {
  const page = await imagePreview(t);
  await page.evaluate(() => window.__preview.patch({ entries: [
    { kind: 'assistant', reasoning: '', streaming: false, text: '![Missing figure](broken.png) [![Guide](broken.png)](guide.md)' },
  ] }));
  const prose = page.locator('.prose');
  await prose.getByRole('status').nth(1).waitFor();
  assert.match(await prose.getByRole('status').first().innerText(), /Missing figure/);
  const link = prose.getByRole('link');
  assert.equal(await link.locator('button').count(), 0);
  await repairImages(page);
  for (const label of ['Guide', 'Missing figure']) {
    await prose.getByRole('button', { name: `Retry preview of ${label}` }).press('Enter');
    await prose.getByRole('img', { name: label }).evaluate(img => img.decode());
  }
  assert.equal(await link.getAttribute('href'), 'guide.md');
  assert.equal(await link.locator('button').count(), 0);
  await prose.getByRole('button', { name: 'View Missing figure' }).press('Enter');
  await page.getByRole('dialog', { name: 'broken.png' }).locator('img').evaluate(img => img.decode());
});
