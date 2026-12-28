// From apps/desktop after preview:ui --fixtures (Chromium; DIAL_UI_BROWSER=webkit also works):
//   node --test --test-concurrency=1 scripts/ui-audit-states.mjs
// Per-control state reconciliation: every distinct control that exposes a state (aria-expanded,
// aria-pressed, aria-checked, native checkbox or radio, <details>, combobox) across the shared
// audit scenes is activated once in a fresh page. Its announced state must change, and an expanded
// control's aria-controls target must exist and be visible. A checked radio or selected segment is
// tested by choosing a sibling (it must then read unchecked); a combobox by ArrowDown from focus,
// which must open its popup; a native select by choosing another option, which must stick.
// Results go to .tmp/ui-audit/states-<engine>.json.
// Synthetic preview fixtures: a control whose change round-trips through the engine depends on the
// fixture echoing it; such cases are listed in EXPECTED_STATIC with the reason.
import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { after, test } from 'node:test';
import { browserName } from './transcript-preview.mjs';
import { openScene, scenes } from './ui-audit-scenes.mjs';

/** Controls whose state legitimately does not flip on activation here, by `owner|kind|name` prefix. */
const EXPECTED_STATIC = new Map([
  // Pressed mirrors the engine's voice phase; the fixture records `voice_start` but does not echo a
  // listening phase, and real listening needs a microphone.
  ['components/ComposerToolbar.vue|pressed|Voice mode', 'engine round trip (voice phase), microphone'],
  // With no image yet, choosing it opens the native file chooser; the state follows the pick.
  ['components/BackgroundSettings.vue|checked|Your image', 'native file chooser'],
  // The palette shows its results under the field for as long as it is open.
  ['components/Palette.vue|expanded|Search actions and chats', 'results list always shown'],
]);

/** Marks stateful controls in DOM order and describes them; same order on every fresh page. */
function markStateful() {
  const ownerOf = el => {
    while (el && !el.__vnode?.ctx && !el.__vueParentComponent) el = el.parentElement;
    let component = el?.__vnode?.ctx ?? el?.__vueParentComponent;
    while (component && !component.type.__file) component = component.parent;
    const file = component?.type.__file;
    return file ? file.slice(file.lastIndexOf('/src/') + 5) : '?';
  };
  const sel = '[aria-expanded],[aria-pressed],[aria-checked],input[type=checkbox],input[type=radio],details>summary,select';
  const modal = document.querySelector('dialog:modal');
  // Markers from an earlier call (before a dialog opened) would make two controls share an index.
  for (const old of document.querySelectorAll('[data-audit-state],[data-audit-other]')) {
    delete old.dataset.auditState;
    delete old.dataset.auditOther;
  }
  const scope = modal ?? document;
  return [...scope.querySelectorAll(sel)]
    .filter(el => el.getClientRects().length && !el.closest('[inert]') && !el.matches(':disabled,[aria-disabled=true]') && !el.closest('[role=listbox]'))
    .map((el, index) => {
      el.dataset.auditState = String(index);
      const kind = el.tagName === 'SELECT' ? 'value' : el.hasAttribute('aria-expanded') ? 'expanded' : el.hasAttribute('aria-pressed') ? 'pressed'
        : el.tagName === 'SUMMARY' ? 'details' : 'checked';
      const name = (el.getAttribute('aria-label') || (el.tagName === 'SELECT' ? el.labels?.[0]?.textContent || el.title : el.textContent)
        || el.getAttribute('title') || '').trim().replace(/\s+/g, ' ').slice(0, 60);
      // A native select is changed to its first other enabled option; its value must stay there.
      const otherOption = el.tagName === 'SELECT' ? [...el.options].find(o => !o.disabled && o.value !== el.value)?.value ?? null : null;
      // A select can also be a menu of actions ("Manage models…" opens Settings): choosing one closes
      // this surface, so it counts when a new dialog opened instead of a value sticking.
      const menu = el.tagName === 'SELECT';
      // A pressed member of a group of pressed buttons is a selected segment: activating it again
      // keeps it selected, so the check selects a sibling instead.
      const segment = kind === 'pressed' && el.getAttribute('aria-pressed') === 'true' && !el.hasAttribute('aria-expanded') &&
        [...(el.parentElement?.children ?? [])].filter(s => s !== el && s.getAttribute('aria-pressed') === 'false').length > 0;
      // The nearest Vue list key (a `v-for` row) identifies the control when its row moves.
      let row = el, depth = 0;
      while (row && row.__vnode?.key == null && depth++ < 6) row = row.parentElement;
      const rowKey = row?.__vnode?.key != null ? String(row.__vnode.key) : null;
      const radio = ['radio', 'menuitemradio'].includes(el.getAttribute('role')) || el.type === 'radio';
      // A checked radio stays checked when activated again, so the check chooses another radio of
      // its group (same `name`, or the same radiogroup/fieldset/menu group) and expects this one to clear.
      const radioGroup = el.closest('[role=radiogroup],[role=group],[role=menu],fieldset');
      const siblings = !radio ? [] : (el.name ? [...document.querySelectorAll(`input[type=radio][name="${CSS.escape(el.name)}"]`)]
        : [...(radioGroup ?? el.parentElement).querySelectorAll('[role=radio],[role=menuitemradio],input[type=radio]')]);
      const isChecked = r => r.getAttribute('aria-checked') === 'true' || r.checked === true;
      const other = radio && isChecked(el) ? siblings.find(r => r !== el && !isChecked(r) && r.getClientRects().length && !r.matches(':disabled,[aria-disabled=true]')) : null;
      if (other) other.dataset.auditOther = String(index);
      return { index, kind, name, owner: ownerOf(el), radio, segment, rowKey, otherRadio: !!other, otherOption, menu,
        combobox: el.getAttribute('role') === 'combobox',
        // Content of a closed <details> keeps its boxes but cannot be clicked; the check opens the
        // section first (its own summary is the exception: that is the control being tested).
        collapsed: el.tagName === 'SUMMARY' ? !!el.parentElement.parentElement?.closest('details:not([open])') : !!el.closest('details:not([open])'),
        // Sidebar rows: pressed means picked for a multi-chat action (⌘/Ctrl-click); a plain click opens.
        pick: el.classList.contains('session') };
    });
}

