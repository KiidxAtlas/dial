import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName as name, preview } from './transcript-preview.mjs';

test(`${name}: turn disclosure controls single tools and their diff actions keep the owning checkpoint`, async t => {
  const page = await preview(t, { viewport: { width: 1280, height: 900 }, ready: 'textarea[data-prompt]' });
  await page.evaluate(() => {
    const state = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    const path = 'src/local.txt';
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'engine_call' && args.method === 'checkpoint_diff') {
        const { path, turn } = args.params;
        return { path, turn, token: 'local', safe_restore: true, truncated: false, diff: `@@ -1 +1 @@\n-old ${turn} ${path}\n+new\n` };
      }
      return invoke(cmd, args);
    };
    const turn = key => [
      { kind: 'user', text: 'Edit file', images: 0 },
      { kind: 'tool', key, label: 'Edit', activity: 'edit', target: path, state: 'succeeded', check: false,
        changedPaths: [path], images: [], facts: [], output: { caption: 'result', text: 'updated' } },
      { kind: 'assistant', text: 'Done.', reasoning: '', streaming: false },
    ];
    const receipt = checkpoint_turn => ({ paths: [path], incomplete: null, changeset: {
      outcome: 'completed', checkpoint_turn, summary: {}, contract: {}, checks: [], groups: [],
    } });
    state.snap = { ...state.snap, entries: [...turn('first'), ...turn('second')], turnRunning: false,
      turnFiles: { 0: receipt(7), 3: receipt(8) } };
  });
  const card = page.getByRole('region', { name: 'Turn summary' }).first();
  const first = page.locator('.k-run [data-tool="first"]');
  const disclosure = card.locator('.what');
  await disclosure.press('Enter');
  await first.locator('.details').waitFor();
  assert.equal(await page.locator('.k-run [data-tool="second"] .head').getAttribute('aria-expanded'), 'false');
  await disclosure.press('Enter');
  await first.locator('.details').waitFor({ state: 'hidden' });
  await page.locator('.k-run .file-pill').last().click();
  const inspector = page.locator('aside.inspector');
  await inspector.getByText('-old 8 src/local.txt', { exact: true }).waitFor();
  await first.locator('.head').press('Enter');
  await first.locator('.tool-actions .mono').press('Enter');
  await inspector.getByText('-old 7 src/local.txt', { exact: true }).waitFor();
});

test(`${name}: citing a file under edit shows saved lines and Back preserves the draft`, async t => {
  const page = await preview(t, { viewport: { width: 1280, height: 900 }, ready: 'textarea[data-prompt]' });
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => cmd === 'read_file' && args.path === 'local.txt'
      ? { path: args.path, text: 'one\ntwo\nthree', size: 13, truncated: false, sha256: 'a'.repeat(64) }
      : invoke(cmd, args);
    (await import('/src/workspace.ts')).showFile('local.txt');
  });
  await page.getByRole('button', { name: 'Click to edit local.txt' }).press('Enter');
  const editor = page.getByRole('textbox', { name: 'Edit local.txt' });
  await editor.fill('my unsaved changes');
  await page.evaluate(async () => (await import('/src/workspace.ts')).showFile('local.txt', { start: 2, end: 2 }));
  assert.equal(await page.locator('.viewer .line.cited').textContent(), 'two');
  await page.locator('.reader-head').getByRole('button', { name: 'Back' }).press('Enter');
  assert.equal(await editor.inputValue(), 'my unsaved changes');
});

