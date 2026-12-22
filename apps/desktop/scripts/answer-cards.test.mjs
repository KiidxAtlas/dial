import assert from 'node:assert/strict';
import test from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const prompt = text => ({ kind: 'user', text, images: 0 });
const answer = (...cards) => ({ kind: 'assistant', reasoning: '', streaming: false, abandoned: false,
  text: cards.map(card => '```dial-app\n' + JSON.stringify(card) + '\n```').join('\n\n') });
async function show(page, entriesTail, sessionId = 'card-test') {
  await page.evaluate(patch => window.__preview.patch(patch), { sessionId, entriesFrom: 0, entriesTail });
  // The JSON syntax highlighter replaces the source fragment on its first load.
  await page.locator('.reply-app > details pre span').first().waitFor({ state: 'attached' });
}

test(`${browserName}: calculator labels, radio keys and invalid drafts stay local to their card`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 800 } });
  const calculator = { kind: 'calculator', title: 'Cost', inputs: [
    { type: 'number', id: 'units', label: 'Units', min: 1, max: 8, value: 3 },
    { type: 'select', id: 'rate', label: 'Rate', options: [{ label: 'Single', value: 1 }, { label: 'Double', value: 2 }] },
  ], outputs: [{ label: 'Total', formula: 'units > 0 ? units * rate : 0' }] };
  await show(page, [prompt('Compare'), answer(calculator, calculator)]);
  const cards = page.getByRole('region', { name: 'Cost' });
  const second = cards.nth(1);
  await second.getByText('Units', { exact: true }).click();
  const units = second.getByRole('spinbutton', { name: 'Units' });
  assert.ok(await units.evaluate(el => document.activeElement === el));
  await second.getByRole('radio', { name: 'Single' }).press('ArrowRight');
  assert.ok(await second.getByRole('radio', { name: 'Double' }).evaluate(el => el.checked && document.activeElement === el));
  assert.ok(await cards.first().getByRole('radio', { name: 'Single' }).isChecked());
  const result = second.locator('.result');
  assert.equal(await result.innerText(), '6');
  for (const draft of ['', '9', '1.5']) {
    await units.fill(draft);
    assert.equal(await units.inputValue(), draft);
    assert.equal(await units.getAttribute('aria-invalid'), 'true');
    assert.equal(await result.innerText(), '—');
  }
  await units.fill('4');
  assert.equal(await result.innerText(), '8');
  assert.equal(await cards.first().locator('.result').innerText(), '3');
  assert.ok(await second.evaluate(el => el.scrollWidth <= el.clientWidth));
});

test(`${browserName}: identical guides restore ticks only in the same session, turn and card`, async t => {
  const page = await preview(t, { viewport: { width: 400, height: 800 } });
  const guide = { kind: 'guide', title: 'Setup', steps: [{ title: 'Review', text: 'Preview', checklist: ['Checked'] }] };
  const surface = { kind: 'surface', version: 1, title: 'Checks', blocks: [guide, guide] };
  const entries = [prompt('First'), answer(surface, surface), prompt('Second'), answer(surface)];
  await show(page, entries);
  const ticks = page.getByRole('checkbox', { name: 'Checked' });
  await ticks.nth(1).press('Space');
  assert.ok(await ticks.nth(1).isChecked());
  const checked = () => ticks.evaluateAll(boxes => boxes.map(box => box.checked));
  await show(page, entries, 'other-session');
  assert.deepEqual(await checked(), Array(6).fill(false));
  await show(page, entries);
  assert.deepEqual(await checked(), [false, true, false, false, false, false]);
  await page.evaluate(() => {
    const state = window.__preview;
    state.patch({ workspace: { ...state.snap.workspace, root: '/other-project' } });
  });
  assert.deepEqual(await checked(), Array(6).fill(false));
});

test(`${browserName}: unavailable cards and diagrams keep their source reachable at narrow widths`, async t => {
  const page = await preview(t, { viewport: { width: 320, height: 740 } });
  const invalid = { kind: 'not-a-card', title: 'Migration review' };
  const reply = answer(invalid);
  reply.text += '\n\n```mermaid\nnot a diagram\n```';
  await show(page, [prompt('Check release'), reply]);
  await page.locator('.reply-diagram figcaption').filter({ hasText: 'preview unavailable' }).waitFor();
  for (const [selector, expected] of [['.reply-app', JSON.stringify(invalid)], ['.reply-diagram', 'not a diagram']]) {
    const details = page.locator(`${selector} details`);
    const summary = details.locator('summary');
    assert.equal(await details.locator('pre').innerText(), expected);
    assert.ok(await summary.evaluate(el => el.getBoundingClientRect().right <= el.parentElement.getBoundingClientRect().right + 1));
    await summary.press('Enter');
    await page.keyboard.press('Tab');
    assert.equal(await details.evaluate(el => el.open), false);
    await summary.evaluate(el => Promise.all(el.getAnimations().map(animation => animation.finished)));
    assert.equal(await summary.evaluate(el => getComputedStyle(el).opacity), '1');
    await summary.press('Space');
    assert.ok(await details.locator('pre').isVisible());
  }
});

