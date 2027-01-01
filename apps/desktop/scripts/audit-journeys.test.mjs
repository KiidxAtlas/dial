import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const sends = page => page.evaluate(() => window.__preview.calls.filter(cmd => cmd === 'send_prompt').length);

async function journey(t, width) {
  const page = await preview(t, { viewport: { width, height: 720 }, ready: 'textarea[data-prompt]' });
  const command = await page.evaluate(() => /mac/i.test(navigator.platform) ? 'Meta' : 'Control');
  const prompt = page.locator('textarea[data-prompt]');
  const keys = page.keyboard;
  await keys.press(`${command}+l`);
  await page.locator('textarea[data-prompt]:focus').waitFor();
  async function search(query) {
    await keys.press(`${command}+p`);
    await page.locator('input[role=combobox]:focus').waitFor();
    await keys.type(query);
  }
  return { page, prompt, keys, search };
}

test(`${browserName}: keyboard only — return from an empty file search, reference source and send once`, async t => {
  const { page, prompt, keys, search } = await journey(t, 400);
  await keys.type('Explain ');
  await search('missing.rs');
  await page.getByRole('status').filter({ hasText: 'No matching files' }).waitFor();
  await keys.press('Escape');
  await page.locator('textarea[data-prompt]:focus').waitFor();
  assert.equal(await prompt.inputValue(), 'Explain ');

  await keys.type('@src');
  const selected = page.locator('.composer .file-row.active');
  await selected.filter({ hasText: 'src/main.cpp' }).waitFor();
  await keys.press('ArrowDown');
  await selected.filter({ hasText: 'src/blink.py' }).waitFor();
  await keys.press('Tab');
  assert.equal(await prompt.inputValue(), 'Explain `src/blink.py` ');
  await keys.type('first.');
  await keys.press('Shift+Enter');
  await keys.type('Then suggest tests.');
  const text = 'Explain `src/blink.py` first.\nThen suggest tests.';
  assert.equal(await prompt.inputValue(), text);
  assert.equal(await sends(page), 0);
  await keys.press('Enter');
  await page.locator('.send-group .stop').waitFor();
  const sent = page.locator('.k-user .user-text').filter({ hasText: 'Then suggest tests.' });
  await sent.waitFor();
  assert.equal(await page.evaluate(() => window.__preview.snap.entries.findLast(e => e.kind === 'user').text), text);
  assert.equal(await sent.getByRole('button', { name: 'Open src/blink.py', exact: true }).textContent(), 'src/blink.py');
  assert.equal(await sent.textContent(), 'Explain src/blink.py first.\nThen suggest tests.');
  assert.equal(await prompt.inputValue(), '');
  assert.equal(await sends(page), 1);
});

test(`${browserName}: coding — recover a refused save across file switches without losing a chat draft`, async t => {
  const { page, prompt, keys, search } = await journey(t, 1280);
  const draft = 'Review my LED change';
  await keys.type(draft);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.writes = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'write_file') {
        window.writes.push(args.path);
        if (window.writes.length === 1) throw new Error('Preview write refused');
      }
      return invoke(cmd, args);
    };
  });
  async function open(path) {
    await search(path);
    await page.getByRole('option', { name: path }).waitFor();
    await keys.press('Enter');
    await page.getByRole('dialog', { name: 'Quick-open project file' }).waitFor({ state: 'hidden' });
  }
  const path = 'src/blink.py';
  await open(path);
  const edit = page.getByRole('button', { name: `Click to edit ${path}` });
  await edit.click();
  const editor = page.getByRole('textbox', { name: `Edit ${path}` });
  const original = await editor.inputValue();
  const changed = original.replace('led.toggle()', 'led.on()');
  assert.notEqual(changed, original);
  await editor.fill(changed);
  await editor.press('Control+s');
  await page.getByText('Preview write refused', { exact: false }).first().waitFor();
  assert.equal(await editor.inputValue(), changed);
  assert.equal(await page.evaluate(path => window.__preview.boardFiles[path], path), original);

  await open('src/main.cpp');
  await page.getByRole('button', { name: 'Click to edit src/main.cpp' }).waitFor();
  assert.equal(await editor.count(), 0);
  await open(path);
  assert.equal(await editor.inputValue(), changed);
  assert.deepEqual(await page.evaluate(() => window.writes), [path]);
  await editor.press('Control+s');
  await edit.waitFor();
  assert.deepEqual(await page.evaluate(() => window.writes), [path, path]);
  assert.equal(await page.evaluate(path => window.__preview.boardFiles[path], path), changed);
  assert.equal(await prompt.inputValue(), draft);
  assert.equal(await sends(page), 0);
});

