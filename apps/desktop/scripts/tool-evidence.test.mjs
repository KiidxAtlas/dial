import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName as name, preview } from './transcript-preview.mjs';
import inventory from '../dev/audit/surfaces.json' with { type: 'json' };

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
  await first.locator('.head').press('Enter');
  await first.locator('.details').waitFor();
  assert.equal(await page.locator('.k-run [data-tool="second"]').count(), 0);
  await disclosure.press('Enter');
  await first.locator('.details').waitFor({ state: 'hidden' });
  await page.locator('.turn-summary .file-pill').last().click();
  const inspector = page.locator('aside.inspector');
  await inspector.getByText('-old 8 src/local.txt', { exact: true }).waitFor();
  await page.locator('.k-work .work-line').first().press('Enter');
  await first.locator('.head').press('Enter');
  await first.locator('.details').waitFor();
  await first.locator('.tool-actions .mono').press('Enter');
  await inspector.getByText('-old 7 src/local.txt', { exact: true }).waitFor();
});

test(`${name}: search evidence uses safe links and keeps the full receipt keyboard reachable`, async t => {
  const page = await preview(t, { viewport: { width: 460, height: 780 } });
  await page.evaluate(() => {
    const state = window.__preview;
    state.snap = { ...state.snap, entriesFrom: 0, turnRunning: false, entries: [
      { kind: 'user', text: 'Find the guide', images: 0 },
      { kind: 'tool', key: 'web', activity: 'webSearch', label: 'Search the web', state: 'succeeded',
        target: 'guide', changedPaths: [], images: [], facts: [], output: { caption: 'result', text: 'Full receipt' },
        search: { provider: 'exa', cached: true, intent: 'docs', results: [
          { title: 'Guide', url: 'https://example.org/docs', snippet: '[2026-02-15] Migration guide' },
          { title: '<img src=x>', url: 'javascript:alert(1)', snippet: 'a'.repeat(250) },
        ] } },
      { kind: 'assistant', text: 'See the guide.', reasoning: '', streaming: false },
    ] };
  });
  await page.locator('.k-work .work-line').press('Enter');
  const row = page.locator('.k-run [data-tool="web"]');
  await row.getByText('1 source · Exa · Cached · docs').waitFor();
  await row.locator('.head').press('Enter');
  await row.getByText('[2026-02-15] Migration guide').waitFor();
  await row.getByText('<img src=x>').waitFor();
  await row.getByText('Powered by Exa').waitFor();
  assert.equal(await row.locator('.sources img').count(), 0);
  const link = row.getByRole('link');
  assert.equal(await link.getAttribute('href'), 'https://example.org/docs');
  assert.ok(await row.evaluate(el => el.scrollWidth <= el.clientWidth));
  const tab = name === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
  await link.press(tab);
  for (const title of ['Verify', 'Follow…', 'Keep as a Type']) {
    const action = row.getByRole('button', { name: title, exact: true });
    assert.ok(await action.evaluate(el => el === document.activeElement));
    await action.press(tab);
  }
  const summary = row.getByText('Full search output');
  assert.ok(await summary.evaluate(el => el === document.activeElement));
  await summary.press('Enter');
  await row.getByText('Full receipt').waitFor();
});

test(`${name}: answers surface sources without inline links and verify without sending the draft`, async t => {
  const page = await preview(t, { viewport: { width: 390, height: 780 } });
  await page.evaluate(() => {
    const state = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.sentResearch = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'send_prompt') return invoke(cmd, args);
      window.sentResearch.push(args.text);
      return {};
    };
    state.snap = { ...state.snap, turnRunning: false, entries: [
      { kind: 'user', text: 'Find the guide', images: 0 },
      { kind: 'tool', key: 'web', activity: 'webSearch', label: 'Search the web', state: 'succeeded',
        target: 'guide', changedPaths: [], images: [], facts: [],
        search: { provider: 'exa', results: [{ url: 'https://example.org/docs', title: 'Guide', snippet: 'Example' }] } },
      { kind: 'assistant', text: 'No inline links.', reasoning: '', streaming: false },
    ] };
  });
  const composer = page.locator('textarea[data-prompt]');
  await composer.fill('Leave this alone');
  const row = page.locator('.answer-sources');
  await row.getByRole('link', { name: 'example.org' }).waitFor();
  await row.locator('summary').press('Enter');
  await row.getByRole('button', { name: 'Verify' }).click();
  await page.waitForFunction(() => window.sentResearch.length === 1);
  const sent = await page.evaluate(() => window.sentResearch);
  assert.equal(sent.length, 1);
  assert.match(sent[0], /Verify.*\n\["guide"\]$/);
  assert.doesNotMatch(sent[0], /Leave this alone/);
  assert.equal(await composer.inputValue(), 'Leave this alone');
});

