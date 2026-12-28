// State families on surfaces the scenario tests did not reach (register refs 43, 50, 162):
// empty panes and lists explain themselves, and controls disabled while offline say why instead
// of offering an action they cannot take. Synthetic preview fixtures only.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { browserName, preview } from './transcript-preview.mjs';

const INSPECTOR_EMPTY = {
  plan: /No plan yet.*task list/,
  changes: /No changes yet.*appear here/,
  activity: /No tool calls yet.*listed here/,
  workers: /Connect to a live chat to see its workers/,
  peers: /Connect to a live chat to see other chats/,
  browser: /Enter an address or search above/,
};

test(`${browserName}: Empty — every inspector pane in a new project explains itself: what will appear, or what it needs`, async t => {
  for (const [tab, explanation] of Object.entries(INSPECTOR_EMPTY)) {
    const page = await preview(t, { state: 'empty&theme=light', viewport: { width: 1440, height: 900 }, ready: 'textarea[data-prompt]' });
    await page.evaluate(async tab => { const { ui } = await import('/src/ui.ts'); ui.inspectorOpen = true; ui.inspectorTab = tab; }, tab);
    const inspector = page.locator('aside.inspector');
    await inspector.waitFor();
    await assert.doesNotReject(() => inspector.getByText(explanation).first().waitFor({ timeout: 3000 }), `${tab}: ${explanation}`);
    assert.ok(await inspector.getByText(explanation).first().isVisible(), `${tab} explanation visible`);
    await page.close();
  }
});

test(`${browserName}: Disabled — offline sidebar controls are unavailable without promising an action`, async t => {
  const page = await preview(t, { state: 'offline&theme=light', viewport: { width: 1280, height: 800 }, ready: '.composer.offline' });
  const sidebar = page.locator('.sidebar');
  for (const name of ['Companion chat', 'Routines', 'New chat']) {
    const controls = await sidebar.getByRole('button', { name, exact: true }).all();
    assert.ok(controls.length, `${name} is shown`);
    for (const control of controls) assert.ok(await control.isDisabled(), `${name} disabled offline`);
  }
  // The engine failure and its recovery are stated above the conversation.
  assert.ok(await page.getByRole('button', { name: 'Reconnect', exact: true }).first().isVisible());
  // The lock setting never loaded, so the control must not state the client's default as fact.
  await sidebar.getByRole('button', { name: 'Identities', exact: true }).click();
  const lock = sidebar.locator('.agent-lock');
  assert.ok(await lock.isDisabled());
  assert.equal(await lock.innerText(), 'Agent lock');
  assert.equal(await lock.getAttribute('aria-pressed'), null);
  const title = await lock.getAttribute('title');
  assert.doesNotMatch(title, /Click to|cannot edit|can request/, 'neither invites a click nor states an unloaded value');
  assert.match(title, /has not loaded yet/);
});

const openUi = (page, source) => page.evaluate(async source => { const { ui } = await import('/src/ui.ts'); new Function('ui', source)(ui); }, source);

test(`${browserName}: Initial and Empty — the palette opens ready to type, and a search with no results says so and recovers`, async t => {
  const page = await preview(t, { state: 'empty&theme=light', viewport: { width: 1280, height: 800 }, ready: 'textarea[data-prompt]' });
  await openUi(page, 'ui.paletteOpen = true');
  const field = page.getByRole('combobox', { name: 'Search actions and chats' }).or(page.getByPlaceholder('Search actions and chats')).first();
  await field.waitFor();
  assert.ok(await field.evaluate(el => el === document.activeElement), 'focus starts in the search field');
  const options = page.getByRole('option');
  const initial = await options.count();
  assert.ok(initial > 10, `actions listed before typing (${initial})`);
  await page.keyboard.type('zzqqxxnotathing');
  await page.getByText(/Nothing matches “zzqqxxnotathing”/).waitFor();
  assert.equal(await options.count(), 0);
  await page.getByRole('button', { name: 'Clear search' }).click();
  await page.waitForFunction(n => document.querySelectorAll('[role=option]').length === n, initial);
  assert.equal(await field.inputValue(), '');
  assert.ok(await field.evaluate(el => el === document.activeElement), 'focus returns to the field');
});

