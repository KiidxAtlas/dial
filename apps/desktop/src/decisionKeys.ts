// Approvals and questions share the rule for when a page-level key belongs to the card on screen.
import { mayAnswerFrom } from './approvalKeys';
import { ui } from './ui';

/** Only an empty prompt, the card itself or an unfocused page yields its keys. */
export function decisionOwnsKeys(card: HTMLElement | null, promptEmpty: boolean): boolean {
  if (ui.settingsOpen || ui.paletteOpen || ui.shortcutsOpen || ui.modelPickerOpen || ui.menu ||
    document.querySelector('[aria-modal="true"], dialog[open]')) return false;
  const active = document.activeElement as HTMLElement | null;
  if (!active || active === document.body) return true;
  if (card?.contains(active)) return mayAnswerFrom(active);
  return active.matches('textarea[data-prompt]') && promptEmpty && mayAnswerFrom(active);
}
