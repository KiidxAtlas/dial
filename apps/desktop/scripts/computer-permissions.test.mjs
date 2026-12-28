import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const capability = JSON.parse(readFileSync(new URL('../src-tauri/capabilities/default.json', import.meta.url)));
const allowed = capability.permissions.find(p => p.identifier === 'opener:allow-open-url').allow.map(a => a.url);

for (const [backend, buttons] of [['macos', 1], ['linux', 0]]) {
  test(`${browserName}: a missing ${backend} permission says why and leads to an allowed settings pane`, async t => {
    const page = await preview(t, { state: 'idle' });
    await page.evaluate(async backend => {
      const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
      window.opened = [];
      ipc.invoke = async (cmd, args) => {
        if (cmd === 'plugin:opener|open_url') { window.opened.push(args.url); return null; }
        const result = await invoke(cmd, args);
        return cmd === 'engine_call' && args.method === 'computer_status' ? { ...result, capabilities: { ...result.capabilities, backend, capturePermission: window.granted ? 'granted' : 'denied' } } : result;
      };
      const { ui } = await import('/src/ui.ts');
      ui.settingsTab = 'integrations';
      ui.settingsOpen = true;
    }, backend);
    const settings = page.getByRole('dialog', { name: 'Settings' });
    await settings.getByText('Screen Recording is off').waitFor();
    await settings.getByText(/Lets Dial take the screenshots it works from/).waitFor();
    assert.equal(await settings.getByText('Accessibility is off').count(), 0, 'a granted permission is not listed');
    const open = settings.getByRole('button', { name: 'Open Screen Recording settings' });
    assert.equal(await open.count(), buttons);
    if (buttons) {
      await open.press('Enter');
      const [url] = await page.evaluate(() => window.opened);
      assert.ok(allowed.includes(url), `${url} is not allowed by the app's capability`);
    } else assert.equal(await settings.getByText(/System Settings → Privacy/).count(), 0);
    await page.evaluate(() => { window.granted = true; });
    const group = settings.locator('.s-group', { hasText: 'Screen Recording is off' });
    await group.getByRole('button', { name: 'Check again' }).press('Enter');
    await settings.getByText('Screen Recording is off').waitFor({ state: 'detached' });
    await settings.getByText(/Screenshots are scaled/).waitFor();
  });
}
