import assert from 'node:assert/strict';
import test from 'node:test';
import { bridgeServer } from '../dev/bridge-fixture.mjs';

test('the copied report hides home folders and always says what happened to the engine part', async (t) => {
  const server = await bridgeServer(t);
  const { diagnosticReport, hideHome } = await server.ssrLoadModule('/src/diagnosticReport.ts');

  for (const [path, shown] of [
    ['/Users/ada/.dial/bin/dial', '~/.dial/bin/dial'],
    ['(/home/ada/x)', '(~/x)'],
    ['C:\\Users\\Ada\\dial.exe', '~\\dial.exe'],
    ['/opt/Users/ada', '/opt/Users/ada'],
    ['/usr/local/bin/dial', '/usr/local/bin/dial'],
  ]) assert.equal(hideHome(path), shown);

  const facts = ['Dial Desktop 1.0', 'Engine binary: /Users/ada/dial'];
  const head = 'Dial Desktop 1.0\nEngine binary: ~/dial\n\n';
  assert.equal(await diagnosticReport(facts, async () => ({ text: 'Dial: 1.0' })), `${head}Dial: 1.0`);
  assert.equal(await diagnosticReport(facts, null), `${head}Engine report: open a project to include it`);
  const failing = (message) => diagnosticReport(facts, async () => { throw new Error(message); });
  assert.match(await failing('unknown RPC method'), /unavailable: update the Dial engine/);
  assert.match(await failing('cannot read /Users/ada/config.toml'), /unavailable: cannot read ~\/config\.toml/);
});
