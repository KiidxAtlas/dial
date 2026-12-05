import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { after, before, test } from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';

const browserName = process.env.DIAL_UI_BROWSER ?? 'chromium';
const browserType = { chromium, webkit }[browserName];
assert.ok(browserType, `Unknown UI test browser: ${browserName}`);
let browser, server, origin;

before(async () => {
  server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
  await server.listen();
  origin = `http://127.0.0.1:${server.httpServer.address().port}`;
  browser = await browserType.launch();
});
after(async () => {
  try { await browser?.close(); }
  finally { await server?.close(); }
});

test(`${browserName}: agent Identity deletion requires a decision inside Dial`, async () => {
  const page = await browser.newPage();
  try {
    await page.addInitScript(() => { window.isTauri = true; });
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('textarea[data-prompt]').waitFor();
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
      window.decisions = [];
      ipc.invoke = (command, args) => {
        if (command === 'plugin:event|emit' && args.event === 'identity-delete-reply-test') {
          window.decisions.push(args.payload);
          return Promise.resolve();
        }
        return original(command, args);
      };
    });
    const dialog = page.getByRole('dialog', { name: 'Delete Identity?' });
    for (const confirm of [false, true]) {
      await page.evaluate(() => window.__preview.emit('identity-delete-request', { name: 'Reviewer', id: 'reviewer', reply: 'identity-delete-reply-test' }));
      await dialog.getByText(/Reviewer.*reviewer/).waitFor();
      assert.equal(await dialog.getByRole('button', { name: 'Cancel' }).evaluate(el => el === document.activeElement), true);
      if (confirm) await dialog.getByRole('button', { name: 'Delete Identity' }).click();
      else await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
    }
    assert.deepEqual(await page.evaluate(() => window.decisions), [false, true]);
  } finally { await page.close(); }
});

test(`${browserName}: goal and mode hubs work without standalone shortcuts`, async () => {
  const page = await browser.newPage();
  const manual = ['loop', 'cleanse', 'advisor', 'external-thinking'];
  const retired = ['review-file', 'rollback', 'plan-yolo', 'graphify', 'prewalk', 'guided-goal', 'contract', 'vibe', 'skillful', 'ratchet', 'tan', 'outcome'];
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.waitFor();
    await page.evaluate(async ({ manual, retired }) => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const builtin = name => ({ name, kind: 'builtin', usage: '', description: name, rpc: { surface: 'method', method: name === 'goal' ? 'goal' : 'get_modes' } });
      window.modeCalls = [];
      const modeState = { vibe: false, skillful: false };
      ipc.invoke = (command, args) => {
        if (command === 'engine_call' && args.method === 'get_available_commands') return Promise.resolve({ commands: [
          ...[...manual, ...(window.advertiseRetired ? retired : []), 'goal', 'review', 'plan', 'mode', 'workers', 'checks'].map(builtin),
          { name: 'advisor-notes', kind: 'custom', usage: '', description: 'Project notes' },
        ] });
        if (command === 'engine_call' && args.method === 'get_modes') return Promise.resolve({
          plan: false, external_thinking: true, advisor: { enabled: true, model: 'preview/coach' },
          modes: modeState, settings: {},
        });
        if (command === 'engine_call' && args.method === 'set_mode') {
          const { mode, enabled } = args.params;
          window.modeCalls.push(args.params);
          modeState[mode] = enabled;
          return Promise.resolve({});
        }
        return invoke(command, args);
      };
      const { loadEngineCommands } = await import('/src/engineTools.ts');
      await loadEngineCommands(true);
    }, { manual, retired });

    await prompt.fill('/');
    const command = name => page.locator('.slash-row .mono').filter({ hasText: new RegExp(`^/${name}(?: [<\\[].*)?$`) });
    for (const name of ['goal', 'review files', 'undo files', 'plan', 'workers', 'checks', 'advisor-notes']) await command(name).waitFor();
    for (const name of ['goal guided', 'goal contract']) await command(name).waitFor();
    await page.evaluate(async () => {
      window.advertiseRetired = true;
      const { loadEngineCommands } = await import('/src/engineTools.ts');
      await loadEngineCommands(true);
    });
    for (const name of ['goal guided', 'goal contract']) await command(name).waitFor();
    for (const name of [...manual, ...retired]) assert.equal(await command(name).count(), 0, `/${name} appeared in suggestions`);

    await prompt.fill('/goal');
    assert.equal(await page.locator('.slash-row.active .mono').textContent(), '/goal');
    for (const [prefix, form] of [['gu', 'guided'], ['co', 'contract']]) {
      await prompt.fill(`/goal ${prefix}`);
      await command(`goal ${form}`).click();
      assert.equal(await prompt.inputValue(), `/goal ${form} `);
    }

    await prompt.fill('/review files');
    await command('review files').click();
    await page.getByRole('group', { name: 'Workspace panels' }).getByRole('button', { name: 'Changes', exact: true, pressed: true }).waitFor();
    await prompt.fill('/undo fi');
    await command('undo files').click();
    const undoFiles = page.getByRole('dialog', { name: 'Undo files only' });
    await undoFiles.getByText(/Turn results.*Checkpoint review.*Restore file/).waitFor();
    await undoFiles.getByRole('button', { name: 'Close', exact: true }).click();

    await prompt.fill('/mode');
    await command('mode').click();
    const modes = page.getByRole('dialog', { name: 'Session modes' });
    await modes.getByRole('switch', { name: /^Plan mode/ }).waitFor();
    for (const label of [/^Read-only tools/, /^Offer skills/]) {
      const control = modes.getByRole('switch', { name: label });
      await control.click();
      await control.and(modes.getByRole('switch', { checked: true })).waitFor();
    }
    assert.deepEqual(await page.evaluate(() => window.modeCalls), [
      { mode: 'vibe', enabled: true },
      { mode: 'skillful', enabled: true },
    ]);
    assert.equal(await modes.getByRole('switch', { name: /Advisor|Private thinking|Plan.Yolo/ }).count(), 0);
    await modes.getByRole('button', { name: 'Close picker' }).click();

    const mod = await page.evaluate(() => window.__preview.snap.platform === 'macos' ? 'Meta' : 'Control');
    await page.keyboard.press(`${mod}+k`);
    const palette = page.getByRole('dialog', { name: 'Command palette' });
    const search = palette.getByRole('combobox');
    for (const name of ['contract', 'loop']) {
      await search.fill(name);
      assert.equal(await palette.getByRole('option', { name: /Start a task as a contract|Repeat a prompt in a loop/ }).count(), 0);
    }
    await search.fill('plan-review');
    await palette.getByRole('option', { name: /Re-open the submitted plan/ }).waitFor();
    await search.press('Escape');

    // A longer custom suggestion must not intercept an exact typed compatibility command.
    await prompt.fill('/advisor');
    await prompt.press('Enter');
    await page.getByText(/preview\/coach/).waitFor();
    assert.equal(await prompt.inputValue(), '');
  } finally { await page.close(); }
});

