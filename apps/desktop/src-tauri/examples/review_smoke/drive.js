(async () => {
  const visible = el => el?.getClientRects().length && getComputedStyle(el).visibility === 'visible';
  const find = (selector, text) => [...document.querySelectorAll(selector)]
    .find(el => visible(el) && !el.disabled && (text === undefined || el.textContent.trim().startsWith(text)));
  async function wait(label, predicate) {
    const deadline = performance.now() + 14000;
    do {
      const value = predicate();
      if (value) return value;
      await new Promise(resolve => setTimeout(resolve, 50));
    } while (performance.now() < deadline);
    const alert = document.querySelector('.recorded [role="alert"]');
    throw new Error(`waiting for ${label}${alert ? `: ${alert.textContent}` : ''}`);
  }
  // Measure readiness as soon as Vue mounts or enables the prompt. A polling
  // interval adds noise to the launch budget, and hidden windows can suspend rAF.
  function waitForPrompt() {
    return new Promise((resolve, reject) => {
      const observer = new MutationObserver(check);
      const timeout = setTimeout(() => {
        observer.disconnect();
        reject(new Error('waiting for message box'));
      }, 14000);
      function check() {
        const input = find('textarea[aria-label="Prompt"]');
        if (!input || input.readOnly || input.closest('[inert]')) return;
        observer.disconnect();
        clearTimeout(timeout);
        resolve();
      }
      observer.observe(document.body, { subtree: true, childList: true, attributes: true });
      check();
    });
  }
  const click = async (selector, text) => (await wait(text ?? selector, () => find(selector, text))).click();
  const phase = name => new Promise(resolve => {
    window.reviewSmokeContinue = resolve;
    document.title = `review-smoke:${name}`;
  });
  async function send(text) {
    const input = await wait('prompt', () => find('textarea[aria-label="Prompt"]'));
    type(input, text);
    await click('button[aria-label="Send"]');
  }
  const contains = text => document.body.innerText.includes(text);
  // WebKit may suspend animation frames when the test window is occluded. A leaving
  // Vue card can remain mounted after the engine has settled its approval.
  const approvalSettled = card => !card.isConnected || card.classList.contains('pop-leave-active');
  // Frames in which a docked sidebar took more than half of the window. Timers, not animation
  // frames: WebKit suspends those for an occluded window.
  const crowded = [];
  const watchSidebar = () => setInterval(() => {
    const sidebar = document.querySelector('.shell > .sidebar:not(.floating)');
    if (!visible(sidebar)) return;
    const { left, right } = sidebar.getBoundingClientRect();
    const shown = Math.min(right, innerWidth) - Math.max(left, 0);
    if (shown > innerWidth / 2) crowded.push(`${Math.round(shown)} of ${innerWidth}`);
  }, 4);
  const reachable = (label, element) => wait(`${label} reachable at ${innerWidth}x${innerHeight}`, () => {
    const el = element();
    if (!visible(el)) return false;
    const { left, right, top, bottom } = el.getBoundingClientRect();
    return left >= 0 && right <= innerWidth && top >= 0 && bottom <= innerHeight
      && el.contains(document.elementFromPoint((left + right) / 2, (top + bottom) / 2));
  });
  const prompt = () => find('textarea[aria-label="Prompt"]');
  const file = 'notes 日本語.txt';
  const draft = 'Unsent draft 日本語, finished later'; // DRAFT in review_smoke.rs
  const type = (input, text) => {
    input.value = text;
    input.dispatchEvent(new Event('input', { bubbles: true }));
  };
  const stop = () => find('button[aria-label="Stop the running turn"]');

  /** The second process: what quitting during a turn left behind. */
  async function relaunched() {
    const row = await wait('the chat marked Draft', () => [...document.querySelectorAll('.session')]
      .find(el => visible(el) && /, Draft\b/.test(el.getAttribute('aria-label') ?? '')));
    row.click();
    await wait('the earlier conversation', () => contains('Approved turn finished.'));
    await wait('the unsent draft', () => prompt()?.value === draft);
    await wait('the interrupted-turn review', () => visible(document.querySelector('.recovery[aria-label="Resume interrupted work"]')));
    if (stop()) throw new Error('the interrupted turn started again');
    await phase('resumed');

    await click('button[aria-label="Send"]');
    const paragraph = await wait('the first streamed paragraph', () => [...document.querySelectorAll('.k-assistant .prose p')]
      .find(p => p.textContent.includes('A stable paragraph to select.')));
    const words = String(paragraph.textContent);
    getSelection().selectAllChildren(paragraph);
    // Let the pause in following settle before measuring.
    await new Promise(resolve => setTimeout(resolve, 200));
    const top = paragraph.getBoundingClientRect().top;
    if (!stop()) throw new Error('the reply ended before the selection was measured');
    await wait('the streamed turn to end', () => !stop());
    if (String(getSelection()).trim() !== words.trim()) throw new Error(`streaming changed the selection to "${getSelection()}"`);
    const moved = Math.abs(paragraph.getBoundingClientRect().top - top);
    if (!paragraph.isConnected || moved > 1) throw new Error(`streaming moved the selected text by ${moved}px`);
    getSelection().removeAllRanges();
    await wait('the finished reply', () => contains('Stream finished.') && contains('streamed line 60'));
    await phase('streamed');

    if (navigator.userAgent.includes('Macintosh')) {
      for (const name of ['Reviewer', 'Writer']) await window.__TAURI_INTERNALS__.invoke('identities_create', { name });
      await click('.rail-foot .foot-btn', 'Identities');
      const identity = name => [...document.querySelectorAll('.identities .row-wrap')].find(el => el.textContent.includes(name));
      const pressed = name => identity(name)?.querySelector('.row').getAttribute('aria-pressed') === 'true';
      const editor = () => find('button[aria-label="Close Identity editor"]');
      (await wait('the Writer Identity', () => identity('Writer'))).querySelector('.row').focus();
      await phase('key-space');
      await wait('Space to select Writer', () => pressed('Writer'));
      if (editor()) throw new Error('selecting an Identity opened its editor');
      identity('Reviewer').querySelector('.row').focus();
      await phase('key-tab');
      await wait('Tab to reach Edit Identity', () => document.activeElement === identity('Reviewer').querySelector('[aria-label="Edit Identity"]'));
      await phase('key-enter');
      await wait('Return to open the editor', editor);
      if (!pressed('Writer') || pressed('Reviewer')) throw new Error('editing an Identity switched to it');
      await phase('key-escape');
      await wait('Escape to close the editor', () => !editor());
    }
    document.title = 'review-smoke:relaunch-done';
  }

  try {
    await waitForPrompt();
    await phase('launched');
    if (window.reviewSmokeRelaunched) return await relaunched();
    const viewOptions = await wait('View options', () => find('button[aria-label="View options"]'));
    await phase('before-companion');
    // The menu offers Companion only once its status has loaded, so reopen it until it does.
    const show = await wait('Show Companion', () => {
      const item = find('[role="menuitem"]', 'Show Companion');
      if (!item) viewOptions.click();
      return item;
    });
    show.click();
    // The switch is in the top bar only while Companion is on.
    const companion = () => find('[role="switch"][aria-checked="true"]', 'Companion');
    const toggle = await wait('Companion enabled', companion);
    await phase('companion-open');
    toggle.click();
    await wait('Companion disabled', () => !companion());
    await send('Deny the fixture edit');
    const denied = await wait('approval for the denied edit', () => find('.approval button.deny', 'Deny'));
    const deniedCard = denied.closest('.approval');
    await phase('before-deny');
    denied.click();
    await wait('denied turn settled', () => contains('Denied turn finished.') && approvalSettled(deniedCard));
    await phase('after-deny');
    const width = innerWidth;
    const watching = watchSidebar();
    await phase('narrow');
    await wait('narrow window', () => innerWidth < width);
    await phase('zoom');
    await wait('zoomed window', () => innerWidth < 500);
    await reachable('prompt', prompt);
    await reachable('answer', () => [...document.querySelectorAll('.k-assistant .prose p')]
      .find(p => p.textContent.includes('Denied turn finished.')));
    await send('Approve the fixture edit');
    const allowed = await wait('approval for the allowed edit', () => find('.approval:not(.pop-leave-active) button', 'Allow once'));
    const allowedCard = allowed.closest('.approval');
    await phase('before-allow');
    await reachable('prompt beside an approval', prompt);
    await reachable('Stop', () => find('button[aria-label="Stop the running turn"]'));
    await reachable('Allow once', () => allowed);
    await phase('full-size');
    await wait('restored window', () => innerWidth >= width);
    clearInterval(watching);
    if (crowded.length) throw new Error(`sidebar crowded the window: ${crowded.slice(0, 5).join(', ')}`);
    allowed.click();
    await wait('approved turn settled', () => contains('Approved turn finished.') && approvalSettled(allowedCard));
    await phase('after-allow');
    const summary = await wait('turn summary for one changed file', () =>
      [...document.querySelectorAll('.turn-summary button.what')]
        .find(button => visible(button) && button.getAttribute('aria-label').startsWith('1 file changed · ')));
    if (summary.getAttribute('aria-expanded') !== 'true') summary.click();
    const receipts = document.getElementById(summary.getAttribute('aria-controls'));
    const results = await wait('Recorded results & checkpoints', () => {
      const button = receipts?.querySelector('button.results');
      return visible(button) && !button.disabled && button;
    });
    results.click();
    await click('.recorded button', file);
    await wait('checkpoint patch', () => {
      const patch = document.querySelector('.recorded .hunk-body');
      return visible(patch) && patch.textContent.includes('-one') && patch.textContent.includes('+updated');
    });
    await click('.recorded button', 'Restore this file to before the turn');
    const dialog = await wait('restore confirmation', () => {
      const panel = document.querySelector('dialog[aria-labelledby="confirmation-title"][open]');
      return panel?.querySelector('#confirmation-title')?.textContent === 'Restore checkpointed files'
        && panel.querySelector('#confirmation-message')?.textContent === `Restore ${file} to its state before turn 2? Only this file will change.`
        && panel;
    });
    const confirm = await wait('Restore file', () => [...dialog.querySelectorAll('footer button')]
      .find(button => visible(button) && !button.disabled && button.textContent.trim() === 'Restore file'));
    confirm.click();
    await wait('restore receipt with chat retained', () => contains(`Restored ${file}`) && contains('Approved turn finished.'));
    await phase('after-restore');
    await send('Quit during this turn');
    await wait('the turn to interrupt', stop);
    type(prompt(), draft.slice(0, 12));
    await new Promise(resolve => setTimeout(resolve, 100));
    // Later typing is saved after a pause, unlike the first characters.
    type(prompt(), draft);
    await new Promise(resolve => setTimeout(resolve, 600));
    document.title = 'review-smoke:quit-during-turn';
  } catch (error) {
    const approval = document.querySelector('.approval')?.innerText.trim() ?? '(none)';
    const chat = document.body.innerText.trim().slice(-1000);
    const nativeApprovals = await window.__TAURI_INTERNALS__.invoke('snapshot')
      .then(({ snapshot }) => snapshot.approvals.length, () => 'unavailable');
    const card = document.querySelector('.approval')?.className;
    document.title = `review-smoke:error:${error.message}; prompt: ${JSON.stringify(prompt()?.value)}; native approvals: ${nativeApprovals}; card: ${card}; approval: ${approval}; chat: ${chat}`;
  }
})();
