import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

async function inspector(t) {
  const page = await preview(t, { viewport: { width: 800, height: 760 } });
  const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
  if (await toggle.getAttribute('aria-pressed') !== 'true') await toggle.press('Enter');
  const panel = page.locator('aside.inspector');
  const select = name => panel.getByRole('button', { name, exact: true }).press('Enter');
  return { page, panel, select };
}

test(`${browserName}: hiding a persistent shell and cancelling close keep it running`, async t => {
  const { page, panel, select } = await inspector(t);
  if (!await page.evaluate(() => /Mac|Linux/.test(navigator.platform))) return t.skip('Persistence unavailable');
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.closedShells = [];
    ipc.invoke = (cmd, args) => {
      if (cmd === 'terminal_close') window.closedShells.push(args.detach);
      return invoke(cmd, args);
    };
  });
  await select('Terminal');
  await select('Persistent shell');
  const running = panel.getByRole('status').filter({ hasText: 'Persistent shell: Running' });
  await running.waitFor();
  await select('Plan');
  await select('Terminal');
  await running.waitFor();
  await panel.getByRole('tab', { name: 'Persistent' }).press('Delete');
  await page.getByRole('button', { name: 'Cancel', exact: true }).press('Enter');
  assert.deepEqual(await page.evaluate(() => window.closedShells), []);
  await select('Close Persistent');
  await page.getByRole('button', { name: 'Close shell', exact: true }).press('Enter');
  await running.waitFor({ state: 'detached' });
  assert.deepEqual(await page.evaluate(() => window.closedShells), [false]);
});

test(`${browserName}: losing the guest picture blocks stale input until a full frame arrives`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.pulls = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'app_runner_preferred_target') return 'linux';
      if (cmd === 'app_runner_state') return { status: 'running', guestTarget: 'linux', run: {
        runId: 'demo', workspaceRoot: args.workspaceRoot, title: 'Demo', status: 'running',
        controller: 'user', origin: 'user', guestTarget: 'linux',
      } };
      if (cmd === 'app_runner_frame_bytes') {
        const seq = window.pulls.push(args.since);
        if (seq === 2) throw Error('Connection lost');
        return new Uint32Array([seq, 0, 1, 1, 0, 1]).buffer;
      }
      return invoke(cmd, args);
    };
  });
  await select('More panels');
  await page.getByRole('menuitem', { name: 'App', exact: true }).press('Enter');
  const keys = panel.getByRole('button', { name: 'Send keys' });
  await panel.locator('canvas:visible').waitFor();
  assert.ok(await keys.isEnabled());
  await page.evaluate(() => window.__preview.emit('app_runner', {
    kind: 'frame', runId: 'demo', workspaceRoot: window.__preview.snap.workspace.root, seq: 2,
  }));
  await panel.getByRole('alert').filter({ hasText: 'Connection lost' }).waitFor();
  assert.ok(await keys.isDisabled());
  await select('Check again');
  await panel.locator('canvas:visible').waitFor();
  assert.ok(await keys.isEnabled());
  assert.deepEqual(await page.evaluate(() => window.pulls), [null, 1, null]);
});

test(`${browserName}: an ambiguous board unplug keeps frozen output without switching ports`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => {
      const result = await invoke(cmd, args);
      if (cmd !== 'board_ports') return result;
      const other = { ...result[0], path: '/dev/twin' };
      return window.unplugged ? [other] : [result[0], other];
    };
  });
  await select('More panels');
  await page.getByRole('menuitem', { name: 'Boards' }).press('Enter');
  const port = panel.getByRole('group', { name: 'Serial devices' }).getByRole('button', { name: /usbmodem-demo/ });
  await port.waitFor();
  assert.ok(await port.locator('small').evaluate(el => el.scrollWidth <= el.clientWidth));
  await port.press('Enter');
  await select('Connect');
  await panel.getByRole('button', { name: 'Upload', exact: true }).waitFor();
  await panel.getByRole('tab', { name: 'Console' }).press('Enter');
  await page.evaluate(() => window.__preview.boardSay('first sample\r\n'));
  await select('Freeze text');
  const frozen = panel.getByLabel('Frozen console text');
  const sample = await frozen.inputValue();
  assert.match(sample, /first sample/);
  await page.evaluate(() => {
    const p = window.__preview;
    p.boardSay('later sample\r\n');
    window.unplugged = true;
    clearInterval(p.board);
    p.emit('board-serial', { kind: 'closed', id: p.boardId, reason: 'Device removed' });
  });
  await panel.getByText(/Unplugged ·/).waitFor();
  await panel.getByRole('status').filter({ hasText: /connect manually/ }).waitFor();
  assert.equal(await frozen.inputValue(), sample);
  assert.equal(await panel.getByRole('button', { name: 'Connect', exact: true }).count(), 0);
  await select('Resume live');
  await select('Freeze text');
  assert.match(await frozen.inputValue(), /later sample/);
});