test(`${browserName}: research — inspect a source and diagram, then edit a suggested follow-up before sending`, async t => {
  const { page, prompt, keys } = await journey(t, 400);
  await keys.type('Explain rate limiting with a source');
  await keys.press('Enter');
  await page.locator('.send-group .stop').waitFor();
  const ask = 'What happens on a retry?';
  const card = {
    kind: 'explore', title: 'Request path', diagram: 'flowchart TD\n A[Client] --> B[Limiter]',
    nodes: { A: { title: 'Client', text: 'Sends a request.' }, B: { title: 'Limiter', text: 'Checks for a token.' } },
    followUps: [{ label: 'Retry policy', ask }],
  };
  const text = ['A rate-limited request may receive **429**. See [RFC 6585](https://www.rfc-editor.org/rfc/rfc6585#section-4).',
    '| Tokens | Action |\n| --- | --- |\n| 0 | Reject |\n| 1 | Accept |',
    '```dial-app\n' + JSON.stringify(card) + '\n```'].join('\n\n');
  await page.evaluate(text => {
    const p = window.__preview;
    p.patch({ turnRunning: false, entriesFrom: p.snap.entries.length, entriesTail: [
      { kind: 'assistant', text, streaming: false, reasoning: '' },
    ] });
  }, text);
  const reply = page.locator('.k-assistant').last();
  const source = reply.getByRole('link', { name: 'RFC 6585' });
  assert.equal(await source.getAttribute('href'), 'https://www.rfc-editor.org/rfc/rfc6585#section-4');
  assert.deepEqual(await reply.locator('tbody tr').first().locator('td').allTextContents(), ['0', 'Reject']);
  const region = reply.getByRole('region', { name: 'Request path' });
  await region.getByRole('button', { name: 'Explore Limiter', exact: true }).press('Enter');
  await region.getByText('Checks for a token.', { exact: true }).waitFor();
  await region.getByRole('button', { name: 'Retry policy' }).press('Enter');
  await page.locator('textarea[data-prompt]:focus').waitFor();
  assert.equal(await prompt.inputValue(), ask);
  assert.equal(await sends(page), 1);
  await keys.type(' Include timing.');
  await keys.press('Enter');
  await page.locator('.k-user .user-text').filter({ hasText: `${ask} Include timing.` }).waitFor();
  assert.equal(await sends(page), 2);
});

test(`${browserName}: everyday coding — approve a batch, then review the edit and its passed check`, async t => {
  const page = await preview(t, { state: 'approvals', viewport: { width: 1280, height: 800 }, ready: '.card.approval' });
  const calls = cmd => page.evaluate(cmd => window.__preview.calls.filter(c => c === cmd).length, cmd);
  const pending = await page.evaluate(() => window.__preview.snap.approvals.length);
  await page.getByRole('button', { name: `Allow all ${pending} once`, exact: true }).press('Enter');
  await page.locator('.card.approval').waitFor({ state: 'hidden' });
  assert.equal(await page.evaluate(() => window.__preview.snap.approvals.length), 0);
  assert.equal(await calls('approve'), pending);

  const path = 'src/server/limiter.rs';
  const tool = { kind: 'tool', tone: 'tools', retryKey: null, progress: null, input: null, lineCounts: [], images: [], facts: [], spoken: null, batch: 0 };
  // The turn ends: the fixture's in-flight call is replaced by this turn's recorded edit and check.
  await page.evaluate(tail => {
    const p = window.__preview;
    p.patch({ turnRunning: false, entries: [...p.snap.entries.filter(e => e.state !== 'running'), ...tail] });
  }, [
    { ...tool, key: 'tool:j2-edit', label: 'Edit', activity: 'edit', target: path, check: false, state: 'succeeded', outcome: null,
      output: { caption: 'diff', text: '+pub fn retry_after() {}' }, changedPaths: [path] },
    { ...tool, key: 'tool:j2-check', label: 'Run', activity: 'verify', target: 'cargo test -p server limiter', check: true,
      state: 'succeeded', outcome: 'checkPassed', output: { caption: 'output', text: 'test result: ok. 12 passed' }, changedPaths: [] },
    { kind: 'assistant', text: 'The limiter test passes.', streaming: false, reasoning: '' },
  ]);
  const chat = page.locator('.scroller');
  await chat.getByText('The limiter test passes.').waitFor();
  const run = chat.locator('.row.k-work').last();
  await run.locator('.work-line').press('Enter');
  await run.getByText('12 tests passed', { exact: true }).waitFor();
  assert.doesNotMatch(await run.innerText(), /Verifying|remaining/);
  const summary = chat.locator('.head').filter({ has: page.getByRole('button', { name: 'Review changes' }) }).last();
  await summary.getByText(/1 check passed/).waitFor();
  await summary.getByRole('button', { name: 'Review changes' }).press('Enter');
  await page.locator('aside.inspector').getByText(path, { exact: false }).first().waitFor();
  assert.equal(await calls('send_prompt'), 0);
});

