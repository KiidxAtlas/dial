// Editable starting points shared by the empty conversation and the command palette.
import { snapshot } from "./bridge";
import { draftFor } from "./drafts";
import type { Snapshot } from "./types";
import { ui } from "./ui";
import { addToPrompt } from "./workspace";
import { appearance } from "./appearance";

export interface TaskRecipe { id: string; title: string; detail: string; prompt: string; needs?: "cards" | "diagrams" }

export const RECORDING_INVESTIGATION = `Investigate the attached screen recording(s) in this workspace. Start with the supplied video or prepared frames and transcript. Inspect any supporting logs or traces I attach or name, then look at relevant code in this project if it can help explain the behavior. Do not edit project files.

Return a short timeline with recording-relative times, what you directly observed, and a source for each entry. Cite prepared frames using their exact workspace-relative paths in inline code so they open in Desktop; cite file lines or retained evidence for other observations. Sampled frame times are approximate seeks; a gap between frames is not evidence that nothing happened. For a specific gap, use the video reader if available and approved, or the existing time selector on the staged video with approval. Say what you could not inspect rather than guessing.

Correlate sources only when an event ID or a shared event gives you a basis; call out clock offsets and uncertainty, or keep incomparable clocks separate. Give the leading explanation, a plausible alternative if warranted, and the smallest focused check that would distinguish them. Clearly separate observations, inferences, and checks actually run.`;

const ALL: TaskRecipe[] = [
  {
    id: "explain-visually",
    title: "Explain with a diagram",
    detail: "Turn a topic into a visual explanation",
    prompt: "Explain the topic below in plain language. Choose a small diagram that fits the information (timeline for events, mindmap for topics, pie for shares, sequenceDiagram for exchanges, flowchart for processes) in a fenced mermaid block. Follow it with the key takeaways.\n\nTopic: ",
    needs: "diagrams",
  },
  {
    id: "make-interactive",
    title: "Make it interactive",
    detail: "Build a guide, calculator, comparison, explorable diagram, or decision helper",
    prompt: 'Make an interactive card about the topic below. Return one fenced dial-app block of JSON with a "title", a "kind", and up to four "followUps" like {"label":"Go deeper","ask":"Explain … in more detail"}. Pick the kind that fits best:\n- "guide": {"steps":[{"title":"Install","text":"Markdown","checklist":["Node 20 installed"]}]}\n- "calculator": {"inputs":[{"id":"users","label":"Users","type":"slider","min":0,"max":1000,"step":10,"value":100,"unit":"k"}],"outputs":[{"id":"cost","label":"Monthly cost","formula":"users * 0.4","unit":"$","decimals":0}]}. Input types are slider, number, select (with "options":[{"label":"…","value":1}]) and toggle. Formulas use + - * / % ^, comparisons, a ? b : c, and min max abs round floor ceil sqrt pow clamp log ln exp; they may use input ids and earlier output ids.\n- "compare": {"tabs":[{"label":"Option A","text":"Markdown"}]} with 2-8 tabs.\n- "explore": {"diagram":"flowchart LR\\n  A[Client] --> B[Server]","intro":"Markdown","nodes":{"A":{"text":"Markdown","ask":"optional prompt"},"B":{"text":"Markdown"}}}, keyed by Mermaid node id. Use a flowchart or stateDiagram-v2 (other diagram types have no clickable nodes) and give every node and subgraph an entry, so none is left unexplained.\n- "screens": branching steps {"screens":[{"id":"start","text":"Markdown","choices":[{"label":"Next","to":"end"}]},{"id":"end","text":"Done"}]}; a choice may instead be {"label":"…","ask":"prompt"}.\n- "surface": combine 1–6 independent cards with "version":1, "layout":"stack" or "grid", and "blocks" containing complete cards from the kinds above or {"kind":"markdown","title":"Context","text":"Markdown"}. No nested surfaces.\nText fields are Markdown and may include code, tables, and mermaid blocks. Keep labels short. JSON only: no scripts or HTML.\n\nTopic: ',
    needs: "cards",
  },
  {
    id: "map-codebase",
    title: "Map this codebase",
    detail: "Explain the structure and main flows",
    prompt: "Map the main modules and trace one representative flow through the codebase. Cite the files to start with and note any assumptions. Do not edit files.",
  },
  {
    id: "fix-test",
    title: "Fix a failing test",
    detail: "Reproduce the failure, fix it, and verify the fix",
    prompt: "Reproduce the reported test failure with the narrowest available test. If no failure is specified, use the project's documented test command to find one. Identify the root cause, make a focused fix, and rerun the failing test. Report what passed and what remains unverified.",
  },
  {
    id: "review-changes",
    title: "Review my changes",
    detail: "Check uncommitted work for problems",
    prompt: "Review my uncommitted changes for bugs, regressions, and missing tests. List actionable findings in severity order with file and line references. Do not edit files.",
  },
  {
    id: "add-tests",
    title: "Add tests",
    detail: "Cover an important behavior and an edge case",
    prompt: "Find an important untested behavior in this project and add focused tests using the existing test conventions. Cover a representative case and a meaningful edge case. Run the tests and report the result.",
  },
];

/** The recipes in effect: one whose answer the Appearance settings would not draw is left out. */
export function taskRecipes(): TaskRecipe[] {
  return ALL.filter((r) => !r.needs || appearance[r.needs]);
}

/** What a new session can tell about its project before the first message. */
export interface ProjectFacts {
  /** Paths with uncommitted changes; 0 outside a repository. */
  changed: number;
  /** Names at the project's root; `null` when they could not be read. */
  entries: string[] | null;
}

/** A root entry that marks a folder as a software project with something to build or test. */
const CODE_MARKER = /^(?:src|lib|app|tests?|spec|__tests__|package\.json|Cargo\.toml|pyproject\.toml|setup\.py|requirements\.txt|go\.mod|pom\.xml|build\.gradle(?:\.kts)?|Gemfile|composer\.json|CMakeLists\.txt|Makefile|Package\.swift|.+\.(?:sln|csproj|xcodeproj))$/i;

/**
 * The recipes ordered for a new session in this project: reviewing its uncommitted changes first
 * when it has some (the label says how many), then the code tasks when it holds code, then the
 * rest in their usual order. Every recipe stays in the list.
 */
export function projectStarters(facts: ProjectFacts, recipes: TaskRecipe[] = taskRecipes()): TaskRecipe[] {
  const lead: TaskRecipe[] = [];
  const take = (id: string, title?: string) => {
    const recipe = recipes.find((r) => r.id === id);
    if (recipe) lead.push(title ? { ...recipe, title } : recipe);
  };
  if (facts.changed > 0) take("review-changes", `Review ${facts.changed} uncommitted ${facts.changed === 1 ? "change" : "changes"}`);
  if (facts.entries?.some((name) => CODE_MARKER.test(name))) ["map-codebase", "fix-test", "add-tests"].forEach((id) => take(id));
  else if (facts.entries?.length) take("map-codebase");
  return [...lead, ...recipes.filter((r) => !lead.some((l) => l.id === r.id))];
}

/** Recipes edit the local draft; engine state only controls what can be sent. */
export function canUseTaskRecipes({ workspace, sessionId, startupDraftKey }: Snapshot) {
  return !!workspace && !draftFor({ workspace, sessionId, startupDraftKey }).sending;
}

/** Prepare a prompt, never send it or change the engine's permissions. */
export function insertTaskRecipe(prompt: string) {
  const snap = snapshot.value;
  if (!snap || !canUseTaskRecipes(snap)) return;
  ui.settingsOpen = false;
  addToPrompt(prompt);
}
