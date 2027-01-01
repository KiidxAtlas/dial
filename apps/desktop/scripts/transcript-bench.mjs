// From apps/desktop after preview:ui --fixtures:
// DIAL_UI_BROWSER=chromium|webkit node scripts/transcript-bench.mjs
import assert from 'node:assert/strict';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';

const name = process.env.DIAL_UI_BROWSER ?? 'chromium';
const engine = { chromium, webkit }[name];
assert.ok(engine?.launch, `Unknown browser: ${name}`);

async function history(page) {
  const result = await page.evaluate(async () => {
    const { patch, snap } = window.__preview;
    const entries = Array.from({ length: 10000 }, (_, i) => ({ ...snap.entries[i % 2],
      text: i === 42 ? 'ArchiveNeedle' : `History message ${i}` }));
    const initialRenderMs = await window.renderTime(() => patch({ entriesFrom: 0, entriesTail: entries }),
      () => document.querySelector('[data-entry="9999"]')?.textContent.includes('History message 9999'));
    return { initialRenderMs, mountedRows: document.querySelectorAll('.transcript [data-entry]').length };
  });
  assert.ok(result.mountedRows < 100, 'history window should stay bounded');
  await page.keyboard.press(await page.evaluate(() => window.__preview.snap.platform === 'macos' ? 'Meta+f' : 'Control+f'));
  result.searchMs = await page.locator('input[aria-label="Find in chat"]').evaluate(input =>
    window.renderTime(() => {
      input.value = 'ArchiveNeedle';
      input.dispatchEvent(new Event('input', { bubbles: true }));
    }, () => document.querySelector('[data-entry="42"] .find-current')?.textContent === 'ArchiveNeedle'));
  return result;
}

async function streaming(page) {
  const result = await page.evaluate(async () => {
    const p = window.__preview;
    const anchor = 'Selected paragraph';
    const selected = () => [...document.querySelectorAll('.k-assistant .prose p')].find(el => el.textContent === anchor);
    await window.renderTime(() => p.patch({ entriesFrom: 0, entriesTail: [{ kind: 'user', text: 'Explain', images: 0 },
      { kind: 'assistant', reasoning: '', streaming: false, abandoned: false, text: `${'Background. '.repeat(200)}\n\n${anchor}\n\n${'More context. '.repeat(500)}` }] }),
      selected);
    const row = selected();
    const view = row.closest('.scroller');
    view.dispatchEvent(new WheelEvent('wheel', { deltaY: -120 }));
    view.scrollTop += row.getBoundingClientRect().top - view.getBoundingClientRect().top - view.clientHeight / 2;
    await new Promise(requestAnimationFrame);
    const selection = getSelection();
    selection.selectAllChildren(row);
    // Let the selection settle before recording its position.
    await new Promise(requestAnimationFrame);
    const top = row.getBoundingClientRect().top;
    if (top < 0 || top > innerHeight) throw new Error('Selection not visible before streaming');
    let maxDriftPx = 0, selectionLost = false, frame;
    function sample() {
      selectionLost ||= selection.toString() !== anchor;
      maxDriftPx = Math.max(maxDriftPx, Math.abs(top - row.getBoundingClientRect().top));
      frame = requestAnimationFrame(sample);
    }
    sample();
    const frames = await p.stream(3000, 24);
    await new Promise(requestAnimationFrame);
    cancelAnimationFrame(frame);
    frames.sort((a, b) => a - b);
    return { frames: frames.length, medianMs: frames[Math.ceil(frames.length / 2) - 1],
      p95Ms: frames[Math.ceil(frames.length * .95) - 1], worstMs: frames.at(-1), over25Ms: frames.filter(ms => ms > 25).length,
      selectionLost, maxDriftPx, streamed: document.querySelector('[data-entry="2"]')?.textContent.includes('token bucket') };
  });
  assert.ok(result.frames && result.streamed && !result.selectionLost && result.maxDriftPx <= 1, JSON.stringify(result));
  return result;
}

// Exercise the animated path too. Track a stable paragraph through the handoff to a
// settled answer, separate from the selection test which runs with motion disabled.
async function handoff(page) {
  const result = await page.evaluate(async () => {
    const { patch } = window.__preview;
    const question = { kind: 'user', text: 'Explain the result', images: 0 };
    const reply = { kind: 'assistant', text: 'A stable paragraph.\n\n', reasoning: '', streaming: true, abandoned: false };
    const first = () => document.querySelector('.k-assistant .prose p');
    await window.renderTime(() => patch({ turnRunning: true, entriesFrom: 0, entriesTail: [question, reply], turnFiles: {} }),
      () => first()?.textContent === 'A stable paragraph.');
    await new Promise(resolve => setTimeout(resolve, 300));
    const top = first().getBoundingClientRect().top;
    let driftPx = 0;
    const intervals = [];
    let last;
    for (let i = 1; i <= 60; i++) {
      const now = await new Promise(requestAnimationFrame);
      if (last !== undefined) intervals.push(now - last);
      last = now;
      if (i <= 40) patch({ turnRunning: i < 40, entriesFrom: 1, entriesTail: [
        { ...reply, streaming: i < 40, text: reply.text + 'result '.repeat(i) },
      ] });
      driftPx = Math.max(driftPx, Math.abs(first().getBoundingClientRect().top - top));
    }
    return { driftPx, p95Ms: intervals.sort((a, b) => a - b)[Math.ceil(intervals.length * .95) - 1],
      words: document.querySelector('.k-assistant .prose').textContent.match(/result/g)?.length };
  });
  assert.equal(result.words, 40);
  assert.ok(result.driftPx <= 1, JSON.stringify(result));
  return result;
}

