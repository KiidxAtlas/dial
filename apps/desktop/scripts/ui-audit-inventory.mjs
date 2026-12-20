// Compare independently maintained audit scope with declarations, never with a test pass count.
import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import { parse } from 'vue/compiler-sfc';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const read = file => readFileSync(resolve(root, file), 'utf8');
const walk = dir => readdirSync(resolve(root, dir), { recursive: true }).map(file => file.split(sep).join('/')).sort();
const words = text => text.trim().split(/\s+/);

export function reconcile(name, declared, classified) {
  const actual = new Set(declared), expected = new Set(classified);
  assert.equal(actual.size, declared.length, `${name}: duplicate declaration`);
  assert.equal(expected.size, classified.length, `${name}: duplicate classification`);
  const missing = declared.filter(key => !expected.has(key));
  const stale = classified.filter(key => !actual.has(key));
  assert(!missing.length && !stale.length, `${name}: unclassified [${missing}], stale [${stale}]`);
}

// Resolve discriminated unions and tuple-derived types without executing application modules.
const domains = {
  types: ['Entry', 'ToolActivity', 'ToolState', 'TranscriptOutcome', 'ProofState', 'VoicePhase'],
  chatApp: ['ChatAppKind'], ui: ['InspectorTab', 'DockPanel'], undoReport: ['UndoStatus'],
  appRunner: ['AppRunStatus'], runtimeUpdates: ['RuntimeStatus'],
};
function states() {
  const files = Object.keys(domains).map(name => resolve(root, `src/${name}.ts`));
  const program = ts.createProgram(files, { noResolve: true, lib: ['lib.es5.d.ts'], types: [], strict: true });
  const checker = program.getTypeChecker();
  const result = {};
  for (const [index, names] of Object.values(domains).entries()) {
    const source = program.getSourceFile(files[index]);
    for (const name of names) {
      const node = source.statements.find(n => ts.isTypeAliasDeclaration(n) && n.name.text === name);
      assert(node, `Missing type ${name}`);
      const type = checker.getTypeAtLocation(node);
      assert(type.isUnion(), `Review ${name}: expected a union`);
      result[name] = type.types.map(member => {
        const value = name === 'Entry' ? checker.getTypeOfSymbolAtLocation(member.getProperty('kind'), node) : member;
        assert(value.isStringLiteral(), `Review nonliteral ${name}`);
        return value.value;
      });
    }
  }
  const nav = ts.createSourceFile('settingsNav.ts', read('src/settingsNav.ts'), ts.ScriptTarget.Latest);
  const pages = nav.statements.filter(ts.isVariableStatement).flatMap(s => s.declarationList.declarations)
    .find(d => d.name.getText(nav) === 'PAGES')?.initializer;
  assert(pages && ts.isArrayLiteralExpression(pages), 'Review Settings registry');
  result.Settings = pages.elements.map(page => {
    const id = page.properties?.find(p => p.name?.getText(nav) === 'id')?.initializer;
    assert(id && ts.isStringLiteral(id), 'Review nonliteral Settings page');
    return id.text;
  });
  return result;
}

// Index sites, not instances: v-for, v-html, teleports and runtime menus need rendered checks.
function templateSites(file, text) {
  const { descriptor, errors } = parse(text, { filename: file });
  assert.deepEqual(errors, [], file);
  const sites = [];
  function visit(node) {
    if (!node.tag) return;
    const attrs = node.props.map(p => p.loc.source);
    const cues = attrs.filter(a => /^(v-(if|else|show|for|html)|@|:?role=|:?aria-label=|:?title=|:?tabindex=)/.test(a));
    if (cues.length || /^(button|a|input|textarea|select|summary|video|iframe|dialog|canvas)$/.test(node.tag)) {
      sites.push({ line: node.loc.start.line, tag: node.tag, cues });
    }
    node.children.forEach(visit);
  }
  descriptor.template?.ast?.children.forEach(visit);
  return sites;
}