test(`${browserName}: older chat stays outside the scroll range until drawn`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle&turns=12');
    const scroller = page.locator('.scroller');
    await scroller.locator('.row').last().waitFor();
    const first = await scroller.evaluate(el => {
      const row = el.querySelector('.row');
      return Number(row.dataset.entry ?? row.dataset.run);
    });
    assert.ok(first > 0, 'unprepared rows must not make up part of the scrollbar');
    const anchor = await scroller.evaluateHandle(el => {
      const row = el.querySelector('.row');
      const column = row.parentElement;
      const result = { row, el, first: row.dataset.entry ?? row.dataset.run, loading: false };
      const observer = new MutationObserver(() => {
        if (column.querySelector('[role=status].older-history')?.textContent.includes('Loading older messages')) {
          result.loading = el.scrollTop === 0 && row === el.querySelector('.row');
        }
      });
      observer.observe(column, { childList: true, subtree: true, attributes: true });
      el.scrollTop = 0;
      result.offset = row.getBoundingClientRect().top - el.getBoundingClientRect().top;
      return result;
    });
    await page.waitForFunction(({ el, first }) => {
      const row = el.querySelector('.row');
      return Number(row.dataset.entry ?? row.dataset.run) < Number(first);
    }, anchor);
    const result = await anchor.evaluate(({ row, el, offset, loading }) => ({
      loading, delta: row.getBoundingClientRect().top - el.getBoundingClientRect().top - offset,
    }));
    assert.equal(result.loading, true, 'show loading at the upper edge before drawing');
    assert.ok(Math.abs(result.delta) <= 1, `prepending history moved the reader by ${result.delta}px`);

    // Keep moving through batches until the actual beginning, where there is no loading edge.
    for (let batch = 0; batch < 5 && await scroller.locator('.older-history').count(); batch++) {
      const previous = await scroller.evaluate(el => {
        const row = el.querySelector('.row');
        el.scrollTop = 0;
        return Number(row.dataset.entry ?? row.dataset.run);
      });
      await page.waitForFunction(previous => {
        const row = document.querySelector('.scroller .row');
        return Number(row.dataset.entry ?? row.dataset.run) < previous;
      }, previous);
    }
    assert.equal(await scroller.locator('.row').first().getAttribute('data-entry'), '0');
    assert.equal(await scroller.locator('.older-history').count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: a chat preview stays readable without mounting full history on handoff`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => window.__preview?.snap?.workspace);
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ sessionId: 'fast-preview', historyLoading: true, canSend: false, entriesFrom: 0,
        entriesTail: [{ kind: 'user', text: 'Newest saved prompt', images: 0 }] });
    });
    const scroller = page.locator('.scroller');
    await scroller.getByText('Newest saved prompt').waitFor();
    await page.getByRole('status').filter({ hasText: 'Connecting to conversation…' }).waitFor();
    assert.equal(await scroller.getByText('Loading older messages…').count(), 0);
    await page.evaluate(() => {
      window.__preview.patch({ historyLoading: false, canSend: true, entriesFrom: 0, entriesTail: [
        ...Array.from({ length: 160 }, (_, i) => ({ kind: 'user', text: `Archived prompt ${i}`, images: 0 })),
        { kind: 'user', text: 'Newest saved prompt', images: 0 },
      ] });
    });
    const latest = scroller.getByText('Newest saved prompt');
    await page.waitForFunction(() => {
      const el = document.querySelector('.scroller');
      return el.querySelector('[data-entry="160"]') && el.scrollHeight - el.scrollTop - el.clientHeight <= 2;
    });
    assert.equal(await latest.isVisible(), true);
    assert.equal(await scroller.locator('[data-entry="0"]').count(), 0);
    assert.equal(await scroller.locator('[data-entry]').count(), 40);
  } finally { await page.close(); }
});

test(`${browserName}: Find reaches messages outside the rendered history`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle&turns=12');
    const oldest = page.locator('.scroller [data-entry="0"]');
    await page.locator('.scroller .row').last().waitFor();
    assert.equal(await oldest.count(), 0);
    const { platform, text } = await page.evaluate(() => ({
      platform: window.__preview.snap.platform, text: window.__preview.snap.entries[0].text,
    }));
    await page.keyboard.press(platform === 'macos' ? 'Meta+f' : 'Control+f');
    await page.getByRole('textbox', { name: 'Find in conversation' }).fill(text);
    await oldest.locator('.find-current').waitFor();
    await page.waitForFunction(() => {
      const match = document.querySelector('.scroller [data-entry="0"] .find-current');
      const view = match?.closest('.scroller')?.getBoundingClientRect();
      const rect = match?.getBoundingClientRect();
      return rect && view && rect.bottom > view.top && rect.top < view.bottom;
    });
  } finally { await page.close(); }
});

test(`${browserName}: Context stays open across chat updates`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=session');
    const trigger = page.getByRole('button', { name: /Open context controls/ });
    const panel = page.getByRole('region', { name: 'Context window' });
    await trigger.click();
    await panel.waitFor({ state: 'visible' });
    await page.evaluate(async () => {
      window.__preview.snap = structuredClone(window.__preview.snap);
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    assert.ok(await panel.isVisible(), 'refreshing the same chat must not dismiss Context');
    await page.evaluate(() => { window.__preview.snap = { ...window.__preview.snap, sessionId: 'another-chat' }; });
    await panel.waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: dragging the sidebar resizes the conversation and preserves the chosen width`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const handle = page.getByRole('separator', { name: 'Resize sidebar' });
    await handle.waitFor();
    const rail = page.locator('.sidebar');
    const main = page.locator('.main');
    const initial = await rail.boundingBox();
    const initialMain = await main.boundingBox();
    const edge = await handle.boundingBox();
    const x = edge.x + edge.width / 2;
    const y = edge.y + edge.height / 2;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 96, y, { steps: 6 });
    await page.waitForFunction(w => document.querySelector('.sidebar').getBoundingClientRect().width === w, initial.width + 96);
    await page.mouse.up();
    assert.equal((await main.boundingBox()).width, initialMain.width - 96);
    await handle.press('ArrowLeft');
    const saved = initial.width + 80;
    await page.waitForFunction(w => document.querySelector('.sidebar-resize').getAttribute('aria-valuenow') === String(w), saved);
    await page.reload();
    await handle.waitFor();
    assert.equal((await rail.boundingBox()).width, saved);
    await page.setViewportSize({ width: 600, height: 800 });
    await page.waitForFunction(() => document.querySelector('.sidebar').getBoundingClientRect().width === 280);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.waitForFunction(w => document.querySelector('.sidebar').getBoundingClientRect().width === w, saved);

    const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
    await toggle.click();
    const inspector = page.locator('.inspector');
    await inspector.waitFor();
    await page.setViewportSize({ width: 1080, height: 800 });
    await page.waitForFunction(() => {
      const width = selector => document.querySelector(selector)?.getBoundingClientRect().width;
      return width('.sidebar') === 260 && width('.inspector') === 260 && width('.main') === 560;
    });
    await page.setViewportSize({ width: 1000, height: 800 });
    await handle.waitFor({ state: 'hidden' });
    await toggle.click();
    await handle.waitFor();
    assert.equal((await rail.boundingBox()).width, saved);
  } finally { await page.close(); }
});

test(`${browserName}: the composer microphone toggles voice mode`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const mic = page.locator('button.mic');
    await page.locator('.composer').hover();
    await mic.waitFor({ timeout: 3000 });
    assert.equal(await mic.getAttribute('aria-pressed'), 'false');
    const initial = await mic.elementHandle();
    await mic.click();
    await page.waitForFunction(() => window.__preview.calls.includes('voice_start'));
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'starting' } });
    });
    await page.waitForFunction(el => el.isConnected && el.getAttribute('aria-pressed') === 'true', initial);
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ turnRunning: true, voice: { ...p.snap.voice, phase: 'thinking' } });
    });
    await mic.click();
    await page.waitForFunction(() => window.__preview.calls.includes('voice_stop'));
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'off' } });
    });
    await page.waitForFunction(el => el.isConnected && el.disabled && el.getAttribute('aria-pressed') === 'false', initial);
    assert.deepEqual(await page.evaluate(() => window.__preview.calls.filter(cmd => /^voice_/.test(cmd))), ['voice_start', 'voice_stop']);
  } finally { await page.close(); }
});

test(`${browserName}: the composer keeps voice images until the engine accepts them`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => !!window.__dialDevInternals);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      ipc.invoke = (cmd, args) => {
        if (cmd === 'voice_start') window.voiceArgs = args;
        return invoke(cmd, args);
      };
    });
    const field = page.locator('.composer textarea');
    await field.evaluate(el => {
      const files = new DataTransfer();
      const png = atob('iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAIAAAD8GO2jAAAAKklEQVR4nO3NMQ0AAAgDsB34N4BYUMFB0qR/Uz2nIhAIBAKBQCAQCL4EC+w7eFstPuLuAAAAAElFTkSuQmCC');
      files.items.add(new File([Uint8Array.from(png, c => c.charCodeAt(0))], 'voice.png', { type: 'image/png' }));
      el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: files, bubbles: true, cancelable: true }));
    });
    const tray = page.getByRole('button', { name: 'Preview voice.png' });
    await tray.waitFor();
    await page.locator('.composer').hover();
    await page.locator('button.mic').click();
    await page.waitForFunction(() => window.voiceArgs?.images?.length === 1);
    const { id, data } = await page.evaluate(() => window.voiceArgs.images[0]);
    assert.ok(id && data.startsWith('iVBORw0'));
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'listening' } });
    });
    await tray.waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'paused' } });
    });
    await tray.waitFor();
    await page.evaluate(id => {
      const p = window.__preview;
      p.patch({ voice: { ...p.snap.voice, phase: 'thinking', acceptedImages: [id] } });
    }, id);
    await tray.waitFor({ state: 'detached' });
  } finally { await page.close(); }
});