test(`${name}: a pinned citation drafts only its own claim and snippet without sending`, async t => {
  const page = await preview(t, { viewport: { width: 460, height: 780 } });
  await page.evaluate(() => {
    const state = window.__preview;
    state.snap = { ...state.snap, turnRunning: false, entries: [
      { kind: 'user', text: 'What changed?', images: 0 },
      { kind: 'tool', key: 'web', activity: 'webSearch', label: 'Search the web', state: 'succeeded',
        target: 'guide', changedPaths: [], images: [], facts: [], output: { caption: 'result', text: 'Full receipt' },
        search: { provider: 'exa', results: [{ title: 'Guide', url: 'https://example.org/docs', snippet: 'Use options.' }] } },
      { kind: 'assistant', text: 'Unrelated. The [guide](https://example.org/docs) requires **options**.\n\n[Guide](https://example.org/docs)', reasoning: '', streaming: false },
    ] };
  });
  const composer = page.locator('textarea[data-prompt]');
  await composer.fill('Existing draft');
  const pins = page.getByRole('button', { name: 'Pin source from example.org' });
  const check = page.getByRole('button', { name: 'Draft a claim check' });
  await pins.last().press('Enter');
  await page.locator('.citation').waitFor();
  assert.equal(await check.count(), 0);
  await page.keyboard.press('Escape');
  await pins.first().press('Enter');
  await check.waitFor();
  assert.ok(await check.evaluate(el => el === document.activeElement));
  await page.keyboard.press('Enter');
  const draft = await composer.inputValue();
  assert.ok(draft.startsWith('Existing draft\n\n'));
  assert.deepEqual(JSON.parse(draft.split('\n').at(-1)), {
    claim: 'The guide requires options.', url: 'https://example.org/docs', snippet: 'Use options.',
  });
  assert.equal(await page.evaluate(() => window.__preview.snap.entries.length), 3);
});

function mockLocalFile(page) {
  return page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => cmd === 'read_file' && args.path === 'local.txt'
      ? { path: args.path, text: 'one\ntwo\nthree', size: 13, truncated: false, sha256: 'a'.repeat(64) }
      : invoke(cmd, args);
  });
}

