import assert from 'node:assert/strict';
import test from 'node:test';
import { chromium, webkit } from 'playwright';
import { createServer } from 'vite';

const name = process.env.DIAL_UI_BROWSER ?? 'chromium';
test(`${name}: large editor bursts coalesce and folder moves recover unopened drafts`, async t => {
  const server = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false, watch: null } });
  t.after(() => server.close());
  await server.listen();
  const browser = await ({ chromium, webkit })[name].launch();
  t.after(() => browser.close());
  const page = await browser.newPage();
  page.setDefaultTimeout(10000);
  await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/dev/ui-preview.html?state=idle`);
  await page.getByRole('textbox', { name: 'Prompt' }).waitFor();
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'read_file' && args.path === 'src/large.txt') return {
        path: args.path, text: 'first', size: 5, truncated: false, sha256: 'a'.repeat(64),
      };
      return invoke(cmd, args);
    };
    (await import('/src/workspace.ts')).showFile('src/large.txt');
  });
  await page.getByRole('button', { name: 'Click to edit src/large.txt' }).press('Enter');
  const metrics = await page.getByRole('textbox', { name: 'Edit src/large.txt' }).evaluate(async editor => {
    const { EDITOR_DRAFTS, readLocal } = await import('/src/localPrompts.ts');
    const { draftKey } = await import('/src/workspaceDrafts.ts');
    const root = window.__preview.snap.workspace.root;
    const text = ('x'.repeat(79) + '\n').repeat(6400);
    let puts = 0;
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (...args) {
      if (this.name === EDITOR_DRAFTS) puts++;
      return put.apply(this, args);
    };
    const samples = [];
    for (let i = 0; i < 20; i++) {
      editor.value = text + i;
      const start = performance.now();
      editor.dispatchEvent(new Event('input', { bubbles: true }));
      await Promise.resolve();
      samples.push(performance.now() - start);
    }
    editor.blur();
    const saved = await readLocal(EDITOR_DRAFTS, draftKey(root, 'src/large.txt'));
    IDBObjectStore.prototype.put = put;
    return { puts, latest: saved?.text === text + '19', samples };
  });
  assert.equal(metrics.latest, true);
  assert.ok(metrics.puts > 0 && metrics.puts <= 2);
  t.diagnostic(`500 KiB, 20 input events + Vue updates (excluding layout/paint): ${metrics.samples.reduce((a,b) => a+b, 0).toFixed(1)} ms, ${metrics.puts} puts`);
  const result = await page.evaluate(async () => {
    const { DraftStore } = await import('/src/workspaceDrafts.ts');
    const root = window.__preview.snap.workspace.root;
    const warnings = [];
    const cold = new DraftStore();
    cold.enableRecovery(() => warnings.push('index'));
    await cold.prepareRename(root, 'src', 'lib');
    cold.rename(root, 'src', 'lib');
    await cold.flush();
    const restarted = new DraftStore();
    restarted.enableRecovery(() => warnings.push('restore'));
    await restarted.restore(root, 'lib/large.txt');
    const draft = restarted.get(root, 'lib/large.txt');
    return { warnings, old: restarted.isDirty(root, 'src/large.txt'), tail: draft?.text.slice(-2), sha: draft?.baseSha256 };
  });
  assert.deepEqual(result, { warnings: [], old: false, tail: '19', sha: 'a'.repeat(64) });
});
