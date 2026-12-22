import { isProjectRelativePath, relativeTo } from './paths.ts';
import { toolTarget } from './toolFolds.ts';
import type { ToolEntry } from './types';

export interface Highlight {
  kind: 'Errors' | 'Warnings' | 'Failed tests' | 'Tests' | 'Matches';
  text: string;
  /** Diagnostic without its location when rendered beside a source link. */
  message?: string;
  file?: { path: string; line: number };
}

/** Command output isn't a URL. Only offer navigation for project paths, retaining
 * the original location in the receipt even when the link isn't available. */
function location(root: string, name: string, number: string) {
  const path = relativeTo(root, name.trim()).replace(/^\.\//, '');
  const line = Number(number);
  if (!root || !isProjectRelativePath(path) || !Number.isSafeInteger(line) || line < 1) return;
  return { path, line };
}

/** Extract evidence, never infer the command outcome. Limit both pattern work
 * on untrusted output and the number of rendered actions in an expanded run. */
export function commandLens(tool: ToolEntry, root: string) {
  const output = tool.output;
  if (!output || output.caption === 'diff' || tool.state === 'running'
    || !['run', 'verify', 'search'].includes(tool.activity)) return null;
  const command = toolTarget(tool);
  const search = tool.activity === 'search' || /^(?:rg|grep|git grep)\s/.test(command);
  const tests = tool.check || tool.activity === 'verify' || /\b(?:test|pytest|jest|vitest|nextest)\b/.test(command);
  // Keep scanning past a page of warnings for failures, preserving order within each tier.
  const failures: Highlight[] = [], others: Highlight[] = [];
  const capacity = 80;
  function retain(row: Highlight) {
    const tier = row.kind === 'Errors' || row.kind === 'Failed tests' ? failures : others;
    if (tier.length < capacity) tier.push(row);
    else clipped = true;
  }
  const limit = 128 * 1024;
  let clipped = output.text.length > limit;
  const lines = output.text.slice(0, limit).split(/\r?\n/);
  if (clipped) lines.pop();
  for (const [index, raw] of lines.entries()) {
    if (failures.length === capacity || (search && others.length === capacity)) { clipped = true; break; }
    if (raw.length > 1024) { clipped = true; continue; }
    const text = raw.replace(/\x1b\[[0-9;]*m/g, '').trim();
    if (!text) continue;
    if (search) {
      const hit = /^((?:[a-z]:)?[^:]+):(\d+):/i.exec(text);
      if (hit) retain({ kind: 'Matches', text, file: location(root, hit[1], hit[2]) });
      continue;
    }
    // TypeScript (both formats), GCC/Clang and Rust short diagnostics.
    const diagnostic = /^((?:[a-z]:[\\/])?[^:]+?)(?:\((\d+),\d+\)|:(\d+)(?::\d+)?):?\s*(?:-\s*)?((?:fatal )?(error|warning)\b.*)/i.exec(text);
    if (diagnostic) {
      const file = location(root, diagnostic[1], diagnostic[2] ?? diagnostic[3]);
      retain({ kind: diagnostic[5].toLowerCase() === 'error' ? 'Errors' : 'Warnings', text, file,
        message: file ? diagnostic[4] : undefined });
      continue;
    }
    // Rust's normal format gives the primary span on the next line.
    const rust = /^(error|warning)(?:\[\w+\])?: /.exec(text);
    if (rust) {
      const span = /^\s*--> ((?:[a-z]:)?[^:]+):(\d+):\d+\s*$/i.exec((lines[index + 1] ?? '').slice(0, 1024).replace(/\x1b\[[0-9;]*m/g, ''));
      retain({ kind: rust[1] === 'error' ? 'Errors' : 'Warnings', text,
        file: span ? location(root, span[1], span[2]) : undefined });
      continue;
    }
    if (!tests) continue;
    if (/^(?:test .+ \.\.\. FAILED|FAIL(?:ED)? |not ok \d+|✖ |× )/.test(text)) {
      retain({ kind: 'Failed tests', text });
    } else if (/^(?:test result: |Tests:\s|Tests\s+\d|# (?:tests|pass|fail|skipped) \d|ℹ (?:tests|pass|fail|skipped) \d|(?:=+ )?\d+ (?:passed|failed|skipped|errors?)\b)/.test(text)) {
      retain({ kind: 'Tests', text });
    }
  }
  const rows = failures.concat(others);
  return rows.length ? { rows: rows.slice(0, capacity), clipped: clipped || rows.length > capacity } : null;
}