test(`${browserName}: Disabled — commit actions without staged files say what to do first`, async t => {
  const page = await preview(t, { state: 'empty&theme=light', viewport: { width: 1440, height: 900 }, ready: 'textarea[data-prompt]' });
  await openUi(page, 'ui.inspectorOpen = true; ui.inspectorTab = "changes"');
  const inspector = page.locator('aside.inspector');
  const write = inspector.getByRole('button', { name: 'Write with AI' });
  await write.waitFor();
  assert.ok(await write.isDisabled());
  assert.equal(await write.getAttribute('title'), 'Stage files first');
  assert.ok(await inspector.getByRole('button', { name: 'Commit…' }).isDisabled());
  assert.ok(await inspector.getByText('Tick files to stage them').isVisible(), 'the next step is stated beside the disabled actions');
});

test(`${browserName}: Dense — every Settings page fits a compact window without sideways scrolling`, async t => {
  const { scenes, openScene } = await import('./ui-audit-scenes.mjs');
  const crowded = [];
  for (const scene of scenes.filter(s => s.name.startsWith('settings-'))) {
    const page = await openScene(t, { ...scene, viewport: { width: 820, height: 640 } });
    // The section chips (.jump) scroll sideways by design; each must come fully into view on focus.
    const hiddenChips = await page.evaluate(async () => {
      const out = [];
      for (const chip of document.querySelectorAll('.jump button')) {
        chip.focus();
        await new Promise(requestAnimationFrame);
        const bar = chip.parentElement.getBoundingClientRect(), box = chip.getBoundingClientRect();
        if (box.left < bar.left - 1 || box.right > bar.right + 1) out.push(chip.textContent.trim());
      }
      return out;
    });
    if (hiddenChips.length) crowded.push(`${scene.name}: section chips out of view on focus: ${hiddenChips.join(', ')}`);
    const overflow = await page.evaluate(() => [...document.querySelectorAll('dialog:modal *, [role=dialog] *')]
      .filter(el => !el.matches('.jump') && el.scrollWidth > el.clientWidth + 1 && ['auto', 'scroll'].includes(getComputedStyle(el).overflowX))
      .map(el => `${el.tagName.toLowerCase()}.${[...el.classList].join('.')} ${el.scrollWidth}>${el.clientWidth}`)
      .concat(document.documentElement.scrollWidth > innerWidth + 1 ? [`page ${document.documentElement.scrollWidth}`] : []));
    if (overflow.length) crowded.push(`${scene.name}: ${overflow.slice(0, 2).join(', ')}`);
    await page.close();
  }
  assert.deepEqual(crowded, []);
});