function readState(index) {
  const el = document.querySelector(`[data-audit-state="${index}"]`);
  if (!el?.isConnected) return { gone: true };
  const value = el.hasAttribute('aria-expanded') ? el.getAttribute('aria-expanded')
    : el.hasAttribute('aria-pressed') ? el.getAttribute('aria-pressed')
    : el.tagName === 'SUMMARY' ? String(el.parentElement.open)
    : el.tagName === 'SELECT' ? el.value
    : el.hasAttribute('aria-checked') ? el.getAttribute('aria-checked') : String(el.checked);
  const controls = el.getAttribute('aria-controls');
  const target = controls && document.getElementById(controls);
  return { value, controls, targetVisible: controls ? !!target?.getClientRects().length : null };
}

const key = c => `${c.owner}|${c.kind}|${c.name}`;
const tested = new Set();
const results = [];
const dialogs = () => document.querySelectorAll('dialog[open],[role=dialog],[role=alertdialog]').length;
/** Open dialogs by name, to tell which surface an action menu opened. */
const openDialogs = () => [...document.querySelectorAll('dialog[open],[role=dialog],[role=alertdialog]')]
  .filter(d => d.getClientRects().length).map(d => d.getAttribute('aria-label') || d.querySelector('h1,h2,[role=heading]')?.textContent?.trim() || d.className);
