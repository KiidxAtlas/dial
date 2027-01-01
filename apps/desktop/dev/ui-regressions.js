// Run in a dedicated ?state=idle browser preview, not in the native app:
// await (await import('/dev/ui-regressions.js')).providerScenarios()
// Reload the preview for an independent run. No real settings, Engine or dialogs are used.
function preview() {
  const state = window.__preview;
  const ipc = window.__dialDevInternals;
  assert(location.pathname === '/dev/ui-preview.html' && state?.snap.workspace && ipc, 'Open the idle browser preview first');
  return { state, ipc, original: ipc.invoke };
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

async function until(predicate, message) {
  const deadline = performance.now() + 6000;
  do {
    const result = predicate();
    if (result) return result;
    await new Promise(resolve => setTimeout(resolve, 16));
  } while (performance.now() < deadline);
  throw new Error(`Timed out: ${message}`);
}

// By visible text, else by accessible name (file rows show name and folder apart; the label is the path).
// A button's shortcut hint is hidden from assistive tech and is not part of its name.
const buttonLabel = el => [...el.childNodes].filter(node => node.nodeName !== 'KBD' && node.nodeType !== Node.COMMENT_NODE).map(node => node.textContent).join('').trim();
const button = (root, text) => {
  const usable = [...(root?.querySelectorAll('button') ?? [])].filter(el => !el.disabled && el.offsetWidth);
  return usable.find(el => buttonLabel(el) === text) ?? usable.find(el => el.getAttribute('aria-label') === text);
};
async function click(root, text) {
  (await until(() => button(root, text), text)).click();
}
// Settings opens from the gear in the sidebar's window bar, which has no visible label.
const confirmation = () => until(() => document.querySelector('dialog[aria-labelledby="confirmation-title"][open]'), 'Dial confirmation');
const accept = panel => panel.querySelector('footer button:last-child').click();
const openSettings = async () => (await until(() => document.querySelector('.sidebar button[aria-label="Settings"]'), 'Settings')).click();

export async function providerScenarios() {
  const { state, ipc, original } = preview();
  const dest = () => ({ workspaceRoot: state.snap.workspace.root, expectSession: { engineId: state.snap.engineId, sessionId: state.snap.sessionId } });
  const rpc = (method, params) => original('engine_call', { ...dest(), method, params });
  const put = (id, scope, value) => rpc('set_setting', { key: `providers.${id}`, scope, value });
  const reset = (id, scope) => rpc('reset_setting', { key: `providers.${id}`, scope });
  const refresh = () => original('refresh_settings', dest());
  const calls = [];
  let intercept;
  ipc.invoke = (command, args) => {
    calls.push({ command, args });
    const next = () => original(command, args);
    return intercept ? intercept(command, args, next) : next();
  };
  const row = (id, scope) => [...document.querySelectorAll('.s-label[title]')]
    .find(el => el.title === `providers.${id}${scope === 'project' ? ' · this project' : ''}`)?.closest('.s-row');
  const open = async (id, scope) => click(await until(() => row(id, scope), `${id} (${scope})`), 'Edit');
  const editName = async value => {
    const input = await until(() => document.querySelector('form.endpoint label:nth-child(2) input'), 'endpoint name');
    input.value = value;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await click(document, 'Save changes');
  };
  const remove = async (id, scope) => {
    await click(await until(() => row(id, scope), `${id} (${scope})`), 'Remove');
    await click(await confirmation(), 'Remove');
  };
  const note = text => [...document.querySelectorAll('.s-note[role=status]')].find(el => el.textContent.includes(text))?.textContent;
  const confirmNote = text => until(() => note(text), text);
  const count = method => calls.filter(c => c.args?.method === method || c.command === method).length;
  const results = [];
  try {
    if (!document.querySelector('.settings')) await openSettings();
    await click(document, 'Models & providers');
    await put('global-check', 'global', { base_url: 'https://global.example/v1', label: 'Global check' });
    await put('project-check', 'project', { base_url: 'https://project.example/v1', label: 'Project check' });
    await put('mixed-check', 'global', { base_url: 'https://mixed.example/v1', label: 'Lower layer', api_key_env: 'FIXTURE_KEY' });
    await put('mixed-check', 'project', { label: 'Upper layer', allow_insecure: true });
    await refresh();
    await until(() => row('global-check', 'global') && row('project-check', 'project') && row('mixed-check', 'project'), 'per-endpoint ownership');
    const writes = count('set_setting');
    await open('mixed-check', 'project');
    await click(document, 'Save changes');
    await until(() => !document.querySelector('form.endpoint'), 'unchanged endpoint form closed');
    assert(count('set_setting') === writes, 'An unchanged form wrote settings');
    results.push('mixed ownership and no-op edit');

    intercept = (cmd, args, next) => cmd === 'engine_call' && args.method === 'apply_settings'
      ? Promise.reject({ code: 'busy', message: 'Fixture turn started' }) : next();
    await open('mixed-check', 'project');
    await editName('Edited upper layer');
    const scheduled = await confirmNote('A reload was scheduled.');
    const write = calls.findLast(c => c.args?.method === 'set_setting').args.params;
    assert(write.key === 'providers.mixed-check' && write.scope === 'project' && write.value.label === 'Edited upper layer'
      && write.value.allow_insecure === true && Object.keys(write.value).length === 2, 'Mixed edit copied inherited values');
    assert(scheduled.includes('Saved “Edited upper layer” for this project.'), 'Save receipt was not shown separately');
    results.push('project-only write and deferred apply');

    intercept = (cmd, args, next) => cmd === 'engine_call' && args.method === 'apply_settings'
      ? Promise.reject({ code: 'failed', message: 'Fixture rejected apply' }) : next();
    await remove('mixed-check', 'project');
    const revealed = await confirmNote('an endpoint with that ID is still saved for every project');
    assert(revealed.includes('Dial could not confirm a reload.'), 'Rejected apply was reported as confirmed');
    const lower = row('mixed-check', 'global');
    assert(lower?.querySelector('.s-label > span')?.textContent.trim() === 'Lower layer'
      && lower.querySelector('.s-desc')?.textContent.trim().split(' · ')[0] === 'https://mixed.example/v1', 'Lower endpoint was not revealed');
    results.push('confirmed removal reveals the lower layer; rejected apply stays unconfirmed');

    await reset('project-check', 'project'); // External change, not yet in the displayed snapshot.
    const applies = count('apply_settings');
    await remove('project-check', 'project');
    await confirmNote('No endpoint was removed from that layer.');
    assert(count('apply_settings') === applies && !row('project-check', 'project'), 'No-op removal applied changes or left a stale row');
    results.push('removed:false is not a removal or an apply');

    await put('mixed-check', 'project', { label: 'Another upper layer' });
    await refresh();
    intercept = (cmd, _args, next) => cmd === 'refresh_settings' ? Promise.resolve(null) : next();
    await remove('mixed-check', 'project');
    const stale = await confirmNote('The settings page could not be refreshed.');
    assert(!stale.includes('still saved') && !!row('mixed-check', 'project'), 'An unconfirmed refresh claimed the lower layer was shown');
    results.push('unconfirmed refresh does not claim ownership changed');

    await refresh();
    const pending = Promise.withResolvers();
    intercept = (cmd, args, next) => cmd === 'engine_call' && args.method === 'apply_settings' ? pending.promise : next();
    await open('global-check', 'global');
    await editName('Saved on original worker');
    await until(() => note('Applying…') && count('apply_settings') > applies, 'apply in flight');
    const worker = state.snap.engineId;
    const oldReads = () => calls.filter(c => c.command === 'refresh_settings' && c.args.expectSession.engineId === worker).length;
    const readCount = oldReads();
    const sameJournal = state.snap.sessionId;
    state.patch({ engineId: worker + 1, settingsPage: null });
    pending.resolve({ applied: 'rebuild' });
    // The button stays disabled while a save is running.
    await until(() => button(document, 'Add endpoint') && !note('Applying…'), 'old save settled');
    assert(state.snap.sessionId === sameJournal && oldReads() === readCount && !note('Saved on original worker'), 'A replaced worker refreshed or showed old feedback');
    results.push('replace worker while applying without retargeting the refresh');

    intercept = undefined;
    await refresh();
    const page = structuredClone(state.snap.settingsPage);
    const providers = page.settings.find(s => s.key === 'providers');
    delete providers.leafSources;
    delete providers.memberSources;
    state.patch({ settingsPage: page });
    await open('mixed-check', 'global');
    await click(document, 'Save changes');
    await until(() => !document.querySelector('form.endpoint'), 'legacy unchanged form closed');
    const before = count('set_setting');
    await open('mixed-check', 'global');
    await editName('Legacy edited');
    await confirmNote('Saved “Legacy edited” for every project.');
    const legacy = calls.findLast(c => c.args?.method === 'set_setting').args.params;
    assert(count('set_setting') === before + 1 && legacy.scope === 'global' && legacy.value.base_url === 'https://mixed.example/v1' && legacy.value.api_key_env === 'FIXTURE_KEY', 'Legacy aggregate owner or existing endpoint fields were lost');
    results.push('legacy aggregate-source fallback');
    return results;
  } finally {
    ipc.invoke = original;
  }
}

/** Drive the menu and the actual composer, including confirmations held across a worker swap. */
export async function sessionScenarios() {
  const { state, ipc, original } = preview();
  assert(state.snap.entries.some(entry => entry.kind === 'user') && !state.snap.turnRunning, 'Use the idle conversation fixture');
  const entries = JSON.stringify(state.snap.entries);
  const journal = state.snap.sessionId;
  const calls = [];
  let dialog, operation;
  ipc.invoke = (command, args) => {
    calls.push({ command, args });
    if (dialog && command === dialog.command) {
      dialog.args = args;
      return dialog.reply.promise;
    }
    return operation?.(command, args) ?? original(command, args);
  };
  const panel = title => document.querySelector(`[role=dialog][aria-label="${title}"]`);
  const result = (title, text) => until(() => panel(title)?.textContent.includes(text), `${title}: ${text}`);
  const close = async title => {
    const sheet = await until(() => panel(title), title);
    sheet.querySelector('button[aria-label=Close]').click();
    await until(() => !panel(title), `${title} closed`);
  };
  const type = async text => {
    const input = await until(() => document.querySelector('textarea[data-prompt]'), 'composer');
    input.value = text;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await Promise.resolve();
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
  };
  const fromMenu = async label => {
    await until(() => !document.querySelector('[role=menu]'), 'previous menu closed');
    document.querySelector('button[title="Rename, pin, export and more"]').click();
    await click(await until(() => document.querySelector('[role=menu]'), 'session menu'), label);
  };
  const replace = () => state.patch({ engineId: state.snap.engineId + 1 });
  const results = [];
  try {
    document.querySelector('button[aria-label="Close settings"]')?.click();
    for (const [label, dialogCommand, action, feedback] of [
      ['Undo last turn', null, 'undo_turn', 'Nothing was undone.'],
      ['Export as Markdown…', 'plugin:dialog|save', 'export_session', 'Nothing was exported.'],
    ]) {
      dialog = { command: dialogCommand, reply: Promise.withResolvers() };
      await fromMenu(label);
      const panel = dialogCommand ? null : await confirmation();
      const args = panel ? null : await until(() => dialog.args, `${label} dialog`);
      replace();
      if (panel) accept(panel); else dialog.reply.resolve(args.options.defaultPath);
      await until(() => document.body.innerText.includes(feedback), feedback);
      assert(!calls.some(c => c.command === action), `${label} reached the replacement worker`);
      results.push(`${label}: no stale IPC`);
    }

    for (const [text, title, method] of [['/undo 2', 'Undo', 'undo'], ['/branch 1', 'Branch', 'branch_session']]) {
      const worker = state.snap.engineId;
      await type(text);
      const panel = await confirmation();
      replace();
      accept(panel);
      await result(title, 'The active session changed');
      const request = calls.findLast(c => c.args?.method === method);
      assert(request.args.expectSession.engineId === worker && request.args.expectSession.sessionId === journal, `${text} lost its original scope`);
      await close(title);
      results.push(`${text}: confirmation keeps the original worker`);
    }

    // Typed export does not ask for a save dialog: its argument is already the chosen path.
    dialog = undefined;
    const exportWorker = state.snap.engineId;
    operation = (cmd, args) => {
      if (cmd === 'engine_call' && args.method === 'export') {
        replace();
        return original(cmd, args);
      }
    };
    await type('/export --html report.html');
    await result('Export', 'The active session changed');
    const exported = calls.findLast(c => c.args?.method === 'export').args;
    assert(exported.expectSession.engineId === exportWorker && exported.params.format === 'html' && exported.params.path === 'report.html', 'Typed export lost its scope or options');
    await close('Export');
    assert(state.snap.sessionId === journal && JSON.stringify(state.snap.entries) === entries && !state.lastExport, 'Stale action changed the journal or exported it');
    results.push('/export: stale transport delivery keeps the original worker and options');

    const old = Promise.withResolvers();
    operation = (cmd, args) => cmd === 'compact_session' && args.instructions === 'first focus' ? old.promise : undefined;
    await type('/compact soft first focus');
    await result('Compact', 'Compact');
    const first = calls.findLast(c => c.command === 'compact_session').args;
    assert(first.method === 'soft' && first.instructions === 'first focus' && first.expectSession.engineId === state.snap.engineId, 'Compact dropped the selected method, focus or scope');
    await close('Compact');
    await type('/compact remote second focus');
    await result('Compact', 'The chat was compacted.');
    old.resolve({ context_reset: true });
    await new Promise(resolve => requestAnimationFrame(resolve));
    assert(panel('Compact')?.textContent.includes('The chat was compacted.'), 'Late same-title compaction replaced its successor');
    await close('Compact');

    const handoff = Promise.withResolvers();
    operation = (cmd, args) => cmd === 'compact_session' && args.instructions === 'late handoff' ? handoff.promise : undefined;
    await type('/handoff preserve decisions');
    await result('Handoff', 'Started a fresh context with a handoff summary.');
    const handed = calls.findLast(c => c.command === 'compact_session').args;
    assert(handed.method === 'handoff' && handed.instructions === 'preserve decisions', 'Handoff dropped its method or focus');
    await close('Handoff');
    await type('/handoff late handoff');
    await result('Handoff', 'Handoff');
    await close('Handoff');
    handoff.reject(new Error('Old reply'));
    await new Promise(resolve => requestAnimationFrame(resolve));
    assert(!panel('Handoff'), 'Late failure reopened a dismissed result');
    results.push('compact and handoff options/results; late success or failure cannot replace or reopen a panel');

    const prefix = state.snap.entries.slice(0, state.snap.entries.findLastIndex(entry => entry.kind === 'user'));
    window.__undoPreview = { files: { restored: ['src/kept.ts'], removed: ['src/new.ts'], unrestorable: [], edited_since: ['src/later.ts'] } };
    await fromMenu('Undo last turn');
    const undoCard = await confirmation();
    for (const line of ['Restores: src/kept.ts', 'Deletes: src/new.ts', 'Discards later edits to: src/later.ts'])
      assert(undoCard.textContent.includes(line), `Undo confirmation omitted "${line}"`);
    await click(undoCard, 'Cancel');
    await new Promise(resolve => requestAnimationFrame(resolve));
    assert(!calls.some(c => c.command === 'undo_turn') && JSON.stringify(state.snap.entries) === entries, 'Cancel changed the conversation');
    results.push('cancel undo keeps the turn and sends no IPC');

    window.__undoPreview = { blocked: 'a job is still running' };
    await fromMenu('Undo last turn');
    await until(() => document.body.innerText.includes('a job is still running'), 'blocked undo reason');
    assert(!calls.some(c => c.command === 'undo_turn') && JSON.stringify(state.snap.entries) === entries, 'A blocked undo changed the conversation');
    results.push('blocked undo says why and asks nothing');
    delete window.__undoPreview;

    await fromMenu('Undo last turn');
    await click(await confirmation(), 'Undo');
    await until(() => state.snap.entries.length === prefix.length, 'undo removed exactly the last turn');
    const undos = calls.filter(c => c.command === 'undo_turn');
    assert(undos.length === 1 && undos[0].args.workspaceRoot === state.snap.workspace.root
      && undos[0].args.expectSession.engineId === state.snap.engineId && undos[0].args.expectSession.sessionId === journal,
    'Confirmed undo did not target the current worker exactly once');
    assert(JSON.stringify(state.snap.entries) === JSON.stringify(prefix), 'Undo changed earlier conversation entries');
    results.push('confirmed undo removes only the last turn');
    return results;
  } finally {
    ipc.invoke = original;
  }
}

export async function questionScenarios() {
  const { state, ipc, original } = preview();
  const base = state.snap.question;
  assert(base?.items.length, 'Open the question browser preview first');
  const presentations = [];
  const answers = [];
  ipc.invoke = (command, args) => {
    if (command === 'question_presented' || command === 'answer_question') {
      const reply = { args, ...Promise.withResolvers() };
      (command === 'question_presented' ? presentations : answers).push(reply);
      return reply.promise;
    }
    return original(command, args);
  };
  let shown = '';
  const card = () => [...document.querySelectorAll('.card.question')].find(el => el.querySelector('.ask p')?.textContent === shown);
  const action = text => [...(card()?.querySelectorAll('button') ?? [])].find(el => buttonLabel(el) === text);
  const input = () => card()?.querySelector('input.custom');
  const fill = value => {
    input().value = value;
    input().dispatchEvent(new Event('input', { bubbles: true }));
  };
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
  // With choices to click, Answer appears only once there is something to send.
  const pending = () => action('Skip')?.disabled && action('Answer')?.disabled !== false;
  const question = id => {
    shown = `${base.items[0].text} (${id})`;
    return { id, items: [{ ...base.items[0], text: shown }] };
  };
  try {
    const connection = state.snap.connection;
    state.patch({ historyLoading: true, question: question('receipt') });
    await frame();
    assert(!presentations.length, 'Read-only history acknowledged a live question');
    state.patch({ historyLoading: false });
    await until(() => presentations[0] && pending(), 'presentation pending');
    const originalCard = card();
    fill('Keep this answer');
    input().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    assert(!answers.length, 'Enter sent an answer before acknowledgement');
    presentations[0].reject(new Error('Fixture refused presentation'));
    await until(() => action('Retry showing question'), 'presentation refused');
    assert(pending() && input().value === 'Keep this answer', 'Refusal unlocked or erased the form');
    await click(card(), 'Retry showing question');
    await until(() => presentations[1] && pending(), 'retry pending');
    presentations[1].resolve();
    await until(() => button(card(), 'Skip') && button(card(), 'Answer'), 'acknowledged');

    await click(card(), 'Answer');
    await until(() => answers[0], 'answer dispatch');
    state.patch({ connection: { state: 'ended' } });
    await frame();
    // While an answer is being sent, a status replaces the buttons.
    assert(!button(card(), 'Skip') && !button(card(), 'Answer') && presentations.length === 2, 'Disconnected question is still actionable');
    state.patch({ connection });
    await until(() => presentations[2], 'same-card reconnection');
    presentations[2].resolve();
    answers[0].reject(new Error('Fixture refused answer'));
    await until(() => button(card(), 'Answer'), 'answer retry after reconnection');
    assert(card() === originalCard && input().value === 'Keep this answer', 'Reconnection replaced the card or lost its draft');
    await click(card(), 'Answer');
    await until(() => answers[1], 'answer retry');
    assert(answers[1].args.answers[0].custom === 'Keep this answer', 'Retry changed the draft');
    await original('answer_question', answers[1].args);
    answers[1].resolve();
    await until(() => !card(), 'confirmed answer closed the question');

    state.patch({ question: question('old') });
    await until(() => presentations[3] && pending(), 'old card waiting');
    state.patch({ question: question('replacement') });
    await until(() => presentations[4] && pending(), 'replacement card waiting');
    presentations[3].resolve();
    await frame();
    assert(pending(), 'Stale acknowledgement unlocked the replacement');
    presentations[4].resolve();
    (await until(() => button(card(), 'Skip'), 'replacement Skip enabled')).click();
    await until(() => answers[2], 'acknowledged skip');
    assert(answers[2].args.questionId === 'replacement' && answers[2].args.reply === 'cancel', 'Skip used a stale destination');
    await original('answer_question', answers[2].args);
    answers[2].resolve();
    return ['refusal and retry preserve input', 'same card recovers after history/disconnect', 'stale acknowledgement cannot unlock a replacement'];
  } finally {
    ipc.invoke = original;
  }
}

// Mount the same companion component with an isolated transport. No OS picker or IPC runs.
export async function companionScenarios() {
  assert(location.pathname === '/companion.html', 'Open the Companion browser preview first');
  const [{ createApp, nextTick }, { default: Widget }, { idle }, { appearancePreference }] = await Promise.all([
    import('vue'), import('../src/features/companion/Widget.vue'), import('../src/features/companion/widgetTransport.ts'),
    import('../src/appearancePrefs.ts'),
  ]);
  const host = document.createElement('div');
  host.style.cssText = 'position:fixed;inset:0;z-index:1000;background:var(--bg)';
  document.body.append(host);
  const original = document.getElementById('app');
  original.hidden = true;
  let view = { revision: 1, generation: 1, project: 'Fixture A', expanded: true, canCapture: true, reply: [1, 'Fixture reply'], live: idle };
  let update;
  const publish = patch => { view = { ...view, ...patch, revision: view.revision + 1 }; update(view); };
  const answers = [], captures = [], controls = [];
  const pending = (list, ...args) => new Promise((resolve, reject) => list.push({ args, resolve, reject }));
  const showQuestion = (id, answerable = true) => publish({ live: { ...idle, working: true, question: { id, answerable, text: 'Which option?', options: ['First', 'Second'] } } });
  const noop = async () => {};
  const transport = {
    subscribe: async fn => { update = fn; fn(view); return noop; },
    send: async (...args) => { controls.push(['send', ...args]); },
    expand: async (_generation, expanded) => publish({ expanded }),
    voice: async (...args) => { controls.push(['voice', ...args]); },
    voiceSetup: async () => ({ ready: true, options: [] }),
    drag: noop, research: noop, autonomy: noop, openUrl: noop,
    prefs: async (generation, speakReplies) => { controls.push(['prefs', generation, speakReplies]); publish({ speakReplies }); },
    open: async generation => { controls.push(['open', generation]); },
    close: async generation => { controls.push(['close', generation]); publish({ generation: null, live: idle }); },
    abort: async generation => { controls.push(['abort', generation]); publish({ live: idle }); },
    approve: async (...args) => { controls.push(['approve', ...args]); publish({ live: idle }); },
    answer: (...args) => pending(answers, ...args),
    capture: (...args) => pending(captures, ...args),
    cancelCapture: async generation => { controls.push(['cancel', generation]); },
  };
  const app = createApp(Widget, { transport, prefs: appearancePreference.read() });
  app.mount(host);
  const field = () => host.querySelector('textarea');
  const draft = text => { field().value = text; field().dispatchEvent(new Event('input')); };
  const named = async text => (await until(() => host.querySelector(`button[aria-label="${text}"]:not(:disabled)`), text)).click();
  const status = () => host.querySelector('[role="status"]')?.textContent;
  const screenshot = () => host.querySelector('img[alt="Screenshot"]');
  const same = (actual, expected, message) => assert(JSON.stringify(actual) === JSON.stringify(expected), message);
  // A single-pixel PNG. The capture mock returns bytes, not an OS screenshot.
  const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/pXkAAAAASUVORK5CYII=';
  try {
    assert(!captures.length && !controls.length, 'Opening the companion performed an action');
    const mic = host.querySelector('[aria-label="Microphone"]');
    const speaker = host.querySelector('[aria-label="Spoken replies"]');
    assert(mic.nextElementSibling === speaker, 'Speaker is not next to the microphone');
    await named('Spoken replies');
    await until(() => speaker.getAttribute('aria-pressed') === 'true', 'speaker on');
    same(controls.pop(), ['prefs', 1, true], 'Speaker did not save the preference');
    assert(mic.getAttribute('aria-pressed') === 'false', 'Speaker opened the microphone');
    publish({ voice: 'Microphone listening' });
    await named('Spoken replies');
    await until(() => speaker.getAttribute('aria-pressed') === 'false', 'speaker off');
    same(controls.pop(), ['prefs', 1, false], 'Speaker did not save mute');
    assert(mic.getAttribute('aria-pressed') === 'true', 'Muting replies closed the microphone');
    publish({ voice: null });
    await nextTick();
    draft('Keep this draft');
    await named('Attach a screenshot');
    await click(host, 'Select region');
    same(captures[0].args, [1, 'region'], 'Wrong region capture request');
    await named('Cancel screenshot selection');
    same(controls.pop(), ['cancel', 1], 'Cancel went to the wrong generation');
    captures[0].resolve(png);
    await until(() => host.querySelector('[aria-label="Attach a screenshot"]'), 'cancel completed');
    assert(!screenshot() && field().value === 'Keep this draft', 'Cancel changed the attachment or draft');

    await named('Attach a screenshot');
    await click(host, 'Select window');
    same(captures[1].args, [1, 'window'], 'Wrong window capture request');
    captures[1].resolve(png);
    await until(screenshot, 'window capture attached');
    showQuestion('q1');
    await click(host, 'First');
    same(answers[0].args, [1, 'q1', 'First', null], 'Suggested answer included the unsent draft or wrong question');
    answers[0].reject(new Error('Fixture refused answer'));
    await until(() => status()?.includes('Fixture refused answer'), 'refusal shown');
    assert(field().value === 'Keep this draft' && screenshot(), 'Refusal lost text or attachment');
    await click(host, 'First');
    publish({ live: idle });
    answers[1].resolve();
    await until(() => status()?.includes('Answered.'), 'choice acknowledged');
    assert(field().value === 'Keep this draft' && screenshot(), 'Choice consumed the draft or attachment');

    showQuestion('q2');
    await named('Send answer');
    same(answers[2].args, [1, 'q2', null, 'Keep this draft'], 'Typed answer included an attachment or wrong question');
    publish({ live: idle });
    answers[2].resolve();
    await until(() => field().value === '' && screenshot(), 'typed answer retained attachment');
    await named('Microphone');
    await until(() => controls.at(-1)?.[0] === 'voice', 'voice start after readiness check');
    const [method, generation, images] = controls.pop();
    assert(method === 'voice' && generation === 1 && images?.[0]?.data === png, 'Voice start omitted the screenshot');
    publish({ voice: 'Microphone listening', live: { ...idle, working: true, activity: 'Microphone listening' } });
    await nextTick();
    assert(screenshot(), 'Listening cleared the screenshot');
    publish({ voice: null, live: idle });
    await nextTick();
    assert(screenshot(), 'Aborted capture cleared the screenshot');
    await named('Microphone');
    await until(() => controls.at(-1)?.[0] === 'voice', 'voice retry after readiness check');
    same(controls.pop(), ['voice', 1, images], 'Retry did not carry the same attachment');
    publish({ voice: 'Voice paused', live: idle });
    await nextTick();
    assert(screenshot(), 'A listen without a transcript cleared the screenshot');
    await named('Attach a screenshot');
    await click(host, 'Select region');
    captures.at(-1).resolve(png);
    await until(() => controls.length > 0, 'stage a second screenshot during voice');
    const staged = controls.pop();
    assert(staged[0] === 'voice' && staged[2].length === 2 && staged[3] === true, 'Voice attachment change was not sent');
    publish({ voice: null, live: { ...idle, acceptedVoiceImages: [images[0].id] } });
    await until(() => host.querySelectorAll('img[alt="Screenshot"]').length === 1, 'only the accepted screenshot was cleared');
    showQuestion('complex', false);
    await click(host, 'Answer in Dial');
    same(controls.pop(), ['open', 1], 'Complex question did not hand off');
    assert(!button(host, 'First'), 'Complex question showed answer controls');
    await named('Stop');
    same(controls.pop(), ['abort', 1], 'Stop was not sent to the open companion');
    publish({ live: { ...idle, working: true, approval: { id: 'a1', tool: 'fixture', summary: 'Fixture approval' } } });
    await click(host, 'Deny');
    same(controls.pop(), ['approve', 1, 'a1', 'deny'], 'Approval decision was not sent');

    await named('Remove Screenshot');
    await named('Attach a screenshot');
    await click(host, 'Capture main display');
    same(captures[3].args, [1, 'screen'], 'Wrong display capture request');
    showQuestion('q3');
    await click(host, 'Second');
    await named('Close Companion');
    same(controls.pop(), ['close', 1], 'Close was not scoped');
    await until(() => !field(), 'closed companion hides composer');
    publish({ generation: 2, project: 'Fixture B', expanded: true });
    await until(field, 'replacement companion');
    draft('New project draft');
    showQuestion('q3');
    await click(host, 'First');
    same(answers[4].args, [2, 'q3', 'First', null], 'Replacement request did not use its own generation');
    captures[3].resolve(png);
    answers[3].reject(new Error('Stale refusal'));
    await new Promise(resolve => requestAnimationFrame(resolve));
    assert(!screenshot() && field().value === 'New project draft' && !status()?.includes('Stale refusal'), 'Old companion affected the replacement');
    assert(host.querySelector('.answer-options button:disabled'), 'Old receipt cleared the new answer’s pending state');
    publish({ live: idle, canCapture: false });
    answers[4].resolve();
    await nextTick();
    assert(!host.querySelector('[aria-label="Attach a screenshot"]'), 'Unsupported capture still offered');
    assert(!controls.length, 'An unexpected control or send was dispatched');
    return ['capture modes, cancellation and attachment retention', 'choice and typed answer with refusal/retry', 'complex handoff, Stop and approval', 'close/switch ignores stale answer and capture', 'unsupported capture stays hidden'];
  } finally {
    app.unmount();
    host.remove();
    original.hidden = false;
  }
}

/** Drive the real checkpoint review component, with IPC and confirmation responses controlled here. */
export async function checkpointScenarios() {
  const { state, ipc, original } = preview();
  const { root } = state.snap.workspace;
  const journal = state.snap.sessionId;
  const worker = state.snap.engineId;
  const entries = JSON.stringify(state.snap.entries);
  const path = 'nested/日本語 notes.txt', other = 'other.txt';
  const turn = { id: 'review', label: 'Fixture turn', outcome: 'complete', step_limit: false, turn: 7, files: [path, other], details: [] };
  const patch = '@@ -1 +1 @@\n-before\n+after\n';
  const operations = [], reads = [];
  let mode = 'unsafe';
  let held;
  const result = (file, token = 'review-token', safe = true) => ({ path: file, turn: 7, token, diff: patch, safe_restore: safe, conflict: 'The file changed on disk' });
  ipc.invoke = async (command, args) => {
    if (command !== 'engine_call') return original(command, args);
    const { method, params } = args;
    if (method === 'evidence' && params.action === 'turns') return { session_id: state.snap.sessionId, turns: [turn] };
    if (method === 'checkpoint_diff') {
      reads.push(args);
      if (held && params.path === path) return held.promise;
      return result(params.path, mode === 'conflict' ? 'stale-token' : 'review-token', mode !== 'unsafe');
    }
    if (method === 'restore_checkpoint_files' || method === 'restore_checkpoint_hunk') {
      operations.push(args);
      if (mode === 'conflict') throw { code: 'conflict', message: 'Preserved later local edits' };
      return {};
    }
    return original(command, args);
  };
  const panel = () => document.querySelector('details.recorded');
  const restore = 'Restore this file to before the turn…';
  const contains = text => until(() => panel()?.innerText.includes(text), text);
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
  const open = async () => {
    // Completed turns keep their results behind the summary card's "Recorded results" action.
    if (!panel()) {
      const what = await until(() => [...document.querySelectorAll('.turn-summary .what')].at(-1), 'turn summary');
      if (what.getAttribute('aria-expanded') !== 'true') what.click();
      (await until(() => button(what.closest('.turn-summary'), 'Recorded results & checkpoints…'), 'Recorded results')).click();
    }
    const summary = await until(() => panel()?.querySelector('summary'), 'Turn results');
    if (!panel().open) summary.click();
  };
  try {
    // The preview may have mounted RecordedTurns before the test installed its IPC fixture.
    state.patch({ historyLoading: true });
    await until(() => !panel(), 'initial review unmounted');
    state.patch({ historyLoading: false });
    await open();
    await click(panel(), path);
    await contains('Restore unavailable: The file changed on disk');
    assert(!button(panel(), restore) && !button(panel(), 'Undo hunk'), 'Unsafe diff offered a write');

    mode = 'safe';
    await click(panel(), path);
    await click(panel(), restore);
    const first = await confirmation();
    assert(!button(panel(), restore) && !button(panel(), 'Undo hunk'), 'Confirmation did not disable competing restores');
    await click(first, 'Cancel');
    await until(() => button(panel(), restore), 'restore re-enabled after cancellation');
    assert(!operations.length, 'A cancelled dialog dispatched a write');

    await click(panel(), 'Undo hunk');
    accept(await confirmation());
    await until(() => operations.length === 1 && button(panel(), 'Undo hunk') && reads.length === 3, 'hunk restore and refreshed review');
    const hunk = operations[0];
    assert(hunk.workspaceRoot === root && hunk.method === 'restore_checkpoint_hunk'
      && hunk.expectSession.sessionId === journal && hunk.expectSession.engineId === worker
      && hunk.params.session_id === journal && hunk.params.path === path && hunk.params.turn === 7
      && hunk.params.token === 'review-token' && hunk.params.hunk_index === 0, 'Hunk restore lost the reviewed destination');

    mode = 'conflict';
    await click(panel(), path);
    await click(panel(), restore);
    accept(await confirmation());
    await contains('Preserved later local edits');
    assert(!button(panel(), restore) && operations[1].params.files[0].token === 'stale-token', 'Conflict retained a stale Restore button or used the wrong token');

    mode = 'safe';
    await click(panel(), path);
    await click(panel(), restore);
    accept(await confirmation());
    await until(() => document.body.innerText.includes(`Restored ${path}`), 'successful restore feedback');
    const whole = operations[2];
    assert(whole.workspaceRoot === root && whole.method === 'restore_checkpoint_files'
      && whole.expectSession.sessionId === journal && whole.expectSession.engineId === worker
      && whole.params.session_id === journal && whole.params.turn === 7 && whole.params.files.length === 1
      && whole.params.files[0].path === path && whole.params.files[0].token === 'review-token', 'Whole-file restore lost the reviewed destination');
    assert(!button(panel(), restore) && JSON.stringify(state.snap.entries) === entries, 'Restore left stale controls or changed chat');

    held = Promise.withResolvers();
    await click(panel(), path);
    await click(panel(), other);
    await until(() => panel()?.innerText.includes('-before') && button(panel(), restore), 'second review rendered');
    held.resolve({ ...result(path), diff: '@@ -1 +1 @@\n-old selection\n+stale result\n' });
    await frame();
    assert(!panel().innerText.includes('stale result'), 'Old diff replaced the current file');
    await click(panel(), restore);
    const old = await confirmation();
    assert(old.textContent.includes(other), 'Confirmation targeted a stale file');
    const oldAccept = old.querySelector('footer button:last-child');
    const reviewed = panel();
    state.patch({ sessionId: 'replacement-review-session' });
    // A fresh review mounts closed, or stays tucked behind the summary card for a completed turn.
    await until(() => panel() !== reviewed && !panel()?.open, 'replacement session mounted');
    assert(!old.open || !old.isConnected, 'Replacement session left restore confirmation open');
    oldAccept.click();
    await frame();
    assert(operations.length === 3, 'An old confirmation wrote into a replacement session');

    await open();
    await click(panel(), other);
    await click(panel(), restore);
    const staleWorker = await confirmation();
    const workerAccept = staleWorker.querySelector('footer button:last-child');
    const workerReview = panel();
    state.patch({ engineId: state.snap.engineId + 1 }); // Same journal, different worker.
    await until(() => panel() !== workerReview && !panel()?.open, 'replacement worker mounted a fresh review');
    assert(!staleWorker.open || !staleWorker.isConnected, 'Replacement worker left restore confirmation open');
    workerAccept.click();
    await frame();
    assert(operations.length === 3, 'An old confirmation wrote into a replacement worker for the same session');
    return ['unsafe diff hides writes', 'cancel and disable competing writes', 'hunk restore uses correct token and refreshes', 'conflict clears stale controls', 'whole-file restore keeps chat', 'late diff and confirmation cannot retarget', 'same-session worker replacement invalidates confirmation'];
  } finally {
    ipc.invoke = original;
  }
}

/** The editor displays the Shell family without translating or widening a command-prefix rule. */
export async function permissionScenarios() {
  const { ipc, original } = preview();
  const rules = [{ index: 0, effect: 'allow', tool: 'bash', command_prefix: ['git', 'status'], paths: [], saved: true },
    { index: 1, effect: 'deny', tool: 'write', command_prefix: [], paths: [], saved: false }];
  const writes = [];
  const folders = ['/shared'], folderChanges = [];
  ipc.invoke = async (command, args) => {
    if (command !== 'engine_call') return original(command, args);
    if (args.method === 'list_permission_rules') return { rules };
    if (args.method === 'list_dirs') return { root: args.workspaceRoot, dirs: [...folders], read_only_dirs: ['/reference'] };
    if (args.method === 'remove_dir' || args.method === 'add_dir') {
      folderChanges.push([args.method, args.params.path]);
      if (args.method === 'add_dir') folders.push(args.params.path);
      else folders.splice(folders.indexOf(args.params.path), 1);
      return {};
    }
    if (args.method !== 'add_permission_rule') return original(command, args);
    writes.push(args.params);
    rules.push({ index: rules.length, ...args.params });
    return { count: rules.length };
  };
  try {
    if (!document.querySelector('.settings')) await openSettings();
    // Menu entries and tabs carry change badges and compact labels, so match the label itself.
    const labelled = (selector, text) => until(() => [...document.querySelectorAll(selector)]
      .find(el => (el.getAttribute('aria-label') ?? el.querySelector('.truncate, :scope')?.firstChild?.textContent ?? '').trim() === text
        || [...el.childNodes].some(n => n.nodeType === Node.TEXT_NODE && n.textContent.trim() === text)), text);
    (await labelled('.settings .nav .item', 'Safety & permissions')).click();
    const id = await until(() => document.querySelector('input[aria-label="Engine permission ID"]'), 'permission editor');
    const form = id.form;
    assert(id.value === 'bash' && document.querySelector('.settings').textContent.includes('bash git status'), 'The editor hid the persisted permission ID');
    const shown = document.querySelector('.settings');
    assert(shown.textContent.includes('Saved in this project') && shown.textContent.includes('This chat only'), 'A rule does not say where it came from');
    await until(() => shown.textContent.includes('/shared'), 'extra folders');
    assert(shown.textContent.includes('Read and write · this chat') && shown.textContent.includes('Read-only · until Dial restarts'), 'A folder does not state its access and lifetime');
    const folderRow = () => [...shown.querySelectorAll('.s-row')].find(row => row.textContent.includes('/shared'));
    await click(folderRow(), 'Remove');
    await until(() => !folderRow(), 'folder removed');
    assert(!document.querySelector('[role="dialog"][aria-label="Remove folder"]'), 'Removing a folder asked first although it can be undone');
    const undo = await until(() => [...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'Undo'), 'folder Undo');
    undo.click();
    await until(folderRow, 'folder restored');
    assert(JSON.stringify(folderChanges) === JSON.stringify([['remove_dir', '/shared'], ['add_dir', '/shared']]), 'Undo did not give back the same folder');
    const add = form.querySelector('button[type="submit"], button.btn-primary');
    assert(add.disabled, 'A command-prefix rule can be submitted without a prefix');
    const fill = (input, value) => {
      input.value = value;
      input.dispatchEvent(new Event('input', { bubbles: true }));
    };
    fill(form.querySelector('input[aria-label="Command starts with"]'), 'npm test');
    await click(form, 'Add rule');
    await until(() => writes.length === 1 && add.disabled, 'saved command-prefix rule');
    const [saved] = writes;
    assert(saved.tool === 'bash' && saved.command_prefix.join(' ') === 'npm test' && saved.paths.length === 0, 'The rule did not retain its exact owner and command prefix');
    return ['folder removal offers Undo', 'command rule preserves engine ID and requires a prefix'];
  } finally {
    ipc.invoke = original;
  }
}

/** A numerical progress receipt isn't itself verification evidence. */
export async function toolProgressScenarios() {
  const { state } = preview();
  const entries = state.snap.entries;
  const check = entries.find(entry => entry.kind === 'tool' && entry.state === 'running' && entry.check);
  assert(check, 'Use the running check preview fixture');
  const currentRun = () => document.querySelector('.k-work .run.running')?.closest('.work');
  const approvals = state.snap.approvals;
  try {
    // A pending approval takes over the line; this is about the call that is running.
    state.patch({ approvals: [] });
    await until(() => currentRun()?.querySelector('.meter.results') && currentRun().textContent.includes('Verifying'), 'colored check meter');
    assert(currentRun().textContent.includes('Verifying') && currentRun().textContent.includes('8 passed'), 'Check progress is not labeled distinctly');
    state.patch({ entries: entries.map(entry => entry === check ? { ...entry, activity: 'run', check: false } : entry) });
    await until(() => currentRun()?.textContent.includes('Running commands'), 'ordinary shell progress');
    assert(currentRun().querySelector('.meter:not(.results)') && !currentRun().querySelector('.meter.results'), 'Ordinary command output was styled as evidence of a check');
    return ['check activity alone enables result coloring'];
  } finally {
    state.patch({ entries, approvals });
  }
}

export async function toolOutcomeScenarios() {
  const { state } = preview();
  const entries = state.snap.entries;
  const tool = (key, activity, target, outcome, status = 'failed') => ({
    kind: 'tool', key, activity, target, outcome, check: activity === 'verify', state: status,
    label: activity === 'verify' ? 'Verify' : activity === 'run' ? 'Run' : 'Search',
    progress: null, input: null, output: { caption: 'result', text: 'Example diagnostic output' },
    facts: status === 'failed' ? ['status: error'] : [], changedPaths: [], images: [],
  });
  const failed = { ...tool('check-1', 'verify', 'unit tests', 'checkFailed'), retryKey: 'unit tests' };
  const passed = { ...tool('check-2', 'verify', 'unit tests', 'checkPassed', 'succeeded'), retryKey: 'unit tests' };
  const run = () => document.querySelector('.scroller .work');
  const turnRunning = state.snap.turnRunning;
  try {
    state.patch({ turnRunning: false, entries: [failed, tool('command', 'run', 'git diff --check', 'commandFailed'), tool('search', 'search', 'src', 'toolError')] });
    await until(() => run()?.textContent.includes('Check failed'), 'collapsed check failure');
    assert(run().textContent.includes('Command failed') && run().textContent.includes('Tool error'), 'Distinct failures were not visible in the collapsed run');
    assert(!run().textContent.includes('Example diagnostic output'), 'Diagnostics are visible without expansion');
    state.patch({ entries: [...state.snap.entries, passed] });
    await until(() => !run()?.querySelector('.work-line').textContent.includes('Check failed'), 'recovered check leaves the work line');
    assert(run().querySelector('.work-line').textContent.includes('Command failed'), 'An unrelated failure was retired with it');
    run().querySelector('.work-line').click();
    const row = await until(() => document.querySelector('[data-tool="check-1"]'), 'historical failed check');
    assert(row.textContent.includes('Check failed') && !row.textContent.includes('status: error'), 'Original failure is missing or too noisy');
    assert(document.querySelector('[data-tool="check-2"]').textContent.includes('Passed on rerun'), 'Passing row did not explain the rerun');
    row.querySelector('.head').click();
    await until(() => row.textContent.includes('Example diagnostic output'), 'expanded diagnostics');
    assert(row.textContent.includes('status: error'), 'Expanded row lost raw failure status');
    state.patch({ entries: [
      tool('invalid', 'verify', 'bad arguments', 'invalidInvocation'),
      tool('unsupported', 'other', 'callback', 'unsupportedOperation'),
      tool('unavailable', 'webSearch', 'query', 'providerUnavailable'),
      tool('cancelled', 'run', 'sleep', 'cancelled'),
      tool('accepted', 'run', 'inspection', 'expectedExit', 'succeeded'),
    ] });
    const summary = await until(() => run()?.textContent.includes('Expected exit') && run(), 'classified outcomes');
    for (const label of ['Invalid call', 'Unsupported operation', 'Provider unavailable', 'Stopped']) {
      assert(summary.textContent.includes(label), `Missing ${label} in the opened work`);
    }
    assert(!/Check (failed|passed)/.test(summary.textContent), 'Non-check outcome counted as verification');
    return ['distinct outcomes and recovered checks stay visible without opening diagnostics'];
  } finally {
    state.patch({ entries, turnRunning });
  }
}
