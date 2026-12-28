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
    const cues = attrs.filter(a => /^(v-(if|else|show|for|html|on:|model)|@|:?(is|to|sandbox)=|:?role=|:?aria-label=|:?title=|:?tabindex=)/.test(a));
    if (cues.length || /^(button|a|input|textarea|select|summary|video|iframe|dialog|canvas|teleport|component)$/i.test(node.tag)) {
      sites.push({ line: node.loc.start.line, tag: node.tag, cues });
    }
    node.children.forEach(visit);
  }
  descriptor.template?.ast?.children.forEach(visit);
  return sites;
}

// A native file can own multiple independent surfaces. Keep every call site for review,
// but gate only the owner/kind pairs: line shifts and repeated calls aren't new surfaces.
const nativePatterns = {
  dialog: /\.dialog\s*\(/g,
  window: /\bWebviewWindowBuilder::new\s*\(/g,
  webview: /\bWebviewBuilder::new\s*\(/g,
  menu: /\b(?:MenuBuilder::new|Menu::default|MenuItem::with_id|TrayIconBuilder::new)\s*\(/g,
  notification: /\.notification\s*\(/g,
  macNotification: /\bmac_usernotifications::Notification::new\s*\(/g,
  windowsToast: /\bToast::new\s*\(/g,
  notificationBuilder: /(?<!::)\bNotification::new\s*\(/g,
};
export function nativeSites(text) {
  const sites = [];
  for (const [kind, pattern] of Object.entries(nativePatterns)) {
    for (const match of text.matchAll(pattern)) {
      sites.push({ kind, line: text.slice(0, match.index).split('\n').length, call: match[0].trim() });
    }
  }
  return sites.sort((a, b) => a.line - b.line);
}

export function scriptSources(files) {
  const sources = { menu: new Map(), event: new Map(), listen: new Map(), devicePreference: new Map(), command: new Map() };
  for (const [file, text] of files) {
    const descriptor = file.endsWith('.vue') ? parse(text).descriptor : null;
    const blocks = descriptor ? [descriptor.script, descriptor.scriptSetup].filter(Boolean) : [{ content: text }];
    for (const block of blocks) {
      const source = ts.createSourceFile('script.ts', block.content, ts.ScriptTarget.Latest);
      function record(domain, value) {
        const paths = sources[domain].get(value) ?? new Set();
        paths.add(`src/${file}`);
        sources[domain].set(value, paths);
      }
      // Include providers of MenuItem arrays and template-only openers, not just script calls.
      const helpers = new Map();
      for (const statement of source.statements.filter(ts.isImportDeclaration)) {
        const bindings = statement.importClause?.namedBindings;
        if (!bindings || !ts.isNamedImports(bindings)) continue;
        const module = statement.moduleSpecifier.text;
        for (const item of bindings.elements) {
          const name = (item.propertyName ?? item.name).text;
          if (/\/ui(?:\.ts)?$/.test(module) && ['openMenu', 'MenuItem'].includes(name)) record('menu', file);
          if ((module === '@tauri-apps/api/event' && name === 'listen') ||
              (/\/devicePreference(?:\.ts)?$/.test(module) && name === 'devicePreference')) {
            helpers.set(item.name.text, name);
          }
        }
      }
      function visit(node, commands = file === 'commands.ts') {
        if (file === 'sessionActions.ts' && ts.isFunctionDeclaration(node) && node.name?.text === 'sessionItems') commands = true;
        if (ts.isCallExpression(node)) {
          const callee = node.expression;
          const name = ts.isIdentifier(callee) ? helpers.get(callee.text) :
            ts.isPropertyAccessExpression(callee) && callee.name.text === 'addEventListener' ? 'event' : null;
          if (name) {
            const arg = node.arguments[0];
            assert(arg && ts.isStringLiteralLike(arg), `Review dynamic ${name} key in src/${file}`);
            record(name, arg.text);
          }
        }
        if (commands && ts.isPropertyAssignment(node) && node.name.getText(source) === 'id') {
          const id = node.initializer;
          assert(ts.isTemplateExpression(id) || ts.isStringLiteralLike(id), 'Review dynamic command ID');
          record('command', ts.isTemplateExpression(id) ? `${id.head.text}*` : id.text);
        }
        ts.forEachChild(node, child => visit(child, commands));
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
  components[21] += ' features/overlay/OverlayHud.vue';
  group('vue', src.filter(f => f.endsWith('.vue')), components, 'src/');
  for (const entry of entries) entry.sites = templateSites(entry.path, files.get(entry.path.slice(4)));
  group('window', readdirSync(root).filter(f => f.endsWith('.html')), scope.windows, '', '.html');
  group('dialog', src.filter(f => files.get(f).includes('@tauri-apps/plugin-dialog')), scope.dialogs, 'src/');
  // Reuse the component's primary pass for each dynamic rendering boundary.
  for (const [kind, matches] of Object.entries({
    teleport: site => site.tag.toLowerCase() === 'teleport',
    iframe: site => site.tag === 'iframe',
    html: site => site.cues.some(cue => cue.startsWith('v-html')),
    component: site => site.tag === 'component',
  })) {
    const owners = entries.filter(entry => entry.id.startsWith('vue:') && entry.sites.some(matches));
    reconcile(kind, owners.map(entry => entry.path.slice(4)), scope.dynamic[kind]);
    for (const { pass, path, sites } of owners) add(`${kind}:${path.slice(4)}`, pass, { path, sites: sites.filter(matches) });
  }
  const native = new Map();
  for (const file of walk('src-tauri/src')) {
    if (!file.endsWith('.rs') || file.endsWith('tests.rs')) continue;
    const sites = nativeSites(read(`src-tauri/src/${file}`));
    if (sites.length) native.set(file, sites);
  }
  reconcile('native', [...native.keys()], Object.keys(scope.native));
  for (const [file, sites] of native) {
    const [pass, kinds] = scope.native[file];
    reconcile(`native:${file}`, [...new Set(sites.map(site => site.kind))], words(kinds));
    add(`native:${file}`, pass, { path: `src-tauri/src/${file}`, sites });
  }
  const discovered = states();
  reconcile('domains', Object.keys(discovered), Object.keys(scope.states));
  for (const [domain, values] of Object.entries(discovered)) {
    const [pass, names] = scope.states[domain];
    reconcile(domain, values, words(names));
    for (const value of values) add(`${domain}:${value}`, pass);
  }
  const sourcePass = { menu: 21, event: 28, listen: 28, devicePreference: 24, command: 21 };
  for (const [domain, sites] of Object.entries(scriptSources(files))) {
    reconcile(domain, [...sites.keys()], words(scope.sources[domain]));
    for (const [value, paths] of sites) add(`${domain}:${value}`, sourcePass[domain], { paths: [...paths] });
  }
  return entries;
}

// Join the hand-reviewed requirements to discovery, without copying pass outcomes to children.
export function reviewMatrix(entries) {
  const rows = read('docs/ui-audit/coverage.md').split('\n').filter(line => /^\| \[.\] \d\d /.test(line));
  reconcile('review passes', rows.map(line => line.slice(6, 8)),
    Array.from({ length: 30 }, (_, i) => String(i + 1).padStart(2, '0')));
  const lines = ['# Desktop review queue', '',
    'Generated candidates, not results. Check applicability per ID, including the cross-cutting passes 27–30.',
    'Record decisions and evidence in [coverage](../../docs/ui-audit/coverage.md), not here. See inventory.json for sites.', ''];
  for (const row of rows) {
    const [, heading, scope, check] = row.split('|').map(cell => cell.trim());
    assert(scope && check, `Missing review requirements: ${heading}`);
    const pass = Number(row.slice(6, 8));
    lines.push(`## ${heading.slice(4)}`, '', `States and interactions: ${scope}`, '', `Required check: ${check}`, '');
    for (const item of entries.filter(item => item.pass === pass)) {
      const owners = item.paths ?? (item.path ? [item.path] : []);
      lines.push(`- \`${item.id}\` ${owners.map(file => `[${file}](../../${file})`).join(', ')}`);
    }
    lines.push('');
  }
  return lines.join('\n');
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const entries = inventory();
  const dir = resolve(root, '.tmp/ui-audit');
  mkdirSync(dir, { recursive: true });
  writeFileSync(resolve(dir, 'inventory.json'), JSON.stringify(entries, null, 2) + '\n');
  writeFileSync(resolve(dir, 'review.md'), reviewMatrix(entries));
  console.log(`${entries.length} classified IDs, ${entries.filter(e => e.id.startsWith('vue:')).reduce((n, e) => n + e.sites.length, 0)} template sites. Discovery only; no verification credit.`);
}
