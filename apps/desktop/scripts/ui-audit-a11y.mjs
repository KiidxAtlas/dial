// From apps/desktop after preview:ui --fixtures and audit:ui:
//   node scripts/ui-audit-a11y.mjs                         (Chromium: exact accessibility tree)
//   DIAL_UI_BROWSER=webkit node scripts/ui-audit-a11y.mjs  (WebKit: Playwright's aria snapshot)
// Reconciles the rendered accessibility tree with the source inventory in both directions:
//  - rendered → source: every focusable widget in the tree maps to a Vue file classified in
//    .tmp/ui-audit/inventory.json and has an accessible name;
//  - source → rendered: classified Vue files that declare controls but drew none in these scenes
//    are listed in .tmp/ui-audit/a11y-<engine>.json for review (not a failure: scenes are finite).
// Discovery evidence only: synthetic preview fixtures, no assistive technology or native window.
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { test, after } from 'node:test';
import { browserName } from './transcript-preview.mjs';
import { openScene, scenes } from './ui-audit-scenes.mjs';

const inventory = JSON.parse(readFileSync('.tmp/ui-audit/inventory.json', 'utf8'));
const classified = new Set(inventory.filter(e => e.id.startsWith('vue:')).map(e => e.id.slice(4)));
const WIDGETS = new Set(['button', 'link', 'textbox', 'searchbox', 'checkbox', 'radio', 'switch', 'tab', 'menuitem',
  'menuitemcheckbox', 'menuitemradio', 'option', 'combobox', 'slider', 'spinbutton', 'treeitem']);
// Options inside a native <select> are named by their text and are not separate tab stops.
const CONTROL_CUE = /^(button|a|input|select|textarea)$|@click|@keydown|role="(button|link|tab|switch|checkbox|radio|menuitem|option|slider)"/;

/** The source file whose template created `this`. `__vnode.ctx` is the rendering (authoring)
 *  instance; `__vueParentComponent` would be the mount site, which credits slot content to the
 *  wrapper (an Overlay) instead of the component that wrote it. */
function ownerOf() {
  let el = this.nodeType === 1 ? this : this.parentElement;
  while (el && !el.__vnode?.ctx && !el.__vueParentComponent) el = el.parentElement;
  let component = el?.__vnode?.ctx ?? el?.__vueParentComponent;
  while (component && !component.type.__file) component = component.parent;
  const file = component?.type.__file;
  return file ? file.slice(file.lastIndexOf('/src/') + 5) : null;
}

/** Chromium: the browser's own computed tree, each widget mapped to its DOM node and owner. */
async function chromiumWidgets(page) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('DOM.getDocument', { depth: 0 });
  const { nodes } = await cdp.send('Accessibility.getFullAXTree');
  const widgets = [];
  for (const node of nodes) {
    const role = node.role?.value;
    if (node.ignored || !WIDGETS.has(role) || node.backendDOMNodeId == null) continue;
    const disabled = node.properties?.some(p => p.name === 'disabled' && p.value.value);
    const { object } = await cdp.send('DOM.resolveNode', { backendNodeId: node.backendDOMNodeId });
    const { result } = await cdp.send('Runtime.callFunctionOn', { objectId: object.objectId, returnByValue: true,
      functionDeclaration: `function () { const owner = (${ownerOf}).call(this);
        const el = this.nodeType === 1 ? this : this.parentElement;
        return { owner, nativeOption: el?.tagName === 'OPTION', html: el?.outerHTML.slice(0, 160) }; }` });
    widgets.push({ role, name: (node.name?.value ?? '').trim(), disabled: !!disabled, ...result.value });
  }
  await cdp.detach();
  return widgets;
}

/** WebKit: Playwright's aria snapshot, without DOM mapping. The snapshot honours neither `inert`
 *  nor a native modal `<dialog>` (`showModal()` makes the rest of the page inert by specification;
 *  for Settings, Tab was also observed to stay inside the sheet in both engines). So a modal
 *  dialog's own snapshot is used alone, and otherwise widgets in outermost inert subtrees are subtracted. */
