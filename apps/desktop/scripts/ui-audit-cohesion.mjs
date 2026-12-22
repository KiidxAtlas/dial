// From apps/desktop after preview:ui --fixtures (Chromium; DIAL_UI_BROWSER=webkit also works):
//   node --test --test-concurrency=1 scripts/ui-audit-cohesion.mjs
// Visual cohesion by computed style: in every shared audit scene, each visible element that shows
// text or is a control is read for font size, font family, corner radius and (controls only)
// height. Values off the design scale in src/styles.css (--text-*, --radius-*, --control-height)
// are grouped by owning component and selector, so a stray 15.5px label or 7px corner stands out.
// Report: .tmp/ui-audit/cohesion-<engine>.json. Content the user or model wrote (rendered Markdown,
// code, media, embedded apps) and decorative glyph sizes are excluded; see SKIP.
// The test fails when an off-scale value appears that is not listed in ACCEPTED with a reason.
// Known answer: DIAL_COHESION_INJECT=stray adds a 15.5px label with a 7px corner, which must fail.
import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { after, test } from 'node:test';
import { browserName } from './transcript-preview.mjs';
import { openScene, scenes } from './ui-audit-scenes.mjs';

const css = readFileSync('src/styles.css', 'utf8');
const tokens = prefix => [...css.matchAll(new RegExp(`--${prefix}-[a-z]+:\\s*([\\d.]+)px`, 'g'))].map(m => Number(m[1]));
/**
 * Steps used across several components that have no token yet (recorded, not endorsed: a token
 * for each would let the scale live in one place). A value outside tokens and these steps fails.
 */
const DE_FACTO = {
  fontSize: new Map([
    [15, 'reading size: answers, user messages, palette field, sheet title'],
    [12, 'secondary descriptions and rail headings (s-desc, rail-head, notes)'],
    [10.5, 'key caps and tags (kbd, s-tag, changed marker)'],
    [11.5, 'monospace inside chips, which reads larger than the UI face at the same size'],
    [32, 'display headings (welcome)'],
    [28, 'empty chat heading'],
  ]),
  radius: new Map([
    [11, 'settings cards and rows (s-row, s-tiles, s-empty)'],
    [5, 'small rows and key caps (kbd, file rows, terminal tabs)'],
    [13, 'user message bubble'],
  ]),
};
const SCALE = {
  fontSize: [...new Set([...tokens('text'), ...DE_FACTO.fontSize.keys()])],
  radius: [0, ...new Set([...tokens('radius'), ...DE_FACTO.radius.keys()])],
  controlHeight: [Number(css.match(/--control-height:\s*([\d.]+)px/)[1])],
  families: [...css.matchAll(/--font-[a-z]+:\s*"?([^",;]+)/g)].map(m => m[1].trim()),
};
/** Containers whose inside is authored content, not app chrome. */
const SKIP = '.markdown, .md, pre, code, .code, svg, img, video, canvas, iframe, .xterm, .cm-editor, [data-user-content]';

