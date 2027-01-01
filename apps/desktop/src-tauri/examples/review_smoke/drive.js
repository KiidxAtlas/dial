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

  const unix = /Mac|Linux/.test(navigator.platform);
  const attached = 'attached 日本語.txt'; // ATTACHED_COPY in review_smoke.rs
  const pixel = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
  const paste = (target, fill) => {
    const clipboardData = new DataTransfer();
    fill(clipboardData);
    const event = new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true });
    target.dispatchEvent(event);
    return event.defaultPrevented;
  };
  const chip = name => [...document.querySelectorAll('.thumbs .file-chip')].find(el => visible(el) && el.textContent.includes(name));
  const togglePanel = () => dispatchEvent(new KeyboardEvent('keydown', { key: '`', code: 'Backquote', ctrlKey: true, bubbles: true, cancelable: true }));
  /** Run `command` in the project's persistent shell, starting or reattaching it. */
  async function persistentShell(command) {
    if (!find('button[aria-label="New shell"]')) togglePanel();
    await click('button[aria-label="Persistent shell"]');
    const input = await wait('the persistent shell', () => [...document.querySelectorAll('.xterm-helper-textarea')].find(el => el.closest('.xterm').getClientRects().length));
    // Input typed before the shell is attached would be dropped.
    await wait('the shell to run', () => contains('Running'));
    paste(input, data => data.setData('text/plain', `${command}\n`));
  }

  // Smaller displays collapse the sidebar, including on relaunch with the shell open.
  const showSidebar = () => find('button[aria-label="Show sidebar"]')?.click();

  /** The second process: what quitting during a turn left behind. */
  async function relaunched() {
    showSidebar();
    const row = await wait('the chat marked Draft', () => [...document.querySelectorAll('.session')]
      .find(el => visible(el) && /, Draft\b/.test(el.getAttribute('aria-label') ?? '')));
    row.click();
    await wait('the earlier conversation', () => contains('Approved turn finished.'));
    await wait('the unsent draft', () => prompt()?.value === draft);
    const image = await wait('the attached image', () => chip('pixel.png')?.querySelector('img'));
    await wait('the attached image to decode', () => image.complete && image.naturalWidth === 1);
    if (image.src !== `data:image/png;base64,${pixel}`) throw new Error('the attached image changed');
    await wait('the attached file', () => chip(attached));
    // The scripted model takes no images; the file goes with the prompt.
    await click('button[aria-label="Remove pixel.png"]');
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
    // A leaving chip can stay mounted while WebKit suspends the animation of a hidden window.
    const left = [...document.querySelectorAll('.thumbs .file-chip')].filter(el => visible(el) && !el.closest('[class*="-leave-active"]'));
    if (left.length) throw new Error(`sent attachments stayed in the prompt: ${left.map(el => `${el.className} in ${el.parentElement.className}: ${el.textContent.trim()}`)}`);
    if (String(getSelection()).trim() !== words.trim()) throw new Error(`streaming changed the selection to "${getSelection()}"`);
    const moved = Math.abs(paragraph.getBoundingClientRect().top - top);
    if (!paragraph.isConnected || moved > 1) throw new Error(`streaming moved the selected text by ${moved}px`);
    getSelection().removeAllRanges();
    await wait('the finished reply', () => contains('Stream finished.') && contains('streamed line 60'));
    await phase('streamed');

    // A notification opens its own chat from another one, even when clicked twice.
    const invoke = window.__TAURI_INTERNALS__.invoke;
    const { snapshot: open } = await invoke('snapshot');
    showSidebar();
    await click('button[aria-label="New chat"]');
    await wait('an empty chat', () => !contains('Stream finished.') && prompt()?.value === '');
    const payload = { workspaceRoot: open.workspace.root, sessionId: open.sessionId };
    for (let i = 0; i < 2; i++) await invoke('plugin:event|emit', { event: 'notification-open', payload });
    await wait('the notified chat', () => contains('Stream finished.'));
    if ((await invoke('snapshot')).snapshot.sessionId !== open.sessionId) throw new Error('the notification opened another chat');

    await send('Answer despite a refusal');
    await wait('the provider error', () => contains('scripted refusal') && !stop());
    await click('.error-actions button', 'Try again');
    await wait('the retried answer', () => contains('Answered after a retry.') && !stop());
    await phase('retried');

    if (unix) {
      type(prompt(), 'Kept through a crash');
      await phase('kill-engine');
      await wait('the outage notice', () => find('.disconnect'));
      // The outage banner clears when the worker connects, before history has
      // finished loading. Wait for the restored reply and a usable composer.
      await wait('the automatic reconnect and restored history', () => !find('.disconnect') &&
        contains('Answered after a retry.') && find('button[aria-label="Send"]'));
      const { snapshot: restored } = await invoke('snapshot');
      if (restored.sessionId !== open.sessionId || restored.workspace.root !== open.workspace.root ||
          restored.historyLoading || restored.turnRunning || stop()) throw new Error('the reconnected chat changed');
      if (prompt().value !== 'Kept through a crash') throw new Error('the crash lost the prompt');
      await phase('reconnected');
    }

    await send('/plan on');
    // The composer clears slash commands before the engine confirms the mode change.
    await wait('plan mode to turn on', () => contains('Plan mode on'));
    await send('Plan the edit');
    const plan = await wait('the plan approval', () => find('.approval:not(.pop-leave-active) button', 'Allow once'));
    if (!plan.closest('.approval').innerText.includes('start work on this plan')) throw new Error('the plan approval does not say it starts work');
    await phase('plan-waiting');
    plan.click();
    await wait('the plan approval to settle', () => approvalSettled(plan.closest('.approval') ?? plan));
    const write = await wait('approval for the planned edit', () => find('.approval:not(.pop-leave-active) button', 'Allow once'));
    write.click();
    await wait('the planned work', () => contains('Plan carried out.') && !stop());
    await phase('plan-done');

    if (unix) {
      await persistentShell('echo "$$ $KEPT" > ../shell-after');
      await phase('shell-after');
      (await wait('the shell tab', () => [...document.querySelectorAll('[role="tab"]')].find(el => visible(el) && el.textContent.includes('Persistent')))).dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true, cancelable: true }));
      await click('dialog[open] footer button', 'Close shell');
      await phase('shell-closed');
      togglePanel();
    }

    // Highlights belong to one release, so another version shows none before or after a restart;
    // the app and the engine each report their own version.
    if (find('.whats-new')) throw new Error('highlights for another release are showing');
    showSidebar();
    await click('.sidebar button[aria-label="Settings"]');
    await click('nav[aria-label="Settings pages"] button', 'Updates');
    const appVersion = await invoke('plugin:app|version');
    const group = title => [...document.querySelectorAll('.settings section, .settings .group')].find(el => visible(el) && el.innerText.startsWith(title));
    await wait('the app version', () => group('Dial Desktop')?.innerText.includes(`Version ${appVersion}`));
    await wait('the engine row', () => group('Dial engine')?.innerText.includes('Engine to use'));
    if (find('.whats-new')) throw new Error('Settings shows highlights for another release');
    await click('button[aria-label="Close settings"]');

    if (navigator.userAgent.includes('Macintosh')) {
      for (const name of ['Reviewer', 'Writer']) await window.__TAURI_INTERNALS__.invoke('identities_create', { name });
      showSidebar();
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
      // An occluded WebKit window can retain the leaving sheet. Require the main
      // UI to be interactive again, not just the start of an animation.
      await wait('Escape to close the editor', () => !document.querySelector('main').inert &&
        (!editor() || editor().closest('.sheet-leave-active')));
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
        .find(button => visible(button) && button.getAttribute('aria-label').startsWith('Details: 1 file changed · ')));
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
    if (unix) {
      await persistentShell('KEPT=kept; echo "$$ $KEPT" > ../shell-before');
      await phase('shell-before');
    }
    await send('Quit during this turn');
    // Stop can appear before the send acknowledgement releases the draft for file pastes.
    await wait('the turn to interrupt', () => stop() && prompt() && prompt().placeholder !== 'Write your next message…');
    type(prompt(), draft.slice(0, 12));
    await new Promise(resolve => setTimeout(resolve, 100));
    // Later typing is saved after a pause, unlike the first characters.
    type(prompt(), draft);
    const bytes = Uint8Array.from(atob(pixel), c => c.charCodeAt(0));
    const field = prompt();
    field.focus();
    const accepted = paste(field, data => {
      data.items.add(new File([bytes], 'pixel.png', { type: 'image/png' }));
      data.items.add(new File(['attached bytes survive\n'], attached, { type: 'text/plain' }));
      if (data.files.length !== 2) throw new Error(`clipboard contains ${data.files.length} files`);
    });
    if (!accepted) throw new Error(`file paste not handled: ${field.placeholder}`);
    await wait('both attachments', () => chip('pixel.png') && chip(attached));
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