async function snapshotWidgets(page) {
  const parse = tree => {
    const widgets = [];
    for (const line of tree.split('\n')) {
      const match = line.match(/^\s*- (?:'|")?([a-z]+)(?: "((?:[^"\\]|\\.)*)")?/);
      if (match && WIDGETS.has(match[1])) widgets.push({ role: match[1], name: (match[2] ?? '').trim(), owner: undefined });
    }
    return widgets;
  };
  const modal = page.locator('dialog:modal');
  if (await modal.count()) {
    const widgets = [];
    for (let i = 0; i < await modal.count(); i++) widgets.push(...parse(await modal.nth(i).ariaSnapshot()));
    return widgets;
  }
  const widgets = parse(await page.locator('body').ariaSnapshot());
  const inert = page.locator('[inert]:not([inert] [inert])');
  for (let i = 0; i < await inert.count(); i++) {
    for (const hidden of parse(await inert.nth(i).ariaSnapshot())) {
      const at = widgets.findIndex(w => w.role === hidden.role && w.name === hidden.name);
      assert.ok(at >= 0, `inert ${hidden.role} "${hidden.name}" missing from the page snapshot`);
      widgets.splice(at, 1);
    }
  }
  return widgets;
}

const report = { engine: browserName, scenes: {}, unclassified: [], unnamed: [], rendered: new Set() };
for (const scene of scenes) {
  test(`${browserName}: accessibility tree reconciles with the inventory — ${scene.name}`, async t => {
    // Known-answer checks for this script: DIAL_A11Y_INJECT=unnamed adds an unnamed button, which
    // must fail the name check; =named adds a named button outside Vue, which must fail ownership.
    // It goes inside an open modal dialog, since a modal makes the rest of the page inert.
    const page = await openScene(t, scene);
    if (process.env.DIAL_A11Y_INJECT) await page.evaluate(named => {
      const button = document.createElement('button');
      if (named) button.textContent = 'Injected outside Vue';
      (document.querySelector('dialog:modal') ?? document.body).append(button);
      return new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    }, process.env.DIAL_A11Y_INJECT === 'named');
    const widgets = browserName === 'chromium' ? await chromiumWidgets(page) : await snapshotWidgets(page);
    const roles = {};
    for (const w of widgets) roles[w.role] = (roles[w.role] ?? 0) + 1;
    report.scenes[scene.name] = { widgets: widgets.length, roles };
    const unnamed = widgets.filter(w => !w.name && !w.nativeOption);
    for (const w of unnamed) report.unnamed.push({ scene: scene.name, role: w.role, owner: w.owner, html: w.html });
    if (browserName === 'chromium') {
      for (const w of widgets) {
        if (w.owner) report.rendered.add(w.owner);
        if (!w.owner || !classified.has(w.owner)) report.unclassified.push({ scene: scene.name, role: w.role, name: w.name, owner: w.owner, html: w.html });
      }
    }
    assert.ok(widgets.length > 0, 'no widgets in the accessibility tree');
    assert.deepEqual(unnamed.map(w => `${w.role} ${w.owner ?? ''} ${w.html ?? ''}`), [], 'interactive elements without an accessible name');
    if (browserName === 'chromium') {
      assert.deepEqual(widgets.filter(w => !w.owner || !classified.has(w.owner)).map(w => `${w.role} "${w.name}" ${w.owner}`), [],
        'rendered widgets whose source is not classified in the inventory');
    }
  });
}

after(() => {
  const declaring = inventory.filter(e => e.id.startsWith('vue:') && e.sites?.some(s => s.cues.some(c => CONTROL_CUE.test(c)) || CONTROL_CUE.test(s.tag)))
    .map(e => e.id.slice(4));
  const out = {
    engine: browserName,
    scenes: report.scenes,
    totals: { scenes: Object.keys(report.scenes).length, widgets: Object.values(report.scenes).reduce((n, s) => n + s.widgets, 0) },
    unnamed: report.unnamed,
    unclassified: report.unclassified,
    ...(browserName === 'chromium' ? {
      sourceWithControls: declaring.length,
      renderedSourceFiles: [...report.rendered].sort(),
      notRenderedInScenes: declaring.filter(file => !report.rendered.has(file)).sort(),
    } : {}),
  };
  mkdirSync('.tmp/ui-audit', { recursive: true });
  writeFileSync(`.tmp/ui-audit/a11y-${browserName}.json`, JSON.stringify(out, null, 2) + '\n');
  console.log(`a11y ${browserName}: ${out.totals.scenes} scenes, ${out.totals.widgets} widgets, ${out.unnamed.length} unnamed, ${out.unclassified.length} unclassified`
    + (out.notRenderedInScenes ? `, ${declaring.length - out.notRenderedInScenes.length}/${declaring.length} control-declaring files rendered` : ''));
});
