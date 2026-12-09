/** True when focus leaves a group of fields, not when it moves between fields inside it. WebKit
 * gives no related target for clicks on buttons, which counts as leaving. */
export function leftGroup(event: FocusEvent): boolean {
  const next = event.relatedTarget as Node | null;
  return !(next && (event.currentTarget as HTMLElement).contains(next));
}