function scriptSources(files) {
  const sources = { listen: new Map(), devicePreference: new Map(), command: new Map() };
  for (const [file, text] of files) {
    if (file !== 'commands.ts' && !/devicePreference|\blisten\b/.test(text)) continue;
    const descriptor = file.endsWith('.vue') ? parse(text).descriptor : null;
    const blocks = descriptor ? [descriptor.script, descriptor.scriptSetup].filter(Boolean) : [{ content: text }];
    for (const block of blocks) {
      const source = ts.createSourceFile('script.ts', block.content, ts.ScriptTarget.Latest);
      function record(domain, value) {
        const paths = sources[domain].get(value) ?? new Set();
        paths.add(`src/${file}`);
        sources[domain].set(value, paths);
      }
      function visit(node) {
        if (ts.isCallExpression(node) && ts.isIdentifier(node.expression)) {
          const name = node.expression.text;
          const arg = node.arguments[0];
          if ((name === 'listen' || name === 'devicePreference') && arg && ts.isStringLiteralLike(arg)) record(name, arg.text);
        }
        if (file === 'commands.ts' && ts.isPropertyAssignment(node) && node.name.getText(source) === 'id') {
          const id = node.initializer;
          assert(ts.isTemplateExpression(id) || ts.isStringLiteralLike(id), 'Review dynamic command ID');
          record('command', ts.isTemplateExpression(id) ? `${id.head.text}*` : id.text);
        }
        ts.forEachChild(node, visit);
      }
      visit(source);
    }
  }
  return sources;
}

export function inventory() {
  const scope = JSON.parse(read('dev/audit/surfaces.json'));
  const src = walk('src').filter(f => /\.(vue|ts)$/.test(f));
  const files = new Map(src.map(f => [f, read(`src/${f}`)]));
  const entries = [];
  function add(id, pass, detail = {}) {
    assert(Number.isInteger(+pass) && +pass >= 1 && +pass <= 30, `Invalid pass for ${id}`);
    entries.push({ id, pass: +pass, ...detail });
  }
  function group(name, actual, groups, prefix, suffix = '') {
    const expected = [];
    for (const [pass, values] of Object.entries(groups)) {
      for (const value of words(values)) {
        const path = value + suffix;
        expected.push(path);
        add(`${name}:${path}`, pass, { path: prefix + path });
      }
    }
    reconcile(name, actual, expected);
  }
  const components = { 20: 'App.vue' };
  for (const [pass, names] of Object.entries(scope.components)) {
    components[pass] = [components[pass], ...words(names).map(n => `components/${n}.vue`)].filter(Boolean).join(' ');
  }
  components[25] += ' ' + words(scope.companion).map(n => `features/companion/${n}.vue`).join(' ');
  group('vue', src.filter(f => f.endsWith('.vue')), components, 'src/');
  for (const entry of entries) entry.sites = templateSites(entry.path, files.get(entry.path.slice(4)));
  group('window', readdirSync(root).filter(f => f.endsWith('.html')), scope.windows, '', '.html');
  group('dialog', src.filter(f => files.get(f).includes('@tauri-apps/plugin-dialog')), scope.dialogs, 'src/');
  const native = walk('src-tauri/src').filter(f => f.endsWith('.rs') && !f.endsWith('tests.rs') &&
    /\.dialog\(\)|WebviewWindowBuilder::new|\.notification\(\)|MenuBuilder::new/.test(read(`src-tauri/src/${f}`)));
  group('native', native, scope.native, 'src-tauri/src/', '.rs');
  const discovered = states();
  reconcile('domains', Object.keys(discovered), Object.keys(scope.states));
  for (const [domain, values] of Object.entries(discovered)) {
    const [pass, names] = scope.states[domain];
    reconcile(domain, values, words(names));
    for (const value of values) add(`${domain}:${value}`, pass);
  }
  const sourcePass = { listen: 28, devicePreference: 24, command: 21 };
  for (const [domain, sites] of Object.entries(scriptSources(files))) {
    reconcile(domain, [...sites.keys()], words(scope.sources[domain]));
    for (const [value, paths] of sites) add(`${domain}:${value}`, sourcePass[domain], { paths: [...paths] });
  }
  return entries;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const entries = inventory();
  const dir = resolve(root, '.tmp/ui-audit');
  mkdirSync(dir, { recursive: true });
  writeFileSync(resolve(dir, 'inventory.json'), JSON.stringify(entries, null, 2) + '\n');
  console.log(`${entries.length} classified IDs, ${entries.reduce((n,e) => n + (e.sites?.length ?? 0), 0)} template sites. Discovery only; no verification credit.`);
}