test(`${browserName}: long-running — leave a chat waiting on a question, then return and answer it`, async t => {
  const page = await preview(t, { state: 'question', viewport: { width: 1280, height: 800 }, ready: '.card.question' });
  // As the engine does, each chat keeps its own question and transcript while another is on screen.
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    const parked = new Map();
    window.answers = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'answer_question') window.answers.push(args.answers);
      if (cmd !== 'resume') return invoke(cmd, args);
      const { snap } = window.__preview;
      parked.set(snap.sessionId, { question: snap.question, entries: snap.entries, turnRunning: snap.turnRunning });
      const result = await invoke(cmd, args);
      window.__preview.patch(parked.get(args.sessionId) ?? { question: null, entries: [], turnRunning: false });
      return result;
    };
  });
  const prompt = page.locator('textarea[data-prompt]');
  const sessions = page.getByRole('navigation', { name: 'Chats' });
  const waiting = sessions.getByRole('button', { name: /^Rate limiting for the public API, (Has a question for you|Waiting for you)(, Draft)?$/ });
  const draft = 'Afterwards, tag v0.5';
  await prompt.fill(draft);
  await sessions.getByRole('button', { name: 'Fix flaky websocket reconnect test', exact: true }).click();
  await page.locator('.card.question').waitFor({ state: 'hidden' });
  assert.equal(await prompt.inputValue(), '');
  await waiting.waitFor();

  await waiting.click();
  const card = page.locator('.card.question');
  await card.waitFor();
  assert.equal(await prompt.inputValue(), draft);
  await card.getByRole('radio', { name: /^upstream/ }).check();
  await card.getByRole('button', { name: 'Next', exact: true }).press('Enter');
  await card.getByRole('heading', { name: 'Anything else once the branch is up?' }).waitFor();
  const finish = card.getByRole('button', { name: /^(Send|Submit|Answer|Done)/ });
  await finish.first().press('Enter');
  await card.waitFor({ state: 'hidden' });
  const answers = await page.evaluate(() => window.answers);
  assert.equal(answers.length, 1);
  assert.match(JSON.stringify(answers[0]), /upstream/);
  assert.doesNotMatch(JSON.stringify(answers[0]), /origin/);
  assert.equal(await prompt.inputValue(), draft);
  assert.equal(await page.evaluate(() => window.__preview.calls.filter(c => c === 'send_prompt').length), 0);
});

