import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const KINDS = {
  'work line': '.k-work .work-line',
  'tool call': '.k-run .call [data-tool] .head, .k-run .call .head',
  'grouped calls': '.calls > .routine',
  reasoning: '.reasoning > .thinking',
  'received message': '.received > .head',
  'turn receipts': '.turn-summary button.what',
  'turn checks': '.turn-summary button.checks',
  'changed files': '.files > button.file[aria-expanded]',
  'long prompt': '.bubble .more',
  'answer section': '.section-toggle',
  'long notice': '.k-notice summary',
  'diagram source': '.reply-diagram summary',
};

async function demo(t, reducedMotion = 'no-preference') {
  const page = await preview(t, { state: 'demo&expand=0&settled&theme=dark', ready: '.turn-summary .files .file',
    viewport: { width: 1200, height: 1000 }, reducedMotion });
  // The demo chat has no grouped calls, message, long file list, long prompt, long notice or plan.
  await page.evaluate(() => {
    const { snap, patch } = window.__preview;
    const read = snap.entries.find(entry => entry.kind === 'tool' && entry.activity === 'read' && entry.state === 'succeeded');
    const edit = snap.entries.find(entry => entry.kind === 'tool' && entry.changedPaths.length);
    const call = (i, extra) => ({ ...read, key: `motion-${i}`, batch: undefined, outcome: undefined, changedPaths: [], images: [], ...extra });
    patch({
      plan: [{ status: 'completed', text: 'Read' }, { status: 'in_progress', text: 'Write' }, { status: 'pending', text: 'Test' }],
      turnRunning: true,
      entries: [
        ...snap.entries,
        { kind: 'user', text: 'Rename it everywhere', images: 0 },
        { ...edit, key: 'motion-edit', batch: undefined, lineCounts: [], changedPaths: ['a.rs', 'b.rs', 'c.rs', 'd.rs', 'e.rs', 'f.rs'].map(name => `src/server/middleware/rate_limiting/${name}`) },
        { kind: 'assistant', text: 'Renamed.', reasoning: '', streaming: false },
        { kind: 'user', text: Array.from({ length: 60 }, (_, i) => `Line ${i} of a long prompt`).join('\n'), images: 0 },
        { kind: 'notice', message: `Setup needs attention\n${Array.from({ length: 12 }, (_, i) => `Detail ${i} about what to do next`).join('\n')}` },
        { kind: 'received', source: 'live', sender: 'coordinator', text: 'One\nTwo\nThree\nFour' },
        { kind: 'assistant', text: 'Next.', reasoning: '', streaming: false },
        // The plan call starts the current step, so the reads after it are grouped beside it.
        call(3, { activity: 'plan', title: 'Plan', target: '4 steps' }), call(0), call(1), call(2),
        { kind: 'assistant', text: 'Done.', reasoning: '', streaming: false },
      ],
    });
  });
  // Calls, groups and received messages only exist inside open work.
  await page.getByText('Done.', { exact: true }).last().waitFor();
  await page.evaluate(() => document.querySelectorAll('.k-work .work-line[aria-expanded="false"]').forEach(line => line.click()));
  await page.locator('.received').first().waitFor();
  await page.waitForTimeout(700);
  return page;
}

/** Click, then record the transcript's height and the control's position on every frame. */
const record = control => control.evaluate(async el => {
  const scroller = el.closest('.scroller');
  const top = el.getBoundingClientRect().top;
  const heights = [scroller.scrollHeight];
  let drift = 0;
  el.click();
  const until = performance.now() + 700;
  while (performance.now() < until) {
    await new Promise(requestAnimationFrame);
    // Let the timeline's own frame callback run first.
    await Promise.resolve();
    heights.push(scroller.scrollHeight);
    if (scroller.scrollTop > 0 && scroller.scrollTop + scroller.clientHeight < scroller.scrollHeight - 2) {
      drift = Math.max(drift, Math.abs(el.getBoundingClientRect().top - top));
    }
  }
  return { change: heights.at(-1) - heights[0], between: new Set(heights.slice(1).filter(h => h !== heights[0] && h !== heights.at(-1))).size,
    settled: drift, left: scroller.querySelectorAll('[data-closing], .revealing').length };
});

async function control(page, selector) {
  const found = page.locator('.scroller').locator(selector).filter({ visible: true }).last();
  await found.evaluate(el => el.scrollIntoView({ block: 'center' }));
  await page.waitForTimeout(200);
  return found.elementHandle();
}

