import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { checkTargets, expand } from './compatibility.mjs';

const read = name => readFileSync(new URL(name, import.meta.url), 'utf8');
const matrix = JSON.parse(read('../docs/compatibility-matrix.json'));
const workflow = read('../../../.github/workflows/release-build.yml');

test('CLI release targets and the compatibility inventory agree exactly', () => {
  checkTargets(matrix.targets.cli, workflow, 'CLI');
  assert.throws(() => checkTargets(matrix.targets.cli.slice(1), workflow, 'CLI'), /differ/);
  assert.throws(() => checkTargets(matrix.targets.cli, '', 'CLI'), /No CLI release targets/);
  assert.throws(() => checkTargets(matrix.targets.cli, `${workflow}\n    target: unexpected-platform\n`, 'CLI'), /differ/);
});

test('Desktop target validation requires an exact match with a supplied release matrix', () => {
  const declared = matrix.targets.desktop;
  const fixture = declared.map(target => `    target: ${target}`).join('\n');
  checkTargets(declared, fixture, 'Desktop');
  assert.throws(() => checkTargets(declared, '', 'Desktop'), /No Desktop release targets/);
  assert.throws(() => checkTargets(declared, `${fixture}\n    target: aarch64-unknown-linux-musl`, 'Desktop'), /differ/);
});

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
