import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { checkTargets, expand } from './compatibility.mjs';

const read = name => readFileSync(new URL(name, import.meta.url), 'utf8');
const matrix = JSON.parse(read('../docs/compatibility-matrix.json'));
const workflow = read('../../../.github/workflows/release-build.yml');

const { cli, desktop } = matrix.targets;
const fixture = desktop.map(target => `    target: ${target}`).join('\n');
for (const [surface, declared, release, extra] of [
  ['CLI', cli, workflow, 'unexpected-platform\n'],
  ['Desktop', desktop, fixture, 'aarch64-unknown-linux-musl'],
]) {
  test(`${surface} release targets match the inventory`, () => checkTargets(declared, release, surface));
  for (const [label, inventory, source, error] of [
    ['missing inventory entry', declared.slice(1), release, /differ/],
    ['empty workflow', declared, '', new RegExp(`No ${surface} release targets`)],
    ['unexpected release target', declared, `${release}\n    target: ${extra}`, /differ/],
  ]) {
    test(`${surface} rejects ${label}`, () => assert.throws(() => checkTargets(inventory, source, surface), error));
  }
}

test('essential platform risks have entries on every applicable target', () => {
  const rows = expand(matrix);
  for (const [id, surfaces] of Object.entries({
    'permissions-dial': ['desktop', 'cli'], 'permissions-sandbox': ['cli'], 'permissions-os': ['desktop'],
    'mcp-stdio': ['cli'], 'mcp-recovery': ['cli'], 'create-file': ['desktop', 'cli'],
    'create-workspace': ['desktop'], 'create-artifact': ['desktop'], 'edit-review-undo': ['desktop', 'cli'],
    'settings-receipts': ['desktop'], 'question-receipts': ['desktop'], 'companion-lifecycle': ['desktop'],
    'computer-input': ['cli'], 'computer-window-capture': ['cli'], 'browser-engine': ['cli'],
    'browser-panel-interaction': ['desktop'], 'browser-panel-capture': ['desktop'],
    'monitor-watch': ['cli'], 'monitor-pid': ['cli'],
    'shell-lifecycle': ['desktop', 'cli'], 'session-recovery': ['desktop', 'cli'], 'app-guest': ['desktop'],
    'release-install-upgrade': ['desktop', 'cli'],
  })) {
    assert.deepEqual(rows.filter(row => row.id === id).map(({ product, target }) => [product, target]),
      surfaces.flatMap(surface => matrix.targets[surface].map(target => [surface, target])), id);
  }
  assert.throws(() => expand({ ...matrix, scenarios: [...matrix.scenarios, matrix.scenarios[0]] }), /Duplicate scenario/);
});
