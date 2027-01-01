import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview as openPreview } from './transcript-preview.mjs';

const preview = t => openPreview(t, { viewport: { width: 460, height: 740 } });

test(`${browserName}: selection research appends only the chosen code to an editable draft`, async t => {
  const page = await preview(t);
  await page.evaluate(() => window.__preview.patch({ turnRunning: false, entriesFrom: 0, entriesTail: [
    { kind: 'user', text: 'Private question', images: 0 },
    { kind: 'assistant', text: 'Private context\n\n```\nconst answer = 42;\n```', reasoning: '', streaming: false },
  ] }));
  const draft = page.locator('.composer textarea');
  await draft.fill('Keep this');
  await page.locator('.scroller').focus();
  const code = page.locator('.k-assistant code');
  await code.waitFor();
  // Allow the initial jump to live to settle; scrolling dismisses the toolbar.
  await page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  await code.evaluate(el => {
    getSelection().selectAllChildren(el);
    el.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
  });
  const actions = page.getByRole('group', { name: 'Selection actions' });
  await actions.waitFor();
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  assert.ok(await actions.getByRole('button', { name: 'Explore' }).evaluate(el => el === document.activeElement));
  await page.keyboard.press('Tab');
  await page.keyboard.press('Enter');
  await actions.waitFor({ state: 'hidden' });
  assert.ok(await draft.evaluate(el => el === document.activeElement));
  const text = await draft.inputValue();
  assert.match(text, /^Keep this\n\n> const answer = 42;\n\n.+/);
  assert.doesNotMatch(text, /Private question|Private context/);
});

test(`${browserName}: selecting the live reply survives streaming, completion and history rollover`, async t => {
  const page = await preview(t);
  await page.evaluate(() => window.__preview.patch({ turnRunning: true, entriesFrom: 0, entriesTail: [
    ...Array.from({ length: 80 }, (_, i) => ({ kind: 'user', text: `Question ${i}`, images: 0 })),
    { kind: 'assistant', text: 'Reading', reasoning: '', streaming: true },
  ] }));
  const view = page.locator('.scroller');
  const line = view.locator('[data-entry="80"] .prose p');
  await line.waitFor();
  // Let the initial scroll to live settle before selecting; scrolling dismisses Quote.
  await page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  await line.evaluate(el => {
    const range = document.createRange();
    range.selectNodeContents(el);
    window.getSelection().removeAllRanges();
    window.getSelection().addRange(range);
    el.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
  });
  const bar = page.locator('.quote-pop');
  await bar.waitFor();
  assert.ok(await bar.evaluate(el => {
    const r = el.getBoundingClientRect();
    return r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight;
  }));
  const jump = view.getByRole('button', { name: 'Jump to the latest message' });
  await jump.evaluate(el => Promise.all(el.getAnimations().map(animation => animation.finished)));
  // One button, centred above the composer that floats over the transcript.
  assert.ok(await jump.evaluate(el => {
    const button = el.getBoundingClientRect();
    const column = document.querySelector('.transcript').getBoundingClientRect();
    return el.parentElement.children.length === 1
      && Math.abs((button.left + button.right) - (column.left + column.right)) <= 2;
  }));
  assert.ok(await jump.evaluate(el => el.getBoundingClientRect().bottom <= document.querySelector('.composer').getBoundingClientRect().top));
  await page.evaluate(() => window.__preview.patch({ entriesFrom: 80, entriesTail: [
    { kind: 'assistant', text: '**Reading** now', reasoning: '', streaming: true },
  ], plan: [{ text: 'Streaming plan update', status: 'in_progress' }] }));
  await view.getByText('Streaming plan update', { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => getSelection().toString()), 'Reading');
  await page.evaluate(() => window.__preview.patch({ turnRunning: false, entriesFrom: 80, entriesTail: [
    { kind: 'assistant', text: '**Reading** now', reasoning: '', streaming: false },
    ...Array.from({ length: 100 }, (_, i) => ({ kind: 'user', text: `Later ${i}`, images: 0 })),
  ] }));
  await view.locator('.newer-history').waitFor({ state: 'attached' });
  assert.equal(await page.evaluate(() => getSelection().toString()), 'Reading');
  await page.evaluate(() => getSelection().removeAllRanges());
  await line.locator('strong').waitFor();
  await view.getByRole('button', { name: 'Jump to the latest message' }).click();
  await view.getByText('Later 99', { exact: true }).waitFor();
});

