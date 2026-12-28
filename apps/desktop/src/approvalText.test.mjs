import assert from 'node:assert/strict';
import test from 'node:test';
import { approvalActionFor, needsPlace, summaryLine } from './approvalText.ts';

test('requests use plain names and unknown tools keep their own', () => {
  assert.equal(approvalActionFor('write_file'), 'write a file');
  assert.equal(approvalActionFor('Bash'), 'run a command');
  assert.equal(approvalActionFor('web_fetch'), 'fetch a web page');
  assert.equal(approvalActionFor('image_gen'), 'generate or edit an image');
  assert.equal(approvalActionFor('jobs'), 'manage background jobs');
  assert.equal(approvalActionFor('mcp__server__image_gen'), null);
  assert.equal(approvalActionFor('constructor'), null);
});
test('a shortened summary says how much is missing', () => {
  assert.equal(summaryLine('\n git status \n'), 'git status');
  assert.equal(summaryLine('a\nb'), 'a (+1 more line)');
  assert.equal(summaryLine('a\nb\n\nc'), 'a (+2 more lines)');
  assert.equal(summaryLine(''), '');
});
test('only consequential commands ask for their place', () => {
  for (const command of ['git push', 'git -C x push --force', 'git reset --hard HEAD', 'gh pr merge 4', 'npm publish', 'rm -rf dist', 'git branch -D old'])
    assert.ok(needsPlace('bash', command), command);
  for (const command of ['git status', 'git log --oneline', 'cargo test', 'git reset HEAD a', 'npm run build'])
    assert.ok(!needsPlace('bash', command), command);
  assert.ok(!needsPlace('write_file', 'docs/git push.md'), 'a file edit is not a command');
});