test(`${name}: chat and Activity keep each call's state and evidence distinct`, async t => {
  const page = await preview(t, { viewport: { width: 1100, height: 820 } });
  const cases = [
    // Activity, target, outcome, visible result, state
    ['read', 'src/a.ts', 'toolError', 'Tool error', 'failed'],
    ['inspect', 'project', 'unsupportedOperation', 'Unsupported operation', 'failed'],
    ['search', 'warning', 'invalidInvocation', 'Invalid call', 'failed'],
    ['write', 'notes.md', 'blocked', 'Blocked', 'failed'],
    ['edit', 'src/b.ts', 'skipped', 'Skipped', 'failed'],
    ['run', 'grep token notes.md', 'expectedExit', 'Expected exit', 'succeeded'],
    ['run', 'echo hello', 'commandSucceeded', null, 'succeeded'],
    ['run', 'make', 'commandFailed', 'Command failed', 'failed'],
    ['jobs', 'stop', 'aborted', 'Aborted', 'failed'],
    ['verify', 'unit', 'checkFailed', 'Check failed', 'failed'],
    ['verify', 'lint', 'checkPassed', 'Check passed', 'succeeded'],
    ['verify', 'integration', 'checkReused', 'Prior pass reused', 'succeeded'],
    ['verify', 'smoke', 'checkIncomplete', 'Check not verified', 'succeeded'],
    ['verifyPlan', 'project', null, null, 'succeeded'],
    ['web', 'example.test', 'timedOut', 'Timed out', 'failed'],
    ['webSearch', 'manual', 'cancelled', 'Cancelled', 'failed'],
    ['webSearch', 'reference', 'providerUnavailable', 'Provider unavailable', 'failed'],
    ['image', 'diagram', null, null, 'succeeded'],
    ['plan', 'implementation', null, null, 'succeeded'],
    ['other', 'legacy', null, 'Tool error', 'failed'],
    ['workers', 'review', null, 'Outcome unknown', 'unknown', 'Started'],
    ['ask', 'pick a file', null, null, 'succeeded'],
    ['read', 'src/c.ts', null, null, 'running'],
    ['verify', 'docs', null, null, 'running', '2 of 5 tests passed'],
  ];
  await page.evaluate(rows => {
    const tools = rows.map(([activity, target, outcome, , state, progress], i) => ({
      kind: 'tool', key: `case-${i}`, label: activity, activity, target, outcome, state, progress,
      check: activity === 'verify', changedPaths: [], images: [], facts: [`Evidence ${i}`],
    }));
    window.__preview.patch({ turnRunning: true, entriesFrom: 0, entriesTail: [
      { kind: 'user', text: 'Inspect', images: 0 }, ...tools,
    ] });
  }, cases);
  for (const scope of ['.k-run', '.activity']) {
    if (scope === '.activity') await page.locator('.inspect').last().press('Enter');
    const lines = page.locator(`${scope} .run > .line`);
    await lines.nth(1).waitFor();
    for (const line of await lines.all()) {
      if (await line.getAttribute('aria-expanded') === 'false') await line.press('Enter');
    }
    for (const [i, [activity, target, outcome, badge, state]] of cases.entries()) {
      const key = `${scope}: ${activity}/${outcome ?? state}`;
      const row = page.locator(`${scope} [data-tool="case-${i}"]`);
      const head = row.locator('.head');
      // WebKit skips innerText layout for offscreen transcript rows.
      await head.scrollIntoViewIfNeeded();
      assert.equal(await head.locator('.label').innerText(), activity, key);
      assert.equal(await head.locator('.target').innerText(), target, key);
      assert.equal(await head.locator('.status').getAttribute('title'), badge ?? state, key);
      assert.deepEqual(await head.locator('.badge').allInnerTexts(), badge ? [badge] : [], key);
      if (!badge) assert.ok(await head.getByRole('img', { name: state }).isVisible(), key);
      await head.press('Enter');
      assert.equal(await row.locator('.facts').innerText(), `Evidence ${i}`, key);
      if (state === 'unknown') assert.match(await row.locator('.details').innerText(), /Started/, key);
      assert.equal(await row.getByRole('button', { name: 'Ask about failure' }).count(), Number(state === 'failed'), key);
      await head.press('Enter');
    }
  }
});