test(`${browserName}: only incoming assistant text fades in`, async () => {
  const page = await browser.newPage({ reducedMotion: 'no-preference' });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const prior = page.locator('.k-assistant .prose').first();
    await prior.waitFor();
    const row = await page.evaluate(() => window.__preview.snap.entries.length);
    const answer = page.locator(`[data-entry="${row}"] .prose`);
    const reveal = answer.locator('.stream-reveal');
    async function write(text, streaming = true) {
      await page.evaluate(({ row, text, streaming }) => window.__preview.patch({
        turnRunning: streaming, entriesFrom: row,
        entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming, abandoned: false }],
      }), { row, text, streaming });
      await answer.getByText(text.replaceAll('**', ''), { exact: true }).waitFor();
    }
    await write('Settled text');
    // Each incoming word fades in on its own.
    assert.deepEqual(await reveal.allTextContents(), ['Settled', 'text']);
    await reveal.evaluateAll(els => Promise.all(els.flatMap(el => el.getAnimations().map(animation => animation.finished))));
    await write('Settled text **new**');
    assert.deepEqual(await reveal.allTextContents(), ['new']);
    assert.equal(await reveal.evaluate(el => el.closest('strong')?.textContent), 'new');
    assert.match(await reveal.evaluate(el => getComputedStyle(el).animationName), /^stream-reveal(?:-|$)/);
    assert.equal(await prior.locator('.stream-reveal').count(), 0);
    await write('Settled text **new** and finished.', false);
    // The last words finish fading, then the reply settles without reveal spans.
    await page.waitForFunction((row) => !document.querySelector(`[data-entry="${row}"] .prose .stream-reveal`), row, { timeout: 3000 });
    assert.equal(await answer.locator('strong').innerText(), 'new');

    await page.emulateMedia({ reducedMotion: 'reduce' });
    await write('No motion');
    await write('No motion **here**');
    assert.equal(await reveal.count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: transcript glides on growth and holds position through late Turn results`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, reducedMotion: 'no-preference' });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle&turns=12');
    const scroller = page.locator('.scroller');
    await scroller.locator('.row').last().waitFor();
    const motion = await scroller.evaluate(async el => {
      const tick = () => new Promise(requestAnimationFrame);
      const p = window.__preview;
      el.scrollTop = el.scrollHeight;
      await tick(); await tick();
      const start = el.scrollTop;
      const first = el.querySelector('.row');
      const at = p.snap.entries.length;
      const reply = { kind: 'assistant', reasoning: '', text: 'A new line of the streaming response. '.repeat(75), streaming: true };
      p.patch({ turnRunning: true, entriesFrom: at, entriesTail: [reply] });
      const samples = [];
      for (let i = 0; i < 30; i++) { await tick(); samples.push(el.scrollTop); }
      const end = el.scrollHeight - el.clientHeight;
      el.dispatchEvent(new WheelEvent('wheel', { deltaY: -120 }));
      el.scrollTop -= 160;
      await tick(); await tick();
      const reading = el.scrollTop;
      p.patch({ entriesFrom: at, entriesTail: [{ ...reply, text: reply.text + '\n\nMore output. '.repeat(24) }] });
      for (let i = 0; i < 25; i++) await tick();
      return { start, end, samples, sameFirst: first === el.querySelector('.row'), reading, after: el.scrollTop };
    });
    assert.ok(motion.end > motion.start + 100);
    assert.ok(motion.samples.some(top => top > motion.start + 2 && top < motion.end - 2), 'scroll traverses intermediate positions');
    assert.ok(motion.samples.every((top, i) => !i || top >= motion.samples[i - 1] - 1), 'adding a row does not snap the viewport backwards');
    assert.ok(Math.abs(motion.samples.at(-1) - motion.end) <= 1, 'follow settles at the live edge');
    assert.ok(motion.sameFirst, 'appending does not evict an already visible history row');
    assert.ok(Math.abs(motion.reading - motion.after) <= 1, 'new output does not pull the reader down');

    await page.emulateMedia({ reducedMotion: 'reduce' });
    const reopen = await scroller.evaluate(async el => {
      const p = window.__preview, tick = () => new Promise(requestAnimationFrame);
      const entries = p.snap.entries;
      const reply = { ...entries.at(-1), streaming: false };
      const ipc = window.__dialDevInternals;
      const original = ipc.invoke;
      let finish;
      ipc.invoke = (command, args) => command === 'engine_call' && args.method === 'evidence' && args.params.action === 'turns'
        ? new Promise(resolve => { finish = resolve; }) : original(command, args);
      try {
        p.patch({ historyLoading: true, turnRunning: false, entriesFrom: 0, entriesTail: [entries[0], reply], connection: { ...p.snap.connection, state: 'live' } });
        await tick(); await tick();
        el.scrollTop = el.scrollHeight;
        await tick();
        const sample = () => ({ top: el.scrollTop, y: el.querySelector('.k-assistant').getBoundingClientRect().top });
        const before = sample();
        p.patch({ historyLoading: false });
        for (let i = 0; i < 12 && !finish; i++) await tick();
        finish({ session_id: p.snap.sessionId, turns: [{ id: 'done', outcome: 'completed' }] });
        await tick(); await tick();
        return { before, after: sample(), summary: el.querySelector('.recorded summary')?.textContent };
      } finally { ipc.invoke = original; }
    });
    assert.match(reopen.summary, /Turn results.*completed/);
    assert.ok(Math.abs(reopen.after.y - reopen.before.y) <= 1, 'late results do not move the reply');
    assert.ok(Math.abs(reopen.after.top - reopen.before.top) <= 1, 'late results do not change the scroll position');
  } finally { await page.close(); }
});

test(`${browserName}: sidebar drops chats anywhere in a folder and persists folder order`, { timeout: 30_000 }, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => window.__preview?.snap?.workspace);
    const key = await page.evaluate(() => {
      const key = 'dial.chat-folders:' + window.__preview.snap.workspace.root;
      localStorage.setItem(key, JSON.stringify([
        { id: 'alpha', name: 'Alpha', sessions: [], collapsed: false },
        { id: 'beta', name: 'Beta', sessions: ['preview-2'], collapsed: false },
        { id: 'gamma', name: 'Gamma', sessions: [], collapsed: true },
      ]));
      return key;
    });
    await page.reload();
    const folders = () => page.evaluate(key => JSON.parse(localStorage.getItem(key)), key);
    const title = 'Migrate settings to the new schema';
    const chat = page.locator('.session').filter({ hasText: title });
    const existing = page.locator('.session').filter({ hasText: 'Fix flaky websocket reconnect test' });
    const ghost = page.locator('.drag-ghost');
    const group = id => page.locator(`[data-chat-folder="${id}"]`);
    async function point(row, y = 0.5, x = 0.5) {
      await row.scrollIntoViewIfNeeded();
      const box = await row.boundingBox();
      return [box.x + box.width * x, box.y + box.height * y];
    }
    async function drag(from, to) {
      await page.mouse.move(...from);
      await page.mouse.down();
      await page.mouse.move(...to, { steps: 8 });
    }
    await drag(await point(chat, 0.5, 0.25), await point(existing, 0.5, 0.02));
    assert.equal(await group('beta').evaluate(el => el.classList.contains('drop-folder')), true, 'a chat row inside a folder is a drop target');
    assert.match(await ghost.innerText(), new RegExp(title));
    assert.equal(await ghost.evaluate(el => getComputedStyle(el).pointerEvents), 'none');
    await page.mouse.up();
    await ghost.waitFor({ state: 'hidden' });
    assert.deepEqual((await folders())[1].sessions, ['preview-2', 'preview-4']);
    assert.ok(await group('beta').getByText(title).isVisible());

    const alpha = page.getByRole('button', { name: 'Alpha', exact: true });
    const gamma = page.getByRole('button', { name: 'Gamma', exact: true });
    await drag(await point(alpha, 0.5, 0.3), await point(group('beta'), 0.9, 0.35));
    assert.match(await ghost.innerText(), /Alpha/);
    assert.equal(await group('beta').evaluate(el => el.classList.contains('drop-after')), true);
    await page.mouse.up();
    assert.deepEqual((await folders()).map(folder => folder.id), ['beta', 'alpha', 'gamma']);
    assert.equal(await alpha.getAttribute('aria-expanded'), 'true', 'dragging must not toggle the source folder');

    await drag(await point(gamma, 0.5, 0.3), await point(group('beta'), 0.08, 0.35));
    assert.equal(await group('beta').evaluate(el => el.classList.contains('drop-before')), true);
    await page.mouse.up();
    await page.reload();
    await group('gamma').waitFor();
    assert.deepEqual(await page.locator('[data-chat-folder]').evaluateAll(els => els.map(el => el.dataset.chatFolder)), ['gamma', 'beta', 'alpha']);
    assert.equal(await gamma.getAttribute('aria-expanded'), 'false');
    assert.ok(await group('beta').getByText(title).isVisible());
    await gamma.click();
    assert.equal(await gamma.getAttribute('aria-expanded'), 'true', 'ordinary folder clicks still toggle');
    await gamma.click();
    await existing.press('Space');
    await chat.press('Space');
    const before = await folders();
    await drag(await point(chat), [500, 300]);
    assert.match(await ghost.innerText(), /2 chats/);
    await page.mouse.up();
    await ghost.waitFor({ state: 'hidden' });
    assert.deepEqual(await folders(), before, 'dropping outside a folder does not change membership');
    await drag(await point(chat), await point(gamma));
    await page.mouse.up();
    await group('gamma').getByText(title).waitFor();
    const [first, second] = await folders();
    assert.deepEqual([...first.sessions].sort(), ['preview-2', 'preview-4']);
    assert.deepEqual(second.sessions, []);
    assert.equal(await gamma.getAttribute('aria-expanded'), 'true', 'dropping into a collapsed folder reveals the chats');
  } finally { await page.close(); }
});

test(`${browserName}: sidebar keeps local chats visible across a session switch`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const chat = title => page.locator('.session').filter({ hasText: title });
    const local = chat('Migrate settings to the new schema');
    const external = chat('External fixture chat');
    await local.waitFor();
    await page.evaluate(() => {
      const p = window.__preview;
      const row = p.snap.sessions.find(s => s.id === 'preview-4');
      p.patch({ sessions: [...p.snap.sessions, {
        ...row, id: 'external-fixture', title: 'External fixture chat', openElsewhere: true,
      }] });
    });

    await local.click();
    await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-4');
    await chat('Fix flaky websocket reconnect test').click();
    await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-2');
    // Preview snapshots stand in for native output; the Rust regression exercises lock release.
    assert.ok(await local.isVisible());
    assert.equal(await external.count(), 0);
    await local.click();
    await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-4');
  } finally { await page.close(); }
});

test(`${browserName}: normal resume clears a stale sidebar row on external handoff or refusal`, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const chat = page.locator('.session').filter({ hasText: 'Migrate settings to the new schema' });
    await chat.waitFor();
    const initial = await page.evaluate(() => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      ipc.invoke = (command, args) => command !== 'resume' ? invoke(command, args) : new Promise((resolve, reject) => {
        window.resumeFixture = { args, resolve, reject };
      });
      return { root: window.__preview.snap.workspace.root, session: window.__preview.snap.sessionId };
    });
    for (const refuse of [false, true]) {
      await chat.click();
      const opening = page.locator('.session[aria-busy="true"]').filter({ hasText: 'Migrate settings to the new schema' });
      await opening.waitFor();
      await page.waitForFunction(() => !!window.resumeFixture);
      const sent = await page.evaluate(refused => {
        const { args, resolve, reject } = window.resumeFixture;
        delete window.resumeFixture;
        if (refused) reject('The shared service owns a different chat');
        else resolve('external');
        return args;
      }, refuse);
      assert.deepEqual(sent, { sessionId: 'preview-4', workspaceRoot: initial.root, waitForClose: false });
      await opening.waitFor({ state: 'hidden', timeout: 2000 });
      assert.equal(await page.evaluate(() => window.__preview.snap.sessionId), initial.session);
      if (refuse) await page.getByText('The shared service owns a different chat', { exact: true }).waitFor();
    }
  } finally { await page.close(); }
});

test(`${browserName}: Companion mic stays orange when Speak replies changes`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html');
    const mic = page.getByRole('button', { name: 'Voice mode' });
    const speak = page.getByRole('button', { name: 'Speak replies' });
    await mic.click();
    for (const enabled of [false, true, false]) {
      if (await speak.getAttribute('aria-pressed') !== String(enabled)) await speak.click();
      await page.getByRole('button', { name: 'Speak replies', pressed: enabled }).waitFor();
      assert.equal(await mic.getAttribute('aria-pressed'), 'true');
      await page.waitForFunction(el => getComputedStyle(el).backgroundColor === 'rgb(245, 154, 70)', await mic.elementHandle(), { timeout: 2000 });
    }
    await mic.click();
    await page.getByRole('button', { name: 'Voice mode', pressed: false }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: Companion shows what it heard before replying`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html');
    const mic = page.getByRole('button', { name: 'Voice mode' });
    const transcript = page.getByRole('log', { name: 'Voice transcript' });
    await mic.click();
    await transcript.getByText('What did we decide?', { exact: false }).waitFor();
    assert.equal(await page.getByText('Preview reply: let’s keep that plan.').count(), 0);
    await page.getByText('Preview reply: let’s keep that plan.').waitFor();
    assert.match(await transcript.innerText(), /You said:.*What did we decide\?/s);
    await mic.click();
    await transcript.waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: Companion lets you correct a voice message without losing your draft`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html');
    const draft = page.getByRole('textbox', { name: 'Message Companion' });
    const mic = page.getByRole('button', { name: 'Voice mode' });
    const transcript = page.getByRole('log', { name: 'Voice transcript' });
    await draft.fill('One more detail.');
    await mic.click();
    await page.getByRole('button', { name: 'Edit in composer' }).click({ timeout: 5000 });
    assert.equal(await draft.inputValue(), 'One more detail.\n\nWhat did we decide?');
    await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Message Companion');
    await page.getByRole('button', { name: 'Voice mode', pressed: false }).waitFor();
    await transcript.waitFor({ state: 'hidden' });
    await draft.fill('One more detail. What did we decide yesterday?');
    await draft.press('Enter');
    await page.getByLabel('Companion reply').getByText(/Preview reply to “One more detail\. What did we decide yesterday\?”/).waitFor();
    assert.equal(await page.getByText('Preview reply: let’s keep that plan.').count(), 0);

    await draft.fill('Keep this draft');
    await mic.click();
    await page.getByRole('button', { name: 'Stop voice' }).click();
    await page.getByRole('button', { name: 'Voice mode', pressed: false }).waitFor();
    assert.equal(await draft.inputValue(), 'Keep this draft');
  } finally { await page.close(); }
});

test(`${browserName}: a Companion research follow-up arrives without replacing the draft`, async () => {
  const page = await browser.newPage({ viewport: { width: 400, height: 360 } });
  try {
    await page.goto(origin + '/companion.html');
    const reply = page.locator('[aria-label="Companion reply"]');
    await reply.getByText('Hey! What are we working on?').waitFor();
    const draft = page.getByRole('textbox', { name: 'Message Companion' });
    await draft.fill('Keep this draft');
    await page.getByRole('button', { name: 'Research project or topic' }).click();
    await page.getByRole('textbox', { name: 'Research topic (optional)' }).fill('session recovery');
    await page.getByRole('button', { name: 'Go', exact: true }).click();
    const reports = page.locator('[aria-label="Research results"]');
    await reports.getByText('Research results (1)', { exact: true }).click();
    await reports.getByText('Finished: Research topic: session recovery', { exact: true }).click();
    await reports.getByText('Preview only: report for Research topic: session recovery. No live research ran.', { exact: true }).waitFor();
    assert.equal(await draft.inputValue(), 'Keep this draft');
    await reports.getByRole('button', { name: 'Add to draft' }).click();
    assert.equal(await draft.inputValue(), 'Keep this draft\n\nResearch result: Research topic: session recovery\nPreview only: report for Research topic: session recovery. No live research ran.');
    assert.ok(await draft.evaluate(el => el === document.activeElement));
    assert.equal(await reply.innerText(), 'I left a preview note on session recovery in Research results.');
    assert.equal(await page.getByText('researching:', { exact: false }).count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: an old Companion notice gives way to the next turn`, async () => {
  const page = await browser.newPage({ viewport: { width: 396, height: 448 } });
  try {
    await page.goto(origin + '/companion.html');
    const draft = page.getByRole('textbox', { name: 'Message Companion' });
    const status = page.locator('[role="status"]');
    await draft.fill('first');
    await draft.press('Enter');
    await page.getByRole('button', { name: 'Stop', exact: true }).click();
    await status.getByText('Stopped.', { exact: true }).waitFor();
    await draft.fill('second');
    await draft.press('Enter');
    await status.getByText(/Thinking…|Read README\.md|Writing…/).waitFor({ timeout: 3000 });
    assert.equal(await status.getByText('Stopped.').count(), 0);
    await draft.fill('marketing plan');
    await page.getByRole('button', { name: 'Send', exact: true }).waitFor({ timeout: 10000 });
    await draft.press('Enter');
    await page.getByRole('button', { name: 'Indie developers' }).click({ timeout: 8000 });
    const pause = status.getByRole('button', { name: /^(Pause|Resume)$/ });
    await pause.waitFor({ timeout: 6000 });
    const before = await pause.innerText();
    await pause.click();
    await status.getByRole('button', { name: before === 'Pause' ? 'Resume' : 'Pause', exact: true }).waitFor();
  } finally { await page.close(); }
});

