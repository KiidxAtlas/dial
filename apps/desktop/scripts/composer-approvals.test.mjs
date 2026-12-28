import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName as name, preview } from './transcript-preview.mjs';

test(`${name}: approval keys respect focus, worker changes and outstanding decisions`, async t => {
  const page = await preview(t, { viewport: { width: 820, height: 800 }, ready: 'textarea[data-prompt]' });
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.waitFor();
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.decisions = [];
    ipc.invoke = (cmd, args) => {
      if (cmd !== 'approve') return invoke(cmd, args);
      window.decisions.push([args.approvalId, args.decision]);
      return Promise.resolve(); // Approval removal arrives in a separate snapshot.
    };
  });
  const show = async (ids, worker = 11) => {
    await page.evaluate(([ids, engineId]) => window.__preview.patch({ engineId, turnRunning: true, platform: 'linux',
      approvals: ids.map(approvalId => ({ approvalId, tool: 'monitor', summary: `Watch ${approvalId} on ${engineId}`,
        preview: { session: 'Monitor calls', project: 'Monitor calls' } })) }), [ids, worker]);
    await page.getByText(`Watch ${ids[0]} on ${worker}`, { exact: true }).first().waitFor();
  };
  const decisions = () => page.evaluate(() => window.decisions);
  const allow = page.getByRole('button', { name: 'Allow once' });
  await prompt.focus();
  await show(['start']);
  assert.ok(await prompt.evaluate(el => el === document.activeElement));
  await prompt.fill('unsent');
  await show(['a']);
  assert.ok(await prompt.evaluate(el => el === document.activeElement));
  await page.keyboard.press('Control+Backspace');
  assert.deepEqual(await decisions(), []);
  await prompt.fill('');
  await page.getByRole('button', { name: 'Always allow…' }).click();
  await page.getByRole('button', { name: 'For this project' }).waitFor();
  await show(['a'], 12);
  await page.getByRole('button', { name: 'For this project' }).waitFor({ state: 'hidden' });
  await allow.focus();
  await page.keyboard.down('Enter');
  await show(['b'], 12);
  await allow.focus();
  await page.keyboard.down('Enter');
  await page.keyboard.up('Enter');
  assert.deepEqual(await decisions(), [['a', 'allow']]);
  await page.keyboard.down('Control');
  await page.keyboard.down('Backspace');
  await show(['c', 'd'], 12);
  await page.keyboard.down('Backspace');
  await page.keyboard.up('Backspace');
  await page.keyboard.up('Control');
  assert.deepEqual(await decisions(), [['a', 'allow'], ['b', 'deny']]);
  await page.locator('.approval .waiting summary').press('Enter');
  await page.locator('.approval .waiting details[open]').waitFor();
  assert.deepEqual(await decisions(), [['a', 'allow'], ['b', 'deny']]);
  await page.getByRole('button', { name: 'Allow all 2 once' }).click();
  await show(['d'], 12);
  assert.ok(await allow.isDisabled());
  await page.keyboard.press('Control+Backspace');
  assert.deepEqual(await decisions(), [['a', 'allow'], ['b', 'deny'], ['c', 'allow'], ['d', 'allow']]);
  await show(['d'], 13);
  assert.ok(await allow.isEnabled());
});

test(`${name}: reviewing distinct grant scopes at narrow widths is not a decision`, async t => {
  const page = await preview(t, { state: 'question', viewport: { width: 360, height: 540 }, ready: '.card.question', reducedMotion: 'no-preference' });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.decisions = [];
    ipc.invoke = (cmd, args) => {
      if (cmd !== 'approve') return invoke(cmd, args);
      window.decisions.push(args.decision);
      return Promise.resolve();
    };
    window.__preview.patch({ question: null, turnRunning: true, approvals: [{ approvalId: 'watch', tool: 'monitor',
      summary: 'Watch site.log', preview: { session: 'Monitor site.log', project: 'Monitor all logs' } }] });
  });
  const card = page.getByRole('region', { name: 'Permission request' });
  const stop = page.locator('.send-group').getByRole('button', { name: /Stop/ });
  await card.waitFor();
  assert.ok(await stop.evaluate(el => el.getBoundingClientRect().bottom <= innerHeight));
  const toggle = card.getByRole('button', { name: 'Always allow…' });
  await toggle.press('Enter');
  const nextButton = name === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
  await page.keyboard.press(nextButton);
  const session = card.getByRole('button', { name: /For this chat.*Monitor site.log/ });
  assert.ok(await session.evaluate(el => document.activeElement === el));
  const project = card.getByRole('button', { name: /For this project.*Monitor all logs/ });
  await page.keyboard.press(nextButton);
  assert.ok(await project.evaluate(el => document.activeElement === el));
  assert.ok(await card.evaluate(el => el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().top >= 0));
  assert.ok(await stop.evaluate(el => el.getBoundingClientRect().bottom <= innerHeight));
  await page.keyboard.press('Escape');
  assert.ok(await toggle.evaluate(el => document.activeElement === el));
  assert.deepEqual(await page.evaluate(() => window.decisions), []);
});