test(`${browserName}: Loading, Failed and Interrupted — sidebar message search reports progress, a failure with retry, and drops a superseded reply`, async t => {
  const page = await preview(t, { viewport: { width: 1280, height: 800 } });
  await page.evaluate(() => {
    const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
    window.searches = [];
    ipc.invoke = (cmd, args) => cmd === 'search_transcripts'
      ? new Promise((resolve, reject) => window.searches.push({ query: args.query, resolve, reject }))
      : invoke(cmd, args);
  });
  const sidebar = page.locator('.sidebar');
  await sidebar.getByRole('button', { name: /^Search chats/ }).click();
  const search = sidebar.getByRole('textbox', { name: 'Search chats' });
  const pending = () => page.evaluate(() => window.searches.length);
  const start = async query => {
    const before = await pending();
    await search.fill(query);
    const all = sidebar.getByRole('button', { name: 'Search all messages' });
    if (await all.isVisible().catch(() => false)) await all.click();
    await page.waitForFunction(n => window.searches.length > n, before);
  };
  // Loading: a held search says it is working.
  await start('limiter');
  await sidebar.getByRole('status').filter({ hasText: 'Searching messages…' }).waitFor();
  // Failed: the error is announced and the retry is explicit.
  await page.evaluate(() => window.searches.at(-1).reject('Index unavailable'));
  await sidebar.getByRole('alert').filter({ hasText: 'Index unavailable' }).waitFor();
  const retry = sidebar.getByRole('button', { name: 'Retry message search' });
  await retry.click();
  await page.evaluate(() => window.searches.at(-1).resolve({ hits: [], has_more: false }));
  await sidebar.getByRole('status').filter({ hasText: 'No matching messages.' }).waitFor();
  // Interrupted: a reply for a query the user has already replaced never shows.
  await start('alpha');
  const alpha = await page.evaluate(() => window.searches.length - 1);
  await start('beta');
  await page.evaluate(i => window.searches[i].resolve({ has_more: false,
    hits: [{ session_id: 'old', entry_id: 1, title: 'Superseded alpha hit', snippet: 'alpha' }] }), alpha);
  await page.evaluate(() => window.searches.at(-1).resolve({ hits: [], has_more: false }));
  await sidebar.getByRole('status').filter({ hasText: 'No matching messages.' }).waitFor();
  assert.equal(await sidebar.getByText('Superseded alpha hit').count(), 0);
});

// Holds selected bridge commands until the test settles them, so ordering is explicit.
const holdCommands = (page, commands) => page.evaluate(commands => {
  const ipc = window.__dialDevInternals, invoke = ipc.invoke.bind(ipc);
  window.held = [];
  ipc.invoke = (cmd, args) => commands.includes(cmd)
    ? new Promise((resolve, reject) => window.held.push({ cmd, args, resolve, reject }))
    : invoke(cmd, args);
}, commands);
const fileView = text => ({ text, size: text.length, truncated: false, sha256: `sha-${text.length}` });

async function openFiles(t) {
  const page = await preview(t, { state: 'idle&theme=light', viewport: { width: 1440, height: 900 }, ready: 'textarea[data-prompt]' });
  await openUi(page, "ui.inspectorOpen = true; ui.inspectorTab = 'files'");
  const panel = page.locator('aside.inspector');
  await panel.getByRole('button', { name: 'README.md', exact: true }).waitFor();
  await holdCommands(page, ['read_file']);
  return { page, panel };
}

test(`${browserName}: Interrupted — opening another file before the first loads never shows the first file's contents`, async t => {
  const { page, panel } = await openFiles(t);
  await panel.getByRole('button', { name: 'README.md', exact: true }).click();
  await page.waitForFunction(() => window.held.length === 1);
  await panel.getByRole('button', { name: 'Cargo.toml', exact: true }).click();
  await page.waitForFunction(() => window.held.length === 2);
  // The newer request answers first, then the abandoned one.
  await page.evaluate(v => window.held[1].resolve({ path: 'Cargo.toml', ...v }), fileView('[package] CARGO-MARKER'));
  await panel.getByText('CARGO-MARKER').waitFor();
  await page.evaluate(v => window.held[0].resolve({ path: 'README.md', ...v }), fileView('# README-MARKER'));
  await page.waitForTimeout(300);
  assert.equal(await panel.getByText('README-MARKER').count(), 0, 'abandoned read stays hidden');
  assert.ok(await panel.getByText('CARGO-MARKER').isVisible());
});