test(`${browserName}: selected text stays put when the chat grows and then the turn ends`, async t => {
  const page = await preview(t);
  const turn = (running, extra = []) => page.evaluate(([running, extra]) => window.__preview.patch({
    turnRunning: running, entriesFrom: 0, entriesTail: [
      ...Array.from({ length: 30 }, (_, i) => ({ kind: 'user', text: `Question ${i}`, images: 0 })),
      { kind: 'assistant', text: 'Selected line', reasoning: '', streaming: running }, ...extra,
    ],
  }), [running, extra]);
  const later = Array.from({ length: 6 }, (_, i) => ({ kind: 'user', text: `Later ${i}`, images: 0 }));
  await turn(true);
  const view = page.locator('.scroller'), line = view.locator('[data-entry="30"] .prose p');
  await line.waitFor();
  await line.evaluate(el => getSelection().selectAllChildren(el));
  await turn(true, later);
  await view.getByText('Later 5', { exact: true }).waitFor();
  // Read near the new end, where a shorter column would clamp the scroll position.
  await view.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const top = () => line.evaluate(el => el.getBoundingClientRect().top);
  const before = await top();
  await turn(false, later.slice(0, 3));
  await view.getByText('Later 5', { exact: true }).waitFor({ state: 'detached' });
  assert.ok(Math.abs(await top() - before) <= 1, `moved ${await top() - before}px`);
  await page.evaluate(() => getSelection().removeAllRanges());
  await page.waitForFunction(() => !document.querySelector('.scroller > .column').style.minHeight);
});

test(`${browserName}: selected text stays put when the prompt box gets shorter`, async t => {
  const page = await preview(t);
  await page.evaluate(() => window.__preview.patch({ turnRunning: false, entriesFrom: 0, entriesTail: [
    ...Array.from({ length: 30 }, (_, i) => ({ kind: 'user', text: `Question ${i}`, images: 0 })),
    { kind: 'assistant', text: 'Selected line', reasoning: '', streaming: false },
  ] }));
  const view = page.locator('.scroller'), line = view.locator('[data-entry="30"] .prose p');
  await line.waitFor();
  const padding = () => view.evaluate(el => parseFloat(getComputedStyle(el).paddingBottom));
  const resize = height => page.locator('.composer').evaluate((el, height) => { el.style.minHeight = height; }, height);
  const settle = () => page.evaluate(() => new Promise(resolve => setTimeout(resolve, 300)));
  const short = await padding();
  await resize(`${short + 80}px`);
  await settle();
  assert.ok(await padding() > short, 'the chat reserves room for the taller prompt box');
  await view.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await settle();
  await line.evaluate(el => getSelection().selectAllChildren(el));
  await settle();
  const top = () => line.evaluate(el => el.getBoundingClientRect().top);
  const before = await top();
  await resize('');
  await settle();
  assert.ok(Math.abs(await top() - before) <= 1, `moved ${await top() - before}px`);
  await page.evaluate(() => getSelection().removeAllRanges());
  await settle();
  assert.equal(await padding(), short);
});

test(`${browserName}: a unique transcript jump is consumed, saves reading position and keeps the outline bounded`, async t => {
  const page = await preview(t);
  const find = await page.evaluate(async () => {
    const { ui } = await import('/src/ui.ts');
    const p = window.__preview;
    p.patch({ entriesFrom: 0, entriesTail: Array.from({ length: 800 }, (_, i) => ({ kind: 'user', text: `Question ${i}`, images: 0 })) });
    ui.transcriptJump = { root: p.snap.workspace.root, session_id: p.snap.sessionId, role: 'user', preview: 'Question 50' };
    return p.snap.platform === 'macos' ? 'Meta+f' : 'Control+f';
  });
  await page.locator('[data-entry="50"].current-match').waitFor();
  assert.equal(await page.evaluate(async () => (await import('/src/ui.ts')).ui.transcriptJump), null);
  await page.waitForFunction(() => localStorage.getItem('dial.files.reading.v1'));
  await page.keyboard.press(find);
  const outline = page.getByLabel('Jump to a request');
  await outline.waitFor();
  assert.ok(await outline.locator('option').count() < 50);
  await outline.selectOption('799');
  await page.locator('[data-entry="799"]').waitFor();
  await outline.selectOption('0');
  await page.locator('[data-entry="0"]').waitFor();
});

