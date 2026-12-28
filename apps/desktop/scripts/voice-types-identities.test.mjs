import assert from 'node:assert/strict';
import { mkdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const out = '.tmp/voice-types-identities';
mkdirSync(out, { recursive: true });
const asset = name => readFileSync(new URL(`../src-tauri/src/types/${name}`, import.meta.url), 'utf8');

test(`${browserName}: Voice settings play a sample reply and can stop it`, async t => {
  const page = await preview(t);
  page.setDefaultTimeout(6000);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals;
    const invoke = ipc.invoke.bind(ipc);
    window.spoken = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'read_aloud') { window.spoken.push(args.text); return null; }
      return invoke(cmd, args);
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'voice';
    ui.settingsOpen = true;
  });
  const play = page.getByRole('button', { name: 'Play sample' });
  await play.scrollIntoViewIfNeeded();
  assert.deepEqual(await page.evaluate(() => window.spoken), [], 'opening settings plays nothing');
  await play.click();
  await page.waitForFunction(() => window.spoken.length === 1);
  assert.match(await page.evaluate(() => window.spoken[0]), /this is Dial/);
  await page.evaluate(() => { const p = window.__preview; p.patch({ voice: { ...p.snap.voice, reading: true } }); });
  await page.locator('.s-row', { hasText: 'Speaker' }).getByRole('button', { name: 'Stop', exact: true }).click();
  await page.waitForFunction(() => window.spoken.at(-1) === null);
});

test(`${browserName}: reading an answer keeps Stop and Voice settings together`, async t => {
  const page = await preview(t);
  await page.getByRole('button', { name: 'Read aloud', exact: true }).last().press('Enter');
  await page.evaluate(() => {
    const p = window.__preview;
    p.patch({ voice: { ...p.snap.voice, reading: true } });
  });
  const footer = page.locator('.message-footer').filter({ has: page.getByRole('button', { name: 'Stop reading', exact: true }) });
  await footer.getByRole('button', { name: 'Voice settings' }).press('Enter');
  await page.getByRole('button', { name: 'Stop', exact: true }).filter({ visible: true }).first().waitFor();
  await page.getByRole('dialog', { name: 'Settings' }).getByText('Speech program', { exact: true }).first().waitFor();
});

test(`${browserName}: blocked Kokoro offers Piper without starting a download`, async t => {
  const page = await preview(t);
  await page.evaluate(async () => {
    const ipc = window.__dialDevInternals;
    const invoke = ipc.invoke.bind(ipc);
    window.choices = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'doctor_report') return { notes: [], capabilities: [
        { id: 'kokoro', name: 'Kokoro', supported: false, installed: false },
      ] };
      if (cmd === 'voice_setup' && args.kind === 'speaker') {
        if (args.choice) window.choices.push(args.choice);
        return { ready: false, options: [{ id: 'piper:ryan', label: 'Ryan' }] };
      }
      return invoke(cmd, args);
    };
    const { ui } = await import('/src/ui.ts');
    ui.settingsTab = 'health';
    ui.settingsOpen = true;
  });
  const picker = page.getByRole('combobox', { name: 'Piper voice' });
  await picker.selectOption('piper:ryan');
  assert.equal(await page.locator('.s-row', { hasText: 'Kokoro-82M' }).getByRole('button').count(), 0);
  assert.deepEqual(await page.evaluate(() => window.choices), []);
});

test(`${browserName}: pasted templates preview fields before applying and reject invalid changes`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 650 } });
  await page.goto(new URL('/dev/type-tools.html', page.url()).href);
  await page.getByRole('button', { name: 'Templates' }).click();
  await page.getByLabel('Template', { exact: true }).selectOption('Paste JSON');
  const raw = page.getByLabel('Shared template JSON');
  const apply = page.getByRole('button', { name: 'Use template' });
  await raw.fill(JSON.stringify({ version: 1, layout: 'collection', fields: [{ key: 'title', kind: 'text', label: 'Shipment' }] }));
  await page.getByRole('status').filter({ hasText: 'Shipment' }).waitFor();
  assert.ok(await apply.isEnabled());
  await raw.fill('{}');
  await page.getByRole('alert').waitFor();
  assert.ok(await apply.isDisabled());
});