test(`${browserName}: keyboard retry distinguishes a failed folder, empty tree and unreadable file`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    let listed = false, read = false;
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'list_dir') {
        if (!listed) { listed = true; throw Error('Folder offline'); }
        return args.showIgnored ? [{ path: 'notes.txt', name: 'notes.txt', dir: false }] : [];
      }
      if (cmd === 'read_file') {
        if (!read) { read = true; throw Error('File offline'); }
        return { path: args.path, text: 'Recovered', size: 9, truncated: false };
      }
      return invoke(cmd, args);
    };
  });
  await select('Files');
  const alert = panel.getByRole('alert');
  assert.match(await alert.innerText(), /Folder offline/);
  await select('Try again');
  await panel.getByRole('status').filter({ hasText: 'No files to show' }).waitFor();
  await select('Show ignored files');
  await select('notes.txt');
  assert.match(await alert.innerText(), /File offline/);
  await select('Try again');
  await panel.getByText('Recovered').waitFor();
  assert.equal(await alert.count(), 0);
});

test(`${browserName}: keyboard VM retry discovers machines without starting one`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.evaluate(async () => {
    (await import('/src/panelPreferences.ts')).vmPrefs.showShortcut = true;
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.vmCalls = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'app_runner_state') return { status: 'idle', guestTarget: args.guestTarget };
      if (cmd.startsWith('app_runner_')) window.vmCalls.push(cmd);
      if (cmd === 'app_runner_vms') {
        if (window.vmCalls.filter(c => c === cmd).length === 1) throw Error('Discovery failed');
        return { machines: [], notices: [] };
      }
      return invoke(cmd, args);
    };
  });
  await select('More panels');
  await page.getByRole('menuitem', { name: 'App', exact: true }).press('Enter');
  await panel.getByRole('radio', { name: 'App' }).press('ArrowRight');
  const picker = panel.getByRole('region', { name: 'Virtual machines' });
  assert.match(await picker.getByRole('alert').innerText(), /Discovery failed/);
  await picker.getByRole('button', { name: 'Try again' }).press('Enter');
  await picker.getByText(/No VirtualBox or VMware machines/).waitFor();
  assert.deepEqual(await page.evaluate(() => window.vmCalls.filter(c => /vms|start|grant/.test(c))), ['app_runner_vms', 'app_runner_vms']);
});

test(`${browserName}: minimum inspector fits long plan paths and all board tools`, async t => {
  const { page, panel, select } = await inspector(t);
  await select('Plan');
  await page.evaluate(() => {
    const task = { text: `Check \`${'folder/'.repeat(22)}file.ts\``, status: 'in_progress' };
    window.__preview.snap = { ...window.__preview.snap, plan: [task] };
  });
  const fits = async element => assert.ok(await element.evaluate(el => el.scrollWidth <= el.clientWidth));
  await panel.getByText(/folder\/.*file\.ts/).first().waitFor();
  await fits(panel.getByRole('listitem'));
  await select('More panels');
  await page.getByRole('menuitem', { name: 'Boards' }).press('Enter');
  const tools = panel.getByRole('tablist', { name: 'Board tools' });
  await fits(tools);
  for (const name of ['Code', 'Console', 'Board']) {
    await tools.getByRole('tab', { name }).press('Enter');
    await fits(panel.getByRole('tabpanel', { name, exact: true }));
  }
});