test(`${browserName}: a shortened file name opens the file, or asks which one`, async t => {
  const page = await preview(t);
  await page.evaluate(() => {
    window.__preview.boardFiles = { 'src/server/quota.rs': 'one\ntwo\nthree', 'src/a/mod.rs': 'a', 'src/b/mod.rs': 'b' };
    window.__preview.patch({ turnRunning: false, entries: [{ kind: 'user', text: 'Where?' },
      { kind: 'assistant', text: 'In `quota.rs:2` and `mod.rs`.', reasoning: '', streaming: false }] });
  });
  const opened = () => page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); return [ui.filePath, ui.fileLines?.start ?? null]; });
  await page.getByRole('link', { name: 'mod.rs', exact: true }).press('Enter');
  await page.getByRole('menuitem', { name: 'src/b/mod.rs' }).click();
  assert.deepEqual(await opened(), ['src/b/mod.rs', null]);
  await page.evaluate(async () => { (await import('/src/ui.ts')).ui.inspectorOpen = false; });
  await page.getByRole('link', { name: 'quota.rs:2' }).click();
  await page.waitForFunction(async () => (await import('/src/ui.ts')).ui.filePath === 'src/server/quota.rs');
  assert.deepEqual(await opened(), ['src/server/quota.rs', 2]);
});

test(`${browserName}: related topics jump beyond the outline page and keep keyboard focus`, async t => {
  const page = await preview(t);
  const find = await page.evaluate(() => {
    window.__preview.patch({ entriesFrom: 0, entriesTail: [
      '## Parser diagnostics\nReproduce errors', ...Array(80).fill('Next'), 'Fix parser recovery',
    ].map(text => ({ kind: 'user', text, images: 0 })) });
    return window.__preview.snap.platform === 'macos' ? 'Meta+f' : 'Control+f';
  });
  await page.locator('[data-entry="81"]').waitFor();
  await page.keyboard.press(find);
  const outline = page.getByLabel('Jump to a request');
  await outline.selectOption('81');
  const related = page.getByRole('navigation', { name: 'Related requests' });
  await related.getByRole('button', { name: /Parser diagnostics/ }).press('Enter');
  await page.locator('[data-entry="0"]').waitFor();
  assert.equal(await outline.inputValue(), '0');
  assert.ok(await outline.evaluate(el => el === document.activeElement));
  await page.getByLabel('Find in chat', { exact: true }).fill('parser');
  assert.equal(await related.count(), 0);
});

test(`${browserName}: older summaries reveal the recorded results panel outside the history window`, async t => {
  const page = await preview(t);
  await page.evaluate(() => {
    const p = window.__preview;
    p.snap = { ...p.snap, entries: [
      { kind: 'user', text: 'Update', images: 0 },
      { kind: 'assistant', text: 'Updated.', reasoning: '', streaming: false },
      ...Array.from({ length: 150 }, (_, i) => ({ kind: 'user', text: `Next ${i}`, images: 0 })),
    ], turnFiles: { 0: { paths: ['example.ts'], incomplete: null } } };
  });
  const view = page.locator('.scroller');
  await view.locator('[data-entry="151"]').waitFor();
  await view.evaluate(el => { el.scrollTop = 0; });
  await view.locator('[data-entry="80"]').waitFor();
  await view.evaluate(el => { el.scrollTop = 0; });
  await view.locator('[data-entry="40"]').waitFor();
  await view.evaluate(el => { el.scrollTop = 0; });
  await view.locator('.turn-summary .what').click();
  await view.getByRole('button', { name: /Recorded results/ }).click();
  await view.locator('.recorded[open] summary').first().waitFor();
  assert.equal(await view.locator('[data-entry="0"]').count(), 0);
  assert.ok(await view.locator('.recorded').evaluate(el => el.contains(document.activeElement)));
});