test(`${browserName}: empty Types and Identities explain themselves with one example`, async t => {
  const page = await preview(t, { state: 'session', ready: '.sidebar' });
  page.setDefaultTimeout(6000);
  await page.evaluate(async () => {
    const { types } = await import('/src/savedTypes.ts');
    const { identities } = await import('/src/identities.ts');
    Object.assign(types, { list: [], loaded: true, listError: '' });
    Object.assign(identities, { list: [], loaded: true, listError: '' });
  });
  const typeHelp = page.getByText('For example, a Cookbook', { exact: false });
  const identityHelp = page.getByText('For example, a Reviewer', { exact: false });
  const sidebar = page.locator('.sidebar');
  await sidebar.getByRole('button', { name: 'Identities', exact: true }).click();
  await identityHelp.waitFor();
  await page.screenshot({ path: `${out}/identities-empty.png` });
  await sidebar.getByRole('button', { name: 'Types', exact: true }).click();
  await typeHelp.waitFor();
  await page.screenshot({ path: `${out}/types-empty.png` });
  await page.getByRole('button', { name: 'New type', exact: true }).click();
  await typeHelp.waitFor({ state: 'hidden' });
});

test(`${browserName}: a Type follows the app theme, and still works without one`, async t => {
  const page = await preview(t);
  page.setDefaultTimeout(6000);
  const html = asset('layout.html').replace('__DIAL_LAYOUT__', 'collection').replace('<head>', `<head><script>${asset('runtime.js')}</script>`);
  await page.setContent('<iframe width="700" height="500" sandbox="allow-scripts"></iframe>');
  await page.evaluate(html => {
    const frame = document.querySelector('iframe');
    window.post = data => frame.contentWindow.postMessage({ dial: 1, ...data }, '*');
    window.data = theme => window.post({ kind: 'data', theme, type: { name: 'Books', fields: [{ key: 'title', kind: 'text', label: 'Title' }] }, items: [{ id: 'a', fields: { title: 'Emma' } }] });
    addEventListener('message', ({ data }) => { if (data.kind === 'ready') window.data(); });
    frame.srcdoc = html;
  }, html);
  const app = page.frameLocator('iframe');
  const card = app.locator('article').first();
  await card.waitFor();
  const look = () => card.evaluate(el => [getComputedStyle(el).backgroundColor, getComputedStyle(el).color]);
  assert.deepEqual(await look(), ['rgb(255, 255, 255)', 'rgb(0, 0, 0)'], 'system colours without a theme');
  const dark = { scheme: 'dark', values: { bg: '#141618', surface: '#1b1e21', text: '#ececec' } };
  await page.evaluate(theme => window.data(theme), dark);
  await app.locator('html[data-dial-theme="dark"]').waitFor();
  assert.deepEqual(await look(), ['rgb(27, 30, 33)', 'rgb(236, 236, 236)']);
  await page.screenshot({ path: `${out}/type-dark.png` });
  await page.evaluate(() => window.post({ kind: 'theme', theme: { scheme: 'light', values: { surface: '#fcfcfb', text: '#161616' } } }));
  await app.locator('html[data-dial-theme="light"]').waitFor();
  assert.deepEqual(await look(), ['rgb(252, 252, 251)', 'rgb(22, 22, 22)']);
  assert.equal(await app.locator('html').evaluate(() => dial.items.length), 1, 'a theme change keeps the data');
});