test(`${browserName}: everything that opens in the transcript also closes through intermediate heights`, async t => {
  const page = await demo(t);
  for (const [name, selector] of Object.entries(KINDS)) await t.test(name, async () => {
    const el = await control(page, selector);
    // Details also closes the work above it, which the fixture opened separately.
    if (name === 'turn receipts') { await record(el); await record(el); }
    const first = await record(el);
    const second = await record(el);
    assert.ok(Math.abs(first.change) > 4, `changes height: ${JSON.stringify(first)}`);
    for (const pass of [first, second]) {
      assert.ok(pass.between >= 3, `moves rather than jumps: ${JSON.stringify([first, second])}`);
      assert.equal(pass.left, 0, 'leaves no motion state behind');
    }
    assert.ok(Math.abs(first.change + second.change) <= 2, `returns to where it began: ${JSON.stringify([first, second])}`);
  });
});

test(`${browserName}: the clicked summary stays put while the calls above it open`, async t => {
  const page = await demo(t);
  const el = await page.locator('.turn-summary button.what').first().elementHandle();
  await el.evaluate(node => node.scrollIntoView({ block: 'center' }));
  await page.waitForTimeout(200);
  const before = await el.evaluate(node => node.getBoundingClientRect().top);
  for (let i = 0; i < 2; i++) {
    await record(el);
    assert.ok(Math.abs(await el.evaluate(node => node.getBoundingClientRect().top) - before) <= 1.5);
  }
});

test(`${browserName}: a row opened just above the prompt box brings its content into view`, async t => {
  const page = await demo(t);
  for (const name of ['reasoning', 'diagram source', 'turn receipts']) await t.test(name, async () => {
    const el = await control(page, KINDS[name]);
    const composer = () => page.locator('.composer').evaluate(node => node.getBoundingClientRect().top);
    const gap = await composer() - 40;
    await el.evaluate((node, bottom) => {
      node.closest('.scroller').scrollTop += node.getBoundingClientRect().bottom - bottom;
    }, gap);
    await page.waitForTimeout(200);
    const before = await el.evaluate(node => node.getBoundingClientRect().bottom);
    assert.ok(Math.abs(before - gap) < 2, 'starts just above the prompt box');
    const { change } = await record(el);
    const after = await el.evaluate(node => node.getBoundingClientRect().bottom);
    assert.ok(await composer() - after >= Math.min(change, 100), JSON.stringify({ before, after, change }));
    await record(el);
  });
});

test(`${browserName}: reversing part-way ends in the right state`, async t => {
  const page = await demo(t);
  for (const name of ['work line', 'reasoning', 'diagram source', 'long prompt', 'answer section']) await t.test(name, async () => {
    const el = await control(page, KINDS[name]);
    const height = () => page.locator('.scroller').first().evaluate(node => node.scrollHeight);
    const start = await height();
    await el.evaluate(async node => {
      const later = ms => new Promise(resolve => setTimeout(resolve, ms));
      node.click(); await later(90); node.click();
    });
    await page.waitForTimeout(700);
    assert.ok(Math.abs(await height() - start) <= 2);
    assert.equal(await page.locator('.scroller [data-closing]').count(), 0);
  });
});

test(`${browserName}: reduced motion changes height in one step`, async t => {
  const page = await demo(t, 'reduce');
  for (const name of ['work line', 'reasoning', 'diagram source', 'long prompt', 'answer section']) await t.test(name, async () => {
    const el = await control(page, KINDS[name]);
    for (let i = 0; i < 2; i++) assert.equal((await record(el)).between, 0);
  });
});

test(`${browserName}: an explore card fits its diagram and lays its hotspots on the nodes`, async t => {
  const page = await demo(t, 'reduce');
  const stage = page.locator('.stage').filter({ has: page.locator('.hotspot') }).first();
  await stage.scrollIntoViewIfNeeded();
  const fit = await stage.evaluate(el => {
    const image = [...el.querySelectorAll('img')].find(img => img.offsetParent);
    const view = el.parentElement;
    const style = getComputedStyle(view);
    const [, width, height] = /width="([\d.]+)" height="([\d.]+)"/.exec(decodeURIComponent(image.src));
    return { natural: [image.naturalWidth, image.naturalHeight], drawn: [Number(width), Number(height)],
      padding: [style.paddingTop, style.paddingBottom], spare: view.clientHeight - el.offsetHeight };
  });
  // A fractional size is truncated by WebKit, which shifts the picture under its hotspots.
  assert.deepEqual(fit.natural, fit.drawn);
  assert.equal(fit.padding[0], fit.padding[1], 'the transcript\'s own bottom padding must not reach the card');
  assert.ok(fit.spare < 48, JSON.stringify(fit));
});