test(`${name}: citing a file under edit shows saved lines and Back preserves the draft`, async t => {
  const page = await preview(t, { viewport: { width: 1280, height: 900 }, ready: 'textarea[data-prompt]' });
  await mockLocalFile(page);
  await page.evaluate(async () => (await import('/src/workspace.ts')).showFile('local.txt'));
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
    ['jobs', 'stop', 'aborted', 'Stopped', 'failed'],
    ['verify', 'unit', 'checkFailed', 'Check failed', 'failed'],
    ['verify', 'lint', 'checkPassed', 'Check passed', 'succeeded'],
    ['verify', 'integration', 'checkReused', 'Prior pass reused', 'succeeded'],
    ['verify', 'smoke', 'checkIncomplete', 'Check not verified', 'succeeded'],
    ['verifyPlan', 'project', null, null, 'succeeded'],
    ['web', 'example.test', 'timedOut', 'Timed out', 'failed'],
    ['webSearch', 'manual', 'cancelled', 'Stopped', 'failed'],
    ['webSearch', 'reference', 'providerUnavailable', 'Provider unavailable', 'failed'],
    ['image', 'diagram', null, null, 'succeeded'],
    ['plan', 'implementation', null, null, 'succeeded'],
    ['other', 'legacy', null, 'Tool error', 'failed'],
    ['workers', 'review', null, 'Outcome unknown', 'unknown', 'Started'],
    ['ask', 'pick a file', null, null, 'succeeded'],
    ['read', 'src/c.ts', null, null, 'running'],
    ['verify', 'docs', null, null, 'running', '2 of 5 tests passed'],
  ];
  for (const [domain, index] of [['ToolActivity', 0], ['TranscriptOutcome', 2], ['ToolState', 4]]) {
    assert.deepEqual(new Set(cases.map(row => row[index]).filter(Boolean)),
      new Set(inventory.states[domain][1].split(' ')), `missing or obsolete ${domain} render case`);
  }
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
    const lines = page.locator(scope === '.activity' ? '.activity .run > .line' : '.k-work .work-line');
    await lines.first().waitFor();
    for (const line of await lines.all()) {
      if (await line.getAttribute('aria-expanded') === 'false') await line.press('Enter');
    }
    // Chat puts routine calls behind one line per run; Activity lists them all.
    const chat = scope === '.k-run';
    if (chat) for (const line of await page.locator('.k-run .routine[aria-expanded="false"]').elementHandles()) await line.press('Enter');
    for (const [i, [activity, target, outcome, badge, state]] of cases.entries()) {
      const key = `${scope}: ${activity}/${outcome ?? state}`;
      const word = badge ?? { succeeded: 'Done', running: 'Running' }[state];
      const row = page.locator(`${scope} [data-tool="case-${i}"]`);
      // The plan's steps are on screen in chat, so its updates are listed only in Activity.
      if (chat && activity === 'plan') { assert.equal(await row.count(), 0, key); continue; }
      const head = row.locator('.head');
      // WebKit skips innerText layout for offscreen transcript rows.
      await head.scrollIntoViewIfNeeded();
      // Results in chat are in plain words until opened. A question says what you answered. Rows inside the shared line name their call and target.
      const plain = chat && await row.evaluate(el => el.classList.contains('brief'));
      if (chat) assert.equal(plain, !!badge || state === 'running' || activity === 'ask', key);
      if (plain) {
        assert.equal(await head.locator('.target').count(), 0, key);
        assert.deepEqual(await head.locator('.badge').allInnerTexts(), badge && badge !== 'Check passed' ? [badge] : [], key);
        await head.press('Enter');
      }
      // The source label; ToolRow capitalizes its first letter only for display.
      assert.equal(await head.locator('.label').textContent(), activity, key);
      assert.equal(await head.locator('.target').innerText(), target, key);
      assert.equal(await head.locator('.status').getAttribute('title'), word, key);
      assert.deepEqual(await head.locator('.badge').allInnerTexts(), badge ? [badge] : [], key);
      if (!badge) assert.ok(await head.getByRole('img', { name: word, exact: true }).isVisible(), key);
      if (!plain) await head.press('Enter');
      assert.equal(await row.locator('.facts').innerText(), `Evidence ${i}`, key);
      if (state === 'unknown') assert.match(await row.locator('.details').innerText(), /Started/, key);
      assert.equal(await row.getByRole('button', { name: 'Ask about failure' }).count(), Number(state === 'failed'), key);
      await head.press('Enter');
    }
  }
});