test(`${browserName}: wide tables expose keyboard scrolling only while clipped`, async t => {
  const page = await openPreview(t, { viewport: { width: 360, height: 720 } });
  const text = '### Migration results\n\n| Target | Duration | Status | Version |\n|---|---|---|---|\n| staging | 18 seconds | complete | 2.3.4 |\n\n[Source](src/missing.ts#L12) · [Blocked](javascript:void(0))';
  await page.evaluate(text => window.__preview.patch({ turnRunning: false, entries: [
    { kind: 'user', text: 'Summarize the release', images: 0 },
    { kind: 'assistant', text, reasoning: '', streaming: false },
  ] }), text);
  const table = page.locator('.prose table');
  await table.waitFor();
  await page.evaluate(() => document.fonts.ready);
  assert.ok(await table.evaluate(el => el.scrollWidth > el.clientWidth));
  assert.equal(await table.evaluate(el => el.tabIndex), 0);
  assert.equal(await page.locator('.prose a').count(), 1);
  assert.equal(await page.getByRole('link', { name: 'Source' }).getAttribute('href'), 'src/missing.ts#L12');
  await table.press('ArrowRight');
  await page.locator('.prose table.more-start.more-end').waitFor();
  assert.ok(await table.evaluate(el => el.scrollLeft > 0 && el === document.activeElement));
  await table.evaluate(el => { el.scrollLeft = el.scrollWidth; });
  await page.locator('.prose table.more-start:not(.more-end)').waitFor();
  await page.setViewportSize({ width: 1280, height: 720 });
  await page.waitForFunction(() => document.querySelector('.prose table')?.tabIndex === -1);
  assert.ok(await table.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
});

test(`${browserName}: growing tables keep the focused scroller and completed rows`, async t => {
  const page = await openPreview(t, { viewport: { width: 360, height: 720 } });
  const update = tail => page.evaluate(tail => window.__preview.patch({ turnRunning: true, entries: [
    { kind: 'user', text: 'Compare releases', images: 0 },
    { kind: 'assistant', streaming: true, reasoning: '', text:
      '| Target | Duration | Status | Version |\n|---|---|---|---|\n| staging | 18 seconds | complete | 2.3.4 |\n' + tail },
  ] }), tail);
  await update('| prod | 1');
  const table = page.locator('.prose table');
  const first = await table.locator('tbody tr').first().elementHandle();
  await table.focus();
  await table.evaluate(el => { el.scrollLeft = 80; });
  await update('| prod | 12 seconds | ready | 2.3.4 |\n| dev | 5 seconds | testing | 2.3.5 |');
  await table.getByText('testing').waitFor();
  assert.deepEqual(await table.locator('tbody tr td:first-child').allTextContents(), ['staging', 'prod', 'dev']);
  assert.ok(await table.evaluate((el, row) => el === document.activeElement && el.scrollLeft === 80 && el.contains(row), first));
});

test(`${browserName}: completing a code fence preserves horizontal position, focus and copied source`, async t => {
  const page = await openPreview(t, { viewport: { width: 360, height: 720 } });
  const code = 'const message = "' + 'a < b && c > d; '.repeat(8) + '";\n  log(message);';
  const update = (source, streaming) => page.evaluate(({ source, streaming }) => window.__preview.patch({
    turnRunning: streaming, entries: [
      { kind: 'user', text: 'Show code', images: 0 },
      { kind: 'assistant', text: '```ts\n' + source + (streaming ? '' : '\n```'), reasoning: '', streaming },
    ],
  }), { source, streaming });
  await update(code.split('\n')[0], true);
  const pre = page.locator('.prose pre');
  await pre.focus();
  assert.equal(await pre.evaluate(el => { el.scrollLeft = 170; return el.scrollLeft; }), 170);
  await update(code, true);
  await pre.getByText(/log\(message\)/).waitFor();
  assert.ok(await pre.evaluate(el => el.scrollLeft === 170 && el === document.activeElement));
  const bounds = await pre.boundingBox();
  await page.mouse.move(bounds.x + 25, bounds.y + 20);
  await page.mouse.down();
  await page.mouse.move(bounds.x + 120, bounds.y + 20, { steps: 8 });
  await page.mouse.up();
  const selected = await page.evaluate(() => getSelection().toString());
  assert.ok(selected.length > 0);
  await update(code, false);
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.equal(await page.evaluate(() => getSelection().toString()), selected);
  await page.evaluate(() => getSelection().removeAllRanges());
  await page.locator('.prose pre.shiki').waitFor();
  assert.equal(await pre.evaluate(el => el.scrollLeft), 170);
  assert.ok(await pre.evaluate(el => el === document.activeElement));
  await page.keyboard.press('ArrowLeft');
  assert.ok(await pre.evaluate(el => el.scrollLeft < 170 && el.scrollLeft > 0));
  assert.ok(await pre.evaluate(el => el === document.activeElement));
  await page.evaluate(() => {
    Object.defineProperty(navigator, 'clipboard', { value: {
      writeText: async text => { window.copiedSource = text; },
    } });
  });
  await page.locator('.prose [data-copy]').press('Enter');
  assert.equal(await page.evaluate(() => window.copiedSource), code);
  await update('const other = "' + 'unrelated '.repeat(12) + '";', false);
  assert.equal(await pre.evaluate(el => el.scrollLeft), 0);
});

test(`${browserName}: a failed citation opens at the requested line and Back returns to its link`, async t => {
  const page = await openPreview(t, { viewport: { width: 360, height: 720 } });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals;
    const invoke = ipc.invoke.bind(ipc);
    ipc.invoke = (cmd, args) => cmd === 'read_file' && args.path === 'src/missing.ts'
      ? Promise.reject('Missing example file') : invoke(cmd, args);
    window.__preview.patch({ turnRunning: false, entries: [
      { kind: 'user', text: 'Explain the migration', images: 0 },
      { kind: 'assistant', text: '[Source](src/missing.ts#L12)', reasoning: '', streaming: false },
    ] });
  });
  const source = page.getByRole('link', { name: 'Source' });
  await source.press('Enter');
  await page.getByText('Missing example file', { exact: true }).waitFor();
  await page.getByText('line 12', { exact: true }).waitFor();
  await page.getByRole('button', { name: 'Back', exact: true }).press('Enter');
  await page.getByText('Missing example file', { exact: true }).waitFor({ state: 'hidden' });
  assert.ok(await source.evaluate(el => el === document.activeElement));
});