test(`${browserName}: reviewing history — find an early turn and keep the reading position after closing Find`, async t => {
  const page = await preview(t, { state: 'idle&turns=30', viewport: { width: 1000, height: 720 } });
  const command = await page.evaluate(() => /mac/i.test(navigator.platform) ? 'Meta' : 'Control');
  await page.locator('.k-user').first().waitFor();
  const query = '27. ';
  await page.keyboard.press(`${command}+f`);
  const find = page.getByRole('textbox', { name: 'Find in chat' });
  await find.waitFor();
  await find.fill(query);
  await page.locator('.match-count').filter({ hasText: '1 of 1' }).waitFor();
  const current = page.locator('.find-current');
  await current.waitFor();
  const row = page.locator('.k-user').filter({ has: current });
  const inView = () => row.evaluate(el => {
    const box = el.getBoundingClientRect(), view = el.closest('.scroller').getBoundingClientRect();
    return box.bottom > view.top && box.top < view.bottom ? Math.round(box.top) : null;
  });
  const before = await inView();
  assert.notEqual(before, null, 'match is scrolled into view');
  assert.match(await row.locator('.user-text').innerText(), /^27\. /);
  await find.press('Escape');
  await find.waitFor({ state: 'hidden' });
  // Rows above may relayout a frame after the bar closes; the transcript holds the match in place.
  const reread = page.locator('.k-user').filter({ has: page.locator('.user-text', { hasText: /^27\. / }) });
  await page.waitForFunction(([el, top]) => Math.abs(el.getBoundingClientRect().top - top) <= 2, [await reread.elementHandle(), before], { timeout: 1000 })
    .catch(() => {});
  await page.waitForTimeout(350);
  const after = await reread.evaluate(el => Math.round(el.getBoundingClientRect().top));
  assert.ok(Math.abs(after - before) <= 2, `reading position moved from ${before} to ${after}`);
  assert.equal(await page.locator('.find-current').count(), 0);
});

test(`${browserName}: recovery — an engine outage, a provider failure and Retry never resend or lose the draft`, async t => {
  const page = await preview(t, { state: 'idle', viewport: { width: 1000, height: 720 } });
  const attempts = () => page.evaluate(() => window.__preview.calls.filter(cmd => ['send_prompt', 'retry_turn'].includes(cmd)));
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    const live = window.__preview.snap.connection;
    ipc.invoke = async (cmd, args) => {
      const result = await invoke(cmd, args);
      if (cmd === 'reconnect') window.__preview.patch({ connection: live });
      return result;
    };
  });
  const prompt = page.locator('textarea[data-prompt]');
  const draft = 'Summarise the limiter change';
  await prompt.fill(draft);
  await page.evaluate(() => window.__preview.patch({ connection: { state: 'failed', problem: 'other', error: 'dial rpc exited with status 1' } }));
  const banner = page.locator('.disconnect');
  await banner.getByRole('button', { name: 'Reconnect' }).press('Enter');
  await banner.waitFor({ state: 'hidden' });
  assert.equal(await prompt.inputValue(), draft);
  assert.deepEqual(await attempts(), [], 'reconnecting never sends the draft');

  await prompt.press('Enter');
  await page.locator('.send-group .stop').waitFor();
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ turnRunning: false, entriesFrom: p.snap.entries.length, entriesTail: [
      { kind: 'assistant', reasoning: '', text: 'Partial summary', streaming: false, abandoned: true },
      { kind: 'error', message: 'Provider offline: connection refused' },
    ] });
  });
  const chat = page.locator('.scroller');
  await chat.getByRole('button', { name: 'Try again', exact: true }).press('Enter');
  await page.locator('.send-group .stop').waitFor();
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ turnRunning: false, entriesFrom: p.snap.entries.length, entriesTail: [
      { kind: 'assistant', reasoning: '', text: 'The limiter returns 429 with Retry-After.', streaming: false },
    ] });
  });
  await chat.getByText('The limiter returns 429 with Retry-After.').waitFor();
  assert.equal(await chat.getByRole('button', { name: 'Try again', exact: true }).count(), 0);
  assert.deepEqual(await attempts(), ['send_prompt', 'retry_turn']);
  assert.equal(await chat.locator('.k-user .user-text').filter({ hasText: draft }).count(), 1);
  assert.equal(await prompt.inputValue(), '');
});