test(`${browserName}: Stale — refreshing the Files pane replaces an open file's contents with what is on disk now`, async t => {
  const { page, panel } = await openFiles(t);
  await panel.getByRole('button', { name: 'README.md', exact: true }).click();
  await page.waitForFunction(() => window.held.length === 1);
  await page.evaluate(v => window.held[0].resolve({ path: 'README.md', ...v }), fileView('# OLD-VERSION'));
  await panel.getByText('OLD-VERSION').waitFor();
  await panel.getByRole('button', { name: 'Refresh files', exact: true }).click();
  await page.waitForFunction(() => window.held.length === 2);
  await page.evaluate(v => window.held[1].resolve({ path: 'README.md', ...v }), fileView('# NEW-VERSION'));
  await panel.getByText('NEW-VERSION').waitFor();
  assert.equal(await panel.getByText('OLD-VERSION').count(), 0);
});

test(`${browserName}: Pending — the sidebar shows which chats need you, filters to them, and says when none do`, async t => {
  const page = await preview(t, { state: 'approvals&theme=light', viewport: { width: 1280, height: 800 }, ready: '.card.approval' });
  // A pinned chat has no Needs you heading, so the filter is offered.
  await page.evaluate(() => window.__preview.patch({ sessions: window.__preview.snap.sessions.map(s => s.waiting ? { ...s, pinned: true } : s) }));
  const sidebar = page.locator('.sidebar');
  const needs = sidebar.locator('.chat-activity').getByRole('button', { name: /^Needs you · 1$/ });
  await needs.waitFor();
  const waiting = await page.evaluate(() => window.__preview.snap.sessions.filter(s => s.waiting).map(s => s.title));
  assert.equal(waiting.length, 1);
  await needs.click();
  assert.equal(await needs.getAttribute('aria-pressed'), 'true');
  const rows = () => sidebar.getByRole('navigation', { name: 'Chats' }).locator('.title, .truncate').allInnerTexts();
  const shown = (await rows()).map(s => s.trim()).filter(Boolean);
  assert.equal(shown.length, 1, `only the waiting chat is listed: ${shown} (waiting: ${waiting})`);
  // The decision is made elsewhere: the filter stays on and says nothing needs you, with a way back.
  await page.evaluate(() => window.__preview.patch({ approvals: [],
    sessions: window.__preview.snap.sessions.map(s => ({ ...s, waiting: false })) }));
  await sidebar.getByText('No chats need you.').waitFor();
  assert.ok(await sidebar.locator('.chat-activity').getByRole('button', { name: /^Needs you · 0$/ }).isVisible());
  await sidebar.getByRole('button', { name: 'All chats', exact: true }).click();
  await sidebar.getByText('No chats need you.').waitFor({ state: 'hidden' });
});

const emptyMind = { notes: [], episodes: [], leads: [], proposals: [], tasks: [], findings: [], delegations: [],
  delegationNotice: null, held: false, stepsLeft: 6, checkInAt: null };
async function openCompanion(t, viewport = { width: 1280, height: 800 }) {
  const page = await preview(t, { state: 'companion&theme=light', viewport, ready: '.companion-board' });
  const pill = id => page.locator(`#companion-pill-${id}`);
  const panel = page.locator('#companion-board-panel');
  return { page, pill, panel };
}

test(`${browserName}: Initial — a new Companion chat's panels start at zero and explain what will fill them`, async t => {
  const { page, pill, panel } = await openCompanion(t);
  await page.evaluate(mind => window.__preview.patch({ collabMind: mind }), emptyMind);
  for (const [id, texts] of [
    ['memory', [/No notes yet/, /No open leads/, /No recent episodes/]],
    ['research', [/Nothing running\. Start a topic/, /Completed reports and failures will appear here/]],
    ['work', [/Nothing delegated yet/]],
  ]) {
    await page.waitForFunction(id => document.querySelector(`#companion-pill-${id} .companion-count`)?.textContent.trim() === '0', id);
    assert.ok(await pill(id).locator('.companion-count.empty').count(), `${id} count reads as empty`);
    await pill(id).click();
    for (const text of texts) assert.ok(await panel.getByText(text).isVisible(), `${id}: ${text}`);
    assert.equal(await panel.getByText(/No matching/).count(), 0, `${id} does not talk about a search nobody made`);
    await pill(id).click();
  }
});