test(`${browserName}: keyboard users can edit a different Identity without switching`, async t => {
  const page = await preview(t);
  await page.evaluate(async () => {
    const { identities, identityApi } = await import('/src/identities.ts');
    identities.list = ['Reviewer', 'Writer'].map(name => ({ id: name, name, icon: '◈', fileCount: 0, linkCount: 0, docCount: 0 }));
    identityApi.get = async id => ({ def: { id, name: id, files: [], links: [], docs: [] }, agentsMd: '', links: [], docs: [], resourcesDir: '' });
  });
  await page.locator('.rail-foot').getByRole('button', { name: 'Identities', exact: true }).press('Enter');
  const tray = page.getByRole('region', { name: 'Identities' });
  const reviewer = tray.getByRole('button', { name: /◈ Reviewer/ });
  await reviewer.press('Space');
  await reviewer.and(page.getByRole('button', { pressed: true })).waitFor();
  const writer = tray.getByRole('button', { name: /◈ Writer/ });
  await writer.press(browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab');
  await page.keyboard.press('Enter');
  await page.getByRole('button', { name: 'Close Identity editor' }).waitFor();
  assert.equal(await page.evaluate(async () => (await import('/src/ui.ts')).ui.identityEditorId), 'Writer');
  assert.equal(await reviewer.getAttribute('aria-pressed'), 'true');
  await page.screenshot({ path: `${out}/edit-other.png` });
});

async function typePage(t, hasApp) {
  const page = await preview(t, { viewport: { width: 390, height: 680 } });
  await page.evaluate(async hasApp => {
    const { openType, typeApi } = await import('/src/savedTypes.ts');
    const { sessionId, workspace } = window.__preview.snap;
    typeApi.get = async () => ({ def: { id: 'desk', name: 'Desk', fields: [], sessions: { [workspace.root]: sessionId } },
      items: [], hasApp, appVersion: 'v1', assets: '' });
    await openType('desk');
  }, hasApp);
  return page;
}

test(`${browserName}: Type restore requires confirmation and a fresh revision after conflict`, async t => {
  const page = await typePage(t, false);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.restores = [];
    let revision = 0;
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'type_history') return { revision: String(++revision), versions: [
        { key: 'prior', sequence: 2, at: 1700000000, count: 3, before: 'items' },
      ] };
      if (cmd === 'type_restore') {
        window.restores.push(args);
        if (revision === 1) throw Error('History changed');
        return;
      }
      return invoke(cmd, args);
    };
  });
  await page.getByRole('group', { name: 'Type tools' }).getByRole('button', { name: 'History' }).click();
  const history = page.getByRole('dialog', { name: 'Version history' });
  const select = history.getByRole('button', { name: /Restore version 2/ });
  const confirm = page.getByRole('button', { name: 'Restore', exact: true });
  await select.press('Enter');
  await confirm.waitFor();
  await page.keyboard.press('Escape');
  await select.press('Enter');
  assert.deepEqual(await page.evaluate(() => window.restores), []);
  await confirm.click();
  await history.getByRole('alert').waitFor();
  assert.equal(await select.count(), 0, 'stale versions cannot be restored again');
  await page.screenshot({ path: `${out}/restore-conflict.png` });
  await history.getByRole('button', { name: 'Reload history' }).click();
  await select.press('Enter');
  await confirm.click();
  await history.waitFor({ state: 'hidden' });
  assert.deepEqual(await page.evaluate(() => window.restores), ['1', '2'].map(revision => ({ id: 'desk', key: 'prior', revision })));
});

test(`${browserName}: Type generation reviews the prompt before sending and keeps provider failures private`, async t => {
  const page = await typePage(t, true);
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.prompts = [];
    ipc.invoke = async (cmd, args) => {
      if (cmd === 'types_generate') {
        window.prompts.push(args.prompt);
        throw Error('Private provider URL unreachable');
      }
      return invoke(cmd, args);
    };
  });
  const frame = page.locator('.type-view .app-frame');
  await frame.evaluate((el, html) => { el.srcdoc = html; }, `<script>${asset('runtime.js')}</script>
    <button>Draft</button><output></output><script>
      document.querySelector('button').onclick = async () => {
        try { await dial.generate('Draft a plan'); }
        catch (error) { document.querySelector('output').textContent = error.message; }
      };
    </script>`);
  const app = frame.contentFrame();
  await app.getByRole('button', { name: 'Draft' }).click();
  await page.getByRole('dialog').getByText('Draft a plan').waitFor();
  await page.screenshot({ path: `${out}/generation.png` });
  assert.deepEqual(await page.evaluate(() => window.prompts), []);
  await page.getByRole('button', { name: 'Generate', exact: true }).click();
  await app.getByText(/Generation failed/).waitFor();
  assert.doesNotMatch(await app.locator('output').textContent(), /Private provider/);
  assert.deepEqual(await page.evaluate(() => window.prompts), ['Draft a plan']);
});