test(`${browserName}: first-time user — open a recent project, choose a model, then hold a two-message chat`, async t => {
  const page = await preview(t, { state: 'empty', viewport: { width: 1280, height: 800 }, ready: 'textarea[data-prompt]' });
  // The engine's replies to opening a folder and choosing a model arrive as snapshots, as they do live.
  await page.evaluate(() => {
    const preview = window.__preview, ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    const { workspace } = preview.snap;
    window.chosen = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'open_workspace') {
        setTimeout(() => preview.patch({ workspace: { ...workspace, root: args.path, display: '~/code/site', name: 'site' } }), 30);
        return null;
      }
      if (cmd === 'set_model') {
        window.chosen.push(`${args.provider}/${args.modelId}`);
        const model = preview.snap.models.find(m => m.provider === args.provider && m.modelId === args.modelId);
        setTimeout(() => preview.patch({ model }), 30);
      }
      return invoke(cmd, args);
    };
    preview.patch({ workspace: null, model: null, sessions: [] });
  });
  const welcome = page.locator('.welcome');
  await welcome.getByRole('heading', { name: 'Welcome to Dial' }).waitFor();
  await welcome.getByRole('button', { name: 'site ~/code/site', exact: true }).press('Enter');
  await welcome.waitFor({ state: 'detached' });

  const setup = page.getByRole('region', { name: 'Finish setup' });
  await setup.getByRole('button', { name: 'Choose a model' }).press('Enter');
  const picker = page.getByRole('dialog', { name: 'Choose a model' });
  const search = picker.getByRole('textbox', { name: 'Search models' });
  await search.fill('Opus 4.1');
  await picker.getByRole('button', { name: /^Claude Opus 4\.1 Anthropic/ }).waitFor();
  await search.press('Enter');
  await picker.waitFor({ state: 'hidden' });
  await setup.waitFor({ state: 'detached' });
  assert.deepEqual(await page.evaluate(() => window.chosen), ['anthropic/claude-opus-4-1']);

  const prompt = page.locator('textarea[data-prompt]');
  const messages = ['What does this project do?', 'Where are its tests?'];
  for (const [i, text] of messages.entries()) {
    await prompt.fill(text);
    await prompt.press('Enter');
    await page.locator('.k-user .user-text').filter({ hasText: text }).waitFor();
    const reply = ['It serves a small public API.', 'They live under tests/.'][i];
    await page.evaluate(text => {
      const p = window.__preview;
      p.patch({ turnRunning: false, entriesFrom: p.snap.entries.length, entriesTail: [{ kind: 'assistant', text, streaming: false, reasoning: '' }] });
    }, reply);
    await page.locator('.k-assistant .prose').filter({ hasText: reply }).waitFor();
  }
  assert.deepEqual(await page.locator('.k-user .user-text').allTextContents(), messages);
  assert.equal(await sends(page), 2);
  assert.equal(await page.getByRole('region', { name: 'Finish setup' }).count(), 0);
});

test(`${browserName}: debugging — a passing rerun does not hide an independent failure until it is fixed`, async t => {
  const page = await preview(t, { state: 'idle', viewport: { width: 1280, height: 800 } });
  const check = (key, target, state, outcome) => ({
    kind: 'tool', key, activity: 'verify', label: 'Verify', target, retryKey: target, state, outcome, tone: 'tools',
    progress: null, input: null, output: { caption: 'result', text: outcome === 'checkFailed' ? `${target}: FAILED` : `${target}: ok` },
    lineCounts: [], images: [], facts: [], spoken: null, batch: 0, changedPaths: [], check: true,
  });
  const turn = (text, calls, answer) => page.evaluate(([text, calls, answer]) => {
    const p = window.__preview;
    p.patch({ turnRunning: false, entriesFrom: p.snap.entries.length, entriesTail: [
      { kind: 'user', text, images: 0 }, ...calls, { kind: 'assistant', text: answer, streaming: false, reasoning: '' },
    ] });
  }, [text, calls, answer]);
  await turn('Why do the limiter tests fail?', [
    check('d1', 'unit', 'failed', 'checkFailed'),
    check('d2', 'lint', 'failed', 'checkFailed'),
    check('d3', 'unit', 'succeeded', 'checkPassed'),
  ], 'The clock fix makes unit pass; lint still fails.');
  const chat = page.locator('.scroller');
  await chat.getByText('The clock fix makes unit pass; lint still fails.').waitFor();
  const firstRun = await chat.locator('.row.k-work').last().innerText();
  assert.match(firstRun, /failed/i, 'the unresolved lint failure stays visible');
  const summaries = chat.locator('.head').filter({ hasText: /\d+ checks?\b/ });
  const firstSummary = await summaries.last().innerText();
  // The passing unit rerun supersedes unit's earlier failure; only lint is still failed.
  assert.match(firstSummary, /\b2 checks: 1 failed, 1 passed\b/, firstSummary);

  await turn('Fix lint too.', [check('d4', 'lint', 'succeeded', 'checkPassed')], 'Lint passes now.');
  await chat.getByText('Lint passes now.').waitFor();
  const secondSummary = await summaries.last().innerText();
  assert.match(secondSummary, /1 check passed/, secondSummary);
  assert.doesNotMatch(secondSummary, /failed/);
  // The later fix does not rewrite the earlier turn's record.
  assert.match(await summaries.nth(-2).innerText(), /failed/);
});