test(`${name}: a command keeps progress steady, retires it on success and links the first error`, async t => {
  const page = await preview(t, { viewport: { width: 380, height: 760 } });
  const call = { kind: 'tool', key: 'build', label: 'Run', activity: 'run', target: 'tsc', state: 'running',
    images: [], facts: [], changedPaths: [], check: false, progress: 'Compiling' };
  const update = (...tools) => page.evaluate(entriesTail => window.__preview.patch({
    turnRunning: true, entriesFrom: 0, entriesTail,
  }), [{ kind: 'user', text: 'Compile', images: 0 }, ...tools]);
  await update(call);
  const line = page.locator('.k-work .work-line');
  const live = page.locator('.k-work .live-progress');
  await live.getByText('Compiling').waitFor();
  const bounds = await line.boundingBox();
  await update({ ...call, progress: 'Compiling ' + 'a'.repeat(200) });
  await live.getByText(/Compiling a/).waitFor();
  assert.deepEqual(await line.boundingBox(), bounds);
  await page.locator('.send-group').getByRole('button', { name: /Stop/ }).click({ trial: true });
  const passed = { ...call, state: 'succeeded', outcome: 'commandSucceeded' };
  await update(passed);
  await live.waitFor({ state: 'detached' });
  await line.press('Enter');
  const row = page.locator('.k-run [data-tool="build"]');
  await row.locator('.head').waitFor();
  assert.doesNotMatch(await row.innerText(), /Compiling/);
  await row.locator('.head').press('Enter');
  await row.getByText('Compiling').waitFor();
  await row.locator('.head').press('Enter');
  const failure = { ...call, key: 'failed', state: 'failed', outcome: 'commandFailed',
    output: { caption: 'output', text: 'warning: unused\nlocal.txt(2,4): error TS2304: missing\nerror: later' } };
  await update(failure);
  const link = page.locator('.k-run').getByRole('button', { name: 'Open local.txt:2' });
  await link.waitFor();
  assert.equal(await page.locator('.k-run .diagnostic span').innerText(), 'error TS2304: missing');
  await update(passed, failure);
  await line.waitFor();
  await mockLocalFile(page);
  await link.press('Enter');
  assert.equal(await page.locator('.viewer .line.cited').textContent(), 'two');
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
  const update = (turnRunning, ...calls) => page.evaluate(([turnRunning, entries]) => window.__preview.patch({
    turnRunning, entriesFrom: 0, entriesTail: entries,
  }), [turnRunning, [{ kind: 'user', text: 'Tests', images: 0 }, first, ...calls]]);
  await update(true);
  const line = page.locator('.k-work .work-line');
  await line.press('Enter');
  const failed = page.locator('.k-run [data-tool="first"]');
  await failed.locator('.head').press('Enter');
  const other = check('other', 'lint', 'failed', 'checkFailed');
  await update(true, other, check('again', 'unit', 'running'));
  assert.equal(await page.locator('.k-run .badge.failed').count(), 2);
  await update(false, other, check('again', 'unit', 'succeeded', 'checkPassed'));
  await failed.getByText('Check failed · Recovered').waitFor();
  assert.equal(await page.locator('.k-run .badge.failed').count(), 1);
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
  const chips = summary.locator('.file-pill');
  await chips.first().waitFor();
  assert.deepEqual(await chips.allTextContents(), ['index.tsapp+1−1', 'index.tsold+0−5', 'index.tsnew+8−0']);
  await summary.getByRole('button', { name: /Show 1 more/ }).waitFor();
  await summary.locator('.what').press('Enter');
  await summary.getByText('Some files not counted').waitFor();
  await summary.getByText('+9 −6 in 4 files').waitFor();
  assert.deepEqual(await chips.allTextContents(), ['app/index.ts+1−1', 'old/index.ts+0−5', 'new/index.ts+8−0', 'generated.txt—']);
});

test(`${name}: a shell command's row names the files that changed while it ran`, async t => {
  const page = await preview(t, { viewport: { width: 980, height: 760 } });
  await page.evaluate(() => {
    const state = window.__preview;
    const run = { kind: 'tool', key: 'script', activity: 'run', label: 'Run', target: 'python edit.py', state: 'succeeded',
      check: false, facts: [], images: [], changedPaths: ['src/a.rs', 'src/b.rs'], pathsObserved: true,
      output: { caption: 'result', text: 'ok' } };
    state.snap = { ...state.snap, turnRunning: true, turnFiles: {},
      entries: [{ kind: 'user', text: 'Update', images: 0 }, run] };
  });
  await page.locator('.k-work .work-line').press('Enter');
  const row = page.locator('[data-tool="script"]');
  await row.getByText('Changed 2 files').waitFor();
  await row.locator('.head').press('Enter');
  const files = await row.locator('.tool-actions .mono').allTextContents();
  assert.deepEqual(files.map(text => text.trim()), ['src/a.rs', 'src/b.rs']);
});

test(`${name}: the composer's model picker is a centered floating window`, async t => {
  const page = await preview(t, { viewport: { width: 1280, height: 800 } });
  const trigger = page.locator('.composer .picker .trigger');
  const picker = page.getByRole('dialog', { name: 'Choose a model' });
  for (const [width, height] of [[1280, 800], [600, 700]]) {
    await page.setViewportSize({ width, height });
    await trigger.click();
    await picker.getByRole('heading', { name: 'Choose a model' }).waitFor();
    const box = await picker.boundingBox();
    assert.ok(Math.abs(box.x + box.width / 2 - width / 2) <= 1, `centered across at ${width}: ${JSON.stringify(box)}`);
    assert.ok(Math.abs(box.y + box.height / 2 - height / 2) <= 1, `centered down at ${width}: ${JSON.stringify(box)}`);
    assert.ok(box.x >= 0 && box.y >= 0, 'fits the window');
    if (process.env.PICKER_SHOTS) await page.screenshot({ path: `.tmp/picker-${width}.png` });
    await picker.getByRole('button', { name: 'Close picker' }).click();
    await picker.waitFor({ state: 'hidden' });
  }
  await trigger.click();
  await page.mouse.click(5, 5);
  await picker.waitFor({ state: 'hidden' });
});

