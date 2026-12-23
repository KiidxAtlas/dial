// Generate the browser fixtures first: node scripts/ui-preview.mjs --fixtures
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromium } from 'playwright';
import { createServer } from 'vite';

test('Live chat scopes Guide, shared stop and Collaborate speech frames', async () => {
  const server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
  let browser;
  try {
    await server.listen();
    browser = await chromium.launch();
    const context = await browser.newContext({ viewport: { width: 1180, height: 800 } });
    context.setDefaultTimeout(5000);
    const url = `http://127.0.0.1:${server.httpServer.address().port}`;
    const page = await context.newPage();
    page.on('pageerror', error => console.error(error.message));
    await page.addInitScript(() => {
      navigator.mediaDevices.getDisplayMedia = async () => {
        const canvas = document.createElement('canvas');
        canvas.width = 640; canvas.height = 360;
        const ctx = canvas.getContext('2d');
        const paint = () => { ctx.fillStyle = window.scene || '#286962'; ctx.fillRect(0, 0, 640, 360); };
        paint();
        window.stream = canvas.captureStream(20);
        setInterval(paint, 50);
        return window.stream;
      };
    });
    await page.goto(`${url}/dev/ui-preview.html?state=idle`);
    const button = name => page.getByRole('button', { name, exact: true });
    const shareScreen = async () => {
      await button('Add files and more').click();
      await page.getByRole('menuitem', { name: 'Share a screen…', exact: true }).click();
    };
    await button('Add files and more').waitFor();
    const scope = await page.evaluate(() => {
      const { snap, patch } = window.__preview;
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.sent = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'abort') { window.aborted = args; return; }
        if (cmd === 'send_prompt' || cmd === 'voice_start') { window.sent.push(args); return {}; }
        return invoke(cmd, args);
      };
      patch({ engineId: 123, model: { ...snap.model, acceptsImages: true } });
      return { sessionId: snap.sessionId, engineId: 123 };
    });
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const canvas = document.createElement('canvas');
      canvas.width = 640; canvas.height = 360;
      const ctx = canvas.getContext('2d');
      ctx.fillStyle = '#286962'; ctx.fillRect(0, 0, 640, 360);
      ctx.fillStyle = '#eee'; ctx.fillRect(120, 160, 80, 40);
      ctx.fillStyle = '#222'; ctx.font = '16px sans-serif'; ctx.fillText('Next', 140, 185);
      window.clicks = []; window.frames = 0;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'app_runner_state') return args.guestTarget === 'default' ? { openGuestTarget: 'linux' } : {
          run: { workspaceRoot: args.workspaceRoot, guestTarget: 'linux', runId: 'run-7', status: 'running', controller: window.access ? 'agent' : 'user' },
        };
        if (cmd === 'app_runner_live_frame') return { image: canvas.toDataURL().split(',')[1], width: 640, height: 360,
          frameSeq: ++window.frames, token: `test-${window.frames}` };
        if (cmd === 'app_runner_live_click') { window.clicks.push(args); return; }
        return invoke(cmd, args);
      };
    });
    await shareScreen();
    await button('Use App guest').click();
    await page.getByText(/Enable Agent access in the App panel first/).first().waitFor();
    assert.equal(await page.evaluate(() => window.frames), 0);
    await page.evaluate(() => { window.access = true; });
    await shareScreen();
    await button('Use App guest').click();
    await page.locator('.chat-live img').waitFor();
    await page.getByLabel('Prompt', { exact: true }).fill('Next step');
    await button('Send').click();
    await page.waitForFunction(() => window.sent.length === 1);
    const guest = await page.evaluate(() => window.sent[0]);
    assert.equal(guest.liveGuide, true);
    assert.match(guest.liveFrame, /^iVBOR/);
    assert.match(guest.liveInstruction, /App guest/);
    await page.evaluate(() => {
      const { snap, patch } = window.__preview;
      window.beforeGuest = snap.entries;
      window.answer = x => patch({ turnRunning: true, entries: [...window.beforeGuest,
        { kind: 'user', text: 'Next step', images: 1 }, { kind: 'assistant', streaming: true, text: `[[live-point:${x},500]]\nContinue.` }] });
      patch({ turnRunning: true, entries: [...window.beforeGuest, { kind: 'user', text: 'Next step', images: 1 },
        { kind: 'assistant', streaming: true, text: '[[live-point:800,500]]' }] });
    });
    assert.equal(await button('Review click').count(), 0);
    await page.evaluate(() => window.answer(800));
    await button('Review click').click();
    await page.evaluate(() => window.answer(250));
    await page.getByRole('dialog').waitFor({ state: 'hidden' });
    assert.deepEqual(await page.evaluate(() => window.clicks), []);
    await button('Review click').click();
    if (process.env.LIVE_GUEST_SCREENSHOT) await page.screenshot({ path: process.env.LIVE_GUEST_SCREENSHOT });
    await button('Click once in guest').click();
    await button('Review click').waitFor({ state: 'detached' });
    assert.deepEqual(await page.evaluate(() => window.clicks), [{ workspaceRoot: guest.workspaceRoot, runId: 'run-7', frameSeq: 2, token: 'test-2', x: 160, y: 180 }]);
    await page.evaluate(() => { window.answer(900); });
    assert.equal(await button('Review click').count(), 0);
    await page.evaluate(() => window.__preview.patch({ turnRunning: false, entries: window.beforeGuest }));
    await page.getByLabel('Prompt', { exact: true }).fill('Next step');
    await button('Send').click();
    await page.waitForFunction(() => window.sent.length === 2);
    await page.evaluate(() => window.answer(800));
    await button('Review click').click();
    await page.evaluate(() => {
      const { snap, patch } = window.__preview;
      patch({ turnRunning: false, entries: [...snap.entries.slice(0, -1), { kind: 'assistant', abandoned: true, text: '[[point:800,500]]' }] });
    });
    await button('Review click').waitFor({ state: 'detached' });
    await page.evaluate(() => window.answer(800));
    await button('Take over').waitFor();
    assert.equal(await page.locator('.chat-live').getByText('Draft target').count(), 0, 'abandoned guidance stays retired');
    assert.equal(await button('Review click').count(), 0);
    assert.equal(await page.evaluate(() => window.clicks.length), 1);
    await button('Stop Live').click();
    await page.evaluate(() => { window.sent.length = 0; window.__preview.patch({ entries: window.beforeGuest, turnRunning: false }); });
    await shareScreen();
    assert.equal(await button('Guide').getAttribute('aria-pressed'), 'true');
    const automatic = page.getByRole('checkbox', { name: /Auto-check progress/ });
    assert.equal(await automatic.isChecked(), false);
    if (process.env.LIVE_CHAT_SCREENSHOT) {
      await page.locator('.chat-live').evaluate(el => Promise.all(el.getAnimations().map(a => a.finished)));
      await page.locator('.chat-live').screenshot({ path: process.env.LIVE_CHAT_SCREENSHOT });
    }
    await button('Choose source').click();
    await page.locator('.chat-live video').waitFor();
    const strip = page.locator('.composer .chat-live');
    const compact = await strip.boundingBox();
    assert.ok(compact && compact.height <= 44);
    if (process.env.LIVE_STRIP_SCREENSHOT) await page.screenshot({ path: process.env.LIVE_STRIP_SCREENSHOT });
    await button('Expand screen preview').click();
    assert.ok((await strip.boundingBox()).height > compact.height);
    await button('Shrink screen preview').click();
    assert.equal((await strip.boundingBox()).height, compact.height);
    const status = strip.getByRole('button', { name: /Live · Guide/ });
    await status.click();
    assert.equal(await status.getAttribute('aria-expanded'), 'true');
    await status.click();
    assert.equal((await strip.boundingBox()).height, compact.height);
    const prompt = page.getByLabel('Prompt', { exact: true });
    await prompt.fill('/review');
    assert.ok(await button('Send').isDisabled());
    await prompt.fill('Where next?');
    await button('Send').click();
    await page.waitForFunction(() => window.sent.length === 1);
    const first = await page.evaluate(() => window.sent[0]);
    assert.equal(first.liveGuide, true);
    assert.equal(first.text, 'Where next?');
    assert.match(first.liveInstruction, /live-point:X,Y/);
    assert.match(first.liveFrame, /^\/9j/);
    assert.deepEqual(first.expectSession, scope);
    await page.evaluate(() => window.__preview.patch({ turnRunning: true, entries: [...window.__preview.snap.entries,
      { kind: 'assistant', streaming: true, text: '[[live-point:800,500]]\nLook' }] }));
    await strip.getByText('Draft target').waitFor();
    assert.equal(await strip.locator('.live-point').evaluate(el => el.style.left), '80%');
    assert.equal(await button('Check progress').count(), 0);
    if (process.env.LIVE_DRAFT_SCREENSHOT) await strip.screenshot({ path: process.env.LIVE_DRAFT_SCREENSHOT });
    await page.evaluate(() => window.__preview.patch({ turnRunning: false, entries: [...window.__preview.snap.entries.slice(0, -1),
      { kind: 'assistant', text: 'Here\n[[point:200,300]]' }, { kind: 'notice', message: 'Done' }] }));
    await page.locator('.chat-live .live-point').waitFor();
    assert.equal(await strip.locator('.live-point').evaluate(el => el.style.left), '20%');
    assert.equal(await strip.getByText('Draft target').count(), 0);
    assert.equal(await page.getByText('[[point:200,300]]', { exact: false }).count(), 0);
    const reply = text => page.evaluate(text => window.__preview.patch({ entries: [...window.__preview.snap.entries,
      { kind: 'assistant', text }] }), text);
    await page.evaluate(() => { window.scene = '#fff'; });
    await strip.getByText(/Screen changed/).waitFor();
    assert.equal(await page.evaluate(() => window.sent.length), 1);
    await button('Check progress').click();
    await page.waitForFunction(() => window.sent.length === 2);
    const manual = await page.evaluate(() => window.sent.pop());
    assert.equal(manual.liveGuide, true);
    assert.notEqual(manual.liveFrame, first.liveFrame);
    const peer = await context.newPage();
    await peer.goto(`${url}/dev/ui-preview.html?state=idle`);
    await peer.getByRole('button', { name: 'Stop Live · Chat' }).click();
    await page.waitForFunction(() => !window.stream.active);
    await page.bringToFront();
    await shareScreen();
    await button('Dry run').click();
    assert.equal(await automatic.count(), 0);
    await button('Choose source').click();
    await page.locator('.chat-live video').waitFor();
    await prompt.fill('Show how you would do this');
    await button('Send').click();
    await page.waitForFunction(() => window.sent.length === 2);
    const preview = await page.evaluate(() => window.sent.pop());
    assert.equal(preview.liveGuide, true);
    assert.match(preview.liveInstruction, /without acting/);
    await button('Stop Live').click();
    await shareScreen();
    await button('Act').click();
    await automatic.check();
    await button('Choose source').click();
    await page.locator('.chat-live video').waitFor();
    await prompt.fill('Do this');
    await button('Send').click();
    await page.waitForFunction(() => window.sent.length === 2);
    assert.equal(await page.evaluate(() => window.sent[1].liveGuide), false);
    await reply('Action attempted');
    await page.waitForFunction(() => window.sent.length === 3);
    const check = await page.evaluate(() => window.sent[2]);
    assert.equal(check.liveGuide, true);
    assert.match(check.text, /Live progress check/);
    assert.deepEqual(check.expectSession, scope);
    await reply('Result uncertain');
    await button('Check progress').waitFor();
    assert.equal(await page.evaluate(() => window.sent.length), 3);
    await page.evaluate(() => window.__preview.patch({ turnRunning: true }));
    await button('Take over').waitFor();
    await page.keyboard.press('Escape');
    await page.waitForFunction(() => !window.stream.active);
    await page.waitForFunction(() => !!window.aborted);
    assert.deepEqual(await page.evaluate(() => window.aborted.expectSession), scope);
    await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
    await shareScreen();
    assert.equal(await automatic.isChecked(), false);
    await automatic.check();
    await button('Choose source').click();
    await page.locator('.chat-live video').waitFor();
    await prompt.fill('Guide me');
    await button('Send').click();
    await page.waitForFunction(() => window.sent.length === 4);
    await reply('Next\n[[point:500,500]]');
    await strip.locator('.live-point').waitFor();
    if (process.env.LIVE_PROGRESS_SCREENSHOT) await strip.screenshot({ path: process.env.LIVE_PROGRESS_SCREENSHOT });
    await page.evaluate(() => { window.scene = '#111'; });
    await page.waitForFunction(() => window.sent.length === 5);
    assert.equal(await page.evaluate(() => window.sent[4].liveGuide), true);
    await reply('Another\n[[point:100,200]]');
    await strip.locator('.live-point').waitFor();
    await page.evaluate(() => { window.scene = '#aaa'; });
    await strip.getByText(/Screen changed/).waitFor();
    assert.equal(await page.evaluate(() => window.sent.length), 5);
    await button('Stop Live').click();
    await shareScreen();
    await automatic.check();
    const stream = page.getByRole('checkbox', { name: /Stream changes/ });
    assert.equal(await stream.isChecked(), false);
    await page.getByRole('checkbox', { name: /Follow marked/ }).check();
    await stream.check();
    assert.equal(await page.getByRole('checkbox', { name: /Follow marked/ }).isChecked(), false);
    if (process.env.LIVE_STREAM_SCREENSHOT) await strip.screenshot({ path: process.env.LIVE_STREAM_SCREENSHOT });
    await button('Choose source').click();
    await strip.locator('video').waitFor();
    await prompt.fill('Watch for changes');
    await button('Send').click();
    await page.waitForFunction(() => window.sent.length === 6);
    await reply('No target');
    await strip.getByText('Streaming changes: 30').waitFor();
    await page.evaluate(() => { window.scene = '#222'; });
    await page.waitForFunction(() => window.sent.length === 7);
    assert.equal(await page.evaluate(() => window.sent[6].liveGuide), true);
    await reply('Still no target');
    await page.evaluate(() => { window.scene = '#fff'; });
    await strip.getByText(/Screen changed/).waitFor();
    assert.equal(await page.evaluate(() => window.sent.length), 7, 'rate limit');
    await button('Pause checks').click();
    await button('Pause checks').waitFor({ state: 'detached' });
    await button('Stop Live').click();
    await page.evaluate(() => { window.sent.length = 1; });
    await shareScreen();
    await button('Collaborate').click();
    await button('Choose source').click();
    await page.locator('.chat-live video').waitFor();
    await page.evaluate(() => window.__preview.patch({ voice: { ...window.__preview.snap.voice, phase: 'listening', hearingId: 7, utteranceImages: true } }));
    await page.waitForFunction(() => window.sent.length === 2);
    const speech = await page.evaluate(() => window.sent[1]);
    assert.equal(speech.utteranceId, 7);
    assert.deepEqual(speech.images, []);
    assert.deepEqual(speech.expectSession, scope);
    assert.match(speech.liveFrame, /^\/9j/);
    await page.evaluate(() => window.__preview.patch({ engineId: 124 }));
    await page.waitForFunction(() => !window.stream.active);
  } finally {
    await browser?.close();
    await server.close();
  }
});