test(`${name}: an approval says once whether undo covers it, apart from the request`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 640 }, ready: 'textarea[data-prompt]' });
  const card = page.getByRole('region', { name: 'Permission request' });
  const undo = 'Checkpointed: /undo restores the previous file contents.';
  const show = (approvalId, summary, preview) => page.evaluate(request => window.__preview.patch({ turnRunning: true, approvals: [request] }),
    { approvalId, tool: 'edit', summary, preview });
  // The engine's text form repeats every structured field, in this order.
  await show('new', `Update config.json\nOnce: this call\nUndo: ${undo}\nSession: Edits\nProject: Edits`,
    { session: 'Edits', project: 'Edits', unavailableReason: null, undo });
  await card.getByText(undo, { exact: true }).waitFor();
  assert.equal(await card.locator('.summary').innerText(), 'Update config.json\nOnce: this call');
  assert.equal((await card.innerText()).split(undo).length, 2);
  assert.ok(await card.evaluate(el => el.scrollWidth <= el.clientWidth));
  // Engines before `undo` was structured send no note.
  await show('old', 'Update other.json\nSession: Edits', { session: 'Edits', project: null, unavailableReason: null });
  await card.getByText('Update other.json', { exact: true }).waitFor();
  assert.equal(await card.locator('.undo-note').count(), 0);
});

test(`${name}: competing permission scopes and a question leave Stop reachable`, async t => {
  const page = await preview(t, { state: 'question', viewport: { width: 360, height: 540 }, ready: '.question .option' });
  const input = page.locator('.question input.custom');
  await input.fill('Keep this draft');
  await page.evaluate(() => window.__preview.patch({ approvals: [{ approvalId: 'watch', tool: 'monitor',
    summary: 'Watch site.log', preview: { session: 'Monitor site.log', project: 'Monitor all logs' } },
    { approvalId: 'edit', tool: 'edit', summary: 'Update config.json' }] }));
  const toggle = page.getByRole('button', { name: 'Always allow…' });
  await toggle.waitFor();
  const stop = page.locator('.send-group').getByRole('button', { name: /Stop/ });
  const visible = async () => {
    assert.ok(await stop.evaluate(el => el.getBoundingClientRect().bottom <= innerHeight));
    assert.ok(await page.locator('.question .items').evaluate(el => el.clientHeight >= 60));
    await stop.click({ trial: true });
    await page.getByRole('button', { name: 'Deny', exact: true }).click({ trial: true });
  };
  await visible();
  const queued = page.getByText('Update config.json');
  assert.ok(await queued.evaluate(el => el.getBoundingClientRect().bottom <=
    el.closest('.request-details').getBoundingClientRect().bottom + 1), 'show the queued request alongside Allow all');
  await toggle.press('Enter');
  await page.getByRole('button', { name: /For this project/ }).waitFor();
  await visible();
  assert.equal(await queued.count(), 0);
  assert.equal(await page.getByRole('button', { name: /Allow all/ }).count(), 0);
  await page.evaluate(() => window.__preview.patch({ approvals: [] }));
  await page.locator('.approval').waitFor({ state: 'hidden' });
  assert.equal(await input.inputValue(), 'Keep this draft');
  await page.getByRole('button', { name: 'Next', exact: true }).click({ trial: true });
});

