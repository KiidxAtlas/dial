// Shared scene list for the rendered-UI audits (ui-audit-a11y, ui-audit-states): core preview
// states, overlays, every inspector tab and every registered Settings page, on synthetic fixtures.
import { readFileSync } from 'node:fs';
import { preview } from './transcript-preview.mjs';

const settingsPages = (() => {
  const source = readFileSync('src/settingsNav.ts', 'utf8');
  const block = source.slice(source.indexOf('export const PAGES'), source.indexOf('const BY_ID'));
  return [...block.matchAll(/\{ id: "([a-z-]+)"/g)].map(m => m[1]);
})();
const INSPECTOR = ['plan', 'changes', 'activity', 'workers', 'peers', 'files', 'terminal', 'browser', 'app', 'boards'];
const ui = fn => page => page.evaluate(async source => {
  const { ui } = await import('/src/ui.ts');
  new Function('ui', source)(ui);
}, `(${fn})(ui)`);

export const scenes = [
  ...['idle', 'session', 'approvals', 'reusable', 'question', 'empty', 'offline', 'long', 'companion'].map(state => ({ name: state, state })),
  { name: 'welcome', state: 'empty', open: page => page.evaluate(() => window.__preview.patch({ workspace: null })), settle: '.welcome' },
  { name: 'palette', open: ui(ui => { ui.paletteOpen = true; }) },
  { name: 'shortcuts', open: ui(ui => { ui.shortcutsOpen = true; }) },
  { name: 'model-picker', open: ui(ui => { ui.modelPickerOpen = true; }) },
  { name: 'routines', open: async page => {
    // In a narrow window the sidebar is a drawer; open it first, as a person would.
    if (!await page.locator('.sidebar .routines-row').isVisible()) await page.locator('.topbar .show-sidebar').press('Enter');
    await page.locator('.sidebar .routines-row').press('Enter');
  }, settle: '[role=dialog]' },
  ...INSPECTOR.map(tab => ({ name: `inspector-${tab}`, viewport: { width: 1440, height: 900 },
    open: page => page.evaluate(async tab => { const { ui } = await import('/src/ui.ts'); ui.inspectorOpen = true; ui.inspectorTab = tab; }, tab) })),
  ...settingsPages.map(tab => ({ name: `settings-${tab}`,
    open: page => page.evaluate(async tab => { const { ui } = await import('/src/ui.ts'); ui.settingsTab = tab; ui.settingsOpen = true; }, tab),
    settle: '[role=dialog]' })),
];

/** Open `scene` in a fresh isolated page and wait until it has settled. */
export async function openScene(t, scene) {
  const page = await preview(t, { state: `${scene.state ?? 'idle'}&theme=light`, viewport: scene.viewport ?? { width: 1280, height: 800 },
    ready: scene.state === 'offline' ? '.composer.offline' : 'textarea[data-prompt]' });
  if (scene.open) await scene.open(page);
  if (scene.settle) await page.locator(scene.settle).first().waitFor();
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await page.waitForTimeout(150);
  return page;
}