test(`${browserName}: skipped work never becomes the next step and a question pauses progress`, async t => {
  const page = await openPreview(t, { viewport: { width: 320, height: 720 } });
  const plan = [
    { status: 'skipped', text: 'Dry run' },
    { status: 'blocked', text: 'Release' },
    { status: 'pending', text: 'Notify' },
  ];
  await page.evaluate(() => window.__preview.patch({ turnRunning: true, waitingForBackground: true,
    turnStartedAtMs: Date.now() - 25 * 3600000, plan: [] }));
  await page.evaluate(plan => window.__preview.patch({ plan }), plan);
  const card = page.getByRole('list', { name: 'Plan' });
  const wait = page.locator('.scroller .work').filter({ hasText: 'Waiting for background work' });
  await wait.getByText('1d 1h elapsed').waitFor();
  assert.equal(await card.locator('[aria-current]').count(), 0, 'nothing pending is shown as current');
  for (const status of ['skipped', 'blocked']) {
    const label = card.getByText(`${status}:`, { exact: true });
    await label.waitFor();
    assert.ok((await label.boundingBox()).width > 10);
  }
  await page.evaluate(plan => window.__preview.patch({ plan, question: { id: 'ask', items: [
    { id: 'when', text: 'When?', options: [], multi: false, recommended: null },
  ] } }), [...plan.slice(0, 2), { status: 'in_progress', text: 'Notify' }]);
  await page.locator('.card.question').waitFor();
  assert.equal(await page.locator('.scroller [data-o="now"], .scroller [data-s="now"], .scroller .working').count(), 0);
  await page.locator('.send-group').getByRole('button', { name: /Stop/ }).click({ trial: true });
  await page.evaluate(() => window.__preview.patch({ question: null }));
  await wait.getByText('1d 1h elapsed').waitFor();
  await page.evaluate(() => window.__preview.patch({ turnRunning: false }));
  await card.waitFor({ state: 'detached' });
  assert.equal(await wait.count(), 0);
});

test(`${browserName}: finding coordination rows reveals full senders and distinguishes notices from messages`, async t => {
  const page = await openPreview(t, { viewport: { width: 320, height: 720 } });
  const sources = ['live', 'peerNotice', 'workerNotice', 'journal'];
  const find = await page.evaluate(sources => {
    const p = window.__preview;
    p.patch({ entries: [
      { kind: 'user', text: 'Report', images: 0 },
      ...sources.flatMap((source, i) => [
        { kind: 'received', source, sender: `coordinator-with-long-identifier-${i}`, text: `Update ${i}` },
        { kind: 'assistant', text: `Answer ${i}`, reasoning: '', streaming: false },
      ]),
      ...Array.from({ length: 250 }, (_, i) => ({ kind: 'user', text: `Later ${i}`, images: 0 })),
    ] });
    return p.snap.platform === 'macos' ? 'Meta+f' : 'Control+f';
  }, sources);
  await page.keyboard.press(find);
  const search = page.getByRole('textbox', { name: 'Find in chat' });
  const count = text => page.locator('.match-count').filter({ hasText: text }).waitFor();
  await search.fill('absent');
  await count('No matches');
  await search.fill('Update 3');
  await count('1 of 1');
  await search.fill('Update');
  await count('1 of 4');
  for (const [i, noun] of ['message', 'notice', 'preview', 'message'].entries()) {
    const row = page.locator('.received.open').filter({ hasText: `Update ${i}` });
    await row.getByRole('button', { name: `Copy ${noun}` }).waitFor();
    assert.ok(await row.locator('.sender').evaluate(el => el.scrollWidth <= el.clientWidth + 1));
    assert.equal(await row.locator('.find-current').innerText(), 'Update');
    await search.press('Enter');
  }
  await search.press('Escape');
  await page.getByRole('button', { name: 'Jump to the latest message' }).click();
  await page.getByText('Later 249', { exact: true }).waitFor();
  assert.equal(await page.locator('.received').count(), 0);
});