async function receipts(page) {
  return page.evaluate(async () => {
    const { patch, snap } = window.__preview;
    const tools = Array.from({ length: 500 }, (_, i) => ({ kind: 'tool', key: `receipt-${i}`, label: 'Run',
      activity: 'verify', target: `cargo test case_${i}`, state: 'succeeded', check: true,
      changedPaths: [], images: [], facts: [], output: { caption: 'result', text: `case_${i} ... ok` } }));
    const renderMs = await window.renderTime(() => patch({ entriesFrom: 0, entriesTail: [snap.entries[0], ...tools,
      { ...snap.entries[1], text: 'Checks done' }], turnFiles: {} }),
      () => document.querySelector('[data-run="1"] .work-line') && document.querySelector('[data-entry="501"]'));
    const foldedNodes = document.querySelectorAll('.transcript *').length;
    const run = document.querySelector('[data-run="1"]');
    const expandMs = await window.renderTime(() => run.querySelector('.work-line').click(),
      () => run.querySelector('.calls'));
    const groups = [...run.querySelectorAll('.routine[aria-expanded="false"]')];
    const revealMs = groups.length ? await window.renderTime(() => groups.forEach(group => group.click()),
      () => run.querySelectorAll('[data-tool]').length === tools.length) : 0;
    const visibleCalls = run.querySelectorAll('[data-tool]').length;
    if (visibleCalls !== tools.length) throw new Error(`Expected ${tools.length} receipts, got ${visibleCalls}`);
    return { renderMs, foldedNodes, expandMs, revealMs, visibleCalls, expandedNodes: document.querySelectorAll('.transcript *').length };
  });
}

async function rich(page) {
  const result = await page.evaluate(async () => {
    const { patch, snap } = window.__preview;
    const table = '| Left | Right |\n|---|---|\n' + `| ${'x'.repeat(200)} | abc |\n`.repeat(200);
    const code = '```text\n' + ('x'.repeat(250) + '\n').repeat(500) + '```';
    const cards = Array.from({ length: 6 }, (_, i) => '```dial-app\n' + JSON.stringify({
      kind: 'compare', title: `Choice ${i}`, tabs: [{ label: 'A', text: 'First' }, { label: 'B', text: 'Second' }],
    }) + '\n```');
    const text = [code, table, ...cards].join('\n\n');
    const renderMs = await window.renderTime(() => patch({ entriesFrom: 0, entriesTail: [snap.entries[0], { ...snap.entries[1], text }] }),
      () => document.querySelector('.prose pre') && document.querySelector('.prose table') && document.querySelectorAll('.mini-app.kind-compare').length === cards.length);
    const view = document.querySelector('.transcript .scroller');
    return { renderMs, overflowPx: view.scrollWidth - view.clientWidth, nodes: view.querySelectorAll('*').length };
  });
  assert.ok(result.overflowPx <= 1, JSON.stringify(result));
  return result;
}

async function switching(page) {
  await page.evaluate(() => {
    const p = window.__preview, ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
    const entries = p.snap.entries.slice(0, 2);
    ipc.invoke = (cmd, args) => {
      if (cmd === 'resume') p.snap.entries = entries.map((e, i) => ({ ...e, text: `Switch ${args.sessionId} row ${i}` }));
      return original(cmd, args);
    };
  });
  const counts = [];
  // Chromium exposes renderer counters. Sample after identical round trips, outside latency measurements.
  const cdp = name === 'chromium' ? await page.context().newCDPSession(page) : null;
  const resources = [];
  if (cdp) await cdp.send('Performance.enable');
  for (let i = 0; i < 12; i++) {
    const before = await page.evaluate(() => window.__preview.snap.sessionId);
    await page.locator('.sidebar .session:not(.collab-session):not(.selected)').first().press('Enter');
    await page.waitForFunction(previous => {
      const { sessionId } = window.__preview.snap;
      return sessionId !== previous && document.querySelector('.k-assistant')?.textContent.includes(`Switch ${sessionId} row 1`);
    }, before);
    counts.push(await page.locator('.transcript *').count());
    if (cdp && [1, 5, 11].includes(i)) {
      // Include an idle interval so pending UI callbacks can release the previous transcript.
      await page.waitForTimeout(1200);
      const taskSeconds = async () => (await cdp.send('Performance.getMetrics')).metrics.find(m => m.name === 'TaskDuration').value;
      const start = await taskSeconds();
      await page.waitForTimeout(500);
      const idleTaskMs = 1000 * (await taskSeconds() - start);
      await cdp.send('HeapProfiler.collectGarbage');
      const { usedSize } = await cdp.send('Runtime.getHeapUsage');
      const { nodes, jsEventListeners } = await cdp.send('Memory.getDOMCounters');
      resources.push({ switches: i + 1, nodes, jsEventListeners, heapBytes: usedSize, idleTaskMs });
    }
  }
  // Compare the same session after warmup. Live DOM size is not a heap measurement.
  return { counts, growth: counts.at(-1) - counts[1], resources };
}

