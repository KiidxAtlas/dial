import type { ObjectDirective } from 'vue';

function choices(group: HTMLElement) {
  return Array.from(group.querySelectorAll<HTMLButtonElement>(':scope > button[role="radio"]:enabled'));
}

function syncTabStop(group: HTMLElement) {
  const buttons = choices(group);
  const selected = buttons.find(button => button.getAttribute('aria-checked') === 'true') ?? buttons[0];
  for (const button of buttons) button.tabIndex = button === selected ? 0 : -1;
}

function navigate(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const buttons = choices(event.currentTarget as HTMLElement);
  const index = buttons.indexOf(event.target as HTMLButtonElement);
  if (index < 0) return;
  let next: number;
  switch (event.key) {
    case 'Home': next = 0; break;
    case 'End': next = buttons.length - 1; break;
    case 'ArrowUp': case 'ArrowLeft': next = (index + buttons.length - 1) % buttons.length; break;
    case 'ArrowDown': case 'ArrowRight': next = (index + 1) % buttons.length; break;
    default: return;
  }
  event.preventDefault();
  const button = buttons[next];
  button.focus();
  // Keep explicit actions (such as opening a file picker) on Enter or Space.
  if (button.getAttribute('aria-checked') !== 'true' && !button.hasAttribute('data-explicit')) button.click();
}

export const vRadioGroup: ObjectDirective<HTMLElement> = {
  mounted(group) {
    syncTabStop(group);
    group.addEventListener('keydown', navigate);
  },
  updated: syncTabStop,
  beforeUnmount(group) { group.removeEventListener('keydown', navigate); },
};
