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
  const click = async (selector, text) => (await wait(text ?? selector, () => find(selector, text))).click();
  const phase = name => new Promise(resolve => {
    window.reviewSmokeContinue = resolve;
    document.title = `review-smoke:${name}`;
  });
  async function send(text) {
    const input = await wait('prompt', () => find('textarea[aria-label="Prompt"]'));
    input.value = text;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await click('button[aria-label="Send"]');
  }
  const contains = text => document.body.innerText.includes(text);
  // WebKit may suspend animation frames when the test window is occluded. A leaving
  // Vue card can remain mounted after the engine has settled its approval.
  const approvalSettled = card => !card.isConnected || card.classList.contains('pop-leave-active');
  const file = 'notes 日本語.txt';
  try {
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
    await send('Approve the fixture edit');
    const allowed = await wait('approval for the allowed edit', () => find('.approval:not(.pop-leave-active) button', 'Allow once'));
    const allowedCard = allowed.closest('.approval');
    await phase('before-allow');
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
    document.title = 'review-smoke:after-restore';
  } catch (error) {
    const approval = document.querySelector('.approval')?.innerText.trim() ?? '(none)';
    const chat = document.body.innerText.trim().slice(-1000);
    const nativeApprovals = await window.__TAURI_INTERNALS__.invoke('snapshot')
      .then(({ snapshot }) => snapshot.approvals.length, () => 'unavailable');
    const card = document.querySelector('.approval')?.className;
    document.title = `review-smoke:error:${error.message}; native approvals: ${nativeApprovals}; card: ${card}; approval: ${approval}; chat: ${chat}`;
  }
})();