test(`${name}: a long-running command can move to the background, and a refusal restores the control`, async t => {
  const page = await preview(t, { viewport: { width: 480, height: 800 }, ready: 'textarea[data-prompt]' });
  await page.evaluate(() => {
    const state = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.__background = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call' || args.method !== 'background_command') return invoke(cmd, args);
      window.__background.push(args.params);
      if (window.__background.length === 1) throw new Error('No turn is active');
      return { requested: true };
    };
    const call = (key, activity) => [{ kind: 'user', text: 'Go', images: 0 }, { kind: 'tool', key, label: activity, activity,
      target: 'sleep 60', state: 'running', check: false, changedPaths: [], images: [], facts: [], progress: null, input: null, output: null }];
    window.__show = (key, activity) => { state.snap = { ...state.snap, entries: call(key, activity), turnRunning: true }; };
    window.__show('slow', 'run');
  });
  const button = page.getByRole('button', { name: 'Run in background' });
  assert.equal(await button.count(), 0, 'a command that just started shows no control');
  await button.waitFor({ timeout: 10_000 });
  await button.press('Enter');
  await page.waitForFunction(() => window.__background.length === 1);
  await button.waitFor();
  await button.press('Enter');
  const moving = page.getByRole('button', { name: 'Moving to background…' });
  await moving.waitFor();
  assert.equal(await moving.isDisabled(), true);
  await page.evaluate(() => window.__show('reading', 'read'));
  await moving.waitFor({ state: 'detached' });
  await page.waitForTimeout(5500);
  assert.equal(await button.count(), 0, 'only commands can move');
});

test(`${name}: undo under an answer restores that turn's files after one confirmation, and never overwrites later edits`, async t => {
  const page = await preview(t, { viewport: { width: 980, height: 760 } });
  await page.evaluate(() => {
    const state = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    const paths = ['src/a.ts', 'src/b.ts'];
    window.restores = [];
    window.changedAgain = true;
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call') return invoke(cmd, args);
      const { method, params } = args;
      if (method === 'evidence' && params.action === 'turns') return { session_id: state.snap.sessionId,
        turns: [{ id: 't', label: 'Update', outcome: 'complete', step_limit: false, turn: 7, files: paths, details: [] }] };
      if (method === 'checkpoint_diff') return { path: params.path, turn: params.turn, token: `token ${params.path}`,
        safe_restore: !(window.changedAgain && params.path === paths[1]), conflict: 'The file changed on disk', diff: '@@ -1 +1 @@\n-old\n+new\n' };
      if (method === 'restore_checkpoint_files') { window.restores.push(params); return {}; }
      return invoke(cmd, args);
    };
    state.patch({ historyLoading: true });
    state.snap = { ...state.snap, turnRunning: false, entries: [{ kind: 'user', text: 'Update', images: 0 },
      { kind: 'assistant', text: 'Updated.', reasoning: '', streaming: false }],
    turnFiles: { 0: { paths, incomplete: null, changeset: { outcome: 'completed', checkpoint_turn: 7, summary: {}, contract: {}, checks: [], groups: [] } } } };
  });
  await page.evaluate(() => window.__preview.patch({ historyLoading: false }));
  const undo = page.locator('.k-assistant').getByRole('button', { name: 'Undo 2 files' });
  await undo.click();
  await page.locator('.recorded').getByText(/The file changed on disk/).waitFor();
  assert.equal(await page.getByRole('dialog').count(), 0, 'a file edited since opens for review instead');
  assert.deepEqual(await page.evaluate(() => window.restores), []);

  await page.evaluate(() => { window.changedAgain = false; });
  await undo.click();
  const dialog = page.getByRole('dialog');
  await dialog.getByText(/src\/a\.ts/).waitFor();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await dialog.waitFor({ state: 'detached' });
  assert.deepEqual(await page.evaluate(() => window.restores), [], 'cancelling changes nothing');
  await undo.click();
  await dialog.getByRole('button', { name: 'Undo', exact: true }).click();
  await page.waitForFunction(() => window.restores.length === 1);
  const [restored] = await page.evaluate(() => window.restores);
  assert.equal(restored.turn, 7);
  assert.deepEqual(restored.files, [{ path: 'src/a.ts', token: 'token src/a.ts' }, { path: 'src/b.ts', token: 'token src/b.ts' }]);
});