test(`${browserName}: a folded Companion widget stays folded and the model chip follows the pick`, async () => {
  const context = await browser.newContext({ viewport: { width: 396, height: 448 } });
  const page = await context.newPage();
  try {
    await page.goto(origin + '/companion.html');
    const chip = page.locator('.model-chip-label');
    await page.locator('.model-chip').click();
    await page.getByRole('menuitemradio', { name: /GPT-5/ }).click();
    await chip.getByText('GPT-5', { exact: true }).waitFor();
    await page.locator('.model-chip').click();
    const local = page.getByRole('menuitemradio', { name: /Qwen3-8B-4bit/ });
    assert.equal((await local.innerText()).includes('/Users/'), false, 'local models show a name, not a path');
    await local.click();
    await chip.getByText('mlx-community/Qwen3-8B-4bit', { exact: true }).waitFor();

    await page.getByRole('button', { name: 'Collapse', exact: true }).click();
    await page.reload();
    await page.setViewportSize({ width: 396, height: 122 });
    const expand = page.getByRole('button', { name: /^Expand/ });
    await expand.waitFor();
    assert.equal(await page.locator('[aria-label="Companion reply"]').count(), 0, 'the fold survives a reload');
    const draft = page.getByRole('textbox', { name: 'Message Companion' });
    await draft.fill('hello');
    await draft.press('Enter');
    await page.getByText('New reply', { exact: true }).waitFor({ timeout: 15000 });
    assert.equal(await page.getByRole('button', { name: 'Expand · new reply' }).count(), 1);
    assert.equal(await page.locator('[aria-label="Companion reply"]').count(), 0, 'a reply does not unfold it');
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth || document.querySelector('.widget').scrollHeight > innerHeight + 1);
    assert.equal(overflow, false, 'the folded widget fits its compact window');
    await page.screenshot({ path: '.tmp/collab/folded-new-reply.png' });
    await page.getByRole('button', { name: /^Expand/ }).click();
    await page.setViewportSize({ width: 396, height: 448 });
    await page.locator('[aria-label="Companion reply"]').getByText(/Preview reply to “hello”/).waitFor({ timeout: 15000 });
    await page.screenshot({ path: '.tmp/collab/unfolded-after.png' });
  } finally { await context.close(); }
});

