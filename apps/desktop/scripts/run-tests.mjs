import { spawnSync } from 'node:child_process';
import { readdirSync } from 'node:fs';

// Script suites use the browser preview unless explicitly safe for test-logic.
const logic = ['compatibility.test.mjs', 'live-point.test.mjs'];
const chromiumOnly = ['live-chat.test.mjs', 'live-screen.test.mjs', 'live-session.test.mjs'];
const suite = process.argv[2];
const args = ['--test'];
if (suite === 'logic') {
  args.push('src/**/*.test.mjs', 'packaging/runtime/**/*.test.mjs', ...logic.map(file => `scripts/${file}`));
} else if (suite === 'ui') {
  // Each suite starts a Vite server in the same project.
  args.push('--test-concurrency=1');
  for (const file of readdirSync('scripts').sort()) {
    if (!file.endsWith('.test.mjs') || logic.includes(file)) continue;
    if (process.env.DIAL_UI_BROWSER === 'webkit' && chromiumOnly.includes(file)) continue;
    args.push(`scripts/${file}`);
  }
  if (args.length === 2) throw new Error('No browser suites found');
} else {
  throw new Error('Expected logic or ui');
}
const result = spawnSync(process.execPath, args, { stdio: 'inherit' });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