// Cross each boundary width with both themes, input methods and motion preferences.
// Alternating the input assignment covers both values for every pair of factors.
for (const [i, width] of [360, 747, 748, 749].entries()) {
  for (const theme of ['light', 'dark']) {
    const reducedMotion = (i + Number(theme === 'dark')) % 2 ? 'reduce' : 'no-preference';
    const input = (i >> 1) === Number(theme === 'dark') ? 'keyboard' : 'pointer';
    test(`${name}: pending batch replacement ${width} ${theme} ${input} ${reducedMotion}`, async t => {
      const page = await preview(t, { state: `idle&theme=${theme}`, viewport: { width, height: 600 }, reducedMotion });
      const prompt = page.locator('textarea[data-prompt]');
      await prompt.fill('Keep the current branch');
      await page.evaluate(() => {
        const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
        window.decisions = [];
        ipc.invoke = async (cmd, args) => cmd === 'approve'
          ? void window.decisions.push([args.approvalId, args.decision, args.workspaceRoot, args.expectSession]) : invoke(cmd, args);
        window.__preview.patch({ engineId: 71, turnRunning: true, approvals: [
          { approvalId: 'edit', tool: 'edit', summary: 'Update config.json' },
          { approvalId: 'run', tool: 'run', summary: 'Run checks' },
        ] });
      });
      const batch = page.getByRole('button', { name: 'Allow all 2 once' });
      await batch.focus();
      const old = await batch.elementHandle();
      await page.evaluate(() => window.__preview.patch({ engineId: 72, approvals: [
        { approvalId: 'edit', tool: 'edit', summary: 'Edit a different file' },
        { approvalId: 'run', tool: 'run', summary: 'Run another command' },
      ] }));
      await page.getByText('Edit a different file', { exact: true }).first().waitFor();
      const expected = await page.evaluate(() => {
        const { workspace, sessionId } = window.__preview.snap;
        return [['edit', 'deny', workspace.root, { sessionId, engineId: 72 }]];
      });
      await old.evaluate(button => button.click());
      assert.deepEqual(await page.evaluate(() => window.decisions), []);
      const deny = page.getByRole('button', { name: 'Deny', exact: true });
      if (input === 'keyboard') await deny.press('Enter');
      else await deny.click();
      assert.deepEqual(await page.evaluate(() => window.decisions), expected);
      await page.evaluate(() => window.__preview.patch({ connection: { state: 'ended' }, approvals: [], turnRunning: false }));
      await batch.waitFor({ state: 'hidden' });
      assert.equal(await prompt.inputValue(), 'Keep the current branch');
      assert.deepEqual(await page.evaluate(() => window.decisions), expected);
    });
  }
}

test(`${name}: a request waiting when the engine ends or fails cannot be answered while offline`, async t => {
  for (const [label, offline] of [['ended', { state: 'ended' }], ['failed', { state: 'failed', problem: 'exited', error: 'Diagnostic: exited' }]]) {
    for (const scopeOpen of [false, true]) {
      const page = await preview(t, { viewport: { width: 1000, height: 800 }, ready: 'textarea[data-prompt]' });
      await page.evaluate(() => {
        const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
        window.decisions = [];
        ipc.invoke = (cmd, args) => cmd === 'approve' ? (window.decisions.push(args.decision), Promise.resolve()) : invoke(cmd, args);
      });
      const { connection } = await page.evaluate(() => window.__preview.snap);
      await page.evaluate(() => window.__preview.patch({ turnRunning: true, approvals: [
        { approvalId: 'push', tool: 'bash', summary: 'git push', preview: { session: 'git push', project: 'git push' } },
        { approvalId: 'tag', tool: 'bash', summary: 'git tag v1', preview: { session: 'git tag', project: 'git tag' } }] }));
      const card = page.getByRole('region', { name: 'Permission request' });
      const allow = card.getByRole('button', { name: /^Allow once/ });
      await allow.waitFor();
      if (scopeOpen) await card.getByRole('button', { name: 'Always allow…' }).click();
      await page.evaluate(c => window.__preview.patch({ connection: c, turnRunning: false }), offline);
      const where = `${label}${scopeOpen ? ', scope options open' : ''}`;
      // The request stays visible, and every way to decide it is unavailable with the reason stated.
      await card.getByText(/not connected, so this request can’t be answered/).waitFor();
      const controls = [allow, card.getByRole('button', { name: /^Deny/ }),
        ...(scopeOpen ? [card.getByRole('button', { name: /^For this chat/ }), card.getByRole('button', { name: /^For this project/ })]
          : [card.getByRole('button', { name: 'Allow all 2 once' }), card.getByRole('button', { name: 'Always allow…' })])];
      for (const button of controls) assert.ok(await button.isDisabled(), `${where}: ${await button.innerText()}`);
      // The deny shortcut is answered from an unfocused page; try both platform forms.
      await page.evaluate(() => document.activeElement?.blur());
      for (const key of ['Meta+Backspace', 'Control+Backspace']) await page.keyboard.press(key);
      assert.deepEqual(await page.evaluate(() => window.decisions), [], `${where}: no decision sent while offline`);
      // Preview only: the same request is restored with the connection. Natively, reconnecting starts a
      // new engine, so whether the request survives is not established here.
      await page.evaluate(c => window.__preview.patch({ connection: c, turnRunning: true }), connection);
      await assert.doesNotReject(() => page.waitForFunction(() => {
        const b = [...document.querySelectorAll('button')].find(b => b.textContent.startsWith('Allow once'));
        return b && !b.disabled;
      }, null, { timeout: 3000 }), where);
      await allow.click();
      assert.deepEqual(await page.evaluate(() => window.decisions), ['allow'], where);
      await page.close();
    }
  }
});