test(`${browserName}: rich transcript playback and demo isolation`, async () => {
  const page = await browser.newPage({ reducedMotion: 'reduce', viewport: { width: 1024, height: 900 } });
  const gif = await readFile(new URL('./fixtures/transcript.gif', import.meta.url), 'base64');
  const mp4 = await readFile(new URL('./fixtures/transcript.mp4', import.meta.url), 'base64');
  const probe = `${origin}/demo-network-probe`;
  let requests = 0;
  await page.route(probe, route => { requests++; return route.fulfill({ body: 'network reachable' }); });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.locator('.k-assistant .prose').first().waitFor();
    const row = await page.evaluate(({ gif, mp4, probe }) => {
      const backend = window.__dialDevInternals;
      const invoke = backend.invoke.bind(backend);
      backend.invoke = (command, args) => {
        if (command === 'read_transcript_image' && args.path === 'media/clip.gif') return Promise.resolve({ url: `data:image/gif;base64,${gif}` });
        if (command === 'read_transcript_video' && args.path === 'media/clip.mp4') return Promise.resolve(`data:video/mp4;base64,${mp4}`);
        if (command === 'read_transcript_video') return Promise.reject(new Error('Missing file'));
        return invoke(command, args);
      };
      const card = value => '```dial-app\n' + JSON.stringify(value) + '\n```';
      const walkthrough = card({ title: 'How it moves', kind: 'explore',
        diagram: 'flowchart LR\n  A[Start] --> B[Finish]', playback: ['B', 'A'],
        nodes: { A: { text: 'Start explanation' }, B: { text: 'Finish explanation' } } });
      const demo = card({ title: 'Sandbox example', kind: 'demo', html: `<button>Count: 0</button><output></output>
        <script>
          document.querySelector('button').onclick = event => { event.target.textContent = 'Count: 1'; };
          let dom = 'open';
          try { void parent.document.body; } catch { dom = 'blocked'; }
          const bridge = typeof window.__TAURI_INTERNALS__ === 'undefined' && typeof window.__dialDevInternals === 'undefined';
          fetch(${JSON.stringify(probe)}).then(() => 'open', () => 'blocked').then(network => {
            document.querySelector('output').textContent = [dom, bridge ? 'no bridge' : 'bridge', network].join(', ');
          });
        </script>` });
      const text = [walkthrough, '![Project animation](media/clip.gif)', '![Project clip](media/clip.mp4)',
        '![Missing clip](media/missing.mp4)', '![Remote clip](https://example.org/remote.mp4)', demo].join('\n\n');
      const row = window.__preview.snap.entries.length;
      window.__preview.patch({ entriesFrom: row, entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false }] });
      return row;
    }, { gif, mp4, probe });
    const answer = page.locator(`[data-entry="${row}"] .prose`);
    const controls = answer.getByRole('navigation', { name: 'Walkthrough controls' });
    const play = controls.getByRole('button', { name: 'Play walkthrough' });
    await play.waitFor();
    assert.equal(await answer.locator('.hotspot.on, video, img[alt="Project animation"], iframe').count(), 0);
    await play.click();
    const finish = answer.getByText('Finish explanation', { exact: true });
    const start = answer.getByText('Start explanation', { exact: true });
    await finish.waitFor();
    await controls.getByRole('button', { name: 'Pause' }).click();
    await controls.getByRole('button', { name: 'Resume' }).click();
    await start.waitFor();
    await controls.getByRole('button', { name: 'Replay' }).click();
    await finish.waitFor();
    await controls.getByRole('button', { name: 'Next' }).click();
    await start.waitFor();
    await controls.getByRole('button', { name: 'Previous' }).click();
    await finish.waitFor();

    await answer.getByRole('button', { name: 'Play animation' }).click();
    const image = answer.getByRole('img', { name: 'Project animation' });
    await image.evaluate(el => el.decode());
    assert.equal(await image.evaluate(el => el.naturalWidth), 16);
    await answer.getByRole('button', { name: 'Stop animation' }).click();
    assert.equal(await image.count(), 0);
    const clip = answer.locator('.transcript-media').filter({ hasText: 'Project clip' });
    await clip.getByRole('button', { name: 'Load video' }).click();
    const player = clip.locator('video');
    await player.evaluate(el => el.play());
    await page.waitForFunction(() => document.querySelector('video[aria-label="Project clip"]')?.currentTime > 0);
    assert.equal(await player.evaluate(el => el.videoWidth), 32);
    assert.equal(await player.evaluate(el => el.controls), true);
    await answer.locator('.transcript-media').filter({ hasText: 'Missing clip' }).getByRole('button', { name: 'Load video' }).click();
    await answer.getByRole('status').filter({ hasText: 'Video unavailable' }).waitFor();
    assert.equal(await answer.getByRole('link', { name: 'Image: Remote clip' }).count(), 1);

    await answer.getByRole('button', { name: 'Run demo' }).click();
    const frame = answer.frameLocator('iframe[title="Sandbox example"]');
    await frame.getByText('blocked, no bridge, blocked').waitFor();
    await frame.getByRole('button', { name: 'Count: 0' }).click();
    await frame.getByRole('button', { name: 'Count: 1' }).waitFor();
    assert.equal(requests, 0);
    await answer.getByRole('button', { name: 'Stop demo' }).click();
    assert.equal(await answer.locator('iframe').count(), 0);
  } finally { await page.close(); }
});

test(`${browserName}: compaction settings switch trigger modes without leaving a conflicting threshold`, async () => {
  const page = await browser.newPage({ viewport: { width: 1200, height: 850 } });
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const settings = page.locator('.settings');
    const nav = settings.getByRole('navigation', { name: 'Settings pages' });
    const compaction = nav.getByRole('button').filter({ has: page.getByText('Compaction', { exact: true }) });
    const open = () => page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
    await open();
    await settings.getByPlaceholder('Search settings').fill('fixed token trigger');
    await settings.locator('.link-row').filter({ hasText: 'Compaction' }).click();

    const mode = settings.getByRole('radiogroup', { name: 'Compaction trigger mode' });
    const choose = name => mode.getByRole('radio', { name, exact: true }).click();
    const input = name => settings.getByRole('textbox', { name, exact: true });
    const apply = settings.getByRole('button', { name: 'Apply trigger' });
    const saved = text => settings.getByText(`Saved trigger: ${text}. Model or agent overrides can take precedence.`, { exact: true }).waitFor();
    const threshold = suffix => `compaction.threshold_${suffix}`;
    const checkThresholds = async (percent, tokens, source) => {
      const rows = await page.evaluate(keys => keys.map(key => {
        const { value, source } = window.__preview.snap.settingsPage.settings.find(s => s.key === key);
        return [value, source];
      }), [threshold('percent'), threshold('tokens')]);
      assert.deepEqual(rows, [[percent, source], [tokens, source]]);
    };
    await saved('Auto');
    await choose('Tokens');
    await input('Compaction trigger (tokens)').fill('2.5');
    assert.equal(await apply.isEnabled(), false);
    await input('Compaction trigger (tokens)').fill('120000');
    await saved('Auto');
    await checkThresholds('auto', 'auto', undefined);
    await apply.click();
    const tokenText = await page.evaluate(() => (120000).toLocaleString());
    await saved(`${tokenText} tokens`);
    await checkThresholds('auto', 120000, 'global');

    await choose('Percentage');
    await input('Compaction trigger (%)').fill('101');
    assert.equal(await apply.isEnabled(), false);
    await input('Compaction trigger (%)').fill('80.5');
    await apply.click();
    await saved('80.5% of context');
    await checkThresholds(80.5, 'auto', 'global');
    await settings.getByRole('button', { name: 'Advanced compaction', exact: true }).click();
    await settings.getByText('Compaction strategy', { exact: true }).waitFor();
    await settings.getByRole('button', { name: 'Close settings' }).click();

    await open();
    await compaction.click();
    await saved('80.5% of context');
    assert.equal(await input('Compaction trigger (%)').inputValue(), '80.5');
    if (process.env.DIAL_COMPACTION_SCREENSHOT) await page.screenshot({ path: process.env.DIAL_COMPACTION_SCREENSHOT, animations: 'disabled' });
    await settings.getByRole('radiogroup', { name: 'Save changes for' }).getByRole('radio', { name: 'This project' }).click();
    await choose('Auto');
    await apply.click();
    await saved('Auto');
    await checkThresholds('auto', 'auto', 'project');

    const listing = nav.getByRole('button', { name: /this project/ });
    await listing.click();
    for (const label of ['Percentage trigger', 'Fixed token trigger']) {
      const row = settings.locator('.s-row').filter({ has: page.getByText(label, { exact: true }) });
      await row.getByRole('button', { name: "Reset this project's value" }).click();
      await row.waitFor({ state: 'detached' });
    }
    await compaction.click();
    await saved('80.5% of context');
    await checkThresholds(80.5, 'auto', 'global');
  } finally { await page.close(); }
});