test(`${browserName}: Dense — a long Companion history stays bounded and readable in a compact window`, async t => {
  const { page, pill, panel } = await openCompanion(t, { width: 820, height: 640 });
  await page.evaluate(() => {
    const now = Math.floor(Date.now() / 1000);
    const long = n => `Investigate the ${n}th intermittent failure in the gateway limiter when proxied bursts arrive with forwarded headers from several hops`;
    const mind = structuredClone(window.__preview.snap.collabMind);
    mind.notes = Array.from({ length: 60 }, (_, n) => ({ id: 100 + n, kind: ['preference', 'decision', 'person', 'project'][n % 4], text: `${long(n)}; ${'detail '.repeat(20)}`, createdAt: now - n * 600, updatedAt: now - n * 600 }));
    mind.delegations = Array.from({ length: 40 }, (_, n) => ({ id: 300 + n, goal: long(n), prompt: long(n), sessionId: `d-${n}`,
      state: n < 30 ? 'done' : 'running', summary: 'summary '.repeat(30), startedAt: now - n * 900, updatedAt: now - n * 600 }));
    window.__preview.patch({ collabMind: mind });
  });
  await pill('work').click();
  // Finished work is capped with the rest one click away.
  const more = panel.getByRole('button', { name: 'Show 25 older' });
  await more.waitFor();
  assert.equal(await panel.locator('section[aria-labelledby="companion-work-recent"] .companion-row').count(), 5);
  await more.click();
  assert.equal(await panel.locator('section[aria-labelledby="companion-work-recent"] .companion-row').count(), 30);
  for (const id of ['work', 'memory']) {
    if (id === 'memory') await pill('memory').click();
    await panel.locator('.companion-row').first().waitFor();
    const box = await panel.evaluate(el => ({ sideways: el.scrollWidth > el.clientWidth + 1, right: el.getBoundingClientRect().right,
      titles: [...el.querySelectorAll('.companion-title')].filter(t => t.scrollWidth > t.clientWidth + 1 && !t.title && !t.classList.contains('wrap')).length }));
    assert.deepEqual(box, { sideways: false, right: box.right, titles: 0 }, `${id}: no sideways scroll; cut titles keep the full text`);
    assert.ok(box.right <= 820, `${id} panel inside the window`);
    assert.ok(await page.evaluate(() => document.body.scrollWidth <= innerWidth), `${id}: page does not overflow`);
  }
});

test(`${browserName}: Stale — an open Companion panel follows the board instead of keeping old states`, async t => {
  const { page, pill, panel } = await openCompanion(t);
  await pill('work').click();
  const waitingSection = panel.locator('section[aria-labelledby="companion-work-waiting"]');
  await waitingSection.getByText('Add a regression test for proxy-forwarded bursts').waitFor();
  assert.match(await pill('work').innerText(), /2 waiting for you|\b4\b/);
  // Both requests are answered elsewhere and one session finishes.
  await page.evaluate(() => {
    const mind = structuredClone(window.__preview.snap.collabMind);
    for (const d of mind.delegations) if (d.state === 'needs_approval' || d.state === 'needs_answer') { d.state = 'running'; d.updatedAt = Math.floor(Date.now() / 1000); }
    mind.delegations.find(d => d.id === 15).state = 'done';
    window.__preview.patch({ collabMind: mind });
  });
  await waitingSection.waitFor({ state: 'detached' });
  assert.equal(await pill('work').locator('.companion-count.attention').count(), 0, 'no waiting badge');
  const recent = panel.locator('section[aria-labelledby="companion-work-recent"]');
  await recent.getByText('Move the limiter after authentication in the router').waitFor();
  assert.equal(await panel.locator('section[aria-labelledby="companion-work-active"]').getByText('Move the limiter after authentication in the router').count(), 0);
});
