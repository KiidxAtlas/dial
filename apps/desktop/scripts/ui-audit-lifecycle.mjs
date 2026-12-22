// From apps/desktop after preview:ui --fixtures (Chromium; DIAL_UI_BROWSER=webkit also works):
//   node --test --test-concurrency=1 scripts/ui-audit-lifecycle.mjs
// Lifecycle of temporary surfaces: every distinct control across the shared audit scenes that opens
// a menu, listbox, popover, tooltip or dialog is opened from the keyboard (focus, Enter) in a fresh
// page, then closed with Escape. After Escape:
//   - every surface it opened is hidden or removed (no leftovers),
//   - the opener reads aria-expanded="false" again when it announces expansion,
//   - focus is back on the opener,
//   - a surrounding modal (Settings, palette) is still open: Escape closes the innermost layer only.
// Controls that open nothing temporary (inline disclosures) are recorded as `inline` and not judged.
// Results go to .tmp/ui-audit/lifecycle-<engine>.json. DIAL_LIFECYCLE_INJECT=sticky adds a menu
// that ignores Escape, which must fail.
import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { after, test } from 'node:test';
import { browserName } from './transcript-preview.mjs';
import { openScene, scenes } from './ui-audit-scenes.mjs';

/** Surfaces that are temporary by role or mechanism. */
const SURFACE = '[role=menu],[role=listbox],[role=tooltip],[role=dialog],[role=alertdialog],dialog[open],[popover]';

/** Marks candidate openers in DOM order (inside the top modal when one is open). */
function markOpeners() {
  const ownerOf = el => {
    while (el && !el.__vnode?.ctx && !el.__vueParentComponent) el = el.parentElement;
    let component = el?.__vnode?.ctx ?? el?.__vueParentComponent;
    while (component && !component.type.__file) component = component.parent;
    const file = component?.type.__file;
    return file ? file.slice(file.lastIndexOf('/src/') + 5) : '?';
  };
  for (const old of document.querySelectorAll('[data-audit-opener]')) delete old.dataset.auditOpener;
  const scope = document.querySelector('dialog:modal, [aria-modal=true]') ?? document;
  return [...scope.querySelectorAll('[aria-expanded="false"],[aria-haspopup]:not([aria-haspopup=false]):not([aria-expanded="true"])')]
    .filter(el => el.getClientRects().length && !el.matches(':disabled,[aria-disabled=true],input,textarea'))
    .map((el, index) => {
      el.dataset.auditOpener = String(index);
      const name = (el.getAttribute('aria-label') || el.textContent || el.getAttribute('title') || '').trim().replace(/\s+/g, ' ').slice(0, 60);
      return { index, name, owner: ownerOf(el), haspopup: el.getAttribute('aria-haspopup'), expands: el.hasAttribute('aria-expanded') };
    });
}

/** Openers whose surface deliberately sends focus elsewhere on Escape, by `owner|name` prefix. */
const FOCUS_ELSEWHERE = new Map([
  // The conversation model picker is a composer accessory (also opened by shortcut with no trigger
  // focused): closing it returns to the prompt via focusComposer(). Role pickers return to their trigger.
  ['components/ModelPicker.vue|', 'textarea Prompt'],
]);
/** Visible temporary surfaces, each tagged so it can be found again: by role or mechanism, or a
 *  floating layer (absolute or fixed with a stacking z-index, like the `--z-popover` menus). */
function visibleSurfaces(selector) {
  const shown = el => el.getClientRects().length && getComputedStyle(el).visibility !== 'hidden';
  const floating = el => {
    const style = getComputedStyle(el);
    if (!['absolute', 'fixed'].includes(style.position) || style.zIndex === 'auto' || Number(style.zIndex) < 10) return false;
    const box = el.getBoundingClientRect();
    return box.width >= 40 && box.height >= 20;
  };
  return [...document.querySelectorAll(`${selector},body *`)].filter(el => shown(el) && (el.matches(selector) || floating(el)))
    .map(el => {
      el.dataset.auditSurface ??= Math.random().toString(36).slice(2);
      return el.dataset.auditSurface;
    });
}
function afterEscape({ index, opened, modalBefore }) {
  const opener = document.querySelector(`[data-audit-opener="${index}"]`);
  const left = opened.filter(id => {
    const el = document.querySelector(`[data-audit-surface="${id}"]`);
    return el?.isConnected && el.getClientRects().length && getComputedStyle(el).visibility !== 'hidden';
  });
  const active = document.activeElement;
  return {
    left,
    openerGone: !opener?.isConnected,
    expanded: opener?.getAttribute('aria-expanded') ?? null,
    focusBack: !!opener && (active === opener || opener.contains(active)),
    focus: active ? `${active.tagName.toLowerCase()} ${(active.getAttribute('aria-label') || active.textContent || '').trim().slice(0, 40)}` : null,
    modalStillOpen: modalBefore ? !!document.querySelector('dialog:modal, [aria-modal=true]') : null,
  };
}