test(`${browserName}: Mermaid source stays hidden through streaming and image decoding`, async t => {
  const page = await preview(t, { viewport: { width: 390, height: 760 } });
  const body = 'flowchart TD\n A[Build] --> B[Test]';
  const stream = end => page.evaluate(entriesTail => window.__preview.patch({ sessionId: 'stream-chart', entriesFrom: 0, entriesTail }),
    [prompt('Show the process'), { ...answer(), streaming: true, text: '```mermaid\n' + body + '\n' + end }]);
  await stream('');
  await page.getByText('Show the process', { exact: true }).first().waitFor();
  assert.equal(await page.locator('.k-assistant pre:visible').count(), 0);
  await page.locator('.reply-diagram[aria-busy=true]').waitFor();
  await page.evaluate(() => {
    const ready = new Promise(resolve => { window.releaseDiagram = resolve; });
    const decode = HTMLImageElement.prototype.decode;
    HTMLImageElement.prototype.decode = async function () {
      if (this.classList.contains('diagram-light')) await ready;
      return decode.call(this);
    };
  });
  await stream('```');
  const figure = page.locator('.reply-diagram');
  await figure.locator('summary').waitFor();
  assert.equal(await figure.locator('pre').isVisible(), false);
  await page.evaluate(() => window.releaseDiagram());
  await figure.getByRole('button', { name: 'Enlarge flowchart' }).waitFor();
  assert.equal(await figure.locator('pre').isVisible(), false);
  await figure.locator('summary').press('Enter');
  assert.equal(await figure.locator('pre').innerText(), body);
});

test(`${browserName}: extended Mermaid diagrams render both palettes and recover after rejected input`, async t => {
  const page = await preview(t, { viewport: { width: 390, height: 820 } });
  const diagrams = [
    ['Gantt chart', 'gantt\n dateFormat YYYY-MM-DD\n Build :2026-01-01, 3d\n Test :2026-01-04, 2d'],
    ['Git graph', 'gitGraph\n commit\n branch feature\n commit\n checkout main\n merge feature'],
    ['Quadrant chart', 'quadrantChart\n Build: [0.25, 0.75]\n Test: [0.8, 0.2]'],
    ['Sankey diagram', 'sankey-beta\nBudget,Build,75\nBudget,Test,25'],
    ['Treemap', 'treemap-beta\n  "Work"\n    "Build": 75\n    "Test": 25'],
  ];
  const reply = answer();
  reply.text = ['gantt\n%%{init: {}}%%\nBad :2026-01-01, 1d', 'gitGraph\n nonsense', ...diagrams.map(d => d[1])]
    .map(s => '```mermaid\n' + s + '\n```').join('\n\n');
  await page.evaluate(entriesTail => window.__preview.patch({ sessionId: 'extended', entriesFrom: 0, entriesTail }), [prompt('Charts'), reply]);
  const figures = page.locator('.reply-diagram');
  await page.waitForFunction(() => document.querySelectorAll('.reply-diagram button.scroll-x').length +
    [...document.querySelectorAll('.reply-diagram figcaption')].filter(el => el.textContent.includes('unavailable')).length === 7);
  assert.deepEqual(await figures.locator('figcaption').allTextContents(),
    ['Gantt chart preview unavailable', 'Git graph preview unavailable', ...diagrams.map(d => d[0])]);
  assert.equal(await figures.locator('details[open]').count(), 2);
  assert.equal(await figures.locator('button.scroll-x img').count(), 10);
  assert.ok(await figures.locator('button.scroll-x img').evaluateAll(images => images.every(img => img.naturalWidth > 50 && img.naturalHeight > 30)));
  assert.equal(await page.locator('svg[id^=dialDiagram]').count(), 0);
});

test(`${browserName}: visual answers expose exact data and reject incomplete charts`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 760 } });
  const reply = answer();
  reply.text = ['pie title Work\n"Build": 3\n"Test": 1', 'timeline\n2024 : Draft\n : Ship & <check>',
    'mindmap\n  root((App))\n    UI\n      Chat\n    Engine', 'pie\n"A": 3\n"B": -1',
    'timeline\n2024 : Draft\nbroken', 'mindmap\nApp\nOther'].map(s => '```mermaid\n' + s + '\n```').join('\n\n');
  await page.evaluate(entriesTail => window.__preview.patch({ sessionId: 'charts', entriesFrom: 0, entriesTail }), [prompt('Charts'), reply]);
  const figures = page.locator('.reply-diagram');
  const expected = [['Build', '3', '75%', 'Test', '1', '25%'], ['2024', 'Draft', '2024', 'Ship & <check>'],
    ['—', 'App', 'App', 'UI', 'UI', 'Chat', 'App', 'Engine']];
  for (const [i, cells] of expected.entries()) {
    const figure = figures.nth(i);
    await figure.getByText('View data', { exact: true }).press('Enter');
    assert.deepEqual(await figure.getByRole('cell').allTextContents(), cells);
    assert.equal(await figure.locator('button.scroll-x img').count(), 2);
    await figures.nth(i + 3).getByText(/preview unavailable/).waitFor();
    assert.ok(await figures.nth(i + 3).locator('details[open] pre').isVisible());
  }
});

