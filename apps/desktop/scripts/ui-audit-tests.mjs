// Static audit aid. Never import suites: some start browsers or servers on load.
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import ts from 'typescript';

const root = new URL('../', import.meta.url);
const output = '.tmp/ui-audit/tests.md';

function parse(file) {
  const source = ts.createSourceFile(file, readFileSync(new URL(file, root), 'utf8'), ts.ScriptTarget.Latest);
  for (const diagnostic of source.parseDiagnostics) {
    throw new Error(`${file}: ${ts.flattenDiagnosticMessageText(diagnostic.messageText, '\n')}`);
  }
  return source;
}

// Mirror run-tests.mjs discovery, but take the exceptions from the runner itself.
const runner = parse('scripts/run-tests.mjs');
function exceptions(name) {
  for (const statement of runner.statements.filter(ts.isVariableStatement)) {
    for (const declaration of statement.declarationList.declarations) {
      const list = declaration.initializer;
      if (declaration.name.getText(runner) === name && list && ts.isArrayLiteralExpression(list)
        && list.elements.every(ts.isStringLiteral)) {
        return new Set(list.elements.map(item => `scripts/${item.text}`));
      }
    }
  }
  throw new Error(`Review suite classification: expected a literal ${name} list in run-tests.mjs`);
}
const logic = exceptions('logic');
const chromiumOnly = exceptions('chromiumOnly');
function classify(file) {
  if (!file.endsWith('.test.mjs')) return null;
  if (file.startsWith('src/') || file.startsWith('packaging/runtime/') || logic.has(file)) return 'test:logic';
  if (/^scripts\/[^/]+$/.test(file)) return chromiumOnly.has(file) ? 'test:ui (Chromium only)' : 'test:ui';
  return null;
}
// Suites in other languages, with the command that runs each. Their cases are not indexed here.
const otherRunners = new Map([
  ['packaging/engine/fetch.test.py', 'make test-logic (Python)'],
  ['packaging/guest/test_launch.py', 'make test-logic (Python)'],
  ['scripts/test-release-policy.py', 'make test-logic (Python)'],
  ['packaging/macos-guest/tests/run.sh', 'make test-behavior (Apple silicon)'],
  ['packaging/macos-guest/tests/main.swift', 'packaging/macos-guest/tests/run.sh'],
  ['packaging/macos-guest/tests/guest/main.swift', 'packaging/macos-guest/tests/run.sh'],
  ['packaging/macos-guest/tests/bridge/main.swift', 'packaging/macos-guest/tests/run.sh'],
  ['scripts/browser-panel-smoke.py', 'by hand against a built Desktop app'],
]);

function declarations(file) {
  const source = parse(file);
  const names = new Set();
  for (const statement of source.statements) {
    if (!ts.isImportDeclaration(statement) || statement.moduleSpecifier.text !== 'node:test') continue;
    const clause = statement.importClause;
    if (clause?.name) names.add(clause.name.text);
    const bindings = clause?.namedBindings;
    if (bindings && ts.isNamedImports(bindings)) {
      for (const item of bindings.elements) {
        if (['test', 'it'].includes((item.propertyName ?? item.name).text)) names.add(item.name.text);
      }
    }
  }
  const entries = [];
  function visit(node) {
    if (ts.isCallExpression(node)) {
      const call = node.expression.getText(source);
      const base = call.replace(/\.(skip|todo|only)$/, '');
      if (names.has(base) || base === 't.test') {
        const title = node.arguments[0];
        const line = source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;
        const literal = title && ts.isStringLiteralLike(title);
        const text = literal ? title.text : title?.getText(source) ?? '(unnamed)';
        const assertions = [];
        function inspect(child) {
          if (ts.isCallExpression(child)) {
            const operation = child.expression.getText(source);
            if (/^assert(?:\.\w+)?$/.test(operation) || operation.endsWith('.waitFor')) {
              const at = source.getLineAndCharacterOfPosition(child.getStart(source)).line + 1;
              assertions.push(`[${operation.split('.').at(-1)}:${at}](../../${file}#L${at})`);
            }
            if (operation === 't.test') return; // Indexed under the child case.
          }
          ts.forEachChild(child, inspect);
        }
        for (const arg of node.arguments) {
          if (ts.isArrowFunction(arg) || ts.isFunctionExpression(arg)) inspect(arg.body);
        }
        entries.push({ line, call, text, literal, assertions });
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
  return entries;
}

const files = ['scripts', 'src', 'packaging'].flatMap(dir =>
  readdirSync(new URL(dir, root), { recursive: true })
    .map(path => `${dir}/${path.replaceAll('\\', '/')}`)
    .filter(path => !path.includes('/__pycache__/') && (
      /\.(test|spec)\.[cm]?[jt]sx?$/.test(path) || /\/(test[-_].*|.*\.(test|spec)|.*-smoke)\.py$/.test(path)
      || /\/tests\/.*\.(swift|sh)$/.test(path)
    )),
).sort();

const groups = [];
const gaps = [];
const elsewhere = [];
let total = 0;
let dynamic = 0;
for (const file of files) {
  const suite = classify(file);
  if (!suite) {
    const runner = otherRunners.get(file);
    if (runner) {
      elsewhere.push(`- ${file} — ${runner}`);
      continue;
    }
    gaps.push(`- ${file} — outside the Desktop Node runner; not indexed`);
    continue;
  }
  const entries = declarations(file);
  if (!entries.length) {
    gaps.push(`- ${file} — ${suite}, no recognized declarations`);
    continue;
  }
  groups.push(`\n## ${file} — ${suite} (${entries.length})\n`);
  for (const { line, call, text, literal, assertions } of entries) {
    total++;
    if (!literal) dynamic++;
    const title = text.replaceAll('\n', ' ');
    groups.push(`- [${file}:${line}](../../${file}#L${line}) ${call}${literal ? '' : ' (expression)'} — \`\` ${title} \`\``);
    groups.push(`  - ${assertions.join(', ') || 'Review helper or indirect assertions manually.'}`);
  }
}
if (!total) throw new Error('No Desktop test declarations found');
const missing = [...otherRunners.keys()].filter(file => !files.includes(file));
if (missing.length) throw new Error(`Runner list names missing suites: ${missing.join(', ')}`);
const summary = `${total} declaration sites (${dynamic} title expressions), ${elsewhere.length} suites run elsewhere, ${gaps.length} file gaps`;
const report = [
  '# Desktop test source index', '', summary, '',
  'Generated by `node scripts/ui-audit-tests.mjs` from apps/desktop. No tests run; no pass or surface coverage inferred.',
  'Labels reflect scripts/run-tests.mjs routing, not browser availability or outcomes.',
  'Counts include imported node:test test/it calls and t.test subtests, not expanded cases. Loops, conditions, skips and options are not evaluated.',
  'Links locate direct assertions and waits in inline callbacks. They cannot prove a branch ran or a wait checked the correct behavior.',
  'Wrappers, shadowing, other context names and nonstandard file names need manual review. Expression titles show source, not resolved values.',
  '', '## Run elsewhere', '', ...elsewhere, '', '## File gaps', '', ...(gaps.length ? gaps : ['None.']), ...groups, '',
];
mkdirSync(new URL('.tmp/ui-audit/', root), { recursive: true });
writeFileSync(new URL(output, root), report.join('\n'));
console.log(`${output}: ${summary}`);