async function checkpoint(page) {
  return page.evaluate(async () => {
    const p = window.__preview, ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
    const path = 'src/bench.ts';
    ipc.invoke = (cmd, args) => {
      if (cmd === 'engine_call' && args.method === 'checkpoint_diff') {
        const { turn, path } = args.params;
        return Promise.resolve({ path, turn, token: 'fixture', safe_restore: false, diff: `@@ -1 +1 @@\n-old ${turn} ${path}\n+new\n` });
      }
      return original(cmd, args);
    };
    const entries = [7, 8].flatMap(turn => [p.snap.entries[0], { kind: 'tool', key: `edit-${turn}`, label: 'Edit',
      activity: 'edit', target: path, state: 'succeeded', changedPaths: [path], images: [], facts: [] }, p.snap.entries[1]]);
    const receipt = checkpoint_turn => ({ paths: [path], changeset: { outcome: 'completed', checkpoint_turn,
      summary: {}, contract: {}, checks: [], groups: [] } });
    await window.renderTime(() => p.patch({ entries, turnFiles: { 0: receipt(7), 3: receipt(8) } }),
      () => document.querySelectorAll('.turn-summary .file-pill').length === 2);
    const openMs = await window.renderTime(() => document.querySelector('.turn-summary .file-pill').click(),
      () => document.querySelector('aside.inspector')?.innerText.includes(`-old 7 ${path}`));
    return { openMs };
  });
}

async function decisions(page) {
  const result = await page.evaluate(async () => {
    const { patch, snap } = window.__preview;
    const ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
    ipc.invoke = (cmd, args) => cmd === 'engine_call' && args.method === 'evidence' && args.params.action === 'turns'
      ? Promise.resolve({ session_id: snap.sessionId, turns: [{ id: 'done', outcome: 'stopped' }] }) : original(cmd, args);
    await window.renderTime(() => patch({ historyLoading: true, connection: { ...snap.connection, state: 'live' } }),
      () => !document.querySelector('.recorded'));
    const evidenceMs = await window.renderTime(() => patch({ historyLoading: false }),
      () => {
        // Recorded results open from a turn's Details.
        const what = [...document.querySelectorAll('.turn-summary .what')].at(-1);
        if (what?.getAttribute('aria-expanded') === 'false') what.click();
        if (!document.querySelector('.recorded')) what?.closest('.turn-summary').querySelector('.results')?.click();
        return document.querySelector('.recorded summary')?.innerText.includes('stopped');
      });
    const input = document.querySelector('textarea[data-prompt]');
    input.focus();
    const approvalMs = await window.renderTime(() => patch({ turnRunning: true, approvals: [{ approvalId: 'bench',
      tool: 'monitor', summary: 'Watch site.log for runtime errors.' }] }), () => document.querySelector('.approval .deny'));
    return { evidenceMs, approvalMs, promptRetainedFocus: document.activeElement === input };
  });
  assert.ok(result.promptRetainedFocus, 'incoming approval stole focus');
  const deny = page.locator('.approval .deny');
  await deny.focus();
  await page.evaluate(() => window.__preview.stream(500));
  assert.ok(await deny.evaluate(el => el === document.activeElement), 'approval lost focus');
  assert.ok(!await page.evaluate(() => window.__preview.calls.includes('approve')), 'focus must not decide');
  return result;
}

const server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
let browser;
try {
  await server.listen();
  const url = `http://127.0.0.1:${server.httpServer.address().port}/dev/ui-preview.html?state=idle`;
  browser = await engine.launch();
  for (const run of [history, streaming, handoff, receipts, rich, switching, checkpoint, decisions]) {
    const page = await browser.newPage({ viewport: { width: run === rich ? 420 : 1280, height: 800 }, reducedMotion: run === handoff ? 'no-preference' : 'reduce' });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    page.setDefaultTimeout(15000);
    try {
      assert.ok((await page.goto(url)).ok());
      await page.locator('.k-assistant .prose').first().waitFor();
      await page.evaluate(async () => {
        await document.fonts.ready;
        // Measure patch delivery through one frame after the expected DOM change.
        window.renderTime = async (start, ready) => {
          const begin = performance.now();
          start();
          do {
            await new Promise(requestAnimationFrame);
            if (performance.now() - begin > 10000) throw new Error(`Render timeout: ${ready}`);
          } while (!ready());
          await new Promise(requestAnimationFrame);
          return performance.now() - begin;
        };
      });
      const result = await run(page);
      assert.deepEqual(errors, []);
      console.log(JSON.stringify({ browser: name, scenario: run.name, ...result }));
    } finally { await page.close(); }
  }
} finally {
  try { await browser?.close(); } finally { await server.close(); }
}