for (const [platform, backend, prerequisite, permission, manual] of [
  ['macos', 'Apple Virtualization', 'macos-image', 'Download and install macOS', null],
  ['windows', 'Windows Hypervisor Platform', 'hypervisor', 'Turn on', 'Restart Windows to finish.'],
  ['linux', 'KVM', 'kvm', 'Give me access', 'Log out and back in to finish.'],
]) {
  test(`${browserName}: guided VM setup on ${platform}`, async () => {
    const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
    try {
      await page.goto(origin + '/dev/ui-preview.html?state=idle');
      await page.waitForFunction(() => window.__dialDevInternals && document.querySelector('#app')?.childElementCount);
      await page.evaluate(({ platform, backend, prerequisite, permission, manual }) => {
        const ipc = window.__dialDevInternals;
        const original = ipc.invoke.bind(ipc);
        let phase = 'missing';
        const step = (id, label, status, detail, action) => ({ id, label, status, detail, action });
        const setup = () => ({
          platform, backend, guest: platform, ready: phase === 'ready',
          steps: [
            step(prerequisite, backend, ['import', 'ready'].includes(phase) ? 'ready' : phase === 'manual' ? 'blocked' : 'missing',
              phase === 'manual' ? manual : 'Needed for the guest.', phase === 'missing'
                ? { kind: 'install', label: permission, admin: !!manual, cancellable: !manual } : null),
            ...(manual ? [step('guest-disk', 'Guest disk', phase === 'ready' ? 'ready' : 'missing', 'Choose a bootable disk.',
              phase !== 'ready' ? { kind: 'import', label: 'Import guest disk…', admin: false } : null)] : []),
          ],
        });
        let run;
        window.vmSetupFixture = { calls: [], resume: () => { phase = 'import'; }, finish: null };
        ipc.invoke = async (cmd, args) => {
          if (cmd === 'app_runner_preferred_target') return platform;
          if (cmd === 'app_runner_host') return setup();
          if (cmd === 'app_runner_state') return { status: run?.status ?? (phase === 'ready' ? 'idle' : 'missing_runtime'), guestTarget: platform, runtime: 'guest-image', run };
          if (cmd === 'app_runner_frame_bytes') return new ArrayBuffer(0);
          if (cmd === 'app_runner_start') {
            run = { runId: 'startup-test', workspaceRoot: args.workspaceRoot, title: 'Test guest',
              status: 'starting', controller: 'user', origin: 'user', guestTarget: platform };
            return run;
          }
          if (cmd === 'app_runner_host_install') {
            window.vmSetupFixture.calls.push(args.step);
            await new Promise(resolve => { window.vmSetupFixture.finish = resolve; });
            phase = manual ? 'manual' : 'ready';
            return setup();
          }
          if (cmd === 'app_runner_import') {
            window.vmSetupFixture.calls.push(`import:${args.guestTarget}`);
            phase = 'ready';
            return true;
          }
          return original(cmd, args);
        };
      }, { platform, backend, prerequisite, permission, manual });
      const panels = page.getByRole('button', { name: 'Plan and changes', exact: true });
      if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
      await page.getByRole('button', { name: 'More panels', exact: true }).click();
      await page.getByRole('menuitem', { name: 'App', exact: true }).press('Enter');
      const card = page.getByRole('region', { name: 'Virtualization on this computer' });
      const next = card.locator('[aria-current=step]');
      const start = page.getByRole('button', { name: 'Start guest' });
      const importDisk = card.getByRole('button', { name: 'Import guest disk…' });
      await next.getByText(backend, { exact: true }).waitFor();
      assert.equal(await start.count(), 0);
      assert.equal(await importDisk.count(), manual ? 1 : 0);
      await next.getByRole('button', { name: permission }).click();
      await next.getByRole('button', { name: 'Working…' }).waitFor();
      assert.equal(await next.getByRole('button', { name: 'Cancel', exact: true }).count(), manual ? 0 : 1);
      await page.evaluate(() => window.vmSetupFixture.finish());
      if (manual) {
        await next.getByText(manual, { exact: true }).waitFor();
        assert.ok(await importDisk.isEnabled(), 'software emulation still permits disk import');
        await page.evaluate(() => window.vmSetupFixture.resume());
        await card.getByRole('button', { name: 'Check again' }).click();
        await next.getByRole('button', { name: 'Import guest disk…' }).waitFor();
        if (process.env.DIAL_VM_SETUP_SCREENSHOT && platform === 'windows') {
          await card.screenshot({ path: process.env.DIAL_VM_SETUP_SCREENSHOT });
        }
        await importDisk.click();
      }
      await card.getByText('Setup checklist complete.').waitFor();
      await start.waitFor();
      assert.equal(await next.count(), 0);
      assert.deepEqual(await page.evaluate(() => window.vmSetupFixture.calls), manual ? [prerequisite, `import:${platform}`] : [prerequisite]);
      await start.click();
      if (platform === 'macos') {
        const waiting = page.getByText(/Waiting for the Dial Guest Companion…/);
        await waiting.waitFor();
        assert.match(await waiting.innerText(), /Check the Virtual Mac Startup window for boot progress or a sign-in prompt/);
        if (process.env.DIAL_MAC_STARTUP_SCREENSHOT) {
          await page.screenshot({ path: process.env.DIAL_MAC_STARTUP_SCREENSHOT, animations: 'disabled' });
        }
      } else {
        await page.getByText('Starting the guest… Stop cancels the start.').waitFor();
        assert.equal(await page.getByText(/Virtual Mac Startup window/).count(), 0);
      }
      await page.getByRole('button', { name: 'Stop', exact: true }).waitFor();
    } finally { await page.close(); }
  });
}

test(`${browserName}: Changes diffs and restores a file in a folder without Git`, { timeout: 60_000 }, async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.waitForFunction(() => window.__preview?.snap?.workspace && document.querySelector('#app')?.childElementCount);
    await page.evaluate(() => {
      const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc), state = window.__preview;
      const root = state.snap.workspace.root;
      const calls = window.noGitFixture = [];
      let restored = false;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'file_git_status') return { repo: false, branch: null, nestedRepos: [], files: [] };
        if (cmd === 'file_diff') { calls.push('git-diff'); throw new Error('Not a Git repository'); }
        if (cmd === 'engine_call') {
          const { method, params } = args;
          if (method === 'evidence' && params.action === 'turns') return { session_id: state.snap.sessionId, turns: [
            { id: 't5', label: 'Later', outcome: 'complete', step_limit: false, turn: 5, files: ['notes/plan.md'], details: [] },
            { id: 't2', label: 'First', outcome: 'complete', step_limit: false, turn: 2, files: ['notes/plan.md'], details: [] },
          ] };
          if (method === 'checkpoint_diff') {
            calls.push(`diff:${params.turn}:${params.session_id === state.snap.sessionId}`);
            return { path: params.path, turn: params.turn, token: 'tok', safe_restore: true, diff: restored ? '' : '@@ -1 +1 @@\n-old plan\n+new plan\n' };
          }
          if (method === 'restore_checkpoint_files') {
            calls.push(`restore:${params.turn}:${params.files[0].path}:${params.files[0].token}`);
            restored = true;
            return { restored: 1 };
          }
        }
        return original(cmd, args);
      };
      state.patch({ changes: [{ path: `${root}/notes/plan.md`, dir: 'notes/', name: 'plan.md', revision: 1 }] });
    });
    const panels = page.getByRole('button', { name: 'Plan and changes', exact: true });
    if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
    const inspector = page.locator('aside.inspector');
    await inspector.getByRole('button', { name: 'Changes', exact: true }).click();
    await inspector.locator('.file-row button.file', { hasText: 'plan.md' }).click();
    await inspector.getByText('Before Dial’s first edit in this chat → now').waitFor();
    await inspector.getByText('+new plan').waitFor();
    assert.equal(await inspector.getByRole('tablist', { name: 'Diff view' }).count(), 0, 'Git-only scopes shown without Git');
    assert.equal(await inspector.getByRole('button', { name: 'Stage hunk' }).count(), 0);
    await inspector.getByRole('button', { name: 'More file actions' }).click();
    await page.getByRole('menuitem', { name: 'Restore file…' }).press('Enter');
    await page.getByRole('dialog', { name: 'Restore file' }).getByRole('button', { name: 'Restore file' }).click();
    await inspector.getByText('No changes left').waitFor();
    assert.deepEqual(await page.evaluate(() => window.noGitFixture), ['diff:2:true', 'restore:2:notes/plan.md:tok', 'diff:2:true']);
    assert.deepEqual(errors, []);
  } finally { await page.close(); }
});

test(`${browserName}: Type runtime accepts DOM actions, not scripts`, async () => {
  const runtime = await readFile(new URL('../src-tauri/src/types/runtime.js', import.meta.url), 'utf8');
  const page = await browser.newPage();
  try {
    await page.setContent('<iframe sandbox="allow-scripts"></iframe>');
    const receipts = await page.evaluate(async runtime => {
      const frame = document.querySelector('iframe');
      const next = kind => new Promise(resolve => {
        function receive(event) {
          if (event.source !== frame.contentWindow || event.data.kind !== kind) return;
          window.removeEventListener('message', receive);
          resolve(event.data);
        }
        window.addEventListener('message', receive);
      });
      const ready = next('ready');
      frame.srcdoc = `<script>${runtime}</script><input><button onclick="document.querySelector('p').textContent=document.querySelector('input').value">Copy</button><p>Initial</p>`;
      await ready;
      const send = msg => frame.contentWindow.postMessage({ dial: 1, id: 1, ...msg }, '*');
      const run = async operation => {
        const receipt = next('interaction-result');
        send({ kind: 'interact', operation });
        return receipt;
      };
      send({ kind: 'eval', script: 'document.querySelector("p").textContent="unexpected"' });
      return [await run({ action: 'inspect', selector: 'p' }), await run({ action: 'fill', selector: 'input', value: 'Hello' }),
        await run({ action: 'click', selector: 'button' }), await run({ action: 'inspect', selector: 'p' }),
        await run({ action: 'unsupported', selector: 'p' })];
    }, runtime);
    assert.deepEqual(receipts.map(r => r.ok), [true, true, true, true, false]);
    assert.deepEqual([receipts[0].value.text, receipts[3].value.text], ['Initial', 'Hello']);
    assert.match(receipts[4].error, /Unknown Type action/);
  } finally { await page.close(); }
});