test(`${browserName}: Browser comparison drafts contain only the chosen public links and cited passage`, async t => {
  const { page, panel } = await inspector(t);
  const prompt = page.locator('textarea[data-prompt]');
  await prompt.fill('Existing draft');
  const visit = (url, snippet) => page.evaluate(async ([url, snippet]) => {
    const workspace = await import('/src/workspace.ts');
    if (snippet) workspace.openEvidencePassage(url, snippet);
    else workspace.openInBrowser(url);
  }, [url, snippet]);
  await visit('https://first.example/docs?secret=private#section');
  const explore = panel.getByRole('button', { name: 'Explore', exact: true });
  await explore.press('Enter');
  assert.equal(await page.getByRole('menuitem', { name: 'Visit another source to compare' }).isEnabled(), false);
  await page.keyboard.press('Escape');
  await visit('https://second.example/guide?key=private', 'A cited passage about timeouts.');
  await panel.getByText(/Cited passage ·/).press('Enter');
  await panel.getByText('A cited passage about timeouts.', { exact: true }).waitFor();
  await explore.press('Enter');
  await page.getByRole('menuitem', { name: 'Draft comparison with…' }).press('Enter');
  await page.getByRole('menuitem', { name: 'https://first.example/docs', exact: true }).press('Enter');
  const text = await prompt.inputValue();
  assert.match(text, /^Existing draft\n\n/);
  for (const source of ['https://first.example/docs', 'https://second.example/guide', 'A cited passage about timeouts.']) assert.ok(text.includes(source));
  assert.doesNotMatch(text, /=private|#section|:~:text=/i);
});

test(`${browserName}: background browser page can retry a failed reveal without navigating again`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.navigations = [];
    ipc.invoke = (cmd, args) => {
      if (cmd === 'browser_show') {
        if (args.url) window.navigations.push(args.url);
        if (!window.viewAvailable) return Promise.reject(new Error('View unavailable'));
      }
      return invoke(cmd, args);
    };
    await invoke('browser_load', { url: 'https://preview.invalid/' });
  });
  await select('Browser');
  const alert = panel.getByRole('alert');
  assert.match(await alert.innerText(), /View unavailable/);
  // ResizeObserver can trigger additional placements; keep failing until the user retries.
  const retry = panel.getByRole('button', { name: 'Try again', exact: true });
  await retry.evaluate(button => button.addEventListener('click', () => { window.viewAvailable = true; }, { capture: true }));
  await retry.press('Enter');
  await alert.waitFor({ state: 'hidden' });
  assert.equal(await panel.getByRole('textbox', { name: 'Address' }).inputValue(), 'https://preview.invalid/');
  assert.deepEqual(await page.evaluate(() => window.navigations), []);
  assert.equal(await page.evaluate(() => window.__preview.calls.filter(c => c === 'browser_load').length), 1);
});

// Each of the four dockable panels can sit below any of the other nine.
for (const dock of ['Files', 'Browser', 'Workers', 'Terminal']) {
  test(`${browserName}: ${dock} stays docked across panel and overlay switches without losing drafts`, async t => {
    const { page, panel, select } = await inspector(t);
    const prompt = page.locator('textarea[data-prompt]');
    const message = panel.getByRole('textbox', { name: 'Commit message' });
    const toggle = page.getByRole('button', { name: 'Plan and changes', exact: true });
    const overflow = ['Activity', 'Workers', 'Peers', 'App', 'Boards'];
    const open = async name => {
      if (!overflow.includes(name)) return select(name);
      // Wait for the bar to settle after a resize before opening its popup.
      await button('More panels').click();
      const work = ['Activity', 'Workers'].includes(name);
      await page.getByRole('menuitem', { name: work ? 'Work' : name, exact: true }).click();
      if (work) await panel.getByRole('group', { name: 'Work views' }).getByRole('button', { name, exact: true }).click();
    };
    const button = name => panel.getByRole('button', { name, exact: true });
    const targets = {
      Plan: panel.getByRole('listitem').first(),
      Files: button('README.md'),
      Terminal: button('New shell'),
      Browser: panel.getByRole('textbox', { name: 'Address' }),
      Activity: panel.getByRole('button', { name: /Run cargo test/ }),
      Workers: button('Refresh workers'),
      Peers: button('Refresh peers'),
      App: panel.getByLabel('System to run apps in'),
      Boards: button('Refresh serial devices'),
      Changes: button('Sync & stash'),
    };
    await prompt.fill('Review the changes');
    await select('Changes');
    await message.fill('Fix the limiter');
    await open(dock);
    await targets[dock].waitFor();
    await button(`Dock ${dock}`).click();
    const undock = button(`Undock ${dock}`);
    await undock.waitFor();
    let width = 800;
    for (const [name, target] of Object.entries(targets)) {
      if (name === dock) continue;
      width = width === 800 ? 799 : 800;
      await page.setViewportSize({ width, height: 760 });
      await open(name);
      await target.waitFor();
      const label = `${name} over ${dock} at ${width}`;
      const [main, lower] = await Promise.all([target.boundingBox(), undock.boundingBox()]);
      assert.ok(main && lower && main.y + main.height <= lower.y && lower.y + lower.height <= 760, label);
      assert.equal(await panel.evaluate(el => getComputedStyle(el).position === 'absolute'), width < 800, label);
      assert.equal(await prompt.inputValue(), 'Review the changes', label);
    }
    assert.equal(await message.inputValue(), 'Fix the limiter');
    await toggle.press('Enter');
    await panel.waitFor({ state: 'hidden' });
    await prompt.click({ trial: true });
    assert.equal(await prompt.inputValue(), 'Review the changes');
    await toggle.press('Enter');
    await undock.waitFor();
    assert.equal(await message.inputValue(), 'Fix the limiter');
    await undock.press('Enter');
    await targets[dock].waitFor();
    assert.equal(await message.isVisible(), false);
  });
}

