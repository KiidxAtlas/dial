import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

export function checkTargets(declared, workflow, surface) {
  // Release build workflows use literal `target:` entries in matrix.include.
  // An empty extraction is an error, not evidence that no packages ship.
  const shipped = [...workflow.matchAll(/^\s*target:[ \t]+([a-z0-9_-]+)[ \t]*\r?$/gm)].map(([, target]) => target);
  assert.ok(shipped.length, `No ${surface} release targets found`);
  assert.deepEqual([...declared].sort(), [...new Set(shipped)].sort(), `${surface} targets differ from the release workflow`);
}

export function expand({ targets, scenarios }) {
  assert.deepEqual(Object.keys(targets).sort(), ['cli', 'desktop']);
  for (const [surface, values] of Object.entries(targets)) {
    assert.ok(Array.isArray(values) && values.length && new Set(values).size === values.length, `Invalid ${surface} targets`);
    for (const target of values) assert.match(target, /^(aarch64|x86_64)-(apple-darwin|pc-windows-msvc|unknown-linux-(gnu|musl))$/);
  }
  assert.ok(Array.isArray(scenarios) && scenarios.length, 'Missing scenarios');
  const ids = new Set();
  return scenarios.flatMap(({ id, surface, lane, expect, variants }) => {
    assert.match(id, /^[a-z]+(?:-[a-z]+)+$/);
    assert.ok(!ids.has(id), `Duplicate scenario: ${id}`);
    ids.add(id);
    assert.ok(['pr', 'native', 'release'].includes(lane), `Invalid lane: ${id}`);
    assert.ok(['both', 'cli', 'desktop'].includes(surface), `Invalid surface: ${id}`);
    assert.ok(typeof expect === 'string' && expect.trim(), `Missing outcome: ${id}`);
    return (surface === 'both' ? ['desktop', 'cli'] : [surface]).flatMap(product =>
      targets[product].map(target => ({ id, product, target, lane, expect, ...(variants && { variants }) })));
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  assert.ok(!args.length || (args.length === 2 && args[0] === '--desktop-workflow' && args[1]),
    'Usage: node scripts/compatibility.mjs [--desktop-workflow PATH]');
  const load = relative => readFileSync(new URL(relative, import.meta.url), 'utf8');
  const matrix = JSON.parse(load('../docs/compatibility-matrix.json'));
  const checklist = expand(matrix);
  checkTargets(matrix.targets.cli, load('../../../.github/workflows/release-build.yml'), 'CLI');
  const checkedReleaseWorkflows = ['cli'];
  if (args.length) {
    checkTargets(matrix.targets.desktop, readFileSync(resolve(args[1]), 'utf8'), 'Desktop');
    checkedReleaseWorkflows.push('desktop');
  }
  console.log(JSON.stringify({ checkedReleaseWorkflows, checklist }, null, 2));
}