test(`${browserName}: health setup reviews a batch, skips manual steps, and verifies before success`, async () => {
  const page = await browser.newPage();
  const expected = [['ffmpeg', false], ['whisper-cpp', false], ['ffmpeg', true], ['whisper-cpp', true]];
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      const installed = new Set();
      window.setupCalls = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'doctor_report') return { notes: [], capabilities: [
          { id: 'ffmpeg', name: 'FFmpeg', installed: installed.has('ffmpeg'), setupBlocker: '' },
          { id: 'whisper-cpp', name: 'Whisper', installed: installed.has('whisper-cpp'), setupBlocker: '' },
          { id: 'hindsight', name: 'Hindsight', installed: false, setupBlocker: 'Start Docker first.' },
        ] };
        if (cmd === 'doctor_fix') {
          window.setupCalls.push([args.id, args.apply]);
          if (args.apply && (args.id === 'ffmpeg' || window.verifyWhisper)) installed.add(args.id);
          return `${args.apply ? 'Finished' : 'Review'} ${args.id}`;
        }
        if (cmd === 'cli_link_status') return { engine: '/preview/dial', link: '/preview/bin/dial', linked: true, onPath: true };
        if (cmd === 'engine_call' && args.method === 'apply_settings') return { applied: 'live' };
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'health';
      ui.settingsOpen = true;
    });
    await page.getByText('Start Docker first.').waitFor();
    await page.getByRole('button', { name: 'Review 2 available setups' }).click();
    const confirm = page.getByRole('button', { name: 'Install 2 capabilities' });
    await confirm.waitFor();
    assert.deepEqual(await page.evaluate(() => window.setupCalls), expected.slice(0, 2));
    await confirm.click();
    await page.getByText("Dial couldn't verify: Whisper.").waitFor();
    assert.equal(await page.getByText('Setup complete.', { exact: false }).count(), 0);
    assert.deepEqual(await page.evaluate(() => window.setupCalls), expected);
    await page.evaluate(() => { window.verifyWhisper = true; });
    await page.getByRole('button', { name: 'Review setup', exact: true }).click();
    await page.getByRole('button', { name: 'Install', exact: true }).click();
    await page.getByText('Setup complete. Dial verified the selected capabilities are ready.').waitFor();
    assert.deepEqual(await page.evaluate(() => window.setupCalls), [...expected, ['whisper-cpp', false], ['whisper-cpp', true]]);
  } finally { await page.close(); }
});

test(`${browserName}: Kokoro setup downloads and selects in one click, only reporting verified success`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
    await page.evaluate(async () => {
      const ipc = window.__dialDevInternals;
      const invoke = ipc.invoke.bind(ipc);
      window.kokoroCalls = [];
      let installed = false;
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'doctor_report') return { notes: [], capabilities: [
          { id: 'kokoro', name: 'Kokoro-82M local voice', installed, setupBlocker: '' },
        ] };
        if (cmd === 'doctor_fix') {
          window.kokoroCalls.push([args.id, args.apply]);
          if (!window.kokoroRetry) throw new Error('Download checksum mismatch');
          installed = true;
          return 'Kokoro selected';
        }
        if (cmd === 'cli_link_status') return { engine: '/preview/dial', link: '/preview/bin/dial', linked: true, onPath: true };
        if (cmd === 'engine_call' && args.method === 'apply_settings') return { applied: 'live' };
        return invoke(cmd, args);
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'health';
      ui.settingsOpen = true;
    });
    const download = page.getByRole('button', { name: 'Download and use', exact: true });
    await download.click();
    await page.getByRole('alert').filter({ hasText: 'Download checksum mismatch' }).waitFor();
    assert.equal(await page.getByText('Kokoro selected.', { exact: false }).count(), 0);
    await page.evaluate(() => { window.kokoroRetry = true; });
    await download.click();
    await page.getByText('Kokoro selected. Try Read aloud', { exact: false }).waitFor();
    await page.getByRole('button', { name: 'Use Kokoro', exact: true }).click();
    await page.getByText('Kokoro selected. Try Read aloud', { exact: false }).waitFor();
    assert.deepEqual(await page.evaluate(() => window.kokoroCalls), Array.from({ length: 3 }, () => ['kokoro', true]));
  } finally { await page.close(); }
});

for (const [name, path, expected] of [
  ['providerScenarios', '/dev/ui-preview.html?state=idle', 7],
  ['sessionScenarios', '/dev/ui-preview.html?state=idle', 8],
  ['questionScenarios', '/dev/ui-preview.html?state=question', 3],
  ['companionScenarios', '/companion.html', 5],
  ['checkpointScenarios', '/dev/ui-preview.html?state=idle', 7],
  ['permissionScenarios', '/dev/ui-preview.html?state=idle', 1],
  ['toolProgressScenarios', '/dev/ui-preview.html?state=session', 1],
  ['toolOutcomeScenarios', '/dev/ui-preview.html?state=session', 1],
]) {
  test(`${browserName}: ${name}`, { timeout: 60_000 }, async t => {
    const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    try {
      const response = await page.goto(origin + path);
      assert.ok(response?.ok(), `Could not open preview: ${response?.status()}`);
      if (path !== '/companion.html') {
        await page.waitForFunction(() => window.__preview?.snap?.workspace && document.querySelector('#app')?.childElementCount, { }, { timeout: 15_000 });
      }
      const results = await page.evaluate(async name => (await import('/dev/ui-regressions.js'))[name](), name);
      for (const result of results) t.diagnostic(result);
      assert.equal(new Set(results).size, expected, 'Unexpected number of completed scenarios');
      assert.deepEqual(errors, []);
    } finally {
      await page.close();
    }
  });
}

test(`${browserName}: Companion settings reuse role and voice settings and open project memory`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(origin + '/dev/ui-preview.html?state=idle');
    const settings = page.getByRole('dialog', { name: 'Settings' });
    const open = async () => {
      await page.locator('.sidebar').getByRole('button', { name: 'Settings', exact: true }).click();
      await settings.getByRole('navigation', { name: 'Settings pages' }).getByRole('button', { name: 'Companion', exact: true }).click();
    };
    await open();
    for (const [name, role] of [['Conversation model', 'companion'], ['Work model', 'task']]) {
      const picker = settings.getByRole('button', { name, exact: true });
      await picker.getByText('Main model (fallback)').waitFor();
      await picker.click();
      await settings.getByRole('listbox', { name, exact: true }).getByRole('button', { name: /Anthropic/ }).click();
      await page.getByRole('option', { name: /Claude Sonnet 4.5/ }).click();
      await picker.getByText('Claude Sonnet 4.5').waitFor();
      const assignment = await page.evaluate(key => window.__dialDevInternals.invoke('engine_call', { method: 'get_settings', params: { key } }), `model_roles.${role}`);
      assert.deepEqual(assignment.value, { provider: 'anthropic', model: 'claude-sonnet-4-5' });
      await picker.click();
      await page.getByRole('option', { name: 'Main model (fallback)' }).click();
      await picker.getByText('Main model (fallback)').waitFor();
    }

    await settings.getByRole('radio', { name: 'This project', exact: true }).click();
    const talkOver = settings.getByRole('switch', { name: 'Talk over replies' });
    assert.equal(await talkOver.getAttribute('aria-checked'), 'true');
    await talkOver.press('Space');
    await page.waitForFunction(() => window.__preview.snap.settingsPage.settings.some(
      s => s.key === 'voice.live.barge_in' && s.value === false && s.source === 'project'));
    const guidance = 'Keep it short.\nRead units aloud.';
    const instructions = settings.getByRole('textbox', { name: 'Live voice instructions' });
    await instructions.fill(guidance);
    await instructions.press('Tab');
    await page.waitForFunction(value => window.__preview.snap.settingsPage.settings.some(
      s => s.key === 'voice.live.instructions' && s.value === value && s.source === 'project'), guidance);

    for (let i = 0; i < 2; i++) {
      if (i) await open(); // Also works when Companion Memory is already active.
      await settings.getByRole('button', { name: 'Open Companion Memory' }).press('Enter');
      await page.getByRole('heading', { name: 'Project memory' }).waitFor();
      const memory = page.getByRole('group', { name: 'Companion panels' }).getByRole('button', { name: /^Memory/ });
      await page.waitForFunction(() => document.activeElement?.id === 'companion-pill-memory');
      assert.equal(await memory.getAttribute('aria-expanded'), 'true');
      await settings.waitFor({ state: 'hidden' });
    }
  } finally { await page.close(); }
});

