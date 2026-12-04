// How the Settings menu arranges the engine's tabs. Two of them repeat a desktop page's name
// (Memory, Connections), so they are a second tab on that page instead of their own entry; the
// ones few people open sit under "More". Pure, so it can be tested without the app.

/** Engine tab → the desktop page it sits beside, and the two tab labels (page, engine tab). */
const PAIRED: Record<string, { page: string; labels: [string, string] }> = {
  Memory: { page: "memory", labels: ["Saved memory", "Memory settings"] },
  Connections: { page: "integrations", labels: ["Integrations", "Connection settings"] },
};
/** Engine tabs folded under "More". */
const RARE = ["Learning", "Advanced", "Experimental"];

const paired = (tab: string) => (Object.hasOwn(PAIRED, tab) ? PAIRED[tab] : null);
const engineTabOf = (id: string) => (id.startsWith("engine:") ? id.slice(7) : null);

/** The engine tabs with a menu entry of their own: `main` always listed, `more` behind "More". */
export function engineMenu(tabs: readonly string[]): { main: string[]; more: string[] } {
  const own = tabs.filter((t) => !paired(t));
  return { main: own.filter((t) => !RARE.includes(t)), more: own.filter((t) => RARE.includes(t)) };
}

/** The engine tab shown beside desktop page `page`, when this engine has it. */
export function pairedTab(page: string, tabs: readonly string[]): string | null {
  return tabs.find((t) => paired(t)?.page === page) ?? null;
}

/** The menu entry page `current` belongs to: a paired engine tab belongs to its desktop page. */
export function menuEntry(current: string, tabs: readonly string[]): string {
  const tab = engineTabOf(current);
  return (tab && tabs.includes(tab) && paired(tab)?.page) || current;
}

/** The two tabs across a paired page, or `null` when `current` is not one. */
export function pairTabs(current: string, tabs: readonly string[]): { id: string; label: string }[] | null {
  const tab = pairedTab(menuEntry(current, tabs), tabs);
  const pair = tab && paired(tab);
  if (!tab || !pair) return null;
  return [{ id: pair.page, label: pair.labels[0] }, { id: `engine:${tab}`, label: pair.labels[1] }];
}
