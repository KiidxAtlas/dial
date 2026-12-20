import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'vite';

test('the agent sees an open app, its console, and the outcome of scripts run inside it', async () => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, hmr: false, watch: null } });
  try {
    const { attach, update, log, settle, host } = await vite.ssrLoadModule('/src/typeHost.ts');
    assert.deepEqual(JSON.parse(host.status('cook')), { open: false });
    const posted = [];
    const operation = { action: 'inspect', selector: 'main' };
    const detach = attach('cook', () => null);
    assert.match(host.run('cook', operation), /not open/);
    update('cook', { version: 'a1', loaded: true, post: (m) => posted.push(m) });
    log('cook', { level: 'error', text: 'boom' });
    assert.deepEqual(JSON.parse(host.logs('cook')), [{ level: 'error', text: 'boom' }]);

    const { key } = JSON.parse(host.run('cook', operation));
    assert.deepEqual(posted, [{ kind: 'interact', id: key, operation }]);
    assert.deepEqual(JSON.parse(host.result(key)), { pending: true });
    log('cook', { level: 'log', text: 'clicked' });
    settle('cook', key, { ok: true, value: 2 });
    assert.deepEqual(JSON.parse(host.result(key)), { ok: true, value: 2, logs: [{ level: 'log', text: 'clicked' }] });
    assert.match(host.result(key), /lost/);

    // Per-run logs are bounded so a noisy app cannot exhaust memory.
    const noisy = JSON.parse(host.run('cook', operation)).key;
    for (let i = 0; i < 250; i++) log('cook', { level: 'log', text: `line ${i}` });
    settle('cook', noisy, { ok: true, value: 3 });
    const noisyOut = JSON.parse(host.result(noisy));
    assert.equal(noisyOut.logs.length, 200);
    assert.equal(noisyOut.logs[0].text, 'line 50');
    assert.equal(noisyOut.logs[199].text, 'line 249');

    // A reload fails a pending script at once and starts a fresh console.
    const second = JSON.parse(host.run('cook', operation)).key;
    update('cook', { loaded: false, version: 'b2' });
    assert.equal(JSON.parse(host.result(second)).ok, false);
    assert.deepEqual(JSON.parse(host.logs('cook')), []);
    detach();
    assert.deepEqual(JSON.parse(host.status('cook')), { open: false });
  } finally {
    await vite.close();
  }
});

test('preview operations, results and cleanup are isolated from a live frame of the same Type', async () => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, hmr: false, watch: null } });
  try {
    const { attach, update, settle, host, preview } = await vite.ssrLoadModule('/src/typeHost.ts');
    const detachLive = attach('cook', () => null);
    const live = [], isolated = [];
    update('cook', { loaded: true, version: 'app', dataVersion: 'a', post: m => live.push(m) });
    const { key } = JSON.parse(host.preview('cook', true, false));
    const detach = attach(key, () => null);
    try {
      assert.match(host.preview('other', false, false), /in progress/);
      host.close('wrong-key');
      assert.equal(preview.value.narrow, true);
      update(key, { loaded: true, version: 'app', dataVersion: 'b', post: m => isolated.push(m) });
      assert.equal(JSON.parse(host.status('cook')).dataVersion, 'a');
      assert.equal(JSON.parse(host.status(key)).dataVersion, 'b');
      for (const action of ['fill', 'click']) assert.match(host.run(key, { action, selector: 'input' }), /read-only/);
      const { key: run } = JSON.parse(host.run(key, { action: 'inspect', selector: 'main' }));
      assert.equal(isolated.length, 1);
      assert.equal(live.length, 0);
      settle('cook', run, { ok: true, value: 'wrong frame' });
      assert.deepEqual(JSON.parse(host.result(run)), { pending: true });
      settle(key, run, { ok: true, value: 42 });
      assert.equal(JSON.parse(host.result(run)).value, 42);
    } finally {
      detach();
      host.close(key);
      detachLive();
    }
    assert.equal(preview.value, null);
  } finally {
    await vite.close();
  }
});