/** Single sites off the scale on purpose, by `property|owner|selector` prefix → reason. */
const ACCEPTED = new Map([
  ['font-size|components/identities/SidebarIdentities.vue|span.glyph', 'identity emoji glyph, sized as an icon'],
  ['radius|components/timeline/AssistantRow.vue|span', 'answer mark: a 9px square rotated into a diamond'],
  ['radius|components/Inspector.vue|input', '15px custom checkbox; 4px keeps its corner in proportion'],
]);
function collect([scale, skip]) {
  const ownerOf = el => {
    while (el && !el.__vnode?.ctx && !el.__vueParentComponent) el = el.parentElement;
    let component = el?.__vnode?.ctx ?? el?.__vueParentComponent;
    while (component && !component.type.__file) component = component.parent;
    const file = component?.type.__file;
    return file ? file.slice(file.lastIndexOf('/src/') + 5) : '?';
  };
  const selectorOf = el => el.tagName.toLowerCase() + [...el.classList].filter(c => !/^(v-|data-v)/.test(c)).slice(0, 2).map(c => `.${c}`).join('');
  const near = (v, list) => list.some(s => Math.abs(s - v) < 0.26);
  const out = [];
  const scope = document.querySelector('dialog:modal') ?? document.body;
  for (const el of scope.querySelectorAll('*')) {
    if (el.closest(skip) || !el.getClientRects().length) continue;
    const style = getComputedStyle(el);
    if (style.visibility === 'hidden' || Number(style.opacity) === 0) continue;
    const ownText = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim());
    const control = el.matches('button, input:not([type=checkbox]):not([type=radio]):not([type=range]):not([type=color]), select, [role=button], [role=tab], [role=menuitem], [role=option]');
    if (!ownText && !control && style.borderTopLeftRadius === '0px') continue;
    const where = `${ownerOf(el)}|${selectorOf(el)}`;
    if (ownText || control) {
      const size = parseFloat(style.fontSize);
      if (!near(size, scale.fontSize)) out.push({ property: 'font-size', where, value: `${size}px` });
      const family = style.fontFamily.split(',')[0].replace(/"/g, '').trim();
      // The first family of a --font-* token; anything else is an unstyled browser default.
      out.push({ property: 'font-family', where, value: family, info: scale.families.includes(family) });
    }
    const radius = parseFloat(style.borderTopLeftRadius);
    const box = el.getBoundingClientRect();
    // Fully round (pills, dots, avatars) is a shape, not a scale step.
    const round = style.borderTopLeftRadius.endsWith('%') || radius >= Math.min(box.width, box.height) / 2 - 0.5;
    if (radius && !round && !near(radius, scale.radius)) out.push({ property: 'radius', where, value: `${radius}px` });
    if (control && el.tagName !== 'TEXTAREA' && style.display !== 'inline' && box.height > 20 && box.height < 40
      && !near(box.height, scale.controlHeight)) out.push({ property: 'control-height', where, value: `${Math.round(box.height * 2) / 2}px`, info: true });
  }
  return out;
}

const findings = new Map();
for (const scene of scenes) {
  test(`${browserName}: styles stay on the design scale — ${scene.name}`, async t => {
    const page = await openScene(t, scene);
    if (process.env.DIAL_COHESION_INJECT === 'stray') await page.evaluate(() => {
      const label = Object.assign(document.createElement('div'), { textContent: 'Injected stray label' });
      Object.assign(label.style, { fontSize: '15.5px', borderRadius: '7px', padding: '4px', width: '200px' });
      (document.querySelector('dialog:modal') ?? document.body).prepend(label);
    });
    for (const f of await page.evaluate(collect, [SCALE, SKIP])) {
      const id = `${f.property}|${f.where}|${f.value}`;
      const entry = findings.get(id) ?? { ...f, count: 0, scenes: new Set() };
      entry.count++;
      entry.scenes.add(scene.name);
      findings.set(id, entry);
    }
    await page.close();
  });
}

after(() => {
  mkdirSync('.tmp/ui-audit', { recursive: true });
  const rows = [...findings.values()].map(f => ({ ...f, scenes: [...f.scenes] }))
    .sort((a, b) => a.property.localeCompare(b.property) || b.count - a.count);
  const families = {};
  for (const r of rows.filter(r => r.property === 'font-family')) families[r.value] = (families[r.value] ?? 0) + r.count;
  const heights = {};
  for (const r of rows.filter(r => r.property === 'control-height')) heights[r.value] = (heights[r.value] ?? 0) + r.count;
  const off = rows.filter(r => !r.info);
  writeFileSync(`.tmp/ui-audit/cohesion-${browserName}.json`, JSON.stringify({ engine: browserName, scale: SCALE, families, heights, off }, null, 2) + '\n');
  console.log(`cohesion ${browserName}: ${off.length} off-scale style sites`, JSON.stringify({ families, heights }));
  const unexplained = off.filter(r => ![...ACCEPTED.keys()].some(k => `${r.property}|${r.where}`.startsWith(k)));
  assert.deepEqual(unexplained.map(r => `${r.property} ${r.value}: ${r.where} ×${r.count} (${r.scenes.slice(0, 3).join(', ')})`), [],
    'styles off the design scale');
});
