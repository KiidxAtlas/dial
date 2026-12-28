import assert from 'node:assert/strict';
import { test } from 'node:test';
import { inventory, reconcile, reviewMatrix, scriptSources } from '../scripts/ui-audit-inventory.mjs';

test('Desktop audit scope matches source registries and component owners', () => {
  const rows = inventory();
  const byId = new Map(rows.map(row => [row.id, row]));
  assert.equal(byId.size, rows.length);
  const queue = reviewMatrix(rows);
  const listed = [...queue.matchAll(/^- `([^`]+)` /gm)].map(match => match[1]);
  assert.deepEqual(listed.sort(), [...byId.keys()].sort());
  assert.match(queue, /## 01 Decisions[^#]+`vue:components\/QuestionCard.vue`/);
  assert.equal(byId.get('Settings:overview').pass, 24);
  assert.equal(byId.get('Entry:assistant').pass, 16);
  assert.deepEqual(byId.get('listen:capture-privacy').paths, ['src/bridge.ts']);
  assert.deepEqual(byId.get('command:move-folder').paths, ['src/sessionActions.ts']);
  assert.deepEqual(byId.get('command:chat-inbox').paths, ['src/commands.ts']);
  for (const [boundary, file] of [
    ['teleport', 'Overlay'], ['html', 'Markdown'], ['iframe', 'chat-app/Demo'], ['component', 'ChatApp'],
  ]) {
    const path = `components/${file}.vue`;
    assert.equal(byId.get(`${boundary}:${path}`).pass, byId.get(`vue:${path}`).pass);
  }
  assert.ok(byId.get('event:click').paths.includes('src/main.ts'));
  assert.ok(byId.get('native:browser.rs').sites.some(site => site.kind === 'webview'));
  assert.ok(byId.get('native:notifications.rs').sites.some(site => site.kind === 'windowsToast'));
  assert.ok(byId.get('vue:components/QuestionCard.vue').sites.some(site =>
    site.tag === 'button' && site.cues.includes('@click="clearChoice"')));
});

test('audit rejects additions, same-count replacements, removals and duplicate IDs', () => {
  const expected = ['a', 'b'];
  reconcile('example', ['b', 'a'], expected);
  assert.throws(() => reconcile('example', ['a', 'b', 'c'], expected), /unclassified \[c\]/);
  assert.throws(() => reconcile('example', ['a', 'c'], expected), /unclassified \[c\], stale \[b\]/);
  assert.throws(() => reconcile('example', ['a'], expected), /stale \[b\]/);
  assert.throws(() => reconcile('example', ['a', 'a'], expected), /duplicate declaration/);
  assert.throws(() => reconcile('example', expected, ['a', 'a']), /duplicate classification/);
});

test('palette audit includes session menu commands, not unrelated session IDs', () => {
  const scan = scriptSources([['sessionActions.ts', `
    const other = { id: session.id };
    function sessionItems() { return [{ id: 'rename' }]; }
  `]]);
  assert.deepEqual([...scan.command.keys()], ['rename']);
});

test('audit follows named import aliases and distinguishes local handlers from Tauri events', () => {
  const source = `
    import { listen as subscribe } from '@tauri-apps/api/event';
    import { openMenu as show } from './ui';
    function listen(enabled: boolean) {}
    listen(true);
    subscribe<string>('ready', onReady);
  `;
  const scan = extra => scriptSources([['case.ts', source + extra]]);
  assert.deepEqual([...scan('').listen.keys()], ['ready']);
  assert.ok(scan('').menu.has('case.ts'));
  for (const call of ['subscribe(key, onReady)', 'window.addEventListener(key, onReady)']) {
    assert.throws(() => scan(call), /Review dynamic .* key in src\/case.ts/, call);
  }
});
