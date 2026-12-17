import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromium } from 'playwright';
import { createServer } from 'vite';

// Use the real widget and Vue scheduler, but no real user pixels or provider calls.
test('Companion Live consent, scoped images, pointing, voice, and cancellation', async t => {
  const server = await createServer({ server: { host: '127.0.0.1', strictPort: false, hmr: false, watch: null } });
  t.after(() => server.close());
  await server.listen();
  const browser = await chromium.launch();
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 380, height: 510 } });
  page.setDefaultTimeout(6000);
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/companion.html`);
  await page.getByText('Live', { exact: true }).click();
  await page.getByText('Cancel', { exact: true }).click();
  await page.keyboard.press('Control+Shift+L');
  await page.getByRole('group', { name: 'Dial Live' }).waitFor();
  await page.evaluate(() => {
    window.liveEncodes = 0;
    const encode = HTMLCanvasElement.prototype.toDataURL;
    HTMLCanvasElement.prototype.toDataURL = function (...args) {
      if (args[0] === 'image/jpeg') window.liveEncodes++;
      return encode.apply(this, args);
    };
    const canvas = document.createElement('canvas');
    canvas.width = 640;
    canvas.height = 360;
    const ctx = canvas.getContext('2d');
    navigator.mediaDevices.getDisplayMedia = async () => {
      const stream = canvas.captureStream(20);
      window.track = stream.getVideoTracks()[0];
      setInterval(() => {
        ctx.fillStyle = window.scene || '#244361';
        ctx.fillRect(0, 0, 640, 360);
        ctx.fillStyle = 'white';
        ctx.font = '30px sans-serif';
        ctx.fillText('Shared window', 200, 180);
        if (window.cursor) ctx.fillRect(0, 0, 10, 10);
      }, 40);
      return stream;
    };
  });
  await page.getByText('Choose source').click();
  await page.getByText('Expand screen preview').waitFor();
  await page.waitForFunction(() => {
    const video = document.querySelector('.live-preview video');
    return video?.srcObject?.getVideoTracks()[0] === window.track && video.currentTime > 0 && !video.paused;
  });
  assert.equal(await page.evaluate(() => window.liveEncodes), 0, 'Moving preview needs no JPEG');
  if (process.env.LIVE_SCREENSHOT) await page.screenshot({ path: process.env.LIVE_SCREENSHOT });
  await page.keyboard.press('Escape');
  assert.equal(await page.evaluate(() => window.track.readyState), 'ended');
  assert.equal(await page.locator('.live-preview').count(), 0);
  // Mount the real widget with a synthetic native View channel. No OS shortcut is registered.
  await page.evaluate(async () => {
    const { default: Widget } = await import('/src/features/companion/Widget.vue');
    const vue = performance.getEntriesByType('resource').find(entry => new URL(entry.name).pathname.endsWith('/deps/vue.js'));
    const { createApp } = await import(vue.name);
    const host = document.body.appendChild(document.createElement('div'));
    host.id = 'native-test';
    host.style.cssText = 'position:fixed;inset:0;background:white;z-index:9999';
    window.comparisons = [];
    window.sends = [];
    window.shortcuts = [];
    window.framesSent = [];
    let replyId = 0;
    const app = createApp(Widget, { prefs: { companionCafe: 'off' }, transport: {
      voiceSetup: async () => ({ ready: true, options: [] }),
      ptt: async (generation, enabled) => {
        window.shortcuts.push([generation, enabled]);
        window.publish({ pttArmed: enabled });
      },
      voice: async (generation, images, update) => window.framesSent.push([generation, images[0].utteranceId, update]),
      abort: async () => {},
      send: async (generation, text, images, live) => {
        window.sends.push({ generation, text, frame: images?.[0]?.startsWith('/9j/'), live });
        if (window.sends.length === 1 && text === 'Where?') {
          window.publish({ live: { working: true, partial: '[[live-point:250,500]]\nChecking' } });
          await new Promise(resolve => { window.completeDraft = resolve; });
        }
        window.liveEdge(++window.revision, 2, false, [++replyId, 'Here\n[[point:500,500]]']);
      },
      screenChange: async (generation, before, after) => {
        window.comparisons.push([generation, before.startsWith('/9j/'), after.startsWith('/9j/'), before !== after]);
        if (window.comparisons.length === 1) return 'error';
        return new Promise(resolve => { window.resolveHint = resolve; });
      },
      subscribe: async update => {
        window.publish = patch => update({ revision: ++window.revision, generation: 2, expanded: true, ...patch });
        window.liveEdge = (revision, generation, toggleLive = true, reply = null) => update({
          revision, generation, expanded: true, reply, globalLiveKey: true, toggleLive,
        });
        window.liveEdge(1, 1, false);
        return () => {};
      },
    } });
    app.mount(host);
    window.disposeNative = () => { app.unmount(); host.remove(); };
  });
  const native = page.locator('#native-test');
  await page.evaluate(() => window.liveEdge(2, 2));
  assert.equal(await native.locator('.live-consent').count(), 0);
  await page.evaluate(() => window.liveEdge(3, 2));
  await native.locator('.live-consent').waitFor({ state: 'attached' });
  await page.evaluate(() => window.liveEdge(3, 2));
  const optIn = native.getByRole('checkbox', { name: /local Omni/ });
  assert.equal(await optIn.isChecked(), false);
  await page.evaluate(() => { window.revision = 3; });
  await native.getByText('Choose source').evaluate(button => button.click());
  await native.locator('video').waitFor({ state: 'attached' });
  await native.getByLabel('Message Companion').fill('Where?');
  await native.locator('button.send').click();
  const marker = native.locator('.live-point');
  await native.getByText('Draft target').waitFor();
  assert.equal(await marker.evaluate(el => el.style.left), '25%');
  assert.equal(await native.getByText(/live-point:/).count(), 0);
  assert.equal(await page.evaluate(() => window.liveEncodes), 1);
  await page.evaluate(() => window.completeDraft());
  await native.getByText('Draft target').waitFor({ state: 'detached' });
  assert.equal(await marker.evaluate(el => el.style.left), '50%');
  await marker.waitFor();
  await page.evaluate(() => { window.cursor = true; });
  await page.waitForFunction(() => window.track.readyState === 'live' && document.querySelector('#native-test video')?.currentTime > 1);
  assert.equal(await marker.count(), 1, 'tiny cursor movement should not dismiss guidance');
  await marker.locator('svg').waitFor();
  assert.ok(await native.getByText('Check progress', { exact: true }).evaluate(button =>
    button.getBoundingClientRect().bottom <= button.closest('.live-strip').getBoundingClientRect().bottom),
  'Check progress must fit below the compact preview');
  if (process.env.LIVE_TARGET_SCREENSHOT) await native.screenshot({ path: process.env.LIVE_TARGET_SCREENSHOT });
  await page.evaluate(() => { window.scene = '#f0c020'; });
  await native.getByText('Screen changed', { exact: false }).waitFor();
  assert.equal(await marker.count(), 0);
  assert.equal(await native.locator('video').isVisible(), true);
  assert.equal((await native.getByLabel('Companion reply').innerText()).trim(), 'Here');
  assert.equal(await page.evaluate(() => window.liveEncodes), 1, 'only the explicit send should encode');
  if (process.env.LIVE_CHANGED_SCREENSHOT) await native.screenshot({ path: process.env.LIVE_CHANGED_SCREENSHOT });
  await page.evaluate(() => window.liveEdge(++window.revision, 2));
  assert.equal(await page.evaluate(() => window.track.readyState), 'ended');
  assert.deepEqual(await page.evaluate(() => window.comparisons), []);
  await page.evaluate(() => window.liveEdge(++window.revision, 2));
  await optIn.check();
  if (process.env.LIVE_CONSENT_SCREENSHOT) await native.screenshot({ path: process.env.LIVE_CONSENT_SCREENSHOT });
  await native.getByText('Choose source').click();
  await native.locator('video').waitFor();
  const askThenChange = async color => {
    await native.getByLabel('Message Companion').fill('Where?');
    await native.locator('button.send').click();
    await marker.waitFor();
    await page.evaluate(value => { window.scene = value; }, color);
  };
  await askThenChange('#961923');
  await native.getByText(/Possible error message/).waitFor();
  assert.deepEqual(await page.evaluate(() => window.comparisons), [[2, true, true, true]]);
  if (process.env.LIVE_HINT_SCREENSHOT) await native.screenshot({ path: process.env.LIVE_HINT_SCREENSHOT });
  await askThenChange('#244361');
  await native.getByText(/Checking locally/).waitFor();
  await native.getByLabel('Message Companion').fill('Try a different target');
  await native.locator('button.send').click();
  await marker.waitFor();
  await page.evaluate(() => window.resolveHint('success'));
  assert.equal(await native.getByText(/Possible completion/).count(), 0);
  assert.equal(await marker.count(), 1);
  await page.evaluate(() => window.liveEdge(++window.revision, 2));
  await page.evaluate(() => window.liveEdge(++window.revision, 2));
  assert.equal(await optIn.isChecked(), false, 'consent must not carry across shares');
    await native.getByRole('button', { name: 'Guide', exact: true }).click();
    await native.getByRole('checkbox', { name: /Auto-check progress/ }).check();
    const follow = native.getByRole('checkbox', { name: /Follow marked/ });
    assert.equal(await follow.isChecked(), false);
    await follow.check();
    await native.getByText('Choose source').click();
    await native.locator('video').waitFor();
    assert.ok(await native.getByLabel('Microphone').isDisabled());
    assert.equal(await native.getByText(/global hold to talk/).count(), 0);
    await page.evaluate(() => { window.sends = []; });
    await native.getByLabel('Message Companion').fill('Walk me through it');
    await native.locator('button.send').click();
    await marker.waitFor();
    if (process.env.LIVE_FOLLOW_SCREENSHOT) await native.screenshot({ path: process.env.LIVE_FOLLOW_SCREENSHOT });
    for (let n = 1; n <= 5; n++) {
      await page.evaluate(n => { window.scene = n % 2 ? '#ffffff' : '#111111'; }, n);
      await page.waitForFunction(n => window.sends.length === n + 1, n);
      await marker.waitFor();
    }
    await page.evaluate(() => { window.scene = '#222'; });
    await native.getByText(/Screen changed/).waitFor();
    const sends = await page.evaluate(() => window.sends);
    assert.equal(sends.length, 6);
    assert.ok(sends.every(s => s.generation === 2 && s.frame && s.live.guide && s.live.instruction.includes('No model tools')));
    assert.ok(sends.slice(1).every(s => s.text.startsWith('Live progress check:')));
    await native.getByLabel('Message Companion').fill('Next');
    await native.locator('button.send').click();
    await marker.waitFor();
    await native.getByRole('button', { name: 'Pause checks' }).click();
    await page.evaluate(() => { window.scene = '#aaa'; });
    await native.getByText(/Screen changed/).waitFor();
    assert.equal(await page.evaluate(() => window.sends.length), 7);
    await page.evaluate(() => window.liveEdge(++window.revision, 2));
    await page.evaluate(() => window.liveEdge(++window.revision, 2));
    await native.getByText('Choose source').click();
    await native.getByText(/Enable global hold to talk/).click();
    await native.getByText(/Disable global hold to talk/).waitFor();
    assert.ok(await native.getByLabel('Microphone').isDisabled());
    await page.evaluate(() => window.publish({ pttArmed: true, pttHeld: true, voice: 'Listening',
      live: { pushToTalk: true, speechPreview: 'Find the tab', hearingId: 8, utteranceImages: true } }));
    await native.getByText(/Find the tab/).waitFor();
    await page.waitForFunction(() => window.framesSent.length === 1);
    assert.deepEqual(await page.evaluate(() => window.framesSent), [[2, 8, true]]);
    assert.equal(await page.evaluate(() => window.sends.length), 7);
    if (process.env.LIVE_PTT_SCREENSHOT) await native.screenshot({ path: process.env.LIVE_PTT_SCREENSHOT });
    await native.getByText('Stop Live', { exact: true }).click();
    assert.deepEqual(await page.evaluate(() => window.shortcuts), [[2, true], [2, false]]);
  await page.evaluate(() => window.disposeNative());
  const result = await page.evaluate(async () => {
    const { useLiveSession, useLiveProgress } = await import('/src/features/companion/liveSession.ts');
    // Use the same optimized Vue instance as the component, including Vite's version query.
    const vue = performance.getEntriesByType('resource').find(entry => new URL(entry.name).pathname.endsWith('/deps/vue.js'));
    const { effectScope, ref, nextTick } = await import(vue.name);
    const scope = effectScope();
    const view = ref({ generation: 1, expanded: true, revision: 0 });
    let captures = 0, release, counter = 0;
    const events = [];
    const transport = {
      capture: async () => `frame${++captures}`,
      send: async (g, text, images) => events.push(['send', g, text.includes('[[point:X,Y]]'), ...images]),
      voice: async (g, images, update) => events.push(['voice', g, images, !!update]),
      abort: async g => events.push(['abort', g]),
      point: async (...args) => events.push(['point', ...args]),
    };
    const session = scope.run(() => useLiveSession(view, transport, () => String(++counter), ref('')));
    // A late picker grant and a stalled playback must both release tracks without
    // waiting for the first decoded frame or the three-second startup timeout.
    const play = HTMLVideoElement.prototype.play;
    const picker = navigator.mediaDevices.getDisplayMedia;
    for (const late of [true, false]) {
      const stream = document.createElement('canvas').captureStream(0);
      let plays = 0;
      HTMLVideoElement.prototype.play = () => { plays++; return new Promise(() => {}); };
      navigator.mediaDevices.getDisplayMedia = async () => stream;
      session.consent.value = true;
      const opening = session.start('picker');
      if (!late) await Promise.resolve();
      session.end();
      await new Promise(resolve => setTimeout(resolve, 0));
      if (stream.getVideoTracks()[0].readyState !== 'ended' || plays !== Number(!late)) {
        throw new Error(`Picker cancellation failed (late=${late}, plays=${plays})`);
      }
      await opening;
    }
    HTMLVideoElement.prototype.play = play;
    navigator.mediaDevices.getDisplayMedia = picker;
    await session.start('display'); // no consent
    session.consent.value = true;
    await session.start('display');
    await session.send('Where?', 1);
    view.value = { ...view.value, live: { working: true, partial: '[[live-point:100,200]]\nHere' } };
    if (!session.provisional.value || session.annotation.value || events.some(([kind]) => kind === 'point')) {
      throw new Error('Draft must be preview-only');
    }
    view.value = { ...view.value, live: { working: false }, reply: [1, 'Here\n[[point:400,200]]'] };
    if (session.provisional.value) throw new Error('Draft not retired');
    await session.startVoice(1);
    async function hearing(hearingId, extra = {}) {
      view.value = { ...view.value, voice: 'Listening', live: { utteranceImages: true, hearingId, ...extra } };
      await nextTick();
    }
    await hearing(null, { acceptedVoiceImages: ['1'] });
    await hearing(1, { utteranceImages: false });
    await hearing(2, { wakeWord: true });
    if (captures !== 2) throw new Error('Unexpected idle, unsupported or wake capture');
    if (!session.annotation.value) throw new Error('Standby should not interrupt guidance');
    await hearing(3);
    if (session.annotation.value) throw new Error('Speech should retire the previous target');
    await hearing(null);
    await hearing(3);
    await new Promise(resolve => setTimeout(resolve, 0));
    if (captures !== 3) throw new Error('Expected only one frame for utterance 3');
    const normal = transport.capture;
    transport.capture = () => new Promise(resolve => { release = resolve; });
    await hearing(4);
    view.value = { ...view.value, reply: [2, 'Late\n[[point:100,100]]'] };
    if (session.annotation.value) throw new Error('Late reply restored interrupted guidance');
    await hearing(5);
    await hearing(6);
    transport.capture = normal;
    release('superseded');
    await new Promise(resolve => setTimeout(resolve, 0));
    if (captures !== 4) throw new Error('Expected only the newest pending utterance to capture');
    transport.capture = () => new Promise(resolve => { release = resolve; });
    await hearing(7);
    view.value = { ...view.value, capturePaused: true };
    release('paused');
    await nextTick();
    transport.capture = normal;
    const paused = [session.active.value, session.frame.value];
    view.value = { ...view.value, voice: null, capturePaused: false };
    session.consent.value = true;
    await session.start('display');
    transport.capture = () => new Promise(resolve => { release = resolve; });
    let checks = 0;
    const ready = ref(true);
    const progress = scope.run(() => useLiveProgress(session, view, ref('Act'), () => ready.value,
      async () => { checks++; return true; }, ref('')));
    progress.automatic.value = true;
    for (const interrupt of ['pause', 'draft', 'new reply']) {
      ready.value = true;
      view.value = { ...view.value, reply: [22, 'Done'] };
      session.annotation.value = 'Done';
      await nextTick();
      progress.arm();
      const checking = progress.checkProgress(true);
      if (!progress.canPause.value || !progress.checking.value) throw Error('last capture cannot be paused');
      if (interrupt === 'pause') progress.pause();
      if (interrupt === 'draft') ready.value = false;
      if (interrupt === 'new reply') view.value = { ...view.value, reply: [23, 'Done'] };
      release('stale');
      await checking;
      if (checks || progress.canPause.value) throw Error(`stale check after ${interrupt}`);
    }
    const late = session.send('old chat', 1).catch(e => e.message);
    view.value = { ...view.value, generation: 2 };
    release('late');
    const cancelled = await late;
    scope.stop();
    return { events, paused, cancelled };
  });
  assert.deepEqual(result, { events: [
    ['send', 1, true, 'frame2'], ['point', 1, 400, 200], ['voice', 1, [], false],
    ['point', 1, null, null],
    ['voice', 1, [{ id: '1', data: 'frame3', utteranceId: 3 }], true],
    ['voice', 1, [{ id: '2', data: 'frame4', utteranceId: 6 }], true], ['abort', 1],
    // Each interrupted check retires its native marker before sampling.
    ['point', 1, null, null], ['point', 1, null, null], ['point', 1, null, null],
  ], paused: [false, ''], cancelled: 'Screen sharing stopped.' });
  assert.deepEqual(errors, []);
});
