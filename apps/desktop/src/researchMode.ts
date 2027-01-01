// The selected mode travels with the editable draft, including queue, recall and failed sends.
// Auto is ordinary chat, not an instruction to search every time.
export const buildMode = { name: 'Research & Build', calls: 3, task: 'Check official docs, cite them, then implement and test within existing permissions.' } as const;
export const researchModes = [
  { name: 'Quick', calls: 1, task: 'Check a primary source and cite it.' },
  { name: 'Deep Research', calls: 4, task: 'Compare independent sources, cite claims and flag conflicts.' },
  buildMode,
  { name: 'Ambient', calls: 2, task: 'Check upstream only for relevant version, failure or freshness gaps.' },
] as const;
export type ResearchMode = typeof researchModes[number];

export function researchPrefix(mode: ResearchMode, single: boolean, ask: boolean) {
  const limit = single || mode.calls === 1
    ? 'At most one web_search call, intent=quick, no fetch_top.'
    : `At most ${mode.calls} web_search calls.`;
  const privacy = ask ? 'Ask me before sharing any query or URL externally.' : 'Use public terms, never private project data.';
  const label = mode.name === 'Ambient' ? 'Auto' : mode.name;
  return `[Dial Research: ${label}] ${mode.task} ${limit} ${privacy}\n\n`;
}

// Never strip user-edited instructions on a switch back to Auto.
const prefixes = researchModes.flatMap(mode => [false, true].flatMap(single =>
  [false, true].map(ask => ({ mode, single, ask, prefix: researchPrefix(mode, single, ask) }))));

export function researchDraft(text: string) {
  const found = prefixes.find(({ prefix }) => text.startsWith(prefix));
  return { mode: found?.mode, single: found?.single ?? false, ask: found?.ask ?? false,
    topic: found ? text.slice(found.prefix.length) : text };
}