// Known-answer check for this script: DIAL_STATES_INJECT=static adds a toggle button whose
// announced state never changes, which must fail the final assertion.
const open = async (t, scene) => {
  const page = await openScene(t, scene);
  if (process.env.DIAL_STATES_INJECT === 'static') await page.evaluate(() => {
    const button = Object.assign(document.createElement('button'), { textContent: 'Injected static toggle' });
    button.setAttribute('aria-pressed', 'false');
    (document.querySelector('dialog:modal') ?? document.body).prepend(button);
  });
  return page;
};
/** Re-open what was opened to reveal a control (`via`: keys clicked in order); false if one is missing. */
async function reach(page, via) {
  for (const step of via) {
    const list = await page.evaluate(markStateful);
    // A menu button names its current choice ("Workspace layout: Chat"); after a choice it is found
    // by owner, kind and the label before the colon.
    const label = k => k.split(': ')[0];
    const found = list.find(c => key(c) === step) ?? list.find(c => c.name.includes(': ') && label(key(c)) === label(step));
    if (!found) return false;
    await page.locator(`[data-audit-state="${found.index}"]`).click({ timeout: 1500 });
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await page.waitForTimeout(100);
  }
  return true;
}
// Controls revealed by opening another one (a menu, popover or section) are tested too, reached
// the same way in a fresh page, up to this many openings deep.
const MAX_DEPTH = 2;
for (const scene of scenes) {
  test(`${browserName}: stateful controls change their announced state — ${scene.name}`, async t => {
    const first = await open(t, scene);
    const queue = (await first.evaluate(markStateful)).filter(c => !tested.has(key(c))).map(c => ({ ...c, via: [] }));
    for (const c of queue) tested.add(key(c));
    await first.close();
    while (queue.length) {
      const control = queue.shift();
      const page = await open(t, scene);
      const reached = await reach(page, control.via).catch(() => false);
      const listed = reached ? await page.evaluate(markStateful) : [];
      const at = listed.find(c => key(c) === key(control));
      if (!at) { results.push({ scene: scene.name, ...control, outcome: 'not reproducible' }); await page.close(); continue; }
      if (at.collapsed) {
        // Open every closed section around it, as a user would before reaching it (a summary's own
        // section stays as it is: that is the state under test).
        await page.evaluate(index => {
          const el = document.querySelector(`[data-audit-state="${index}"]`);
          const start = el.tagName === 'SUMMARY' ? el.parentElement.parentElement : el;
          for (let d = start?.closest('details:not([open])'); d; d = d.parentElement?.closest('details:not([open])')) d.open = true;
        }, at.index);
        await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      }
      const before = await page.evaluate(readState, at.index);
      const dialogsBefore = await page.evaluate(dialogs);
      const dialogsOpenBefore = at.menu ? await page.evaluate(openDialogs) : [];
      let target = page.locator(`[data-audit-state="${at.index}"]`);
      if (at.segment) {
        target = page.locator(`[data-audit-state="${at.index}"]`).locator('xpath=..').locator(':scope > [aria-pressed="false"]').first();
      } else if (at.otherRadio) {
        target = page.locator(`[data-audit-other="${at.index}"]`);
      }
      try {
        if (at.kind === 'value') {
          if (at.otherOption == null) throw new Error('no other enabled option');
          await target.selectOption(at.otherOption, { timeout: 1500 });
        } else if (at.combobox) {
          await target.focus({ timeout: 1500 });
          await page.keyboard.press('ArrowDown');
        } else await target.click({ timeout: 1500, modifiers: at.pick ? ['ControlOrMeta'] : [] });
        await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
        await page.waitForTimeout(100);
        let after = await page.evaluate(readState, at.index);
        if (after.gone) {
          // Re-rendered by its own change (a reordered list, a remounted switch): find it again by
          // name, or, when its name follows its state ("Favorite X" becomes "Remove X from
          // favorites"), as the only newly named control of its owner and kind in the same keyed row.
          const now = await page.evaluate(markStateful);
          const same = c => c.owner === control.owner && c.kind === control.kind;
          const fresh = now.filter(c => same(c) && at.rowKey != null && c.rowKey === at.rowKey && !listed.some(l => key(l) === key(c)));
          const again = now.find(c => key(c) === key(control)) ?? (fresh.length === 1 ? fresh[0] : undefined);
          after = again ? { ...(await page.evaluate(readState, again.index)), renamed: again.name !== control.name ? again.name : undefined } : after;
          // A menu closes once an item is chosen: open it again the same way and read the item there.
          if (after.gone && control.via.length && await reach(page, control.via).catch(() => false)) {
            const reopened = (await page.evaluate(markStateful)).find(c => key(c) === key(control));
            if (reopened) after = { ...(await page.evaluate(readState, reopened.index)), reopened: true };
          }
        }
        const newDialogs = at.menu ? (await page.evaluate(openDialogs)).filter(d => !dialogsOpenBefore.includes(d)) : [];
        const outcome = after.gone && newDialogs.length ? 'acted'
          : after.gone ? 'gone after activation'
          // The selected radio of a group of one (a single Companion chat) has nothing to switch to.
          : at.radio && before.value === 'true' && !at.otherRadio && after.value === 'true' ? 'only choice'
          : after.value === before.value ? (await page.evaluate(dialogs) > dialogsBefore ? 'asked first' : 'unchanged')
          : after.value === 'true' && after.controls && !after.targetVisible ? 'expanded target missing'
          : 'changed';
        results.push({ scene: scene.name, ...control, before: before.value, after: after.value, renamed: after.renamed, opened: newDialogs.length ? newDialogs : undefined, outcome });
        // Something opened: queue the stateful controls it revealed.
        if (outcome === 'changed' && after.value === 'true' && (at.kind === 'expanded' || at.kind === 'details') && control.via.length < MAX_DEPTH) {
          const revealed = (await page.evaluate(markStateful)).filter(c => !tested.has(key(c)) && !listed.some(l => key(l) === key(c)));
          for (const c of revealed) {
            tested.add(key(c));
            queue.push({ ...c, via: [...control.via, key(control)] });
          }
        }
      } catch (error) {
        results.push({ scene: scene.name, ...control, outcome: 'not clickable', error: error.message.split('\n')[0] });
      }
      await page.close();
    }
  });
}

after(() => {
  const counts = {};
  for (const r of results) counts[r.outcome] = (counts[r.outcome] ?? 0) + 1;
  mkdirSync('.tmp/ui-audit', { recursive: true });
  writeFileSync(`.tmp/ui-audit/states-${browserName}.json`, JSON.stringify({ engine: browserName, counts, results }, null, 2) + '\n');
  console.log(`states ${browserName}: ${results.length} distinct controls`, JSON.stringify(counts));
  const accepted = new Set(['changed', 'asked first', 'acted', 'only choice']);
  const unexpected = results.filter(r => !accepted.has(r.outcome) && ![...EXPECTED_STATIC.keys()].some(k => key(r).startsWith(k)));
  assert.deepEqual(unexpected.map(r => `${r.outcome}: ${key(r)} (${r.scene})`), [], 'stateful controls whose state did not change');
});
