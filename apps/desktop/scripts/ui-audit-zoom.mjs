// From apps/desktop after preview:ui --fixtures (Chromium; DIAL_UI_BROWSER=webkit also works):
//   node --test --test-concurrency=1 scripts/ui-audit-zoom.mjs
// Every shared audit scene at 200% zoom, emulated as the 640×400 CSS viewport a 1280×800 window has
// at that zoom (the way webview zoom reflows layout; not the native zoom setting). For each scene:
//   - page content does not overflow sideways,
//   - every visible enabled control in the top layer (the open dialog, else the page) can be
//     scrolled to, then lies inside the viewport and is what a pointer at its centre hits.
// Results go to .tmp/ui-audit/zoom-<engine>.json. DIAL_AUDIT_INJECT=covered lays a fixed sheet over
// the page's lower half, which must fail.
import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { after, test } from 'node:test';
import { browserName } from './transcript-preview.mjs';
import { openScene, scenes } from './ui-audit-scenes.mjs';

const VIEWPORT = { width: 640, height: 400 };
const CONTROLS = 'button,a[href],input:not([type=hidden]),select,textarea,[role=button],[role=tab],[role=menuitem],[role=option],[role=switch],[role=checkbox],[tabindex="0"]';
const results = [];
mkdirSync('.tmp/ui-audit', { recursive: true });
after(() => writeFileSync(`.tmp/ui-audit/zoom-${browserName}.json`, `${JSON.stringify(results, null, 2)}\n`));

for (const scene of scenes) {
  test(`${browserName}: 200% zoom keeps every control reachable — ${scene.name}`, async t => {
    const page = await openScene(t, { ...scene, viewport: VIEWPORT });
    if (process.env.DIAL_AUDIT_INJECT === 'covered') {
      await page.evaluate(() => document.body.append(Object.assign(document.createElement('div'),
        { style: 'position:fixed;left:0;right:0;bottom:0;height:50%;z-index:2147483647;background:#0000' })));
    }
    const overflow = await page.evaluate(() => Math.max(document.body.scrollWidth, document.getElementById('app')?.scrollWidth ?? 0) - innerWidth);
    const count = await page.evaluate(selector => {
      // The top layer: an open modal, else the inspector while it floats over the conversation as a
      // drawer (below 800px; focus moving behind it puts it away, which the state tests cover).
      const floating = [...document.querySelectorAll('aside.inspector')].find(el => el.getBoundingClientRect().width > 0 && getComputedStyle(el).position === 'absolute');
      const top = [...document.querySelectorAll('dialog[open],[aria-modal=true]')].filter(el => el.getClientRects().length).at(-1) ?? floating ?? document;
      const controls = [...top.querySelectorAll(selector)].filter(el => {
        if (!el.getClientRects().length || el.matches(':disabled,[aria-disabled=true],[inert] *') || el.closest('[inert],[aria-hidden=true]')) return false;
        // Content of a closed disclosure is not on screen; its summary is.
        if (el.closest('details:not([open])') && !el.closest('summary')) return false;
        const style = getComputedStyle(el);
        return style.visibility !== 'hidden' && style.opacity !== '0' && el.offsetWidth > 1 && el.offsetHeight > 1;
      });
      controls.forEach((el, i) => { el.dataset.zoomAudit = String(i); });
      return controls.length;
    }, CONTROLS);
    const unreachable = [], gone = [];
    for (let i = 0; i < count; i++) {
      const control = page.locator(`[data-zoom-audit="${i}"]`);
      // A cue can retire once reaching an earlier control satisfies it (the question card's
      // "N more options" goes when focus scrolls the last option into view). Record, don't judge.
      if (!await control.count()) { gone.push(i); continue; }
      const problem = await control.evaluate(el => {
        const name = (el.getAttribute('aria-label') || el.textContent || el.getAttribute('title') || el.getAttribute('placeholder') || el.tagName).trim().replace(/\s+/g, ' ').slice(0, 50);
        // Reach it the way a keyboard user does: focus scrolls it into view and reveals
        // hover-only action bars (`:focus-within`).
        el.focus({ preventScroll: true });
        el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
        for (let n = el; n; n = n.parentElement) if (getComputedStyle(n).opacity === '0') return `${name}: invisible while focused`;
        // The part of the control left visible by every clipping ancestor and the window.
        let { left, top, right, bottom } = el.getBoundingClientRect();
        [left, top, right, bottom] = [Math.max(left, 0), Math.max(top, 0), Math.min(right, innerWidth), Math.min(bottom, innerHeight)];
        for (let n = el.parentElement; n && n !== document.body; n = n.parentElement) {
          if (getComputedStyle(n).overflow === 'visible') continue;
          const r = n.getBoundingClientRect();
          [left, top, right, bottom] = [Math.max(left, r.left), Math.max(top, r.top), Math.min(right, r.right), Math.min(bottom, r.bottom)];
        }
        if (right - left < 2 || bottom - top < 2) return `${name}: clipped out of view`;
        const hit = document.elementFromPoint((left + right) / 2, (top + bottom) / 2);
        if (!hit || !(el.contains(hit) || hit.contains(el) && hit.closest(':is(label, [role=switch], [role=checkbox])'))) {
          return `${name}: covered by ${hit ? hit.tagName.toLowerCase() + (typeof hit.className === 'string' && hit.className.trim() ? '.' + hit.className.trim().split(/\s+/)[0] : '') : 'nothing'}`;
        }
        return null;
      }).catch(error => `#${i}: ${error.message.split('\n')[0]}`);
      if (problem) unreachable.push(problem);
    }
    if (gone.length) t.diagnostic(`retired while reaching earlier controls: ${gone.join(', ')}`);
    results.push({ scene: scene.name, controls: count, overflow, unreachable, gone });
    t.diagnostic(`${count} controls`);
    assert.ok(overflow <= 1, `content overflows sideways by ${overflow}px`);
    assert.ok(count > 0, 'no controls found');
    assert.deepEqual(unreachable, []);
  });
}

test(`${browserName}: 200% zoom — Tab from the floating inspector into the conversation puts the drawer away`, async t => {
  const page = await openScene(t, { ...scenes.find(s => s.name === 'inspector-plan'), state: 'idle', viewport: VIEWPORT });
  const drawer = page.locator('aside.inspector');
  await drawer.waitFor();
  assert.ok(await drawer.evaluate(el => getComputedStyle(el).position === 'absolute'), 'the inspector floats at 640px');
  // Shift+Tab from the prompt would leave the drawer; focusing a covered conversation control is the
  // same event a keyboard user produces.
  const behind = page.locator('main .transcript button:not([disabled])').first();
  await behind.focus();
  await drawer.waitFor({ state: 'hidden' });
  assert.ok(await behind.evaluate(el => el === document.activeElement), 'focus stays where it went');
  // Focus in the title bar (the drawer's own toggle) leaves it open.
  await page.evaluate(async () => { const { ui } = await import('/src/ui.ts'); ui.inspectorOpen = true; });
  await drawer.waitFor();
  await page.locator('.topbar button').first().focus();
  await page.waitForTimeout(200);
  assert.ok(await drawer.isVisible(), 'title bar focus keeps the drawer');
});
