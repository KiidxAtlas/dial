/** Plain words for what a request lets Dial do; tools not listed keep their own name. */
const TOOL_ACTIONS: Record<string, string> = {
  bash: 'run a command', run: 'run a command', shell: 'run a command', bg: 'start a background job',
  monitor: 'start a watch',
  edit: 'edit files', write: 'write a file', write_file: 'write a file', ast_edit: 'edit code', delete: 'delete files', move: 'move files',
  web: 'use the web', fetch: 'fetch a web page', web_search: 'search the web', batch: 'run several tools at once',
  web_fetch: 'fetch a web page', jobs: 'manage background jobs',
  image_gen: 'generate or edit an image', image_generate: 'generate or edit an image',
  read: 'read content', search: 'search the project', create: 'write a file',
  exit_plan: 'start work on this plan',
};
export const approvalActionFor = (tool: string): string | null =>
  Object.hasOwn(TOOL_ACTIONS, tool.toLowerCase()) ? TOOL_ACTIONS[tool.toLowerCase()] : null;

/** The first written line of a request, saying when there is more to read. */
export function summaryLine(summary: string): string {
  const lines = summary.split('\n').map(line => line.trim()).filter(Boolean);
  return lines.length > 1 ? `${lines[0]} (+${lines.length - 1} more ${lines.length === 2 ? 'line' : 'lines'})` : lines[0] ?? '';
}

const COMMAND_TOOLS = new Set(['bash', 'run', 'shell', 'bg', 'batch', 'git', 'native']);
/** Commands that publish, or that throw work away: where they land matters as much as what they do. */
const CONSEQUENTIAL = [
  /\bgit\b[^\n;|&]*\s(push|merge|rebase|commit|clean)\b/,
  /\bgit\b[^\n;|&]*\s(reset\s[^\n;|&]*--hard|branch\s[^\n;|&]*-D)\b/,
  /\bgh\s+(pr|release|repo|workflow)\s+(create|merge|delete|edit|run|close)\b/,
  /\b(npm|pnpm|yarn|bun|cargo)\s+publish\b/,
  /\brm\s+-\w*[rf]/,
  /\b(deploy|terraform\s+(apply|destroy)|kubectl\s+(apply|delete))\b/,
];
export function needsPlace(tool: string, summary: string): boolean {
  return COMMAND_TOOLS.has(tool.toLowerCase()) && CONSEQUENTIAL.some(pattern => pattern.test(summary));
}