const frames = page => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
const key = c => `${c.owner}|${c.name}`;
const tested = new Set();
const results = [];

const open = async (t, scene) => {
  const page = await openScene(t, scene);
  if (process.env.DIAL_LIFECYCLE_INJECT === 'sticky') await page.evaluate(() => {
    const button = Object.assign(document.createElement('button'), { textContent: 'Injected sticky menu' });
    button.setAttribute('aria-haspopup', 'menu');
    button.setAttribute('aria-expanded', 'false');
    button.addEventListener('click', () => {
      const menu = Object.assign(document.createElement('div'), { textContent: 'stays' });
      menu.setAttribute('role', 'menu');
      document.body.append(menu);
      button.setAttribute('aria-expanded', 'true');
    });
    (document.querySelector('dialog:modal, [aria-modal=true]') ?? document.body).prepend(button);
  });
  return page;
};

for (const scene of scenes) {
  test(`${browserName}: temporary surfaces close on Escape and return focus — ${scene.name}`, async t => {
    const first = await open(t, scene);
    const openers = (await first.evaluate(markOpeners)).filter(c => !tested.has(key(c)));
    await first.close();
    for (const control of openers) {
      tested.add(key(control));
      const page = await open(t, scene);
      const at = (await page.evaluate(markOpeners)).find(c => key(c) === key(control));
      if (!at) { results.push({ scene: scene.name, ...control, outcome: 'not reproducible' }); await page.close(); continue; }
      try {
        const modalBefore = await page.evaluate(() => !!document.querySelector('dialog:modal, [aria-modal=true]'));
        const before = await page.evaluate(visibleSurfaces, SURFACE);
        const opener = page.locator(`[data-audit-opener="${at.index}"]`);
        await opener.focus({ timeout: 1500 });
        await page.keyboard.press('Enter');
        await frames(page);
        await page.waitForTimeout(100);
        const opened = (await page.evaluate(visibleSurfaces, SURFACE)).filter(id => !before.includes(id));
        if (!opened.length) { results.push({ scene: scene.name, ...control, outcome: 'inline' }); await page.close(); continue; }
        await page.keyboard.press('Escape');
        await frames(page);
        await page.waitForTimeout(250);
        const state = await page.evaluate(afterEscape, { index: at.index, opened, modalBefore });
        const problems = [
          state.left.length && 'surface left open',
          !state.openerGone && control.expands && state.expanded !== 'false' && `aria-expanded ${state.expanded}`,
          !state.openerGone && !state.focusBack
            && ![...FOCUS_ELSEWHERE].some(([prefix, focus]) => key(control).startsWith(prefix) && state.focus?.startsWith(focus))
            && `focus on ${state.focus}`,
          state.openerGone && 'opener removed',
          modalBefore && !state.modalStillOpen && 'closed the surrounding modal too',
        ].filter(Boolean);
        results.push({ scene: scene.name, ...control, opened: opened.length, outcome: problems.length ? problems.join('; ') : 'closed', focus: state.focus });
      } catch (error) {
        results.push({ scene: scene.name, ...control, outcome: 'not operable', error: error.message.split('\n')[0] });
      }
      await page.close();
    }
  });
}

after(() => {
  mkdirSync('.tmp/ui-audit', { recursive: true });
  const counts = {};
  for (const r of results) counts[r.outcome] = (counts[r.outcome] ?? 0) + 1;
  writeFileSync(`.tmp/ui-audit/lifecycle-${browserName}.json`, JSON.stringify({ engine: browserName, counts, results }, null, 2) + '\n');
  console.log(`lifecycle ${browserName}: ${results.length} openers`, JSON.stringify(counts));
  const unexpected = results.filter(r => !['closed', 'inline'].includes(r.outcome));
  assert.deepEqual(unexpected.map(r => `${r.outcome}: ${key(r)} (${r.scene})`), [], 'temporary surfaces that did not close cleanly');
});