test(`${browserName}: multitasking — switching chats keeps a running shell, the browser page and each chat's draft`, async t => {
  const page = await preview(t, { state: 'idle', viewport: { width: 1440, height: 800 } });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.shell = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'terminal_open') { window.shell.push('open'); return 1; }
      if (cmd === 'terminal_close') { window.shell.push('close'); return; }
      if (cmd === 'terminal_resize' || cmd === 'terminal_write') return;
      return invoke(cmd, args);
    };
  });
  const button = name => page.getByRole('button', { name, exact: true });
  const toggle = button('Plan and changes');
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.click();
  const panel = page.locator('aside.inspector');
  const running = panel.getByRole('status').filter({ hasText: 'Shell: Running' });
  await button('Browser').press('Enter');
  const address = panel.getByRole('textbox', { name: 'Address' });
  await address.fill('localhost:3000');
  await address.press('Enter');
  await button('Terminal').press('Enter');
  await running.waitFor();

  const prompt = page.locator('textarea[data-prompt]');
  const sessions = page.getByRole('navigation', { name: 'Chats' });
  await prompt.fill('Draft for the limiter chat');
  await sessions.getByRole('button', { name: 'Fix flaky websocket reconnect test', exact: true }).click();
  await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-2');
  assert.equal(await prompt.inputValue(), '');
  await running.waitFor();
  await prompt.fill('Draft for the websocket chat');
  await button('Browser').press('Enter');
  assert.equal(await address.inputValue(), 'localhost:3000');

  await sessions.getByRole('button', { name: /^Rate limiting for the public API/ }).click();
  await page.waitForFunction(() => window.__preview.snap.sessionId === 'preview-session');
  assert.equal(await prompt.inputValue(), 'Draft for the limiter chat');
  await button('Terminal').press('Enter');
  await running.waitFor();
  assert.deepEqual(await page.evaluate(() => window.shell), ['open'], 'switching chats never closes or reopens the shell');
  assert.equal(await sends(page), 0);
});

test(`${browserName}: automation — save a routine, then open the chat its last scheduled run produced`, async t => {
  const page = await preview(t, { state: 'idle', viewport: { width: 1280, height: 800 }, ready: '.sidebar .routines-row' });
  await page.locator('.sidebar .routines-row').press('Enter');
  const dialog = page.getByRole('dialog', { name: 'Routines', exact: true });
  await dialog.getByRole('switch', { name: 'Run routines' }).waitFor();
  await dialog.getByRole('button', { name: 'New routine' }).press('Enter');
  await dialog.getByRole('textbox', { name: 'What should Dial do?' }).fill('Summarise yesterday’s failed CI runs.');
  await dialog.locator('input[type=time]').fill('07:45');
  await dialog.getByRole('button', { name: 'Weekdays', exact: true }).click();
  await dialog.getByRole('status').filter({ hasText: /7:45/ }).waitFor();
  await dialog.getByRole('button', { name: 'Save routine' }).press('Enter');
  const saved = dialog.locator('section[aria-label="Saved routines"]');
  // Saving asks for consent to what will run unattended, and with which access.
  const consent = page.getByRole('alertdialog', { name: 'Save routine' }).or(page.getByRole('dialog', { name: 'Save routine' }));
  await consent.getByText(/read-only|read and search|Summarise yesterday/i).first().waitFor();
  await consent.getByRole('button', { name: 'Save routine', exact: true }).press('Enter');
  await consent.waitFor({ state: 'hidden' });
  const created = saved.locator('li.card').filter({ hasText: /Summarise yesterday/ });
  await created.waitFor();
  assert.ok(await created.getByRole('button', { name: 'View', exact: true }).isDisabled(), 'a routine that never ran has no chat');

  const briefing = saved.locator('li.card').filter({ hasText: /Read my email/ });
  await briefing.getByRole('button', { name: 'View', exact: true }).press('Enter');
  await dialog.waitFor({ state: 'hidden' });
  await page.waitForFunction(() => window.__preview.snap.sessionId === 'briefing-run');
  assert.equal(await page.evaluate(() => window.__preview.snap.title), 'Morning briefing');
  assert.equal(await sends(page), 0);
});