test(`${name}: a matching rerun retires only its failure and keeps the first receipt copyable`, async t => {
  const page = await preview(t, { viewport: { width: 380, height: 760 } });
  await page.evaluate(() => {
    Object.defineProperty(navigator, 'clipboard', { value: {
      writeText: async text => { window.copiedSource = text; },
    } });
  });
  const raw = 'trace\n'.repeat(90) + 'test suite::broken ... FAILED';
  const check = (key, retryKey, state, outcome) => ({
    kind: 'tool', key, activity: 'verify', label: 'Verify', target: retryKey, retryKey, state, outcome,
    images: [], facts: [], changedPaths: [], check: true,
  });
  const first = { ...check('first', 'unit', 'failed', 'checkFailed'), output: { caption: 'result', text: raw },
    input: { caption: 'command', text: 'echo setup\n'.repeat(60) + 'make test' } };
  const update = (...calls) => page.evaluate(entries => window.__preview.patch({
    turnRunning: true, entriesFrom: 0, entriesTail: entries,
  }), [{ kind: 'user', text: 'Tests', images: 0 }, first, ...calls]);
  await update();
  const failed = page.locator('.k-run [data-tool="first"]');
  await failed.locator('.head').press('Enter');
  const other = check('other', 'lint', 'failed', 'checkFailed');
  await update(other, check('again', 'unit', 'running'));
  const line = page.locator('.k-run .run > .line');
  await line.getByText('2 check runs failed').waitFor();
  await update(other, check('again', 'unit', 'succeeded', 'checkPassed'));
  await line.getByText('Passed on rerun').waitFor();
  assert.equal(await line.locator('.failed').innerText(), 'Check failed');
  if (await line.getAttribute('aria-expanded') === 'false') await line.press('Enter');
  assert.equal(await failed.locator('.head').getAttribute('aria-expanded'), 'true');
  await failed.getByRole('button', { name: 'Raw output' }).press('Enter');
  const output = failed.locator('.code-viewport').last();
  assert.equal(await output.evaluate(el => { el.scrollTop = 180; return el.scrollTop; }), 180);
  await failed.getByRole('button', { name: 'Highlights' }).press('Enter');
  await failed.getByRole('button', { name: 'Raw output' }).press('Enter');
  assert.equal(await output.evaluate(el => el.scrollTop), 180);
  const copies = failed.locator('[data-copy]');
  for (const [index, text] of [first.input.text, raw].entries()) {
    await copies.nth(index).press('Enter');
    assert.equal(await page.evaluate(() => window.copiedSource), text);
  }
  await line.press('Enter');
  await failed.waitFor({ state: 'hidden' });
});

test(`${name}: settling a draft distinguishes same-name shell changes and net counts`, async t => {
  const page = await preview(t, { viewport: { width: 980, height: 760 } });
  const update = running => page.evaluate(running => {
    const state = window.__preview;
    const paths = ['app/index.ts', 'old/index.ts', 'new/index.ts', 'generated.txt'];
    const edit = { kind: 'tool', key: 'draft', activity: 'edit', label: 'Edit', target: paths[0],
      state: running ? 'running' : 'succeeded', check: false, facts: [], images: [],
      editPreview: running ? '+draft' : null, changedPaths: running ? [] : [paths[0]] };
    const entries = [{ kind: 'user', text: 'Update', images: 0 }, edit];
    if (!running) entries.push({ kind: 'assistant', text: 'Done', reasoning: '', streaming: false });
    state.snap = { ...state.snap, entries, turnRunning: running, turnFiles: running ? {} : {
      0: { paths, incomplete: null, lineCounts: [
        { path: paths[0], added: 1, removed: 1 }, { path: paths[1], added: 0, removed: 5 },
        { path: paths[2], added: 8, removed: 0 },
      ] },
    } };
  }, running);
  await update(true);
  const draft = page.getByRole('region', { name: 'Draft changes, not applied' });
  await draft.getByText('+draft').waitFor();
  assert.equal(await page.locator('.file-pill').count(), 0);
  await update(false);
  await draft.waitFor({ state: 'hidden' });
  const summary = page.getByRole('region', { name: 'Turn summary' });
  await summary.getByText('Partial counts').waitFor();
  assert.match(await summary.locator('.what').textContent(), /\+9−6/);
  const chips = summary.locator('.file-pill');
  assert.deepEqual(await chips.allTextContents(), ['old/index.ts+0−5', 'new/index.ts+8−0', 'generated.txt—']);
  await summary.locator('.what').press('Enter');
  assert.deepEqual(await chips.allTextContents(), ['app/index.ts+1−1', 'old/index.ts+0−5', 'new/index.ts+8−0', 'generated.txt—']);
});