test(`${browserName}: a dropped flowchart connection never becomes a partial preview or walkthrough`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 760 } });
  const broken = 'flowchart LR\n A --> B --> [';
  const card = { kind: 'explore', title: 'Release', diagram: broken,
    nodes: { A: { title: 'Build', text: 'Compile' }, B: { text: 'Deploy' } }, playback: ['A', 'B'] };
  const reply = answer(card);
  const valid = 'graph TD\n%% ignored --> arrow\n A["Compile --> test"]-->|ready|B & C';
  for (const diagram of [broken, 'graph TD\n A --> [', valid]) {
    reply.text += '\n\n```mermaid\n' + diagram + '\n```';
  }
  await show(page, [prompt('Explain the release'), reply]);
  const figures = page.locator('.reply-diagram');
  await figures.last().getByRole('button', { name: 'Enlarge flowchart' }).waitFor();
  await page.waitForFunction(() => [...document.querySelectorAll('.reply-diagram')].every(el =>
    el.querySelector('button.scroll-x') || el.querySelector('figcaption').textContent.includes('unavailable')));
  assert.equal(await figures.locator('button.scroll-x').count(), 1);
  assert.equal(await figures.locator('details[open]').count(), 2);
  assert.equal(await figures.first().locator('pre').innerText(), broken);
  const explore = page.locator('.explore');
  await explore.getByRole('status').filter({ hasText: 'Diagram preview unavailable' }).waitFor();
  assert.equal(await page.locator('.explore .hotspot, .explore nav').count(), 0);
  const build = explore.getByRole('button', { name: 'Build' });
  await build.press('Enter');
  await explore.getByText('Compile', { exact: true }).waitFor();
  await explore.getByRole('button', { name: 'B', exact: true }).press('Space');
  await explore.getByText('Deploy', { exact: true }).waitFor();
  assert.equal(await build.getAttribute('aria-pressed'), 'false');
  assert.equal(await explore.getByText('Compile', { exact: true }).count(), 0);
  await page.locator('.reply-app > details > summary').press('Enter');
  assert.deepEqual(JSON.parse(await page.locator('.reply-app pre').innerText()), card);
});

test(`${browserName}: comparison tabs label and control only their own answer panel`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 760 } });
  const compare = { kind: 'compare', title: 'Plans', tabs: [
    { label: 'Basic', text: 'Starter' }, { label: 'Pro', text: 'Advanced' },
  ] };
  await show(page, [prompt('Compare'), answer(compare, compare)]);
  const cards = page.getByRole('region', { name: 'Plans' });
  await cards.last().getByRole('tab', { name: 'Basic' }).press('End');
  await cards.last().getByText('Advanced', { exact: true }).waitFor();
  for (const [card, label] of [[cards.first(), 'Basic'], [cards.last(), 'Pro']]) {
    const active = card.getByRole('tab', { selected: true });
    assert.equal(await active.innerText(), label);
    assert.ok(await active.evaluate(tab => {
      const panel = document.getElementById(tab.getAttribute('aria-controls'));
      return tab.closest('section').contains(panel) && document.getElementById(panel.getAttribute('aria-labelledby')) === tab;
    }), label);
  }
});

test(`${browserName}: screen choices navigate by keyboard and add to a draft without sending`, async t => {
  const page = await preview(t, { viewport: { width: 360, height: 760 } });
  const screens = { kind: 'screens', title: 'Review', screens: [
    { id: 'first', text: 'Review steps', choices: [{ label: 'Continue', to: 'next' }] },
    { id: 'next', text: 'Next step', choices: [{ label: 'Explain', ask: 'Explain the review' }] },
  ] };
  await show(page, [prompt('Walk through'), answer(screens)]);
  const draft = page.locator('textarea[data-prompt]');
  await draft.fill('Existing draft');
  const card = page.getByRole('region', { name: 'Review' });
  await card.getByRole('button', { name: 'Continue' }).press('Enter');
  await card.locator('[role="group"]:focus').waitFor();
  await card.getByRole('button', { name: 'Explain' }).press('Space');
  assert.match(await draft.inputValue(), /Existing draft\s+Explain the review/);
  await card.getByRole('button', { name: /back/ }).press('Enter');
  await card.getByText('Review steps').waitFor();
  assert.ok(!await page.evaluate(() => window.__preview.calls.includes('send_prompt')));
});
