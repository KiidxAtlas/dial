import assert from 'node:assert/strict';

// Renderer keydown through one frame after the expected DOM update. Keep the
// automation transport and fixture preparation outside the measurement.
export async function measure(action, control, key) {
  await control.evaluate((el, { action, expected }) => {
    const before = el.value;
    const steps = window.workerSteps;
    function ready() {
      switch (action) {
        case 'composer':
        case 'editorTyping': return el.value === `${before}${expected}`;
        case 'palette': return document.activeElement?.matches('[role="dialog"] [role="combobox"]');
        case 'sessionSwitch': return el.getAttribute('aria-current') === 'true'
          && document.querySelector('.main')?.textContent.includes(window.lastMessage);
        case 'panelOpen': return !!document.querySelector('aside.inspector')?.getClientRects().length;
        case 'commandLens': return document.querySelector('.command-lens')?.textContent.includes('unused');
        case 'workerUpdate': return document.querySelector('.worker')?.textContent.includes(`Review change ${steps + 1}.`);
      }
    }
    window.sample = new Promise(resolve => {
      const timeout = setTimeout(() => resolve(null), 4000);
      function start(event) {
        if (event.key.toLowerCase() !== expected) return;
        window.removeEventListener('keydown', start, true);
        const begin = performance.now();
        function observe() {
          if (ready()) requestAnimationFrame(() => {
            clearTimeout(timeout);
            resolve(performance.now() - begin);
          });
          else if (performance.now() - begin < 3000) requestAnimationFrame(observe);
        }
        requestAnimationFrame(observe);
      }
      window.addEventListener('keydown', start, true);
    });
  }, { action, expected: key.split('+').at(-1).toLowerCase() });
  await control.press(key);
  const ms = await control.page().evaluate(() => window.sample);
  assert.ok(Number.isFinite(ms) && ms > 0, `${action} did not render`);
  return ms;
}

async function samples(action, control, count, reset) {
  const times = [];
  for (let i = 0; i <= count; i++) {
    const ms = await measure(action, control, action === 'editorTyping' ? 'x' : 'Enter');
    if (i) times.push(ms); // Discard the warmup.
    await reset?.();
  }
  return times;
}

export async function benchmarkExtras(page, count) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    const p = window.__preview, ipc = window.__dialDevInternals, original = ipc.invoke.bind(ipc);
    // Preview resume normally changes only the selection. Supply different histories
    // before it publishes, so a sidebar highlight alone can't satisfy the benchmark.
    const histories = new Map(p.snap.sessions.map(({ id }) => [id,
      Array.from({ length: 1000 }, (_, i) => ({ ...p.snap.entries[i % 2], text: `Message ${i} in ${id}` })),
    ]));
    window.workerSteps = 10;
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'resume') {
        p.snap.entries = histories.get(args.sessionId);
        window.lastMessage = p.snap.entries.at(-1).text;
      }
      if (cmd === 'watch_workers') {
        const steps = ++window.workerSteps;
        return Array.from({ length: 100 }, (_, i) => ({
          id: `task-${i}`, name: `Worker ${i}`, watchToken: String(i), status: 'running', task: `Review change ${steps}.`, steps,
        }));
      }
      return original(cmd, args);
    };
  });
  const sessionSwitch = await samples('sessionSwitch', page.locator('.sidebar .session:not(.collab-session):not(.selected)').first(), count);

  await page.evaluate(() => {
    const p = window.__preview;
    const text = 'test suite::case ... ok\n'.repeat(5000) + 'src/main.rs:12:3: warning: unused\n'.repeat(500);
    p.patch({ entries: [p.snap.entries[0], {
      kind: 'tool', key: 'bench', label: 'Run', activity: 'verify', target: 'cargo test', state: 'failed', check: true,
      changedPaths: [], images: [], facts: [], output: { caption: 'result', text },
    }, p.snap.entries[1]], turnFiles: {} });
  });
  // Finished work folds into one line; open it to reach the check's own row.
  await page.locator('.k-work .work-line').press('Enter');
  const head = page.locator('[data-tool="bench"] .head');
  const commandLens = await samples('commandLens', head, count, async () => {
    await head.press('Enter');
    await page.locator('.command-lens').waitFor({ state: 'hidden' });
  });

  const button = name => page.getByRole('button', { name, exact: true });
  const panels = button('Plan and changes');
  const inspectorPanel = page.locator('aside.inspector');
  const closePanel = async () => {
    if (await panels.getAttribute('aria-pressed') === 'true') await panels.press('Enter');
    await inspectorPanel.waitFor({ state: 'hidden' });
  };
  await closePanel();
  const panelOpen = await samples('panelOpen', panels, count, closePanel);
  if (await panels.getAttribute('aria-pressed') !== 'true') await panels.click();
  await button('More panels').click();
  await page.getByRole('menuitem', { name: 'Work', exact: true }).press('Enter');
  await page.getByRole('button', { name: 'Workers', exact: true }).press('Enter');
  await page.locator('.worker').first().waitFor();
  const workerUpdate = await samples('workerUpdate', button('Refresh workers'), count);

  await page.evaluate(() => {
    const p = window.__preview, name = 'bench.txt';
    p.boardFiles = { [name]: 'A line of editor text\n'.repeat(1000) };
    p.patch({ changes: [{ path: `${p.snap.workspace.root}/${name}`, dir: '', name, revision: 1 }] });
  });
  const inspector = page.locator('aside.inspector');
  await inspector.getByRole('button', { name: 'Changes', exact: true }).click();
  await inspector.locator('.file-row button.file', { hasText: 'bench.txt' }).click();
  await inspector.getByRole('button', { name: 'Open file', exact: true }).click();
  await button('Click to edit bench.txt').press('Enter');
  const editor = inspector.getByRole('textbox', { name: 'Edit bench.txt' });
  await editor.evaluate(el => el.setSelectionRange(el.value.length, el.value.length));
  const editorTyping = await samples('editorTyping', editor, count);
  assert.equal(await page.evaluate(() => window.__preview.calls.includes('write_file')), false);
  return { sessionSwitch, panelOpen, commandLens, workerUpdate, editorTyping };
}