async function companionBoard(page) {
  await page.goto(origin + '/dev/ui-preview.html?state=idle');
  await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
  await page.evaluate(() => {
    const preview = window.__preview;
    const ipc = window.__dialDevInternals;
    const invoke = ipc.invoke.bind(ipc);
    const at = 1_780_000_000;
    const row = (id, goal, state) => ({ id, goal, state, prompt: goal, sessionId: `delegate-${id}`, summary: null, startedAt: at, updatedAt: at + 60 });
    const mind = {
      notes: [{ id: 1, kind: 'decision', text: 'Use the shared cache', createdAt: at, updatedAt: at }],
      episodes: [[at, 'Reviewed the checklist']],
      leads: [{ id: 2, title: 'Retry policy', why: 'Avoid duplicate calls' }, { id: 3, title: 'Old lead', why: 'No longer needed' }],
      proposals: [{ id: 4, kind: 'edit', title: 'Amend the guide', detail: 'Document the cache' }, { id: 5, kind: 'edit', title: 'Remove the appendix', detail: 'Delete outdated instructions' }],
      tasks: [row(6, 'Active research', 'running'), row(7, 'Queued research', 'queued')],
      findings: [{ id: 8, goal: 'Snapshot history', result: 'The report is ready.', failed: false, finishedAt: at }],
      delegations: [row(9, 'Finished draft', 'done'), row(10, 'Awaiting confirmation', 'needs_approval'), row(11, 'Run the checks', 'running')],
      held: false, stepsLeft: 6, checkInAt: null,
    };
    preview.patch({ collabSessionId: preview.snap.sessionId, collabMind: mind });
    window.boardCalls = [];
    ipc.invoke = (command, args) => {
      const action = args?.action;
      const remove = (key, id) => { mind[key] = mind[key].filter(row => row.id !== id); };
      if (!['collab_manage', 'collab_remove_note', 'collab_research', 'collab_set_autonomy', 'resume'].includes(command)) return invoke(command, args);
      window.boardCalls.push([command, args]);
      if (command === 'resume') return Promise.resolve('external');
      if (command === 'collab_set_autonomy') mind.held = !args.enabled;
      if (command === 'collab_remove_note') remove('notes', args.id);
      if (command === 'collab_research') mind.tasks.push(row(12, args.topic, 'queued'));
      if (action?.kind === 'addNote') mind.notes.push({ id: 13, kind: action.category, text: action.text, createdAt: at, updatedAt: at });
      if (action?.kind === 'editNote') mind.notes.find(note => note.id === action.id).text = action.text;
      if (['researchLead', 'dismissLead'].includes(action?.kind)) remove('leads', action.id);
      if (action?.kind === 'resolveProposal') remove('proposals', action.id);
      if (['stopResearch', 'removeQueuedTask'].includes(action?.kind)) remove('tasks', action.id);
      if (action?.kind === 'removeReport') remove('findings', action.id);
      if (action?.kind === 'stopDelegation') mind.delegations.find(item => item.id === action.id).state = 'failed';
      if (action?.kind === 'removeDelegation') remove('delegations', action.id);
      preview.patch({ collabMind: mind });
      return Promise.resolve(null);
    };
  });
  const pills = page.getByRole('group', { name: 'Companion panels' });
  await pills.waitFor();
  return pills;
}

test(`${browserName}: Companion tabs are exclusive, keyboard operable and close with Escape`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    const memory = pills.getByRole('button', { name: /^Memory/ });
    const research = pills.getByRole('button', { name: /^Research/ });
    await memory.focus();
    await page.keyboard.press('Enter');
    await page.getByRole('heading', { name: 'Project memory' }).waitFor();
    await page.keyboard.press('ArrowRight');
    assert.equal(await research.evaluate(el => el === document.activeElement), true);
    await page.keyboard.press('Space');
    await page.getByRole('heading', { name: 'Background research' }).waitFor();
    assert.equal(await memory.getAttribute('aria-expanded'), 'false');
    await page.getByRole('textbox', { name: 'Research topic' }).press('Escape');
    assert.equal(await research.getAttribute('aria-expanded'), 'false');
    assert.equal(await research.evaluate(el => el === document.activeElement), true);
    await memory.click();
    await memory.click();
    assert.equal(await memory.getAttribute('aria-expanded'), 'false');
    await page.evaluate(() => window.__preview.patch({ collabSessionId: 'another-session' }));
    await pills.waitFor({ state: 'hidden' });
  } finally { await page.close(); }
});

test(`${browserName}: Companion Memory searches and manages notes, leads and proposals`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    await pills.getByRole('button', { name: /^Memory/ }).click();
    await page.getByRole('searchbox', { name: 'Search memory' }).fill('checklist');
    await page.getByText('Reviewed the checklist').waitFor();
    assert.equal(await page.getByText('Use the shared cache').count(), 0);
    await page.getByRole('searchbox', { name: 'Search memory' }).clear();
    await page.getByLabel('Filter note kind').selectOption('project');
    await page.getByText('No matching notes.').waitFor();
    await page.getByRole('button', { name: 'Add note' }).click();
    const added = page.getByRole('textbox', { name: 'Note text', exact: true });
    assert.equal(await added.evaluate(el => el === document.activeElement), true);
    await added.fill('Use UTF-8');
    await page.getByRole('button', { name: 'Save note' }).click();
    const note = page.locator('.companion-row').filter({ hasText: 'Use UTF-8' });
    await note.getByRole('button', { name: 'Edit', exact: true }).click();
    const edited = page.getByRole('textbox', { name: 'Edit note text' });
    assert.equal(await edited.evaluate(el => el === document.activeElement), true);
    await edited.fill('Use UTF-8 throughout');
    await page.getByRole('button', { name: 'Save changes' }).click();
    await note.getByRole('button', { name: 'Forget…' }).click();
    await note.getByRole('button', { name: 'Keep note' }).click();
    assert.equal(await note.count(), 1);
    await note.getByRole('button', { name: 'Forget…' }).click();
    await note.getByRole('button', { name: 'Forget note', exact: true }).click();
    await note.waitFor({ state: 'detached' });
    await page.getByRole('button', { name: 'Research lead' }).first().click();
    await page.getByRole('button', { name: 'Dismiss lead' }).click();
    await page.getByText('No open leads.').waitFor();
    await page.getByRole('button', { name: 'Accept', exact: true }).first().click();
    await page.getByRole('button', { name: 'Decline', exact: true }).click();
    await page.getByRole('heading', { name: 'Waiting for you' }).waitFor({ state: 'hidden' });
    const calls = await page.evaluate(() => window.boardCalls);
    assert.deepEqual(calls.map(([cmd, data]) => data.action?.kind ?? cmd), ['addNote', 'editNote', 'collab_remove_note', 'researchLead', 'dismissLead', 'resolveProposal', 'resolveProposal']);
    assert.deepEqual(calls.slice(-2).map(([, data]) => data.action.accepted), [true, false]);
  } finally { await page.close(); }
});

test(`${browserName}: Companion Research controls its queue and adds reports without sending`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    await pills.getByRole('button', { name: /^Research/ }).click();
    await page.getByRole('button', { name: 'Pause background research' }).click();
    await page.getByRole('button', { name: 'Resume background research' }).click();
    await page.getByRole('textbox', { name: 'Research topic' }).fill('Session leases');
    await page.getByRole('button', { name: 'Start research' }).click();
    await page.getByText('Session leases', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Stop research' }).click();
    await page.locator('.companion-row').filter({ hasText: 'Queued research' }).getByRole('button', { name: 'Remove from queue' }).click();
    const prompt = page.getByRole('textbox', { name: 'Prompt' });
    await prompt.fill('Keep my draft');
    await page.locator('.companion-row').filter({ hasText: 'Snapshot history' }).getByRole('button', { name: 'Open report' }).click();
    await page.getByText('The report is ready.', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Add to draft' }).click();
    assert.equal(await prompt.inputValue(), 'Keep my draft\n\nResearch result: Snapshot history\nThe report is ready.');
    await page.getByRole('button', { name: 'Delete report…' }).click();
    await page.getByRole('button', { name: 'Delete report', exact: true }).click();
    await page.getByText('Completed reports and failures will appear here.').waitFor();
    assert.deepEqual(await page.evaluate(() => window.boardCalls.map(([cmd, data]) => data.action?.kind ?? cmd)), ['collab_set_autonomy', 'collab_set_autonomy', 'collab_research', 'stopResearch', 'removeQueuedTask', 'removeReport']);
  } finally { await page.close(); }
});

test(`${browserName}: Companion Working on counts active rows, puts attention first and targets the exact session`, async () => {
  const page = await browser.newPage();
  try {
    const pills = await companionBoard(page);
    const work = pills.getByRole('button', { name: /^Working on/ });
    const count = () => work.locator('.companion-count').evaluate(el => Number(el.firstChild.textContent.trim()));
    await work.click();
    const rows = page.locator('.companion-row');
    const activeRows = page.getByRole('region', { name: /^(Needs you|Running & queued)$/ }).locator('.companion-row');
    assert.equal(await activeRows.count(), 2);
    assert.equal(await count(), await activeRows.count());
    assert.match(await work.ariaSnapshot(), /Working on\s+2\s*,\s*1 waiting for you/);
    assert.match(await rows.first().innerText(), /Needs approval/);
    await rows.first().getByRole('button', { name: 'Open session' }).click();
    await rows.first().getByRole('button', { name: 'Stop session' }).click();
    await page.getByRole('heading', { name: 'Needs you', exact: true }).waitFor({ state: 'hidden' });
    assert.equal(await count(), 1);
    await rows.filter({ hasText: 'Finished draft' }).getByRole('button', { name: 'Remove from list' }).click();
    assert.deepEqual(await page.evaluate(() => window.boardCalls.map(([cmd, data]) => [data.action?.kind ?? cmd, data.action?.id ?? data.sessionId])), [['resume', 'delegate-10'], ['stopDelegation', 10], ['removeDelegation', 9]]);
    await page.evaluate(() => {
      const preview = window.__preview;
      const mind = preview.snap.collabMind;
      preview.patch({ collabMind: { ...mind, delegations: mind.delegations.map(item => item.state === 'running' ? { ...item, state: 'done' } : item) } });
    });
    await page.getByRole('heading', { name: 'Running & queued' }).waitFor({ state: 'hidden' });
    assert.equal(await rows.count(), 2); // History remains visible, but is not counted.
    assert.equal(await count(), 0);
  } finally { await page.close(); }
});