test(`${browserName}: Activity inspects output on demand and stops only the reviewed job instance`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.clock.install();
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.jobsCalls = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd !== 'engine_call' || !['list_jobs', 'stop_job'].includes(args.method)) return invoke(cmd, args);
      window.jobsCalls.push(args);
      if (args.method === 'stop_job') {
        window.replaced = true;
        throw new Error('Job instance changed');
      }
      const job = { name: 'build', command: 'cargo test --workspace', status: 'running', running: true };
      if (window.replaced) return { jobs: [job] };
      return {
        jobs: [{ ...job, instance: '123', elapsed_secs: 68, typical_secs: 100, activity: window.progress ?? 'Compiling 12 of 24',
          output: args.params.output ? ['Compiling dial-app'] : undefined }],
        persistent_jobs: [{ name: 'build', status: 'running', lifetime_secs: 3600 }],
      };
    };
  });
  await select('More panels');
  await page.getByRole('menuitem', { name: 'Work', exact: true }).click();
  const jobs = panel.getByRole('region', { name: 'Background jobs' });
  await jobs.getByText('Compiling 12 of 24').waitFor();
  assert.match(await jobs.innerText(), /1m 8s elapsed · Typically 1m 40s/);
  assert.ok(await page.evaluate(() => window.jobsCalls.every(call => !call.params.output)));
  await page.evaluate(() => { window.progress = 'Compiling 19 of 24'; });
  await page.clock.fastForward(5_100);
  await jobs.getByText('Compiling 19 of 24').waitFor();
  assert.deepEqual(await page.evaluate(() => window.jobsCalls.at(-1).params), {});
  await jobs.getByText(/Persistent · running/).waitFor();
  const summary = jobs.getByRole('button', { name: /build.*running/ });
  await summary.press('Enter');
  await jobs.getByText('Compiling dial-app').waitFor();
  assert.ok(await jobs.evaluate(el => el.scrollWidth <= el.clientWidth));
  const stop = jobs.getByRole('button', { name: 'Stop build' });
  await stop.press('Enter');
  const confirm = page.getByRole('button', { name: 'Stop job', exact: true });
  await confirm.waitFor();
  assert.ok(await page.evaluate(() => window.jobsCalls.every(call => call.method !== 'stop_job')));
  await confirm.press('Enter');
  await jobs.getByText('Job instance changed').waitFor();
  await stop.waitFor({ state: 'detached' });
  assert.equal(await summary.getAttribute('aria-expanded'), 'false');
  assert.doesNotMatch(await jobs.innerText(), /Compiling|elapsed/);
  const calls = await page.evaluate(() => window.jobsCalls);
  assert.deepEqual(calls.filter(call => call.method === 'stop_job'), [
    { ...calls[0], method: 'stop_job', params: { name: 'build', instance: '123' } },
  ]);
});

test(`${browserName}: an AI commit message replaces yours at once and Undo puts it back`, async t => {
  const { page, panel, select } = await inspector(t);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'file_commit_message') return { message: 'Limit requests per client' };
      if (cmd === 'file_git_status') return { repo: true, branch: 'main', nestedRepos: [], files: [
        { path: 'src/server/limiter.rs', status: 'M', added: 4, removed: 1, staged: true },
      ] };
      return invoke(cmd, args);
    };
  });
  await select('Changes');
  const message = panel.getByRole('textbox', { name: 'Commit message' });
  const write = panel.getByRole('button', { name: 'Write with AI' });
  const undo = page.getByRole('button', { name: 'Undo', exact: true });
  const holds = value => page.waitForFunction(value => document.querySelector('.commit-message').value === value, value);
  await message.fill('My own words');
  await write.click();
  await holds('Limit requests per client');
  await undo.click();
  await holds('My own words');

  // An edit after the replacement is newer than what Undo remembers.
  await write.click();
  await holds('Limit requests per client');
  await message.fill('Limit requests per client and route');
  await undo.click();
  await page.getByText('The message changed, so yours was not put back.').waitFor();
  await holds('Limit requests per client and route');
});