test(`${browserName}: recovery with a partial write — a turn that edited a file and then failed keeps the edit visible through Retry`, async t => {
  const page = await preview(t, { state: 'idle', viewport: { width: 1440, height: 900 } });
  const edit = (key, text) => ({ kind: 'tool', key, label: 'Edit', activity: 'edit', target: 'src/server/quota.rs', tone: 'edit', check: false,
    state: 'succeeded', outcome: null, retryKey: null, progress: null, input: null, output: { caption: 'result', text }, changedPaths: ['src/server/quota.rs'],
    lineCounts: [], images: [], facts: [], spoken: null, batch: 0 });
  const quota = revision => ({ path: '/Users/demo/code/app/src/server/quota.rs', dir: 'src/server/', name: 'quota.rs', revision });
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.fill('Add a per-tenant quota');
  await prompt.press('Enter');
  await page.locator('.send-group .stop').waitFor();
  // The engine wrote one file, then the provider dropped the connection.
  await page.evaluate(([e, c]) => {
    const p = window.__preview;
    p.patch({ turnRunning: false, changes: [...p.snap.changes, c], entriesFrom: p.snap.entries.length, entriesTail: [
      e, { kind: 'error', message: 'Provider offline: connection refused' }] });
  }, [edit('tool:q1', 'Created src/server/quota.rs (+40)'), quota(1)]);
  const chat = page.locator('.scroller');
  const retry = chat.getByRole('button', { name: 'Try again', exact: true });
  await retry.waitFor();
  // The write happened: the transcript and Changes both say so before any retry.
  await chat.getByText('Provider offline: connection refused').waitFor();
  await chat.locator('.work-line').last().press('Enter');
  await chat.locator('.tool').filter({ hasText: 'quota.rs' }).first().waitFor();
  assert.ok(await chat.locator('.tool').filter({ hasText: 'quota.rs' }).count() >= 1, 'the completed edit stays in the failed turn');
  await page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.inspectorOpen = true; ui.inspectorTab = 'changes'; });
  const changes = page.locator('aside.inspector');
  await changes.getByText('quota.rs', { exact: true }).first().waitFor();
  await retry.press('Enter');
  await page.locator('.send-group .stop').waitFor();
  await page.evaluate(([e, c]) => {
    const p = window.__preview;
    p.patch({ turnRunning: false, changes: p.snap.changes.map(x => x.name === 'quota.rs' ? c : x), entriesFrom: p.snap.entries.length, entriesTail: [
      e, { kind: 'assistant', reasoning: '', text: 'Added the quota check after the limiter.', streaming: false }] });
  }, [edit('tool:q2', 'Edited src/server/quota.rs (+12 −3)'), quota(2)]);
  await chat.getByText('Added the quota check after the limiter.').waitFor();
  assert.equal(await retry.count(), 0, 'Retry retires once the turn succeeds');
  // One file, changed twice: listed once, and the earlier write is not hidden as if undone.
  assert.equal(await changes.getByText('quota.rs', { exact: true }).count(), 1);
  for (const line of await chat.locator('.work-line[aria-expanded=false]').elementHandles()) await line.press('Enter');
  await chat.locator('.tool').filter({ hasText: 'quota.rs' }).nth(1).waitFor();
  assert.ok(await chat.locator('.tool').filter({ hasText: 'quota.rs' }).count() >= 2, 'both writes remain in the history');
  assert.deepEqual(await page.evaluate(() => window.__preview.calls.filter(cmd => ['send_prompt', 'retry_turn'].includes(cmd))), ['send_prompt', 'retry_turn']);
});
